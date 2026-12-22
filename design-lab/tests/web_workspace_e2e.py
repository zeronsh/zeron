#!/usr/bin/env python3
"""Lane 29 runtime check: the browser editor on lane 28's HTTP core.

Offline (no engine, no profile, no account), the default way to run it:
    python3 -B design-lab/tests/web_workspace_e2e.py --host /abs/host-copy \
        --bridge /abs/bridge --playwright /abs/node_modules/playwright-core \
        --chrome /usr/bin/chromium --shots DIR
  --host is a private copy of the assembled plugin (lanes 01, 28, 29) whose
  build/design-lab/zeron.luau is replaced by review_support's in-memory zeron,
  with tests/review_support.luau, workspace_db.luau and web_workspace_host.luau
  beside it. The real service.luau and every engine extension answer in a
  `luau` REPL (web_workspace_host.luau) with one synthetic Design.

Live (a real headless zeron-engine): only inside the isolated runner, with
DESIGN_LAB_GUARDED_LAUNCH=1 from the coordinator, --live and one plugin route:
    ... --engine /abs/zeron-engine --plugin /abs/assembled/design-lab --live \
        (--launcher-only | --data DIR --reviewed-hash HASH)
  The harness never reviews, signs, decides or installs a plugin
  (parity/plugin_ready.py). --launcher-only copies the unapproved plugin into
  this run's folder, checks the engine lists it pending and granted nothing,
  and stops before any service call. --data is an engine folder inside the
  claimed profile where the person turned Design Lab on; ListPlugins must show
  it on with --reviewed-hash and exactly its manifest's grants first.
  An empty HOME and XDG dirs in the run folder, nothing else of the
  environment, edge on a closed loopback port, error reporting off.

- Transport: `bridge`, built from web_workspace_bridge.rs, is lane 28's
  review_server.rs HTTP core on a free loopback port. Each request goes to the
  plugin's `review_http` with the arguments `zeron plugin design-review` sends.
- Browser: headless Chromium through Playwright, a fresh private context per
  person, no display or session bus in its environment, file inputs fed
  directly (web_workspace_e2e.cjs): no chooser or dialog of any kind.
- Kept: pass/fail lines and screenshots only. The temporary folder (and with
  it any engine log) is removed at the end; every process started is stopped.
"""
import argparse
import asyncio
import base64
import json
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib

from websockets.asyncio.client import connect as ws_connect

HERE = Path(__file__).resolve().parent
SWARM = Path.home() / "Documents/dev/tmp/design-parity-4b15-MNYM"
PLUGIN = "design-lab"
CHAT = "e2e-ws29"
RESULTS = []
REQUESTS = []


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def check(name, cond, detail=""):
    RESULTS.append((name, bool(cond)))
    print(("PASS " if cond else "FAIL ") + name + ("" if cond else f"  {str(detail)[:800]}"), flush=True)


def png(w, h, rgb):
    raw = b"".join(b"\x00" + bytes(rgb) * w for _ in range(h))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


class Rpc:
    """Engine IPC with concurrent calls (the bridge and the scenario share it)."""

    def __init__(self, ws):
        self.ws, self.n, self.waiting = ws, 0, {}
        self.reader = asyncio.create_task(self.read())

    async def read(self):
        async for raw in self.ws:
            frame = json.loads(raw)
            fut = self.waiting.pop(frame.get("id"), None)
            if fut and not fut.done():
                fut.set_result(frame)

    async def call(self, method, params, timeout=120):
        self.n += 1
        mine = self.n
        fut = asyncio.get_running_loop().create_future()
        self.waiting[mine] = fut
        await self.ws.send(json.dumps({"id": mine, "method": method, "params": params}))
        frame = await asyncio.wait_for(fut, timeout)
        if "err" in frame or "error" in frame:
            raise RuntimeError(f"{method}: {frame.get('err') or frame.get('error')}")
        return frame.get("ok")

    async def tool(self, tool, args):
        reply = await self.call("CallPluginTool", {"plugin": PLUGIN, "tool": tool, "args": args, "chatId": CHAT})
        if not reply.get("ok"):
            raise RuntimeError(f"{tool}: {reply}")
        return reply["value"]

    async def service(self, method, args):
        reply = await self.call("CallPluginService", {"plugin": PLUGIN, "method": method, "args": args, "timeout": 60})
        if not reply.get("ok"):
            raise RuntimeError(f"{method}: {reply.get('message') or reply}")
        return reply["value"]

    async def make_design(self):
        """An agent makes the design (design_execute), as in the Lab."""
        await self.tool("design_execute", {"name": "Checkout", "snippet": """
G.screen = Insert({type="frame", name="Checkout", width=480, height=340, fill="#FFFFFF"})
G.card = Insert(G.screen, {type="frame", name="Card", x=24, y=24, width=200, height=120, fill="#2563EB", cornerRadius=16})
G.row = Insert(G.screen, {type="frame", name="Row", x=24, y=180, layout="horizontal", gap=10})
Insert(G.row, {type="rectangle", name="A", width=60, height=40, fill="#16A34A"})
Insert(G.row, {type="rectangle", name="B", width=60, height=40, fill="#F59E0B"})
Insert(G.screen, {type="text", name="Title", x=250, y=40, content="Draft total 4242", fontSize=28, fill="#111111"})
"""})
        st = await self.tool("design_state", {})
        did = (st.get("recent") or [{}])[0].get("did")
        tree = await self.service("tree", {"did": did})
        ids = {}
        def walk(nodes):
            for n in nodes or []:
                ids[n.get("name")] = n.get("id")
                walk(n.get("children"))
        walk(tree.get("nodes") or [])
        return did, ids

    async def agent_update(self, did, nid, props):
        """An agent edit, outside the lease, as agents do (design_execute)."""
        props_luau = ", ".join(f'{k}="{v}"' for k, v in props.items())
        r = await self.tool("design_execute", {"did": did, "snippet": f'Update("{nid}", {{{props_luau}}})'})
        return "error" not in r


class Host:
    """No engine: the assembled service in a `luau` REPL on review_support's
    in-memory zeron (web_workspace_host.luau), one call at a time."""

    def __init__(self, proc):
        self.proc, self.lock = proc, asyncio.Lock()

    @classmethod
    async def start(cls, root):
        proc = await asyncio.create_subprocess_exec("stdbuf", "-oL", "-eL", "luau", cwd=str(root), stdin=asyncio.subprocess.PIPE,
                                                    stdout=asyncio.subprocess.PIPE, limit=64 * 1024 * 1024)
        h = cls(proc)
        proc.stdin.write(b'B = require("./tests/web_workspace_host")\n')
        await proc.stdin.drain()
        assert await h.reply() == "ready", "host did not start"
        return h

    async def reply(self):
        while True:
            line = await self.proc.stdout.readline()
            if not line:
                raise RuntimeError("host exited")
            line = line.decode().rstrip("\n")
            if line.startswith("@@"):
                return line[2:]

    async def raw(self, method, args):
        async with self.lock:
            req = json.dumps({"m": method, "args": args}).encode().hex()
            self.proc.stdin.write(f'B.h("{req}")\n'.encode())
            await self.proc.stdin.drain()
            return json.loads(await self.reply())

    async def service(self, method, args):
        reply = await self.raw(method, args)
        if not reply.get("ok"):
            raise RuntimeError(f"{method}: {reply.get('message') or reply}")
        return reply["value"]

    async def make_design(self):
        v = await self.service("fixture", {})
        return v["did"], v["ids"]

    async def agent_update(self, did, nid, props):
        await self.service("agent_update", {"did": did, "id": nid, "props": props})
        return True


async def serve_bridge(rpc, proc):
    """The CLI's forwarding loop: one request line in, one reply line out."""
    while True:
        line = await proc.stdout.readline()
        if not line:
            return
        args = json.loads(line)
        try:
            v = await rpc.service("review_http", args)
            status = int(v.get("status") or 502)
            headers = v.get("headers") or {}
            body = v.get("body") or ""
            data = base64.b64decode(body) if v.get("encoding") == "base64" else body.encode()
        except Exception as e:  # the CLI answers 502 when the plugin can't
            status, headers, data = 502, {"content-type": "text/plain; charset=utf-8"}, b"Design Lab is not reachable"
            print("bridge:", e, flush=True)
        heads = "".join(f"{k}\n{v}\n" for k, v in headers.items() if isinstance(v, str))
        proc.stdin.write(f"{status}\t{heads.encode().hex()}\t{data.hex()}\n".encode())
        await proc.stdin.drain()
        REQUESTS.append({"method": args["method"], "path": args["path"], "query": args.get("query") or "",
                         "auth": bool(args.get("auth")), "status": status})


async def scenario(rpc, a, profile):
    did, ids = await rpc.make_design()
    check("tree lists Card, A and B", did and all(ids.get(k) for k in ("Card", "A", "B")), ids)

    # 28's transport in front of the engine
    bridge = await asyncio.create_subprocess_exec(str(a.bridge), stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                                                  stderr=asyncio.subprocess.PIPE, limit=32 * 1024 * 1024)
    pump = asyncio.create_task(serve_bridge(rpc, bridge))
    first = (await asyncio.wait_for(bridge.stderr.readline(), 60)).decode().strip()
    origin = first.split(" ", 1)[1] if first.startswith("review ") else ""
    check("lane 28 HTTP core serving on loopback", origin.startswith("http://127.0.0.1:"), first)
    async def drain_log():
        while True:
            l = await bridge.stderr.readline()
            if not l:
                return
            (profile / "bridge.log").open("a").write(l.decode())
    logger = asyncio.create_task(drain_log())

    email = "bo.longname.reviewer@example-design-agency.org"
    inv = await rpc.service("share_link", {"did": did, "action": "create", "kind": "invite", "email": email, "rights": {"comment": True, "edit": True}})
    inv2 = await rpc.service("share_link", {"did": did, "action": "create", "kind": "invite", "email": "ana@example.org", "rights": {"comment": True, "edit": True}})
    anyl = await rpc.service("share_link", {"did": did, "action": "create", "kind": "anyone", "rights": {"comment": True, "edit": True, "live": True}})
    sid = ((await rpc.service("share_state", {"did": did})).get("share") or {}).get("sid")
    check("invite with an explicit edit grant", inv["link"]["rights"].get("edit") is True, inv["link"])
    check("anyone link gets no workspace", not anyl["link"]["rights"].get("live") and not anyl["link"]["rights"].get("edit"), anyl["link"])

    pic = profile / "orange.png"
    pic.write_bytes(png(160, 120, (240, 140, 50)))
    # An allowlist, not the caller's environment: no display, session bus,
    # proxies, real HOME or XDG dirs reach node or the browser.
    home = profile / "home"
    for sub in (".config", ".cache"):
        (home / sub).mkdir(parents=True, exist_ok=True)
    # Chromium keeps its profile and a socket in TMPDIR, and a socket path
    # must be short: a small private folder in /tmp, removed at the end.
    short = Path(tempfile.mkdtemp(prefix="ws29-", dir="/tmp"))
    env = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "TZ": "UTC", "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"),
           "XDG_CACHE_HOME": str(home / ".cache"), "TMPDIR": str(short), "PWCORE": str(a.playwright), "CHROME": str(a.chrome)}
    node = await asyncio.create_subprocess_exec("node", str(HERE / "web_workspace_e2e.cjs"),
                                                json.dumps({"origin": origin, "sid": sid, "invite": inv["token"], "invite2": inv2["token"], "anyone": anyl["token"],
                                                            "picture": str(pic), "shots": str(a.shots), "email": email, "draft": "4242",
                                                            "browserHome": str(profile / "browser")}),
                                                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, env=env, limit=8 * 1024 * 1024)
    result = None
    async def node_says():
        nonlocal result
        while True:
            raw = await node.stdout.readline()
            if not raw:
                return
            line = raw.decode().rstrip("\n")
            if line.startswith("STEP "):
                name = line[5:]
                detail = await step(rpc, name, did, ids, inv["link"]["id"])
                node.stdin.write((json.dumps(detail) + "\n").encode())
                await node.stdin.drain()
            elif line.startswith("RESULT "):
                result = json.loads(line[7:])
            else:
                print("  browser:", line, flush=True)
    try:
        await asyncio.wait_for(node_says(), 600)
        await node.wait()
    finally:
        if node.returncode is None:
            node.kill()
            await node.wait()
        shutil.rmtree(short, ignore_errors=True)
    check("browser driver finished", node.returncode == 0 and result is not None, node.returncode)
    r = result or {}
    for name, (ok, detail) in (r.get("checks") or {}).items():
        check("browser: " + name, ok, detail)
    check("no console errors in the browser", not r.get("errors"), r.get("errors"))

    # what went over the wire, as 28's core forwarded it
    api = [q for q in REQUESTS if "/api/" in q["path"] and q["path"].startswith("/w/")]
    check("every /w/ API call carried the bearer", api and all(q["auth"] for q in api), [q for q in api if not q["auth"]][:5])
    check("no token in any request line", all("k=" not in q["query"] and "token" not in q["query"].lower() for q in REQUESTS), [q for q in REQUESTS if q["query"]][:5])
    check("no state reached the review-only session", any(q["path"].endswith("/api/state") and q["status"] == 403 for q in REQUESTS), [q for q in REQUESTS if q["status"] >= 400][:8])

    bridge.terminate()
    await bridge.wait()
    pump.cancel()
    logger.cancel()


async def node_fill(rpc, did, nid):
    n = await rpc.service("node", {"did": did, "id": nid})
    return (n.get("node") or {}).get("fill")


async def node_box(rpc, did, nid):
    n = await rpc.service("node", {"did": did, "id": nid})
    return n.get("box") or {}


async def step(rpc, name, did, ids, invite_id):
    """Things that happen outside the browser while it runs."""
    if name == "agent-red":
        ok = await rpc.agent_update(did, ids["Card"], {"fill": "#DC2626"})
        return {"ok": ok, "fill": await node_fill(rpc, did, ids["Card"])}
    if name.startswith("agent-fill-"):
        ok = await rpc.agent_update(did, ids["Card"], {"fill": "#" + name[11:]})
        return {"ok": ok}
    if name == "row-boxes":
        a, b = await node_box(rpc, did, ids["A"]), await node_box(rpc, did, ids["B"])
        return {"a": a, "b": b}
    if name.startswith("fill-of-"):
        return {"fill": await node_fill(rpc, did, ids[name[8:]])}
    if name == "window-takeover":
        who = {"did": did, "session": "win:e2e" + str(int(time.time())), "name": "Design Lab"}
        await rpc.service("ws_open", who)
        r = await rpc.service("ws_lease", dict(who, action="takeover"))
        return {"held": (r.get("lease") or {}).get("held")}
    if name == "downgrade":
        # The owner cuts the invite to comments: no workspace any more.
        r = await rpc.service("share_link", {"did": did, "action": "update", "id": invite_id, "rights": {"comment": True}})
        return {"rights": (r.get("link") or r).get("rights")}  # link_update answers with the link itself
    return {"error": "unknown step " + name}


async def main_async(port, token, a, run, gate):
    async with ws_connect(f"ws://127.0.0.1:{port}", additional_headers={"Authorization": f"Bearer {token}"},
                          max_size=64 * 1024 * 1024) as ws:
        rpc = gate.guard(Rpc(ws))  # every engine call goes through the gate
        try:
            await gate.admit(rpc)  # ListPlugins only: the one call before readiness
            if gate.route == "launcher":
                check("launcher: engine up, the unapproved copy listed pending, nothing granted; no service or tool call", True)
                return
            check("plugin already on, unchanged and granted exactly its manifest (read-only)", True)
            await scenario(rpc, a, run)
            bad = await gate.recheck(rpc)
            check("plugin still on and unchanged at the end", not bad, bad)
        finally:
            rpc.reader.cancel()


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--plugin", type=Path, help="live: the assembled plugin (copied only on the --launcher-only route)")
    ap.add_argument("--engine", type=Path, help="live: a zeron-engine binary (needs --live)")
    ap.add_argument("--live", action="store_true", help="really start the engine, inside the isolated runner only")
    ap.add_argument("--host", type=Path, help="no engine: a private assembly copy whose zeron.luau is review_support's")
    ap.add_argument("--bridge", type=Path, required=True)
    ap.add_argument("--playwright", type=Path, required=True)
    ap.add_argument("--chrome", type=Path, required=True)
    ap.add_argument("--shots", type=Path, required=True)
    ap.add_argument("--keep", action="store_true")
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "parity"))
    import plugin_ready  # noqa: E402
    plugin_ready.add_route_args(ap)
    a = ap.parse_args(argv)
    if a.host and (a.live or a.engine or a.launcher_only or a.data or a.reviewed_hash):
        ap.error("--host is the offline route: no --live, --engine or plugin route with it")
    if not a.host and not (a.engine and a.plugin and a.live):
        ap.error("give --host DIR, or --engine, --plugin, --live and a plugin route")
    if a.host:
        profile = Path(tempfile.mkdtemp(prefix="ws29-e2e-", dir=SWARM if SWARM.is_dir() else Path.home() / "Documents/dev/tmp"))
        a.shots.mkdir(parents=True, exist_ok=True)
        (profile / "home").mkdir()

        async def hosted():
            host = await Host.start(a.host)
            try:
                await scenario(host, a, profile)
            finally:
                host.proc.stdin.close()
                await host.proc.wait()
        try:
            asyncio.run(hosted())
        finally:
            shutil.rmtree(profile, ignore_errors=True)
        failed = [n for n, ok in RESULTS if not ok]
        print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} passed")
        sys.exit(1 if failed else 0)
    # experiment rule: only inside the isolated runner (parity/isolate.py), checked before any write;
    # this run's engine data lives in a fresh folder inside the claimed profile
    import isolation_checks  # noqa: E402
    try:
        claimed, run = isolation_checks.engine_run("ws29-e2e-")
    except RuntimeError as e:
        raise SystemExit(f"refused: {e}")
    run = Path(run)
    proc, code = None, 1
    try:
        try:  # screenshots stay in the claimed profile too; a refusal still removes the run folder
            isolation_checks.require_inside(a.shots, claimed)
        except RuntimeError as e:
            raise plugin_ready.Refused(str(e))
        plugin_ready.require_go()
        route = plugin_ready.route_of(a)
        if route == "approved":
            # a plugin the person already turned on in the window: nothing is copied or installed
            data = Path(plugin_ready.approved_data(isolation_checks, a.data, claimed))
            plugin_root = data / "plugins" / PLUGIN
        else:
            # pending-only: a copy no one approved, checked as listed and never used
            data = run / "data"
            plugin_root = data / "plugins" / PLUGIN
            plugin_root.parent.mkdir(parents=True)
            subprocess.run(["cp", "-rL", "--reflink=auto", str(a.plugin), str(plugin_root)], check=True)
            (plugin_root / "parity-applied.json").unlink(missing_ok=True)
        gate = plugin_ready.Gate(route, data, plugin_ready.manifest_asks(plugin_root), reviewed=a.reviewed_hash or None,
                                 claimed=claimed)
        a.shots.mkdir(parents=True, exist_ok=True)
        port, cb = free_port(), free_port()
        # Only what the engine needs to run: no real HOME, XDG dirs, agent CLIs'
        # settings or session bus are passed on. The engine sees an empty home.
        home = run / "home"
        for sub in (".config", ".cache", ".local/share", ".local/state"):
            (home / sub).mkdir(parents=True, exist_ok=True)
        env = {"PATH": os.environ["PATH"], "LANG": os.environ.get("LANG", "C.UTF-8"), "HOME": str(home),
               "XDG_CONFIG_HOME": str(home / ".config"), "XDG_CACHE_HOME": str(home / ".cache"),
               "XDG_DATA_HOME": str(home / ".local/share"), "XDG_STATE_HOME": str(home / ".local/state"),
               "XDG_RUNTIME_DIR": str(run / "run")}
        (run / "run").mkdir(mode=0o700)
        env.update(ZERON_DATA_DIR=str(data), ZERON_IPC_PORT=str(port), ZERON_IPC_TOKEN_FILE=str(data / "ipc-token"),
                   ZERON_CALLBACK_PORT=str(cb), ZERON_EDGE_URL="http://127.0.0.1:1", ZERON_DISABLE_ERROR_REPORTING="1")
        try:
            isolation_checks.check_child_env(env, data)  # the final child env, token paths included
        except RuntimeError as e:
            raise plugin_ready.Refused(str(e))
        (data / "ipc-token").unlink(missing_ok=True)  # an earlier engine's token is not this one's
        with open(run / "engine.log", "wb") as log:
            proc = subprocess.Popen([str(a.engine)], env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        deadline = time.monotonic() + 60
        while True:
            if (data / "ipc-token").exists():
                try:
                    socket.create_connection(("127.0.0.1", port), timeout=0.5).close()
                    break
                except OSError:
                    pass
            if proc.poll() is not None:
                raise plugin_ready.Refused(f"engine exited {proc.returncode} before it listened")
            if time.monotonic() > deadline:
                raise plugin_ready.Refused("engine did not listen within 60 s")
            time.sleep(0.2)
        token = (data / "ipc-token").read_text().strip()
        asyncio.run(main_async(port, token, a, run, gate))
        failed = [n for n, ok in RESULTS if not ok]
        print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} passed ({route})")
        code = 1 if failed else 0
    except plugin_ready.Refused as e:
        print(f"refused: {e}")
        code = 2
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()
        # Raw engine and bridge logs stay in the run folder and go with it: only
        # the pass/fail lines and screenshots are kept. An approved data folder stays.
        if not a.keep:
            shutil.rmtree(run, ignore_errors=True)
        else:
            print("run folder kept at", run)
    sys.exit(code)


if __name__ == "__main__":
    main()
