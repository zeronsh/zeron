#!/usr/bin/env python3
"""The parity launcher's private mode fails closed: python3 design-lab/tests/parity_launch_test.py
No window, engine or dialog is started; the D-Bus test runs a private dbus-daemon only."""
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "parity"))
import launch  # noqa: E402

DEVTMP = Path.home() / "Documents/dev/tmp"


class PrivateMode(unittest.TestCase):
    def setUp(self):
        DEVTMP.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="parity-launch-", dir=DEVTMP))
        self.profile = self.tmp / "profile"
        self.profile.mkdir()

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_handlers_are_runner_stubs(self):
        import isolate
        self.assertFalse(set(launch.HANDLERS) - set(isolate.STUBBED), "every external handler is stubbed")
        env = launch.private_env(self.profile)
        self.assertEqual(env["DBUS_SESSION_BUS_ADDRESS"], "disabled:")
        self.assertEqual(env["BROWSER"], str(isolate.state_dir(self.profile) / "no-agents/xdg-open"))
        self.assertEqual((env["GTK_USE_PORTAL"], env["NO_AT_BRIDGE"]), ("0", "1"))
        self.assertNotIn("PATH", env)
        isolate.build_env(self.profile, env, base={})  # every planned key passes the runner's allow-list


class Guard(unittest.TestCase):
    """display_guard runs nothing unless the display and its window are yours."""
    def setUp(self):
        import display_guard
        self.g = display_guard
        self.row = lambda ident: {"ad5": ("parity-test", "wayland-6", "alive")}[ident] if ident == "ad5" else \
            (_ for _ in ()).throw(launch.run.LabError("not listed"))

    def test_name_and_window_profile(self):
        mine = (21, "zeron-zgx", {"WAYLAND_DISPLAY": "wayland-6", "ZERON_DATA_DIR": "/p/01"})
        theirs = (22, "zeron-zgx", {"WAYLAND_DISPLAY": "wayland-6", "ZERON_DATA_DIR": "/p/14"})
        engine = (23, "zeron-engine", {"ZERON_DATA_DIR": "/p/14"})
        self.assertEqual(self.g.confirm("ad5", "parity-test", "/p/01", self.row, [mine, engine]), "wayland-6")
        for args, procs in ((("ad5", "other"), [mine]), (("ad9", "parity-test"), [mine])):
            with self.assertRaises(self.g.NotYours):
                self.g.confirm(*args, "/p/01", self.row, procs)
        with self.assertRaisesRegex(self.g.NotYours, "runs profile"):
            self.g.confirm("ad5", "parity-test", "/p/01", self.row, [mine, theirs])
        with self.assertRaisesRegex(self.g.NotYours, "no Zeron window"):
            self.g.confirm("ad5", "parity-test", "/p/01", self.row, [])

    def test_cli_refuses_without_running(self):
        saved = launch.display_row
        launch.display_row = self.row
        try:
            self.assertEqual(self.g.main(["--id", "ad5", "--name", "nope", "--", "click", "1", "2"]), 3)
        finally:
            launch.display_row = saved


class Sandboxed(unittest.TestCase):
    """On an agent display the launcher runs engine and window in ONE isolated sandbox, from a
    fresh profile, after every check; it refuses before any write when a check says no
    (mocked display and command: no engine, window or bwrap runs)."""
    def setUp(self):
        import isolate
        self.isolate = isolate
        isolate.lane_scratch().mkdir(mode=0o700, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="parity-sbx-", dir=isolate.lane_scratch()))
        self.profile = isolate.profiles_root() / f"{isolate.lane()}-sbx{''.join(c for c in self.tmp.name[-8:].lower() if c.isalnum())}"
        self.bins = self.tmp / "bin"
        self.bins.mkdir()
        for n in ("zeron", "zeron-engine", "zeron-zgx"):
            (self.bins / n).write_text("#!/bin/sh\nexit 0\n")
            (self.bins / n).chmod(0o755)
        self.saved = (isolate.command, isolate.verify_display, launch.sync_plugin, launch.subprocess.Popen,
                      launch.reset_profile, dict(os.environ), launch.run.run)
        self.calls, self.events = [], []
        launch.sync_plugin = lambda profile: self.events.append("sync") or "current"
        real_reset = launch.reset_profile
        launch.reset_profile = lambda profile: self.events.append("reset") or real_reset(profile)
        isolate.verify_display = self.display
        os.environ.update(AGENT_DISPLAY="ad5", PARITY_DISPLAY_NAME="parity-test", WAYLAND_DISPLAY="wayland-6")

    def display(self, ident, name, **_):
        self.events.append("verify")
        if (ident, name) != ("ad5", "parity-test"):
            raise self.isolate.Unsafe("not yours")
        return self.isolate.VerifiedDisplay(ident, name, "wayland-6", f"/run/user/{self.isolate.UID}/wayland-6",
                                            _token=self.isolate._TOKEN)

    def tearDown(self):
        (self.isolate.command, self.isolate.verify_display, launch.sync_plugin, launch.subprocess.Popen,
         launch.reset_profile, env, launch.run.run) = self.saved
        os.environ.clear()
        os.environ.update(env)
        shutil.rmtree(self.tmp)
        shutil.rmtree(self.profile, ignore_errors=True)
        shutil.rmtree(self.isolate.state_dir(self.profile), ignore_errors=True)

    def run_once(self, reset=False):
        import argparse
        return launch.sandboxed(argparse.Namespace(reset=reset), self.profile, self.bins)

    def record(self):
        def command(profile, argv, ro=(), display=None, env_extra=None, cwd=None, **kw):
            self.assertFalse(kw, "no rw, wayland or x11 options")
            self.calls.append(dict(profile=profile, argv=argv, ro=ro, display=display, env=env_extra))
            return ["true"]

        class Proc:
            def __init__(proc, cmd, **kw):
                self.assertTrue(kw.get("close_fds"))
                self.assertNotIn("pass_fds", kw)
            def wait(self, *_): return 0
            def poll(self): return 0
        self.isolate.command = command
        launch.subprocess.Popen = Proc

    def test_one_sandbox_for_engine_and_window(self):
        self.record()
        self.assertEqual(self.run_once(), 0)
        self.assertEqual(len(self.calls), 1)
        c = self.calls[0]
        self.assertIn("--inside", c["argv"])
        self.assertEqual(c["display"].wayland, "wayland-6")
        self.assertIn(str(self.bins), c["ro"])
        self.assertEqual(set(c["env"]), {"AGENT_DISPLAY", "PARITY_DISPLAY_NAME"} | set(launch.private_env(self.profile)))
        self.assertEqual(c["env"]["DBUS_SESSION_BUS_ADDRESS"], "disabled:")
        self.assertEqual(self.events, ["verify", "sync"])
        # a second start on the same profile is refused (fresh profiles only), and --reset works after the checks
        with self.assertRaisesRegex(launch.run.LabError, "fresh profile"):
            self.run_once()
        self.events.clear()
        self.assertEqual(self.run_once(reset=True), 0)
        self.assertEqual(self.events, ["verify", "reset", "sync"])

    def test_after_start_is_fixed_and_passed_inside(self):
        import argparse
        self.record()
        self.assertEqual(launch.sandboxed(argparse.Namespace(reset=False, after_start="compositor-host",
                                                             expect_hash="9e" * 32), self.profile, self.bins), 0)
        argv = self.calls[0]["argv"]
        self.assertEqual(argv[argv.index("--after-start") + 1], "compositor-host")
        self.assertEqual(argv[argv.index("--expect-hash") + 1], "9e" * 32)
        for bad in ("../../x.py", "/bin/sh", "compositor-host --x", "other"):
            with self.assertRaises(SystemExit, msg=bad):
                launch.main(["--after-start", bad, "--check"])

    def test_checks_come_before_reset_and_writes(self):
        self.record()
        self.assertEqual(self.run_once(), 0)
        before = sorted(os.listdir(self.profile))
        os.environ["PARITY_DISPLAY_NAME"] = "someone-else"
        self.events.clear()
        with self.assertRaisesRegex(launch.run.LabError, "not yours"):
            self.run_once(reset=True)
        self.assertEqual(self.events, ["verify"], "reset or sync ran before the display check")
        self.assertEqual(sorted(os.listdir(self.profile)), before)
        os.environ["PARITY_DISPLAY_NAME"] = "parity-test"
        os.environ["WAYLAND_DISPLAY"] = "wayland-1"
        with self.assertRaisesRegex(launch.run.LabError, "WAYLAND_DISPLAY"):
            self.run_once(reset=True)
        self.assertTrue(self.profile.exists())
        other = self.isolate.profiles_root() / "02-not-mine"
        with self.assertRaisesRegex(launch.run.LabError, "this lane's own"):
            import argparse
            launch.sandboxed(argparse.Namespace(reset=True), other, self.bins)
        self.assertFalse(other.exists())

    def test_guard_refusal_stops_the_launch(self):
        def command(*_a, **_k):
            raise self.isolate.Unsafe("isolation canary failed: reachable socket /run/x")
        self.isolate.command = command
        launch.subprocess.Popen = lambda *_a, **_k: self.fail("must not start anything")
        with self.assertRaisesRegex(launch.run.LabError, "isolated run refused"):
            self.run_once()

    def test_inside_requires_the_real_sandbox(self):
        import argparse
        os.environ["PARITY_ISOLATED"] = "1"  # a flag proves nothing
        launch.run.run = lambda *_a, **_k: self.fail("run.run reached outside the sandbox")
        with self.assertRaisesRegex(launch.run.LabError, "--inside refused"):
            launch.inside(argparse.Namespace(), self.profile, self.bins)
        self.assertEqual(launch.main(["--inside", "--profile", str(self.profile), "--bin", str(self.bins)]), 1)

    def test_no_desktop_or_unsandboxed_path(self):
        with self.assertRaises(SystemExit):
            launch.main(["--desktop"])
        os.environ.pop("AGENT_DISPLAY")
        launch.run.run = lambda *_a, **_k: self.fail("run.run reached without a display")
        self.assertEqual(launch.main(["--profile", str(self.profile), "--bin", str(self.bins)]), 1)
        self.assertFalse(self.profile.exists())

    def test_run_py_refuses_in_the_experiment(self):
        os.environ["PARITY_ISOLATED"] = "1"
        with self.assertRaisesRegex(launch.run.LabError, "parity experiment checkout"):
            launch.run.require_isolation_in_experiment()


class AfterStart(unittest.TestCase):
    """The post-start check: waits for the engine, runs the one fixed script with the exact
    profile and the unchanged planned env, records its status; never more (mocked: nothing runs)."""
    def setUp(self):
        DEVTMP.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="parity-after-", dir=DEVTMP))

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_waits_then_runs_the_fixed_script_once(self):
        states = iter([False, False, True])
        calls = []

        class Proc:
            def __init__(proc, argv, **kw):
                calls.append((argv, kw))
            def wait(proc):
                return 0
        env_before = dict(os.environ)
        code = launch.run_after_start("compositor-host", self.tmp, "7" * 64, ready=lambda p: next(states), popen=Proc,
                                      sleep=lambda s: None)
        self.assertEqual(code, 0)
        self.assertEqual(len(calls), 1)
        argv, kw = calls[0]
        self.assertEqual(argv, ["/usr/bin/python3", "-I", "-B", str(launch.LAB / "tests/compositor_host.py"),
                                "--profile", str(self.tmp), "--expect-hash", "7" * 64])
        self.assertEqual(kw["env"], env_before)
        self.assertTrue(kw["close_fds"])
        self.assertNotIn("pass_fds", kw)
        self.assertEqual((self.tmp / "after-start-compositor-host.status").read_text(), "0\n")
        self.assertEqual(dict(os.environ), env_before)

    def test_never_ready_runs_nothing(self):
        launch.run_after_start("compositor-host", self.tmp, "7" * 64, ready=lambda p: False, timeout=3,
                               popen=lambda *a, **k: self.fail("started"), sleep=lambda s: None)
        self.assertEqual((self.tmp / "after-start-compositor-host.status").read_text(), "not-ready\n")

    def test_only_known_names(self):
        for bad in ("../tests/compositor_host.py", "/usr/bin/python3", "sh -c x", ""):
            with self.assertRaises(launch.run.LabError):
                launch.after_start_argv(bad, self.tmp, "7" * 64)

    def test_the_pinned_hash_is_required_and_exact(self):
        for bad in (None, "", "7" * 63, "7" * 65, "G" * 64, "7" * 63 + "A", " " + "7" * 64, "7" * 64 + "\n"):
            with self.assertRaisesRegex(launch.run.LabError, "--expect-hash"):
                launch.after_start_argv("compositor-host", self.tmp, bad)
            with self.assertRaises(launch.run.LabError):
                launch.run_after_start("compositor-host", self.tmp, bad, ready=lambda p: self.fail("waited"),
                                       popen=lambda *a, **k: self.fail("started"), sleep=lambda s: None)
        self.assertFalse((self.tmp / "after-start-compositor-host.status").exists())

    def test_launcher_refuses_after_start_without_a_pin_before_any_check(self):
        import io, contextlib
        for extra in ([], ["--expect-hash", "short"]):
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                code = launch.main(["--profile", str(self.tmp / "never"), "--after-start", "compositor-host", *extra])
            self.assertEqual(code, 1)
            self.assertIn("--expect-hash", err.getvalue())
            self.assertFalse((self.tmp / "never").exists())

    def test_refused_inside_starts_no_thread(self):
        import argparse
        import threading
        saved = threading.Thread
        threading.Thread = lambda *a, **k: self.fail("a post-start thread outside the sandbox")
        try:
            with self.assertRaisesRegex(launch.run.LabError, "--inside refused"):
                launch.inside(argparse.Namespace(after_start="compositor-host"), self.tmp, self.tmp)
        finally:
            threading.Thread = saved

    def test_the_script_attaches_without_approving(self):
        import isolation_checks
        isolation_checks.no_self_approval(str(launch.LAB / launch.AFTER_START["compositor-host"]))


DRIVER = r"""
import json, os, sys
from pathlib import Path
lab, profile, bins = sys.argv[1:4]
sys.path.insert(0, lab + "/parity"); sys.path.insert(0, lab)
import launch, run
cap = {}
def supervise(bins_, make_env, profile_, worker):  # an inert supervisor: records the child env, starts nothing
    env = make_env(40001, 40002)
    cap["engine"] = env
    cap["window"] = dict(env, XDG_DATA_HOME=str(profile_ / "desktop"))
    cap["worker"] = worker is not None
    return 0
run.supervise = supervise
run.check_plugin_source = lambda src: src
run.install_plugin = lambda src, p, refresh=False: "current"
calls = []
import isolation_checks
orig = isolation_checks.require
def counted(p=None):
    calls.append(str(p)); return orig(p)
isolation_checks.require = counted
real_guard = run.require_isolation_in_experiment
def guard(p=None):  # run.py loads its own copy of the checks module: count at its guard
    calls.append("run.py:" + str(p)); return real_guard(p)
run.require_isolation_in_experiment = guard
rc = launch.main(["--inside", "--profile", profile, "--bin", bins])
cap.update(rc=rc, require_calls=calls)
Path(profile, "child-env.json").write_text(json.dumps(cap))
"""


@unittest.skipUnless(os.access("/usr/bin/bwrap", os.X_OK), "bubblewrap missing")
class InsideChain(unittest.TestCase):
    """launch.py --inside -> run.run inside a real sandbox, both require() checks real, an inert
    supervisor: the planned environment passes twice and the children's env stays in the profile."""
    def test_inside_then_run_py_then_children(self):
        import isolate
        isolate.lane_scratch().mkdir(mode=0o700, exist_ok=True)
        tmp = Path(tempfile.mkdtemp(prefix="parity-chain-", dir=isolate.lane_scratch()))
        profile = isolate.profiles_root() / f"{isolate.lane()}-chain{''.join(c for c in tmp.name[-8:].lower() if c.isalnum())}"
        try:
            bins = tmp / "bin"
            bins.mkdir()
            for n in ("zeron", "zeron-engine", "zeron-zgx"):
                (bins / n).write_text("#!/bin/sh\nexit 99\n")
                (bins / n).chmod(0o755)
            isolate.claim_profile(profile)
            driver = tmp / "driver.py"  # require() refuses inline code: a harness is a file
            driver.write_text(DRIVER)
            argv = isolate.command(profile, ["/usr/bin/python3", "-I", "-B", str(driver), str(HERE), str(profile),
                                             str(bins)], ro=[str(HERE.parent), str(tmp)],
                                   env_extra=launch.private_env(profile), cwd=HERE.parent)
            r = isolate.run(argv, capture_output=True, text=True, timeout=120)
            self.assertEqual(r.returncode, 0, r.stderr[-2000:])
            cap = json.loads((profile / "child-env.json").read_text())
            self.assertEqual(cap["rc"], 0, r.stderr[-2000:])
            self.assertEqual(cap["require_calls"], [str(profile), f"run.py:{profile}"])  # launch --inside, then run.py
            self.assertFalse(cap["worker"])
            state = str(isolate.state_dir(profile))
            for which in ("engine", "window"):
                env = cap[which]
                self.assertTrue(env["HOME"].startswith(str(profile) + "/"), which)
                self.assertEqual(env["ZERON_DATA_DIR"], str(profile))
                self.assertEqual(env["ZERON_IPC_TOKEN_FILE"], str(profile / "ipc-token"))
                self.assertTrue(env["ZERON_EDGE_URL"].startswith("http://127.0.0.1"), env["ZERON_EDGE_URL"])
                self.assertEqual(env["PATH"].split(":")[:2], [str(bins), state + "/no-agents"])
                self.assertEqual(env["DBUS_SESSION_BUS_ADDRESS"], "disabled:")
                self.assertNotIn("WAYLAND_DISPLAY", env)
                self.assertNotIn("DISPLAY", env)
                for k in env:
                    self.assertFalse(any(w in k for w in ("SECRET", "PASSWORD", "API_KEY", "SSH_AUTH", "AWS_"))
                                     or (k.endswith("TOKEN") and k != "ZERON_IPC_TOKEN_FILE"), k)
                for k in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
                    self.assertTrue(env[k].startswith(str(profile) + "/"), (which, k))
        finally:
            shutil.rmtree(tmp)
            shutil.rmtree(profile, ignore_errors=True)
            shutil.rmtree(isolate.state_dir(profile), ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
