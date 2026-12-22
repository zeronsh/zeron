#!/usr/bin/env python3
"""Lane 18 image edits end to end in a real headless engine.

    python3 -B design-lab/tests/imgedit_e2e.py --live --plugin /abs/assembled/design-lab \
        (--launcher-only | --data DIR --reviewed-hash HASH) [--engine /abs/zeron-engine] [--keep]

The harness never reviews, signs, decides or installs a plugin (parity/plugin_ready.py): with
--launcher-only it checks the engine lists an unapproved copy pending and stops before any
service or tool call; with --data and --reviewed-hash it drives a Design Lab the person already
turned on in that engine folder (inside the claimed profile), verified read-only first. Real
launches also need DESIGN_LAB_GUARDED_LAUNCH=1 from the coordinator.

Runs only with --live, and only once the swarm's guarded launcher is confirmed:
inside the isolated runner it starts a zeron-engine with a fresh run folder in the
claimed profile, an empty HOME there, stub agent CLIs ahead of PATH, a loopback-only
edge and error reporting off. Nothing outside the claimed profile is read or written;
the run folder is removed afterwards (an approved data folder stays as it was).

It drives what an agent and the window do:
  - Agent.execute: design_execute with Generate(layer, "", "remove-background")
    and friends returns imageEditRequests at once (no awaits inside eval);
  - the window's responsiveness while a 2 MP picture is cut out (service
    round trips on a second connection, every 100 ms);
  - full size kept, cancellation, conflict (the layer's picture changes
    mid-job), a busy backdrop scored against its truth mask;
  - with lane 17's controller in the assembly: background generation through
    a stand-in worker on render_next/render_result offering the fixture models
    (no generator runs, nothing paid): chosen model, two jobs at once, a
    failure then retry, cancel while generating with the late reply dropped.
"""
import argparse
import asyncio
import base64
import io
import json
import os
from pathlib import Path
import shutil
import socket
import statistics
import subprocess
import sys
import time

from PIL import Image
from websockets.asyncio.client import connect as ws_connect

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from imgedit_native_test import make_scene, scores  # noqa: E402

DEVTMP = Path.home() / "Documents/dev/tmp"
PLUGIN = "design-lab"
CHAT = "e2e-imgedit"
PROVIDERS = [  # as lane 17's worker lists 17-fixtures/generators.json (no paths)
    {"id": "fixture-fast", "label": "Fixture Flare", "kind": "image", "hint": "fast", "references": True},
    {"id": "fixture-detailed", "label": "Fixture Sunburst", "kind": "image", "hint": "detailed"},
    {"id": "fixture-fault", "label": "Fixture Fault", "kind": "image", "hint": "fast"},  # always fails
]
HARNESS_CLIS = ("claude", "codex", "cursor-agent", "cursor", "devin", "opencode", "gemini", "grok", "pi", "amp",
                "qwen", "copilot", "droid", "kimi", "crush", "goose", "aider")
RESULTS = []


def check(name, cond, detail=""):
    RESULTS.append((name, bool(cond)))
    print(("PASS " if cond else "FAIL ") + name + ("" if cond else f"  {str(detail)[:600]}"), flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def b64(im, fmt):
    b = io.BytesIO()
    im.save(b, fmt, **({"quality": 92} if fmt == "JPEG" else {}))
    return base64.b64encode(b.getvalue()).decode()


class Rpc:
    def __init__(self, ws):
        self.ws, self.n = ws, 0

    async def call(self, method, params, timeout=180):
        self.n += 1
        mine = self.n
        await self.ws.send(json.dumps({"id": mine, "method": method, "params": params}))
        deadline = time.monotonic() + timeout
        while True:
            raw = await asyncio.wait_for(self.ws.recv(), timeout=max(1, deadline - time.monotonic()))
            frame = json.loads(raw)
            if frame.get("id") != mine:
                continue
            if "err" in frame or "error" in frame:
                raise RuntimeError(f"{method}: {frame.get('err') or frame.get('error')}")
            return frame.get("ok")

    async def tool(self, tool, args):
        reply = await self.call("CallPluginTool", {"plugin": PLUGIN, "tool": tool, "args": args, "chatId": CHAT})
        if not reply.get("ok"):
            raise RuntimeError(f"{tool}: {reply}")
        return reply["value"]

    async def service(self, method, args, timeout=60):
        reply = await self.call("CallPluginService", {"plugin": PLUGIN, "method": method, "args": args, "timeout": timeout})
        if not reply.get("ok"):
            raise RuntimeError(f"{method}: {reply}")
        return reply["value"]


class Worker:
    """Lane 17's worker protocol, answering image jobs with a flat PNG."""

    def __init__(self, rpc):
        self.rpc, self.seen, self.fail, self.hold, self.late = rpc, [], set(), set(), {}
        self.cancelled, self.stop = [], False

    def png(self, req):
        w = max(16, min(512, int(req.get("width") or 256)))
        h = max(16, min(512, int(req.get("height") or 256)))
        return b64(Image.new("RGB", (w, h), (40, 120, 200)), "PNG")

    async def run(self):
        while not self.stop:
            req = await self.rpc.service("render_next", {"images": True, "providers": PROVIDERS})
            self.cancelled += list(req.get("cancel") or [])
            if not req.get("ticket"):
                await asyncio.sleep(0.2)
                continue
            self.seen.append(req)
            provider = req.get("provider")
            if provider in self.hold:  # answer after the job was cancelled
                self.late[req["ticket"]] = req
                continue
            await asyncio.sleep(0.3)
            if provider == "fixture-fault" or provider in self.fail:
                self.fail.discard(provider)
                reply = {"ticket": req["ticket"], "error": "The fixture model stopped"}
            else:
                reply = {"ticket": req["ticket"], "base64": self.png(req)}
            await self.rpc.service("render_result", reply)


async def ids_by_name(rpc, did):
    tree = await rpc.service("tree", {"did": did})
    out = {}

    def walk(nodes):
        for n in nodes or []:
            out[n.get("name")] = n.get("id")
            walk(n.get("children"))
    walk(tree.get("nodes"))
    return out


async def wait_job(rpc, ticket, until=("completed", "failed", "cancelled", "conflict"), timeout=120):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        job = await rpc.tool("design_image_edit", {"action": "status", "ticket": ticket})
        if job.get("status") in until:
            return job
        await asyncio.sleep(0.1)
    return job


async def fill_url(rpc, did, layer):
    r = await rpc.tool("design_execute", {"did": did, "snippet": f'Print(Get("{layer}").fill)'})
    return json.dumps(r.get("printed") or r.get("output") or r)


async def scenario(rpc, probe, worker_rpc, has17):
    studio, _ = make_scene("studio")
    busy, busy_truth = make_scene("busy")
    other, _ = make_scene("studio", seed=11)

    await rpc.tool("design_execute", {"name": "Image edits", "snippet": """
local board = Insert({type="frame", name="Board", width=3400, height=1300, fill="#FFFFFF"})
for i, n in {"Studio", "Busy", "Spare", "GenA", "GenB"} do
    Insert(board, {type="rectangle", name=n, x=(i-1)*660, width=640, height=480, fill="#DDDDDD"})
end
"""})
    st = await rpc.tool("design_state", {})
    did = (st.get("recent") or [{}])[0].get("did")
    check("design created", bool(did), st)
    await rpc.service("tabs", {"chat": CHAT, "dids": [did]})
    ids = await ids_by_name(rpc, did)
    keys = {}
    for name, im in (("studio", studio), ("busy", busy), ("other", other)):
        keys[name] = (await rpc.service("image_put", {"did": did, "base64": b64(im, "JPEG"), "localMedia": True}))["key"]
    for layer, key in (("Studio", "studio"), ("Busy", "busy"), ("Spare", "studio"), ("GenA", "studio"), ("GenB", "studio")):
        await rpc.tool("design_execute", {"did": did, "snippet":
            f'Update("{ids[layer]}", {{fill={{type="image", url="media:{keys[key]}", mode="cover"}}}})'})

    info = await rpc.tool("design_image_edit", {"action": "info", "did": did, "ids": [ids["Studio"]]})
    print("info:", json.dumps(info)[:400])

    # Agent.execute: queued from inside eval, answered at once
    t0 = time.monotonic()
    r = await rpc.tool("design_execute", {"did": did, "snippet": f'Generate("{ids["Studio"]}", "", "remove-background")'})
    took = time.monotonic() - t0
    reqs = r.get("imageEditRequests") or []
    check("Agent.execute queues the edit without waiting", len(reqs) == 1 and took < 3, {"took": took, "r": r})
    ticket = (reqs[0] if reqs else {}).get("ticket")

    # The window stays responsive while the 2 MP picture is cut out.
    lat = []
    done = asyncio.Event()

    async def probing():
        while not done.is_set():
            a = time.monotonic()
            await probe.service("imgedit_status", {"did": did})
            lat.append(time.monotonic() - a)
            await asyncio.sleep(0.1)
    task = asyncio.create_task(probing())
    job = await wait_job(rpc, ticket)
    done.set()
    await task
    lat.sort()
    p95 = lat[int(0.95 * (len(lat) - 1))] if lat else 0
    print(f"latency during 2 MP cutout: n={len(lat)} median={statistics.median(lat) * 1000 if lat else 0:.0f} ms "
          f"p95={p95 * 1000:.0f} ms max={(lat[-1] if lat else 0) * 1000:.0f} ms")
    check("2 MP cutout completes", job.get("status") == "completed", job)
    check("2 MP cutout keeps the full size", (job.get("w"), job.get("h")) == (1600, 1200) and not (job.get("scale") or 1) < 1, job)
    check("window round trips stay under 1 s at p95", lat and p95 < 1.0, lat[-5:])
    check("layer now shows the cutout", job.get("key") and job["key"] in await fill_url(rpc, did, ids["Studio"]), job)

    # A busy backdrop, scored against the truth mask
    r = await rpc.tool("design_image_edit", {"action": "remove_background", "did": did, "target": ids["Busy"]})
    job = await wait_job(rpc, r["jobs"][0]["ticket"])
    check("busy backdrop completes", job.get("status") == "completed", job)
    if job.get("key"):
        got = await rpc.service("image_get", {"key": job["key"]})
        alpha = Image.open(io.BytesIO(base64.b64decode(got["base64"]))).convert("RGBA").getchannel("A")
        iou, band = scores(alpha.resize(busy_truth.size), busy_truth)
        print(f"busy backdrop: IoU {iou:.3f}, edge band error {band:.3f}, warnings {job.get('warnings')}")
        check("busy backdrop keeps the subject (IoU > 0.85)", iou > 0.85, (iou, band))

    # Cancel, before anything is written
    before = await fill_url(rpc, did, ids["Spare"])
    r = await rpc.tool("design_image_edit", {"action": "remove_background", "did": did, "target": ids["Spare"]})
    t = r["jobs"][0]["ticket"]
    await rpc.tool("design_image_edit", {"action": "cancel", "ticket": t})
    job = await wait_job(rpc, t)
    check("cancelled job ends cancelled", job.get("status") == "cancelled", job)
    check("cancelled job leaves the layer", await fill_url(rpc, did, ids["Spare"]) == before, "")

    # Conflict: the picture changes while it is processed
    r = await rpc.tool("design_image_edit", {"action": "remove_background", "did": did, "target": ids["Spare"]})
    t = r["jobs"][0]["ticket"]
    await wait_job(rpc, t, until=("processing", "completed", "failed", "conflict", "cancelled"), timeout=20)
    await rpc.tool("design_execute", {"did": did, "snippet":
        f'Update("{ids["Spare"]}", {{fill={{type="image", url="media:{keys["other"]}", mode="cover"}}}})'})
    job = await wait_job(rpc, t)
    check("changed layer ends in conflict", job.get("status") == "conflict", job)
    check("conflict keeps the new picture", keys["other"] in await fill_url(rpc, did, ids["Spare"]), "")

    if not has17:
        print("lane 17's controller is not in this assembly: generation checks skipped")
        return
    worker = Worker(worker_rpc)
    wtask = asyncio.create_task(worker.run())
    try:
        await asyncio.sleep(1)
        info = await rpc.tool("design_image_edit", {"action": "info", "did": did, "ids": [ids["GenA"]]})
        check("image models listed", [p.get("id") for p in info.get("providers") or []][:2] == ["fixture-fast", "fixture-detailed"], info)

        def replace(layer, model):
            return rpc.tool("design_image_edit", {"action": "replace_background", "did": did, "target": ids[layer],
                                                   "prompt": "a quiet beach at dawn", "model": model})
        a, b = await replace("GenA", "fixture-fast"), await replace("GenB", "fixture-fast")
        ja, jb = await wait_job(rpc, a["jobs"][0]["ticket"]), await wait_job(rpc, b["jobs"][0]["ticket"])
        check("two generated backgrounds both complete", ja.get("status") == jb.get("status") == "completed", (ja, jb))
        check("the chosen model reached the worker", [s.get("provider") for s in worker.seen] == ["fixture-fast", "fixture-fast"], worker.seen)

        worker.fail.add("fixture-detailed")
        r = await replace("GenA", "fixture-detailed")
        job = await wait_job(rpc, r["jobs"][0]["ticket"])
        check("a failing model ends failed (not cancelled)", job.get("status") == "failed" and job.get("error"), job)
        again = await rpc.tool("design_image_edit", {"action": "retry", "ticket": job["ticket"]})
        job2 = await wait_job(rpc, (again.get("ticket") or (again.get("jobs") or [{}])[0].get("ticket")))
        check("retry succeeds", job2.get("status") == "completed" and job2.get("retry_of") == job["ticket"], (again, job2))

        r = await replace("GenA", "fixture-fault")
        job = await wait_job(rpc, r["jobs"][0]["ticket"])
        again = await rpc.tool("design_image_edit", {"action": "retry", "ticket": job["ticket"]})
        job2 = await wait_job(rpc, again.get("ticket"))
        check("a model that always fails ends failed each time, never stuck",
              job.get("status") == "failed" and job2.get("status") == "failed", (job, job2))

        worker.hold.add("fixture-fast")
        before = await fill_url(rpc, did, ids["GenB"])
        r = await replace("GenB", "fixture-fast")
        t = r["jobs"][0]["ticket"]
        await wait_job(rpc, t, until=("generating",), timeout=20)
        deadline = time.monotonic() + 10
        while not worker.late and time.monotonic() < deadline:
            await asyncio.sleep(0.1)
        await rpc.tool("design_image_edit", {"action": "cancel", "ticket": t})
        job = await wait_job(rpc, t)
        check("cancel while generating ends cancelled", job.get("status") == "cancelled", job)
        for tk, req in list(worker.late.items()):
            late = await worker_rpc.service("render_result", {"ticket": tk, "base64": worker.png(req)})
            print("late reply:", late)
        await asyncio.sleep(1)
        job = await rpc.tool("design_image_edit", {"action": "status", "ticket": t})
        check("late reply changes nothing", job.get("status") == "cancelled" and await fill_url(rpc, did, ids["GenB"]) == before, job)
    finally:
        worker.stop = True
        wtask.cancel()


async def main_async(port, token, has17, gate):
    url, hdr = f"ws://127.0.0.1:{port}", {"Authorization": f"Bearer {token}"}
    async with ws_connect(url, additional_headers=hdr, max_size=64 << 20) as ws, \
            ws_connect(url, additional_headers=hdr, max_size=64 << 20) as ws2, \
            ws_connect(url, additional_headers=hdr, max_size=64 << 20) as ws3:
        # every connection goes through the one gate: ListPlugins only until the plugin is verified on
        rpc, rpc2, rpc3 = gate.guard(Rpc(ws)), gate.guard(Rpc(ws2)), gate.guard(Rpc(ws3))
        await gate.admit(rpc)
        if gate.route == "launcher":
            check("launcher: engine up, the unapproved copy listed pending, nothing granted; no service or tool call", True)
            return
        check("plugin already on, unchanged and granted exactly its manifest (read-only)", True)
        await scenario(rpc, rpc2, rpc3, has17)
        bad = await gate.recheck(rpc)
        check("plugin still on and unchanged at the end", not bad, bad)


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--plugin", type=Path, required=True)
    ap.add_argument("--engine", type=Path, default=Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/bin/zeron-engine"))
    ap.add_argument("--live", action="store_true", help="start a real engine (only with the guarded launcher confirmed)")
    ap.add_argument("--keep", action="store_true")
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "parity"))
    import plugin_ready  # noqa: E402
    plugin_ready.add_route_args(ap)
    a = ap.parse_args(argv)
    if not a.live:
        raise SystemExit("imgedit_e2e: pass --live to start a real engine (live runs are paused until the guarded launcher is confirmed)")
    # experiment rule: only inside the isolated runner (parity/isolate.py), checked before any write;
    # this run's engine data lives in a fresh folder inside the claimed profile
    import isolation_checks  # noqa: E402
    try:
        claimed, run = isolation_checks.engine_run("p18-e2e-")
    except RuntimeError as e:
        raise SystemExit(f"refused: {e}")
    run = Path(run)
    proc, code = None, 1
    try:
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
        render = plugin_root / "engine/render.luau"
        has17 = "onEnd" in render.read_text(errors="ignore") if render.exists() else False
        gate = plugin_ready.Gate(route, data, plugin_ready.manifest_asks(plugin_root), reviewed=a.reviewed_hash or None,
                                 claimed=claimed)
        port, cb = free_port(), free_port()
        home, stubs = run / "home", run / "no-agents"
        for d in (home, stubs, home / ".config", home / ".cache"):
            d.mkdir(parents=True, exist_ok=True)
        for name in HARNESS_CLIS:
            s = stubs / name
            s.write_text("#!/bin/sh\necho \"$0: disabled in the isolated test\" >&2\nexit 127\n")
            s.chmod(0o755)
        env = {k: v for k, v in os.environ.items() if k in ("PATH", "LANG", "LC_ALL", "TZ", "TERM")}
        env.update(PATH=f"{stubs}:{env.get('PATH', '/usr/bin:/bin')}", HOME=str(home),
                   XDG_CONFIG_HOME=str(home / ".config"), XDG_CACHE_HOME=str(home / ".cache"),
                   XDG_DATA_HOME=str(home / ".local/share"), XDG_RUNTIME_DIR=str(home),
                   ZERON_DATA_DIR=str(data), ZERON_IPC_PORT=str(port), ZERON_IPC_TOKEN_FILE=str(data / "ipc-token"),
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
        asyncio.run(main_async(port, token, has17, gate))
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
        if a.keep:
            print("run folder kept at", run)
        else:
            shutil.rmtree(run, ignore_errors=True)  # this run's folder only; an approved data folder stays
    sys.exit(code)


if __name__ == "__main__":
    main()
