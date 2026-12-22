#!/usr/bin/env python3
"""code_runtime_e2e.py refusals and cold-start cleanup, with doubles only.

    python3 -B design-lab/tests/code_runtime_e2e_test.py

No Zeron: isolation_checks is a recording double and the "engine" is a small script that serves
only ListPlugins on a loopback websocket, logs every method it is asked and answers anything
else with an error. It checks the harness never approves a plugin, calls the isolation entry
before any write, goes through parity/plugin_ready.py: --launcher-only stops after seeing the
unapproved copy pending, the approved route (--data, --reviewed-hash) refuses without a service
or tool call unless the plugin is on, unchanged and granted exactly its manifest, and every call
(the scenarios' included) passes the Gate. It stops its engine and removes its own run folder on
every path, and never deletes a --data folder.
"""
import contextlib
import io
import json
import os
from pathlib import Path
import pwd
import shutil
import sys
import tempfile
import time
import types
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import websockets  # noqa: E402

DISK = Path(pwd.getpwuid(os.getuid()).pw_dir) / "Documents/dev/tmp"
REVIEWED = "b3f1c2d4e5a6978812345678abcdef00" * 2  # a full 64-hex content hash
PERMS = ["clipboard", "files", "service", "tools"]
GO = "DESIGN_LAB_GUARDED_LAUNCH"

ENGINE = """#!{python}
import asyncio, json, os, sys
sys.path.insert(0, {site!r})
from websockets.asyncio.server import serve
here = {here!r}
cfg = json.load(open(os.path.join(here, "cfg.json")))
with open(os.path.join(here, "pid"), "w") as p:
    p.write(str(os.getpid()))
print(cfg.get("log", ""), flush=True)
if cfg.get("exit") is not None:
    sys.exit(cfg["exit"])
seen = []
def listing():
    item = dict(cfg["item"])
    item["dir"] = item.get("dir", "{{DATA}}/plugins/design-lab").replace("{{DATA}}", os.environ["ZERON_DATA_DIR"])
    if cfg.get("change_after") and len([m for m in seen if m == "ListPlugins"]) > 1:
        item["hash"] = "0c" * 32
    if cfg.get("duplicate"):
        return {{"plugins": [item, dict(item)]}}
    return {{"plugins": [item] if cfg.get("listed", True) else []}}
async def handle(ws):
    async for raw in ws:
        f = json.loads(raw)
        seen.append(f["method"])
        with open(os.path.join(here, "calls.jsonl"), "a") as c:
            c.write(json.dumps(f["method"]) + "\\n")
        if f["method"] == "ListPlugins":
            await ws.send(json.dumps({{"id": f["id"], "ok": listing()}}))
        else:
            await ws.send(json.dumps({{"id": f["id"], "err": "the double offers ListPlugins only"}}))
async def main():
    async with serve(handle, "127.0.0.1", int(os.environ["ZERON_IPC_PORT"])):
        with open(os.environ["ZERON_IPC_TOKEN_FILE"], "w") as t:
            t.write("double")
        await asyncio.Future()
asyncio.run(main())
"""


class FakeChecks(types.ModuleType):
    """isolation_checks as lane 01 offers it, recording the order of calls and what exists then."""
    def __init__(self, claimed, events):
        super().__init__("isolation_checks")
        self.claimed, self.events = claimed, events
        self.refuse_entry = self.refuse_env = None

    def engine_run(self, prefix):
        self.events.append(("engine_run", sorted(os.listdir(self.claimed))))
        if self.refuse_entry:
            raise RuntimeError(self.refuse_entry)
        return str(self.claimed), tempfile.mkdtemp(prefix=prefix, dir=self.claimed)

    def require_inside(self, path, profile=None):
        self.events.append(("require_inside", str(path)))
        real = os.path.realpath(path)
        if not real.startswith(os.path.realpath(self.claimed) + "/"):
            raise RuntimeError(f"{path} is outside the claimed profile {self.claimed}")
        return str(self.claimed)

    def check_child_env(self, env, run_dir, profile=None):
        self.events.append(("check_child_env", dict(env), str(run_dir)))
        if self.refuse_env:
            raise RuntimeError(self.refuse_env)
        for k in ("ZERON_DATA_DIR", "ZERON_IPC_TOKEN_FILE"):
            assert os.path.realpath(env[k]).startswith(os.path.realpath(run_dir)), k
        return str(self.claimed)


class Harness(unittest.TestCase):
    def setUp(self):
        base = DISK if DISK.is_dir() else None
        self.tmp = Path(tempfile.mkdtemp(prefix="p16-doubles-", dir=base))
        self.claimed = self.tmp / "profiles" / "16-doubles"
        self.claimed.mkdir(parents=True)
        self.dbl = self.tmp / "engine"
        self.dbl.mkdir()
        self.engine = self.dbl / "zeron-engine"
        site = str(Path(websockets.__file__).resolve().parent.parent)
        self.engine.write_text(ENGINE.format(python=sys.executable, site=site, here=str(self.dbl)))
        self.engine.chmod(0o755)
        self.plugin = self.tmp / "assembled"
        (self.plugin / "engine").mkdir(parents=True)
        (self.plugin / "plugin.json").write_text("{}")
        (self.plugin / "zeron-plugin.json").write_text(json.dumps({"id": "design-lab", "permissions": PERMS[::-1]}))
        (self.plugin / "parity-applied.json").write_text("{}")
        self.approved = self.claimed / "approved"  # made by approve(), kept by the harness
        self.events = []
        self.checks = FakeChecks(self.claimed, self.events)
        self.saved = sys.modules.get("isolation_checks")
        self.saved_sc = sys.modules.pop("code_runtime_scenarios", None)
        sys.modules["isolation_checks"] = self.checks
        sys.modules.pop("code_runtime_e2e", None)
        import code_runtime_e2e
        self.h = code_runtime_e2e
        self.env = {k: os.environ.get(k) for k in (GO, "P16_GUARDED_LAUNCH")}
        os.environ[GO] = "1"
        os.environ.pop("P16_GUARDED_LAUNCH", None)

    def tearDown(self):
        pid = self.pid()
        if pid and self.alive(pid):
            os.kill(pid, 9)
        if self.saved is None:
            sys.modules.pop("isolation_checks", None)
        else:
            sys.modules["isolation_checks"] = self.saved
        sys.modules.pop("code_runtime_scenarios", None)
        if self.saved_sc is not None:
            sys.modules["code_runtime_scenarios"] = self.saved_sc
        for k, v in self.env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        shutil.rmtree(self.tmp)

    def pid(self):
        p = self.dbl / "pid"
        return int(p.read_text()) if p.exists() else None

    @staticmethod
    def alive(pid):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return False
        # a zombie of ours counts as gone
        try:
            return Path(f"/proc/{pid}/stat").read_text().split(")")[1].split()[0] != "Z"
        except OSError:
            return False

    def calls(self):
        p = self.dbl / "calls.jsonl"
        return [json.loads(x) for x in p.read_text().splitlines()] if p.exists() else []

    def approve(self):
        """An engine folder in the claimed profile where the person turned the plugin on."""
        plugin = self.approved / "plugins" / "design-lab"
        if not plugin.is_dir():
            plugin.mkdir(parents=True)
            (plugin / "plugin.json").write_text('{"approved": true}')
            (plugin / "zeron-plugin.json").write_text(json.dumps({"id": "design-lab", "permissions": PERMS}))
        return self.approved

    def on(self, **kw):
        item = {"id": "design-lab", "status": "on", "hash": REVIEWED, "permissions": PERMS, "allowed": PERMS, "ask": []}
        item.update(kw)
        return item

    def pending(self, **kw):
        item = {"id": "design-lab", "status": "pending", "hash": REVIEWED, "permissions": PERMS, "allowed": [],
                "ask": PERMS}
        item.update(kw)
        return item

    def engine_cfg(self, **kw):
        cfg = {"item": self.on()}
        cfg.update(kw)
        (self.dbl / "cfg.json").write_text(json.dumps(cfg))
        for old in ("calls.jsonl", "pid"):
            (self.dbl / old).unlink(missing_ok=True)

    def run_harness(self, *extra, route="approved", reviewed=REVIEWED, only="no-such-scenario"):
        argv = ["--plugin", str(self.plugin), "--engine", str(self.engine), "--only", only, *extra]
        if route == "approved":
            argv += ["--data", str(self.approve())]
            if reviewed is not None:
                argv += ["--reviewed-hash", reviewed]
        elif route == "launcher":
            argv += ["--launcher-only"]
        out = io.StringIO()
        self.h.RESULTS.clear()
        self.h.SCENARIOS.clear()
        with contextlib.redirect_stdout(out), self.assertRaises(SystemExit) as ex:
            self.h.main(argv)
        return ex.exception.code, out.getvalue()

    def assert_clean(self):
        """No engine left, no run folder left: only what the test put in the claimed profile."""
        pid = self.pid()
        if pid:
            deadline = time.monotonic() + 5
            while self.alive(pid) and time.monotonic() < deadline:
                time.sleep(0.05)
            self.assertFalse(self.alive(pid), "the engine double still runs")
        keep = ["approved"] if self.approved.exists() else []
        self.assertEqual(sorted(os.listdir(self.claimed)), keep)
        if self.approved.exists():  # the person's folder is used as is
            plugin = self.approved / "plugins" / "design-lab"
            self.assertEqual((plugin / "plugin.json").read_text(), '{"approved": true}')
            self.assertFalse((plugin / "parity-applied.json").exists())

    def refused(self, code, out, words):
        self.assertNotEqual(code, 0, out)
        self.assertIn("refused", str(code) + out)
        for w in words:
            self.assertIn(w, str(code) + out)

    # --- static

    def test_source_never_approves_and_gates_first(self):
        src = (HERE / "code_runtime_e2e.py").read_text()
        for name in (verb + "Plugin" for verb in ("Review", "Sign", "Decide")):  # built: no literal to trip scans
            self.assertNotIn(f'"{name}"', src)
            self.assertNotIn(f"'{name}'", src)
        start = src.index("Popen([str(a." + "engine)]")  # split: this file starts no engine
        entry = src.index("isolation_checks.engine_run(")
        self.assertLess(entry, start)
        self.assertLess(src.rindex("isolation_checks.check_child_env(", 0, start), start)
        self.assertLess(src.index("plugin_ready.require_go()"), src.index("plugin_ready.Gate("))
        self.assertLess(src.index("plugin_ready.Gate("), start)
        self.assertIn("rpc = gate.guard(Rpc(ws))", src)
        self.assertNotIn("def plugin_problems", src)  # one shared check, not a second copy
        main = src[src.index("def main(argv=None):"):]
        before = main[:main.index("isolation_checks.engine_run(")]
        for effect in ("mkdir", "mkdtemp", "open(", "subprocess", "copy", "write_"):
            self.assertNotIn(effect, before, f"{effect} before the isolation entry")
        self.assertIn('raise SystemExit(f"refused: {e}")', main)

    # --- refusals before any engine

    def test_entry_refusal_writes_nothing(self):
        self.checks.refuse_entry = "not inside the isolated sandbox: no runner plan"
        self.engine_cfg()
        code, out = self.run_harness(route="launcher")
        self.refused(code, out, ["not inside"])
        self.assertEqual([e[0] for e in self.events], ["engine_run"])
        self.assertIsNone(self.pid())
        self.assert_clean()

    def test_flag_route_and_hash_refusals_remove_the_run_folder(self):
        self.engine_cfg()
        os.environ.pop(GO)
        os.environ["P16_GUARDED_LAUNCH"] = "1"  # the old lane flag opens nothing
        for route in ("approved", "launcher"):
            code, out = self.run_harness(route=route)
            self.refused(code, out, [GO])
            self.assert_clean()
        os.environ[GO] = "1"
        for bad in (None, "", "short", "x" * 300, "has space in it ......", "b3f1c2d4e5a6978812345678abcdef00",
                    REVIEWED.upper(), REVIEWED[:-1], REVIEWED + "0"):
            code, out = self.run_harness(reviewed=bad)
            self.refused(code, out, ["--reviewed-hash"])
            self.assert_clean()
        code, out = self.run_harness(route=None)  # no route at all
        self.refused(code, out, ["--launcher-only", "--data"])
        for mixed in (["--launcher-only"], ["--launcher-only", "--reviewed-hash", REVIEWED]):
            code, out = self.run_harness(*mixed, route="approved")
            self.refused(code, out, ["--launcher-only"])
            self.assert_clean()
        code, out = self.run_harness("--reviewed-hash", REVIEWED, route="launcher")
        self.refused(code, out, ["--launcher-only"])
        self.assert_clean()
        self.assertIsNone(self.pid())
        self.assertNotIn("check_child_env", [e[0] for e in self.events])

    def test_child_env_refusal_starts_nothing(self):
        self.engine_cfg()
        self.checks.refuse_env = "engine environment refused: HOME /home/x"
        code, out = self.run_harness()
        self.refused(code, out, ["engine environment refused"])
        self.assertIsNone(self.pid())
        self.assert_clean()

    def test_child_env_is_inside_the_run_folder(self):
        self.engine_cfg(item=self.pending())
        code, out = self.run_harness(route="launcher")
        self.assertEqual(code, 0, out)
        env, run = next(e[1:] for e in self.events if e[0] == "check_child_env")
        self.assertTrue(run.startswith(str(self.claimed) + "/p16-e2e-"), run)
        for k, v in env.items():
            if v.startswith("/") and k != "PATH":
                self.assertTrue(v.startswith(run[:run.rindex("/data")] if run.endswith("/data") else run), (k, v))
        self.assertEqual(env["PATH"], os.environ["PATH"])
        self.assertEqual(env["ZERON_EDGE_URL"], "http://127.0.0.1:1")
        self.assertNotIn("DISPLAY", env)
        self.assert_clean()

    def test_data_outside_profile_or_without_plugin_or_linked(self):
        self.engine_cfg()
        outside = self.tmp / "elsewhere"
        (outside / "plugins" / "design-lab").mkdir(parents=True)
        code, out = self.run_harness("--data", str(outside), "--reviewed-hash", REVIEWED, route=None)
        self.refused(code, out, ["outside the claimed profile"])
        self.assert_clean()
        empty = self.claimed / "approved"
        empty.mkdir()
        code, out = self.run_harness("--data", str(empty), "--reviewed-hash", REVIEWED, route=None)
        self.refused(code, out, ["holds no design-lab"])
        self.assertIsNone(self.pid())
        (empty / "plugins").mkdir()
        (empty / "plugins" / "design-lab").symlink_to(self.plugin)  # a link to the unapproved copy
        code, out = self.run_harness("--data", str(empty), "--reviewed-hash", REVIEWED, route=None)
        self.refused(code, out, ["holds no design-lab"])
        self.assertIsNone(self.pid())
        (empty / "plugins" / "design-lab").unlink()
        shutil.rmtree(empty)
        self.assert_clean()

    # --- approved route: an engine runs, the plugin is not ready, nothing but ListPlugins

    def cold(self, words, **cfg):
        self.engine_cfg(**cfg)
        code, out = self.run_harness()
        self.refused(code, out, words)
        self.assertEqual(code, 3, out)
        self.assertEqual(self.calls(), ["ListPlugins"])
        self.assertIsNotNone(self.pid())
        self.assert_clean()
        return out

    def test_cold_start_pending_plugin(self):
        out = self.cold(["status is 'pending'", "still asks"], item=self.pending())
        self.assertIn("model-discovery lines 0, remote-request errors 0", out)

    def test_cold_start_changed_hash(self):
        self.cold(["hash differs"], item=self.on(hash="0" * 64))
        self.cold(["not a full 64-hex"], item=self.on(hash=REVIEWED[:32]))
        item = self.on()
        del item["hash"]
        self.cold(["not a full 64-hex"], item=item)

    def test_cold_start_duplicate_or_alias_rows(self):
        self.cold(["2 design-lab rows"], duplicate=True)

    def test_cold_start_unlisted_or_broken_or_foreign_dir(self):
        self.cold(["not listed"], listed=False)
        self.cold(["reports an error"], item=self.on(error="x"))
        self.cold(["not exactly the installed design-lab directory"], item=self.on(dir=str(self.tmp / "other/design-lab")))
        self.cold(["not exactly the installed design-lab directory"], item=self.on(dir="{DATA}/plugins/design-lab2"))
        self.cold(["not exactly the installed design-lab directory"], item=self.on(dir="{DATA}/plugins/x/../design-lab"))

    def test_cold_start_grants_other_than_the_manifest(self):
        self.cold(["unexpected: ['shell']"], item=self.on(allowed=PERMS + ["shell"]))  # inherited wider grant
        self.cold(["is granted"], item=self.on(allowed=PERMS[:-1]))
        self.cold(["it declares"], item=self.on(permissions=PERMS + ["shell"], allowed=PERMS + ["shell"]))
        self.cold(["still asks"], item=self.on(ask=["files"]))

    def test_engine_that_exits_early(self):
        self.engine_cfg(exit=4)
        code, out = self.run_harness()
        self.refused(code, out, ["engine exited 4"])
        self.assertEqual(self.calls(), [])
        self.assert_clean()

    def test_discovery_in_log_fails_the_run(self):
        self.engine_cfg(log="INFO Model discovery: scanning")
        code, out = self.run_harness()
        self.assertEqual(code, 2, out)
        self.assertIn("model-discovery lines 1", out)
        self.assert_clean()

    # --- approved route, ready: on, unchanged, granted exactly its manifest

    def test_ready_plugin_runs_with_status_reads_only(self):
        self.engine_cfg()
        code, out = self.run_harness()
        self.assertEqual(code, 0, out)
        self.assertEqual(self.calls(), ["ListPlugins", "ListPlugins"])
        self.assertIn("PASS plugin already on and unchanged (read-only)", out)
        self.assertIn(("require_inside", str(self.approved)), self.events)
        self.assert_clean()

    def test_change_during_the_run_fails(self):
        self.engine_cfg(change_after=True)
        code, out = self.run_harness()
        self.assertEqual(code, 1, out)
        self.assertIn("FAIL plugin still on and unchanged at the end", out)
        self.assert_clean()

    def test_scenarios_go_through_the_gate(self):
        """After readiness only design-lab service/tool calls go out; anything else a scenario
        tries is refused before it reaches the engine and fails that scenario."""
        tried = types.ModuleType("code_runtime_scenarios")

        def register(scenario, check, rpc):
            async def stray_method():
                await rpc.call("ListChats", {})

            async def stray_target():
                await rpc.call("CallPluginTool", {"plugin": "design-lab2", "tool": "x", "args": {}})

            async def listing_with_args():
                await rpc.call("ListPlugins", {"all": True})

            async def own_service():
                await rpc.service("status", {})

            async def own_tool():
                await rpc.tool("status", {})

            for f in (stray_method, stray_target, listing_with_args, own_service, own_tool):
                scenario(f)
        tried.register = register
        sys.modules["code_runtime_scenarios"] = tried
        self.engine_cfg()
        code, out = self.run_harness(only="")
        self.assertEqual(code, 1, out)
        self.assertEqual(self.calls(), ["ListPlugins", "CallPluginService", "CallPluginTool", "ListPlugins"])
        for name in ("stray_method", "stray_target", "listing_with_args"):
            self.assertIn(f"FAIL {name} ran to the end", out)
        self.assertIn("ListChats refused", out)
        self.assertIn("must target exactly 'design-lab'", out)
        self.assertIn("PASS plugin still on and unchanged at the end", out)
        self.assert_clean()

    # --- launcher route: the unapproved copy, listed pending, then stop

    def test_launcher_route_stops_after_the_pending_listing(self):
        self.engine_cfg(item=self.pending())
        code, out = self.run_harness(route="launcher", only="")  # every scenario selected, none runs
        self.assertEqual(code, 0, out)
        self.assertEqual(self.calls(), ["ListPlugins"])
        self.assertIn("PASS launcher: engine up, the unapproved copy listed pending", out)
        self.assertIn("1/1 passed (launcher)", out)
        self.assert_clean()

    def test_launcher_route_refuses_anything_but_plain_pending(self):
        for words, item in ((["not pending"], self.on(allowed=[])),
                            (["not pending"], self.pending(status="off")),
                            (["not pending"], self.pending(status="tampered")),
                            (["inherits nothing"], self.pending(allowed=["files"])),
                            (["not exactly"], self.pending(ask=PERMS[:-1])),
                            (["not exactly"], self.pending(ask=PERMS[::-1])),
                            (["it declares"], self.pending(permissions=PERMS + ["shell"]))):
            self.engine_cfg(item=item)
            code, out = self.run_harness(route="launcher")
            self.refused(code, out, words)
            self.assertEqual(self.calls(), ["ListPlugins"])
            self.assert_clean()

    def test_copied_plugin_drops_the_loader_record(self):
        self.engine_cfg(item=self.pending())
        code, out = self.run_harness("--keep", route="launcher")
        self.assertEqual(code, 0, out)
        run = next(p for p in self.claimed.iterdir() if p.name.startswith("p16-e2e-"))
        dest = run / "data" / "plugins" / "design-lab"
        self.assertTrue((dest / "plugin.json").exists())
        self.assertFalse((dest / "parity-applied.json").exists())
        self.assertTrue((self.plugin / "parity-applied.json").exists())
        shutil.rmtree(run)
        self.assert_clean()


if __name__ == "__main__":
    unittest.main()
