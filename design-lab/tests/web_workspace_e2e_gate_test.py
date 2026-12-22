#!/usr/bin/env python3
"""Refusals of web_workspace_e2e.py's live route, with mocks only: no engine,
browser, network or real profile. Process launches are replaced by a
tripwire, 01's isolation_checks by a recording fake, the engine's IPC by a
fake RPC. The live route is lane 01's shared one (parity/plugin_ready.py):
the runner's entry before any write, the coordinator's go-ahead, one plugin
route (--launcher-only, or --data with --reviewed-hash), and every engine
call through plugin_ready.Gate.
    python3 -B design-lab/tests/web_workspace_e2e_gate_test.py
Scratch lives under $DEVTMP and is removed."""
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import types
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "parity"))
import plugin_ready  # noqa: E402

spec = importlib.util.spec_from_file_location("ws29_e2e", HERE / "web_workspace_e2e.py")
E = importlib.util.module_from_spec(spec)
spec.loader.exec_module(E)
DEVTMP = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
HASH = "c0ffee00" * 8
PERMS = ["files", "service", "tools", "web"]
GO = plugin_ready.GO


REAL_POPEN = __import__("subprocess").Popen


def tripwire(*a, **k):
    """No process starts, except the launcher route's own copy of the plugin into its run folder."""
    argv = a[0] if a else k.get("args")
    if isinstance(argv, list) and argv[:1] == ["cp"]:
        return REAL_POPEN(*a, **k)
    raise AssertionError("a process was started: " + repr(argv))


class Checks(types.ModuleType):
    """01's isolation_checks as a recording fake for one claimed profile."""

    def __init__(self, claimed, entry=None, env=None):
        super().__init__("isolation_checks")
        self.claimed, self.entry, self.env, self.calls = claimed, entry, env, []

    def engine_run(self, prefix, profile=None):
        self.calls.append("engine_run")
        if self.entry:
            raise RuntimeError(self.entry)
        return str(self.claimed), tempfile.mkdtemp(prefix=prefix, dir=self.claimed)

    def require_inside(self, path, profile=None):
        self.calls.append(("require_inside", str(path)))
        real = os.path.realpath(str(path))
        if real != os.path.realpath(self.claimed) and not real.startswith(os.path.realpath(self.claimed) + "/"):
            raise RuntimeError(f"{path} is outside the claimed profile {self.claimed}")
        return str(self.claimed)

    def check_child_env(self, env, run_dir, profile=None):
        self.calls.append("check_child_env")
        if self.env:
            raise RuntimeError(self.env)
        return str(self.claimed)


class Live(unittest.TestCase):
    def setUp(self):
        DEVTMP.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="ws29-gate-", dir=DEVTMP))
        self.claimed = self.tmp / "profile"
        self.claimed.mkdir()
        self.shots = self.claimed / "shots"
        self.plugin = self.tmp / "assembled"
        self.plugin.mkdir()
        (self.plugin / "zeron-plugin.json").write_text(json.dumps({"id": E.PLUGIN, "permissions": PERMS}))
        self.base = ["--bridge", "/nonexistent/bridge", "--playwright", "/nonexistent/pw", "--chrome", "/nonexistent/chrome",
                     "--shots", str(self.shots), "--live", "--engine", "/nonexistent/engine-binary", "--plugin", str(self.plugin)]
        self.popen = mock.patch.object(E.subprocess, "Popen", tripwire)
        self.popen.start()
        self.saved = sys.modules.get("isolation_checks")
        self.go = os.environ.get(GO)
        os.environ[GO] = "1"
        E.RESULTS.clear()

    def tearDown(self):
        self.popen.stop()
        if self.saved is None:
            sys.modules.pop("isolation_checks", None)
        else:
            sys.modules["isolation_checks"] = self.saved
        if self.go is None:
            os.environ.pop(GO, None)
        else:
            os.environ[GO] = self.go
        shutil.rmtree(self.tmp, ignore_errors=True)

    def checks(self, **kw):
        c = Checks(self.claimed, **kw)
        sys.modules["isolation_checks"] = c
        return c

    def approved(self):
        d = self.claimed / "approved"
        (d / "plugins" / E.PLUGIN).mkdir(parents=True, exist_ok=True)
        (d / "plugins" / E.PLUGIN / "zeron-plugin.json").write_text(json.dumps({"id": E.PLUGIN, "permissions": PERMS}))
        return d

    def run_main(self, *extra):
        with mock.patch("sys.stdout") as out, self.assertRaises(SystemExit) as r:
            E.main(self.base + list(extra))
        printed = "".join(str(c.args[0]) for c in out.write.call_args_list if c.args)
        return r.exception.code, printed

    def left(self, *keep):
        """Only what the test put there: no run folder, no shots, nothing copied."""
        self.assertEqual(sorted(p.name for p in self.claimed.iterdir()), sorted(keep))

    def test_entry_refusal_writes_nothing(self):
        c = self.checks(entry="not inside the isolated sandbox: no runner plan")
        code, _ = self.run_main("--launcher-only")
        self.assertIn("refused: not inside", str(code))
        self.assertEqual(c.calls, ["engine_run"])
        self.left()

    def test_shots_outside_the_profile_refused_and_run_removed(self):
        self.checks()
        self.base[self.base.index("--shots") + 1] = str(self.tmp / "shots")
        code, out = self.run_main("--launcher-only")
        self.assertEqual(code, 2, out)
        self.assertIn("outside the claimed profile", out)
        self.assertFalse((self.tmp / "shots").exists())
        self.left()

    def test_no_go_ahead_no_launch(self):
        self.checks()
        os.environ.pop(GO)
        code, out = self.run_main("--launcher-only")
        self.assertEqual(code, 2, out)
        self.assertIn(GO, out)
        self.left()

    def test_route_must_be_one_and_complete(self):
        c = self.checks()
        d = self.approved()
        for extra, words in (([], "--launcher-only, or --data"),
                             (["--data", str(d)], "--reviewed-hash"),
                             (["--data", str(d), "--reviewed-hash", HASH.upper()], "full 64-hex"),
                             (["--launcher-only", "--data", str(d)], "--launcher-only"),
                             (["--launcher-only", "--reviewed-hash", HASH], "--launcher-only")):
            code, out = self.run_main(*extra)
            self.assertEqual(code, 2, (extra, out))
            self.assertIn(words, out, extra)
            self.left("approved")
        self.assertNotIn("check_child_env", c.calls)

    def test_never_installs_into_the_approved_folder(self):
        self.checks()
        empty = self.claimed / "approved"
        empty.mkdir()
        code, out = self.run_main("--data", str(empty), "--reviewed-hash", HASH)
        self.assertEqual(code, 2, out)
        self.assertIn("holds no design-lab", out)
        self.assertEqual(list(empty.iterdir()), [], "nothing copied into the approved folder")
        (empty / "plugins").mkdir()
        (empty / "plugins" / E.PLUGIN).symlink_to(self.plugin)
        code, out = self.run_main("--data", str(empty), "--reviewed-hash", HASH)
        self.assertEqual(code, 2, out)
        self.assertIn("holds no design-lab", out)

    def test_approved_folder_outside_the_profile(self):
        self.checks()
        outside = self.tmp / "elsewhere"
        (outside / "plugins" / E.PLUGIN).mkdir(parents=True)
        code, out = self.run_main("--data", str(outside), "--reviewed-hash", HASH)
        self.assertEqual(code, 2, out)
        self.assertIn("outside the claimed profile", out)
        self.left()

    def test_child_env_checked_right_before_the_launch(self):
        for route in (["--launcher-only"], ["--data", str(self.approved()), "--reviewed-hash", HASH]):
            c = self.checks(env="engine environment refused: HOME /home/x")
            code, out = self.run_main(*route)
            self.assertEqual(code, 2, out)
            self.assertIn("engine environment refused", out)
            self.assertEqual(c.calls[-1], "check_child_env")
            self.left("approved", "shots")  # the run folder (and the launcher copy in it) is gone


class FakeRpc:
    """The engine's IPC: answers ListPlugins with one configured row, records every method."""

    def __init__(self, ws=None):
        self.calls = []
        self.reader = mock.Mock()

    async def call(self, method, params, timeout=120):
        self.calls.append(method)
        ORDER.append(method)
        if method == "ListPlugins":
            return {"plugins": [] if ROW is None else [ROW]}
        return {"ok": True, "value": {}}


ORDER = []
ROW = None


class Ws:
    async def __aenter__(self):
        return self

    async def __aexit__(self, *a):
        return False


class Readiness(unittest.TestCase):
    """main_async: ListPlugins first and alone; the scenario only once the plugin is verified on."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="ws29-gate-", dir=DEVTMP))
        self.data = self.tmp / "data"
        (self.data / "plugins" / E.PLUGIN).mkdir(parents=True)
        self.dir = str(self.data / "plugins" / E.PLUGIN)
        E.RESULTS.clear()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def run_async(self, route, row, scenario=None):
        global ROW
        ROW = row
        ORDER.clear()

        async def default(rpc, a, run):
            ORDER.append("scenario")

        gate = plugin_ready.Gate(route, self.data, PERMS, reviewed=HASH if route == "approved" else None, claimed=self.tmp)
        with mock.patch.object(E, "ws_connect", lambda *a, **k: Ws()), mock.patch.object(E, "Rpc", FakeRpc), \
                mock.patch.object(E, "scenario", scenario or default):
            try:
                asyncio.run(E.main_async(1, "t", None, self.tmp, gate))
                return None
            except plugin_ready.Refused as e:
                return str(e)

    def on(self, **kw):
        row = {"id": E.PLUGIN, "status": "on", "hash": HASH, "permissions": PERMS, "allowed": PERMS, "ask": [], "dir": self.dir}
        row.update(kw)
        return row

    def test_service_calls_only_when_already_on(self):
        for status in (None, "pending", "review", "off", "blocked", "tampered", "broken"):
            row = None if status is None else self.on(status=status)
            why = self.run_async("approved", row)
            self.assertIsNotNone(why, status)
            self.assertEqual(ORDER, ["ListPlugins"], f"{status}: read only, never reviewed, signed or approved")
        self.assertIsNone(self.run_async("approved", self.on()))
        self.assertEqual(ORDER, ["ListPlugins", "scenario", "ListPlugins"])

    def test_on_is_not_enough(self):
        for bad in (self.on(hash="0" * 64), self.on(allowed=PERMS + ["shell"]), self.on(ask=["web"]),
                    self.on(dir=str(self.tmp / "other")), self.on(error="x")):
            self.assertIsNotNone(self.run_async("approved", bad), bad)
            self.assertEqual(ORDER, ["ListPlugins"])

    def test_launcher_route_never_reaches_the_scenario(self):
        pending = self.on(status="pending", allowed=[], ask=PERMS)
        self.assertIsNone(self.run_async("launcher", pending))
        self.assertEqual(ORDER, ["ListPlugins"])
        self.assertIsNotNone(self.run_async("launcher", self.on()))  # an "on" copy is not the launcher check
        self.assertEqual(ORDER, ["ListPlugins"])

    def test_scenario_calls_pass_the_gate(self):
        async def stray(rpc, a, run):
            await rpc.call("CallPluginService", {"plugin": E.PLUGIN, "method": "share_state", "args": {}})
            await rpc.call("ListChats", {})

        why = self.run_async("approved", self.on(), stray)
        self.assertIn("ListChats refused", why or "")
        self.assertEqual(ORDER, ["ListPlugins", "CallPluginService"])


class RealGate(unittest.TestCase):
    """01's real isolation_checks: inert outside the runner's sandbox (it reads the runner plan
    beside HOME and refuses before any folder is made)."""

    def test_real_entry_refuses_outside_the_sandbox(self):
        saved = sys.modules.pop("isolation_checks", None)
        tmp = Path(tempfile.mkdtemp(prefix="ws29-gate-", dir=DEVTMP))
        try:
            args = ["--bridge", "b", "--playwright", "p", "--chrome", "c", "--shots", str(tmp / "shots"),
                    "--live", "--engine", "/nonexistent/engine-binary", "--plugin", str(tmp), "--launcher-only"]
            with mock.patch.object(E.subprocess, "Popen", tripwire), self.assertRaises(SystemExit) as r:
                E.main(args)
            self.assertIn("refused: not inside the isolated sandbox", str(r.exception.code))
            self.assertEqual(list(tmp.iterdir()), [], "the gate wrote nothing")
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
            sys.modules.pop("isolation_checks", None)
            if saved is not None:
                sys.modules["isolation_checks"] = saved


class Routes(unittest.TestCase):
    def test_no_real_client_paths_in_the_harness(self):
        src = (HERE / "web_workspace_e2e.py").read_text()
        approvals = [q + verb + "Plugin" + q for verb in ("Review", "Sign", "Decide") for q in "\"'"]  # built: no literal
        for word in approvals + ["InstallPlugin", "plugin install", "sandbox-reviewed", "require_on", "def load_gate",
                                 "gate.require("]:
            self.assertNotIn(word, src, word)
        # the one copy is the launcher route's unapproved plugin, into this run's own folder
        self.assertEqual(src.count('"cp"'), 1)
        launcher = src[src.index("# pending-only: a copy no one approved"):src.index("gate = plugin_ready.Gate(")]
        self.assertIn('"cp"', launcher)
        self.assertIn('data = run / "data"', launcher)
        self.assertIn("rpc = gate.guard(Rpc(ws))", src)

    def test_offline_route_kept_and_separate(self):
        base = ["--bridge", "b", "--playwright", "p", "--chrome", "c", "--shots", "s"]
        with mock.patch.object(E.subprocess, "Popen", tripwire):
            for extra in (["--host", "h", "--live"], ["--host", "h", "--engine", "e"], ["--host", "h", "--launcher-only"],
                          ["--host", "h", "--data", "/p"], ["--host", "h", "--reviewed-hash", HASH],
                          ["--engine", "e", "--live"], ["--profile", "/p", "--live"], []):
                with self.assertRaises(SystemExit) as r, mock.patch("sys.stderr"):
                    E.main(base + extra)
                self.assertEqual(r.exception.code, 2, extra)
        self.assertTrue(hasattr(E, "Host") and hasattr(E.Host, "start"), "the --host route is there")

    def test_hardened_browser_env(self):
        src = (HERE / "web_workspace_e2e.py").read_text()
        body = src[src.index("# An allowlist, not the caller's environment"):src.index("result = None")]
        self.assertNotIn("os.environ", body)
        for k in ('"PATH": "/usr/bin:/bin"', '"TMPDIR": str(short)', '"browserHome"', '"invite2"'):
            self.assertIn(k, body)
        self.assertIn("node.kill()", src)
        self.assertIn("shutil.rmtree(short, ignore_errors=True)", src)


if __name__ == "__main__":
    unittest.main(verbosity=2)
