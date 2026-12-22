#!/usr/bin/env python3
"""p22_runtime_e2e.py's guards, with process and RPC doubles only: no engine, no sandbox, no network.

    python3 -B design-lab/tests/p22_runtime_guard_test.py

- Runner: refuses before any write or launch unless lane 01's
  isolation_checks.require(profile) passes for the exact claimed profile, and
  checks again before every engine start. The verifier and the profile must
  be exact real paths, not symlinks or under one.
- Plugin: status only. Nothing reviews, signs or decides. A missing, off,
  unknown or changed plugin stops it before any service call, after a restart
  too.
- Processes: an engine whose start times out or fails is stopped and waited
  for before the error goes up.
subprocess, sockets and the IPC session are replaced, so even a regression
can't start anything.
"""
import asyncio
import importlib.util
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
SCRATCH = Path.home() / "Documents/dev/tmp"


def load_harness():
    spec = importlib.util.spec_from_file_location("p22_runtime_e2e", HERE / "p22_runtime_e2e.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class Proc:
    """A process double: alive until stopped (or `exit_code`), recording terminate, kill and wait."""
    pid = 4242

    def __init__(self, exit_code=None, stubborn=False):
        self.returncode = exit_code
        self.stubborn = stubborn
        self.log = []

    def poll(self):
        return self.returncode

    def terminate(self):
        self.log.append("terminate")
        if not self.stubborn:
            self.returncode = -15

    def kill(self):
        self.log.append("kill")
        self.returncode = -9

    def wait(self, timeout=None):
        self.log.append("wait")
        if self.returncode is None:
            raise subprocess.TimeoutExpired("engine", timeout)
        return self.returncode


class Rpc:
    """An IPC double: ListPlugins answers from `listings` in turn; every call is recorded."""

    def __init__(self, *listings):
        self.listings = list(listings)
        self.calls = []

    async def call(self, method, params, timeout=120):
        self.calls.append(method)
        if method == "ListPlugins":
            return self.listings.pop(0)
        raise AssertionError(f"{method} called")

    async def service(self, method, args, expect_error=False):
        self.calls.append("service:" + method)
        raise AssertionError(f"service {method} called")


def on(h="h1", status="on"):
    return {"plugins": [{"id": "other", "status": "on", "hash": "x"}, {"id": "design-lab", "status": status, "hash": h}]}


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="p22-guard-", dir=SCRATCH))
        self.profile = self.tmp / "profiles" / "22-guard"
        self.data = self.profile / "data"
        self.data.mkdir(parents=True)
        self.checks = self.tmp / "parity"
        self.checks.mkdir()
        self.seen = self.tmp / "seen"
        self.h = load_harness()
        self.h.CHECKS_DIR = self.checks
        self.launches = []
        mock.patch.object(subprocess, "Popen", side_effect=self.no_launch).start()
        mock.patch.object(subprocess, "run", side_effect=self.no_launch).start()

    def tearDown(self):
        mock.patch.stopall()
        shutil.rmtree(self.tmp, ignore_errors=True)

    def no_launch(self, *a, **k):
        self.launches.append(a)
        raise AssertionError(f"launched: {a}")

    def checks_module(self, body=None, fail_after=None):
        body = body or (f"def require(profile=None):\n"
                        f"    with open({str(self.seen)!r}, 'a') as f: f.write(str(profile) + '\\n')\n"
                        + (f"    if len(open({str(self.seen)!r}).read().splitlines()) > {fail_after}:\n"
                           f"        raise RuntimeError('not inside the isolated sandbox: the plan names another profile')\n"
                           if fail_after else "")
                        + "    return profile\n")
        (self.checks / "isolation_checks.py").write_text(body)

    def main(self, *extra, data=None):
        return self.h.main(["--profile", str(self.profile), "--data", str(data or self.data), *extra])

    def snapshot(self):
        return sorted(str(p.relative_to(self.profile)) for p in self.profile.rglob("*"))


class Runner(Base):
    def assert_untouched(self, before):
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(self.launches, [])

    def test_missing_verifier_refuses(self):
        before = self.snapshot()
        with self.assertRaises(self.h.Refused) as e:
            self.main()
        self.assertIn("isolation_checks.py is missing", str(e.exception.code))
        self.assert_untouched(before)

    def test_verifier_without_require_refuses(self):
        self.checks_module("X = 1\n")
        before = self.snapshot()
        with self.assertRaises(self.h.Refused):
            self.main()
        self.assert_untouched(before)

    def test_symlinked_verifier_refuses(self):
        real = self.tmp / "elsewhere.py"
        real.write_text("def require(profile=None):\n    return profile\n")
        (self.checks / "isolation_checks.py").symlink_to(real)
        before = self.snapshot()
        with self.assertRaises(self.h.Refused) as e:
            self.main()
        self.assertIn("symlink", str(e.exception.code))
        self.assert_untouched(before)

    def test_verifier_under_symlinked_folder_refuses(self):
        real = self.tmp / "real-parity"
        real.mkdir()
        (real / "isolation_checks.py").write_text("def require(profile=None):\n    return profile\n")
        link = self.tmp / "linked-parity"
        link.symlink_to(real)
        self.h.CHECKS_DIR = link
        with self.assertRaises(self.h.Refused) as e:
            self.main()
        self.assertIn("symlink", str(e.exception.code))

    def test_symlinked_profile_refuses(self):
        self.checks_module()
        link = self.tmp / "profiles" / "22-link"
        link.symlink_to(self.profile)
        with self.assertRaises(self.h.Refused) as e:
            self.h.main(["--profile", str(link), "--data", str(link / "data")])
        self.assertIn("symlink", str(e.exception.code))
        self.assertFalse(self.seen.exists())  # refused before the verifier ran
        self.assertEqual(self.launches, [])

    def test_failed_checks_refuse(self):
        self.checks_module("def require(profile=None):\n"
                           "    raise RuntimeError('not inside the isolated sandbox: uid map is the host')\n")
        before = self.snapshot()
        with self.assertRaises(self.h.Refused) as e:
            self.main()
        self.assertIn("uid map is the host", str(e.exception.code))
        self.assert_untouched(before)

    def test_other_profile_refuses(self):
        self.checks_module("def require(profile=None):\n    return '/elsewhere/profiles/22-other'\n")
        before = self.snapshot()
        with self.assertRaises(self.h.Refused):
            self.main()
        self.assert_untouched(before)

    def test_data_and_out_must_be_in_profile(self):
        self.checks_module()
        before = self.snapshot()
        outside = self.tmp / "outside"
        outside.mkdir()
        with self.assertRaises(self.h.Refused):
            self.main(data=outside)
        with self.assertRaises(self.h.Refused):
            self.main(data=self.profile / "absent")
        with self.assertRaises(self.h.Refused):
            self.main("--out", str(self.tmp / "out"))
        linked = self.profile / "linked-data"
        linked.symlink_to(outside)
        with self.assertRaises(self.h.Refused):
            self.main(data=linked)
        before.append("linked-data")
        self.assertEqual(sorted(self.snapshot()), sorted(before))
        self.assertEqual(self.launches, [])

    def test_checked_again_before_each_start(self):
        self.checks_module(fail_after=1)
        mock.patch.stopall()
        launches = []
        with mock.patch.object(subprocess, "Popen", side_effect=lambda *a, **k: launches.append(a)):
            with self.assertRaises(self.h.Refused) as e:
                self.main()
        self.assertIn("another profile", str(e.exception.code))
        self.assertEqual(launches, [])

    def test_one_launch_site_behind_the_guard(self):
        src = (HERE / "p22_runtime_e2e.py").read_text()
        self.assertEqual(src.count("subprocess.Popen("), 1)
        start = src[src.index("def start_engine("):]
        self.assertLess(start.index("guard(profile)"), start.index("subprocess.Popen("))
        for word in ("mkdtemp", "HOME=", "ReviewPlugin", "SignPlugin", "DecidePlugin", "rmtree"):
            self.assertNotIn(word, src)
        main = src[src.index("def main("):]
        self.assertLess(main.index("guard(a.profile)"), main.index(".mkdir("))


class ChildEnv(Base):
    def test_child_env_checked_before_launch(self):
        log = self.tmp / "env"
        self.checks_module("def require(profile=None):\n    return profile\n"
                           f"def check_child_env(env, run_dir, profile=None):\n"
                           f"    open({str(log)!r}, 'w').write(env['ZERON_DATA_DIR'] + '|' + run_dir + '|' + str(profile))\n"
                           f"    raise RuntimeError('engine environment refused: PATH /x')\n")
        mock.patch.stopall()
        launches = []
        with mock.patch.object(subprocess, "Popen", side_effect=lambda *a, **k: launches.append(a)):
            with self.assertRaises(self.h.Refused) as e:
                self.h.start_engine(Path("/bin/false"), self.profile, self.data, 1, 2)
        self.assertIn("PATH /x", str(e.exception.code))
        self.assertEqual(launches, [])
        d = str(self.data)
        self.assertEqual(log.read_text(), f"{d}|{d}|{self.profile}")


class PluginStatus(unittest.TestCase):
    def setUp(self):
        self.h = load_harness()

    def run_on(self, rpc, want=None):
        return asyncio.run(self.h.plugin_on(rpc, want))

    def test_on_gives_its_hash(self):
        rpc = Rpc(on("h1"))
        self.assertEqual(self.run_on(rpc), "h1")
        self.assertEqual(rpc.calls, ["ListPlugins"])

    def test_stops_when_not_usable(self):
        cases = [
            ({"plugins": [{"id": "other", "status": "on", "hash": "x"}]}, "not installed"),
            (on(status="off"), "'off'"),
            (on(status=None), "None"),
            (on(status="review"), "'review'"),
            ({"plugins": [{"id": "design-lab", "status": "on"}]}, "hash is unknown"),
            ({}, "not installed"),
            (None, "not installed"),
        ]
        for listing, why in cases:
            rpc = Rpc(listing)
            with self.assertRaises(self.h.Refused, msg=repr(listing)) as e:
                self.run_on(rpc)
            self.assertIn(why, str(e.exception.code))
            self.assertEqual(rpc.calls, ["ListPlugins"])

    def test_changed_hash_stops(self):
        with self.assertRaises(self.h.Refused) as e:
            self.run_on(Rpc(on("h2")), "h1")
        self.assertIn("changed", str(e.exception.code))

    def test_scenario_stops_before_any_service_call(self):
        rpc = Rpc(on(status="off"))
        with self.assertRaises(self.h.Refused):
            asyncio.run(self.h.scenario(rpc, Path("/nonexistent")))
        self.assertEqual(rpc.calls, ["ListPlugins"])


class Processes(Base):
    def setUp(self):
        super().setUp()
        self.checks_module()
        mock.patch.stopall()
        self.h.STARTUP_TIMEOUT = 0.3
        mock.patch.object(self.h.time, "sleep", lambda s: None).start()

    def test_timeout_stops_and_waits(self):
        p = Proc()
        with mock.patch.object(subprocess, "Popen", return_value=p):
            with self.assertRaises(SystemExit) as e:
                self.h.start_engine(Path("/bin/false"), self.profile, self.data, 1, 2)
        self.assertIn("didn't open its port", str(e.exception.code))
        self.assertEqual(p.log, ["terminate", "wait"])

    def test_stubborn_engine_is_killed(self):
        p = Proc(stubborn=True)
        with mock.patch.object(subprocess, "Popen", return_value=p):
            with self.assertRaises(SystemExit):
                self.h.start_engine(Path("/bin/false"), self.profile, self.data, 1, 2)
        self.assertEqual(p.log, ["terminate", "wait", "kill", "wait"])

    def test_any_exception_stops_and_waits(self):
        p = Proc()

        def token_then_boom(*a, **k):
            raise RuntimeError("unexpected")
        (self.data / "ipc-token").write_text("t")
        with mock.patch.object(subprocess, "Popen", return_value=p), \
             mock.patch.object(socket, "create_connection", side_effect=token_then_boom), \
             mock.patch.object(Path, "unlink", lambda self, missing_ok=False: None):
            with self.assertRaises(RuntimeError):
                self.h.start_engine(Path("/bin/false"), self.profile, self.data, 1, 2)
        self.assertEqual(p.log, ["terminate", "wait"])

    def test_restart_with_changed_plugin_stops_before_service_calls(self):
        procs = [Proc(), Proc()]
        rpcs = [Rpc(on("h1")), Rpc(on("h2"))]

        async def fake_session(port, token, fn, *args):
            return await fn(rpcs.pop(0), *args)

        async def short_scenario(rpc, out, want_hash=None):
            self.h.SEEN_HASH.append(await self.h.plugin_on(rpc, want_hash))
            return "did1"

        started = []

        def popen(*a, **k):
            (self.data / "ipc-token").write_text("t")
            started.append(procs[len(started)])
            return started[-1]
        with mock.patch.object(subprocess, "Popen", side_effect=popen), \
             mock.patch.object(socket, "create_connection", return_value=mock.MagicMock()), \
             mock.patch.object(self.h, "session", fake_session), \
             mock.patch.object(self.h, "scenario", short_scenario), \
             mock.patch.object(self.h, "prefs_after_restart", side_effect=AssertionError("service called")):
            with self.assertRaises(self.h.Refused) as e:
                self.main()
        self.assertIn("changed", str(e.exception.code))
        # both engines stopped and waited for
        self.assertEqual([p.log for p in procs], [["terminate", "wait"], ["terminate", "wait"]])
        # the restart read the same verifier for the exact profile each time
        want = str(self.profile)
        self.assertEqual(self.seen.read_text().splitlines(), [want, want, want])


if __name__ == "__main__":
    unittest.main(verbosity=2)
