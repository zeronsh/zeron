#!/usr/bin/env python3
"""Lane 16 script nodes in a real headless engine.

    python3 design-lab/parity/isolate.py --profile <swarm>/profiles/16-NAME --ro ... -- \
        /usr/bin/python3 -B design-lab/tests/code_runtime_e2e.py --plugin /abs/assembled/design-lab \
        (--launcher-only | --data DIR --reviewed-hash HASH) [--engine .../build/bin/zeron-engine] [--keep] [--only a,b]

Entry, before any write: isolation_checks.engine_run (lane 01: the runner's sandbox for the
claimed profile, no self-approval in this file, a fresh run folder inside that profile). Then
the coordinator's go-ahead (parity/plugin_ready.require_go, DESIGN_LAB_GUARDED_LAUNCH=1) and one
plugin route (parity/plugin_ready.py); without them it refuses and removes its run folder:

  --launcher-only   a copy of the assembled plugin in the run folder, which no one approved: the
                    engine must list it pending, granted nothing, asking exactly what its manifest
                    declares. The run stops there, before any service or tool call.
  --data DIR --reviewed-hash HASH
                    an engine folder inside the claimed profile where the person already turned
                    Design Lab on in the window; nothing is copied there. The one call before any
                    plugin action is ListPlugins: exactly one design-lab row, on, hash == HASH,
                    granted exactly its manifest's permissions, nothing asked, no error, its folder
                    exactly DIR/plugins/design-lab. The same check runs again at the end.

This client never reviews, signs or decides a plugin, and every engine call goes through
plugin_ready.Gate: ListPlugins, and on the approved route after readiness only
CallPluginService / CallPluginTool aimed at design-lab. The final child env passes
isolation_checks.check_child_env before the start. It prints model-discovery and remote-request
counts from the engine log (nonzero fails).
"""
import argparse
import asyncio
import json
import os
import re
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import time

from websockets.asyncio.client import connect as ws_connect

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
PLUGIN = "design-lab"
CHAT = "e2e-code-1"


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Rpc:
    def __init__(self, ws):
        self.ws, self.n = ws, 0

    async def call(self, method, params, timeout=240):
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

    async def tool(self, tool, args, chat=CHAT):
        params = {"plugin": PLUGIN, "tool": tool, "args": args}
        if chat:
            params["chatId"] = chat
        reply = await self.call("CallPluginTool", params)
        if not reply.get("ok"):
            return {"error": reply.get("error") or reply}
        return reply["value"]

    async def service(self, method, args, timeout=120):
        reply = await self.call("CallPluginService", {"plugin": PLUGIN, "method": method, "args": args, "timeout": timeout},
                                timeout=timeout + 30)
        if not reply.get("ok"):
            return {"error": reply.get("error") or reply}
        return reply["value"]


RESULTS = []


def check(name, cond, detail=""):
    RESULTS.append((name, bool(cond)))
    print(("PASS " if cond else "FAIL ") + name + ("" if cond else f"  {str(detail)[:900]}"), flush=True)


SCENARIOS = []


def scenario(f):
    SCENARIOS.append(f)
    return f


async def main_async(port, token, only, gate):
    async with ws_connect(f"ws://127.0.0.1:{port}", additional_headers={"Authorization": f"Bearer {token}"},
                          max_size=64 * 1024 * 1024) as ws:
        rpc = gate.guard(Rpc(ws))  # every call, the scenarios' included, goes through the gate
        await gate.admit(rpc)  # before any service or tool call
        if gate.route == "launcher":
            check("launcher: engine up, the unapproved copy listed pending, nothing granted; no service or tool call", True)
            return
        check("plugin already on and unchanged (read-only)", True)
        from code_runtime_scenarios import register
        register(scenario, check, rpc)
        for f in SCENARIOS:
            if only and not any(o in f.__name__ for o in only):
                continue
            print(f"-- {f.__name__}", flush=True)
            try:
                await f()
            except Exception as e:  # a scenario that breaks is a failure, the rest still run
                check(f"{f.__name__} ran to the end", False, repr(e))
        bad = await gate.recheck(rpc)
        check("plugin still on and unchanged at the end", not bad, bad)


def count_isolation(*logs):
    """Counts only, never contents: proof the engine ran no agent CLI and reached no host."""
    text = ""
    for log in logs:
        if log.is_file() and not log.is_symlink():
            text += log.read_text(errors="replace")
    remote = len(re.findall(r"error sending request for url [(]https?://(?!127[.]0[.]0[.]1)", text))
    return text.count("Model discovery"), remote


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--plugin", type=Path, required=True)
    ap.add_argument("--engine", type=Path, default=Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/bin/zeron-engine"))
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--only", default="", help="comma separated scenario name parts")
    sys.path.insert(0, str(LAB / "parity"))
    import plugin_ready  # noqa: E402
    plugin_ready.add_route_args(ap)
    a = ap.parse_args(argv)
    # experiment rule: only inside the isolated runner (parity/isolate.py), checked before any write;
    # this run's engine data lives in a fresh folder inside the claimed profile
    import isolation_checks  # noqa: E402
    try:
        claimed, run = isolation_checks.engine_run("p16-e2e-")
    except RuntimeError as e:
        raise SystemExit(f"refused: {e}")
    run = Path(run)
    sys.path.insert(0, str(HERE))
    proc, data, code = None, None, 1
    try:
        plugin_ready.require_go()
        route = plugin_ready.route_of(a)
        if route == "approved":
            # a plugin the person already turned on in the window: nothing is copied or installed
            data = Path(plugin_ready.approved_data(isolation_checks, a.data, claimed))
        else:
            # pending-only: a copy no one approved, checked as listed and never used
            data = run / "data"
            dest = data / "plugins" / PLUGIN
            dest.parent.mkdir(parents=True)
            subprocess.run(["cp", "-rL", "--reflink=auto", str(a.plugin), str(dest)], check=True)
            (dest / "parity-applied.json").unlink(missing_ok=True)
        gate = plugin_ready.Gate(route, data, plugin_ready.manifest_asks(data / "plugins" / PLUGIN),
                                 reviewed=a.reviewed_hash or None, claimed=claimed)
        port, cb = free_port(), free_port()
        # never the real HOME: model discovery and agent CLIs would see the person's accounts
        home = run / "home"
        for sub in ("", ".config", ".cache", ".local/share", ".local/state"):
            (home / sub).mkdir(parents=True, exist_ok=True)
        (home / "run").mkdir(mode=0o700, exist_ok=True)
        env = {"PATH": os.environ["PATH"], "LANG": os.environ.get("LANG", "C.UTF-8"), "HOME": str(home),
               "XDG_CONFIG_HOME": str(home / ".config"), "XDG_CACHE_HOME": str(home / ".cache"),
               "XDG_DATA_HOME": str(home / ".local/share"), "XDG_STATE_HOME": str(home / ".local/state"),
               "XDG_RUNTIME_DIR": str(home / "run")}
        env.update(ZERON_DATA_DIR=str(data), ZERON_IPC_PORT=str(port), ZERON_IPC_TOKEN_FILE=str(data / "ipc-token"),
                   ZERON_CALLBACK_PORT=str(cb), ZERON_EDGE_URL="http://127.0.0.1:1", ZERON_DISABLE_ERROR_REPORTING="1")
        try:
            isolation_checks.check_child_env(env, data)  # the final child env, token paths included
        except RuntimeError as e:
            raise plugin_ready.Refused(str(e))
        (data / "ipc-token").unlink(missing_ok=True)  # an earlier engine's token is not this one's
        with open(run / "engine.log", "wb") as log:  # the child keeps its own descriptor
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
                raise plugin_ready.Refused(f"engine exited {proc.returncode} before it listened; see engine.log in the run folder")
            if time.monotonic() > deadline:
                raise plugin_ready.Refused("engine did not listen within 60 s")
            time.sleep(0.2)
        token = (data / "ipc-token").read_text().strip()
        only = [x for x in a.only.split(",") if x]
        asyncio.run(main_async(port, token, only, gate))
        failed = [n for n, ok in RESULTS if not ok]
        print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} passed ({route})")
        code = 1 if failed else 0
    except plugin_ready.Refused as e:
        print(f"refused: {e}", flush=True)
        code = 3
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(10)
        if proc and data is not None:
            disc, remote = count_isolation(run / "engine.log", data / "logs" / "zeron-engine.log")
            print(f"isolation: model-discovery lines {disc}, remote-request errors {remote}", flush=True)
            if disc or remote:
                code = code or 2
        if a.keep:
            print("run folder kept at", run)
        else:  # only this run's own folder; a --data folder is the person's and stays
            shutil.rmtree(run, ignore_errors=True)
    sys.exit(code)


if __name__ == "__main__":
    main()
