#!/usr/bin/env python3
"""Every runtime entry point of the experiment refuses outside the isolated runner, before any write.
    python3 -B design-lab/tests/parity_entrypoints_test.py
Inert: the "engine" handed to each harness is a script that only touches a marker, and on the host
none may get that far. The checks that do run in a real sandbox start only that marker script, a
python probe and bwrap. No engine, window, network or approval."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

LAB = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(LAB / "parity"))
import isolate  # noqa: E402
import isolation_checks  # noqa: E402

RUNTIME_CLIENT = re.compile(r"ws_connect|import websockets|from websockets")
ENGINE_STARTS = re.compile(r"Popen\(\[str\((a\.)?engine\)\]|Popen\(\[engine|zeron-engine\"\]|\[bins\[\"zeron-engine\"\]")


def tree_files():
    for top in ("tests", "parity", "dom_bridge", "extension", "shaders"):
        for p in sorted((LAB / top).rglob("*")):
            if p.is_file() and p.suffix in (".py", ".sh", ".cjs", ".mjs", ".js") and "node_modules" not in p.parts:
                yield p


class HostRefusals(unittest.TestCase):
    """On the host (no runner), with the flag a careless caller might set, every entry point refuses
    and writes nothing: no profile, run folder, log or marker."""
    def setUp(self):
        isolate.lane_scratch().mkdir(mode=0o700, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="entry-", dir=isolate.lane_scratch()))
        self.marker = self.tmp / "engine-started"
        self.engine = self.tmp / "zeron-engine"
        self.engine.write_text(f"#!/bin/sh\ntouch {self.marker}\nexit 0\n")
        self.engine.chmod(0o755)
        self.plugin = self.tmp / "plugin"
        self.plugin.mkdir()
        self.env = dict(os.environ, PARITY_ISOLATED="1")
        self.watch = [isolate.scratch_root(), isolate.profiles_root(), isolate.lane_scratch(),
                      isolate.REAL_HOME / "Documents/dev/tmp"]

    def tearDown(self):
        shutil.rmtree(self.tmp)

    MINE = re.compile(r"^(p09-e2e-|p18-e2e-|p16-e2e-|ws29-e2e-|01-|\.isolate-01-)")

    def snapshot(self):
        """This test's own folder in full; in the shared roots (other agents write there too) only
        names a harness or the runner of this lane would make."""
        snap = {str(d): sorted(n for n in os.listdir(d) if self.MINE.match(n)) if d.is_dir() else None
                for d in self.watch}
        snap["own"] = sorted(str(p.relative_to(self.tmp)) for p in self.tmp.rglob("*"))
        return snap

    def refuses(self, argv, words=("refused", "not inside")):
        before = self.snapshot()
        r = subprocess.run([sys.executable, "-B", *argv], capture_output=True, text=True, timeout=120, env=self.env,
                           stdin=subprocess.DEVNULL, cwd=self.tmp)
        out = r.stdout + r.stderr
        self.assertNotEqual(r.returncode, 0, out[-1500:])
        self.assertTrue(any(w in out for w in words), out[-1500:])
        self.assertFalse(self.marker.exists(), f"{argv[0]} started the engine")
        after = self.snapshot()
        self.assertEqual(before, after, f"{argv[0]} wrote before refusing")
        return out

    def test_engine_harnesses(self):
        common = ["--plugin", str(self.plugin), "--engine", str(self.engine)]
        self.refuses([str(LAB / "tests/p09_typography_e2e.py"), *common])
        self.refuses([str(LAB / "tests/imgedit_e2e.py"), *common, "--live"])
        self.refuses([str(LAB / "tests/code_runtime_e2e.py"), *common])
        self.refuses([str(LAB / "tests/web_workspace_e2e.py"), *common, "--live", "--bridge", "x", "--playwright", "x",
                      "--chrome", "x", "--shots", str(self.tmp / "shots")])
        self.assertFalse((self.tmp / "shots").exists())
        fake_profile = str(isolate.profiles_root() / "01-nope")
        pin = ["--expect-hash", "8" * 64]  # inert pin: the isolation refusal itself is exercised
        self.refuses([str(LAB / "tests/agent_tools_e2e.py"), *common, *pin, "--profile", fake_profile],
                     words=("refused", "not inside", "isolat"))
        self.refuses([str(LAB / "tests/agent_tools_e2e.py"), *common, *pin, "--inside", "--profile", fake_profile],
                     words=("refused", "not inside", "isolat"))
        for bad in ([], ["--expect-hash", "8" * 63], ["--expect-hash", "X" * 64]):  # no or a malformed pin
            self.refuses([str(LAB / "tests/agent_tools_e2e.py"), *common, *bad], words=("--expect-hash is required",))
            self.refuses([str(LAB / "tests/agent_tools_e2e.py"), *common, *bad, "--inside", "--profile", fake_profile],
                         words=("--expect-hash is required",))
        self.refuses([str(LAB / "tests/p22_runtime_e2e.py"), "--profile", fake_profile, "--data",
                      fake_profile + "/p22-data", "--engine", str(self.engine)], words=("refused", "not inside", "isolat"))

    def test_attach_harnesses(self):
        self.refuses([str(LAB / "tests/p14_runtime_smoke.py"), "--profile", str(self.tmp)])

    def test_launchers(self):
        self.refuses([str(LAB / "parity/launch.py"), "--inside", "--profile", str(isolate.profiles_root() / "01-nope")])
        env = dict(self.env)
        env.pop("AGENT_DISPLAY", None)
        self.env = env
        self.refuses([str(LAB / "parity/launch.py"), "--profile", str(isolate.profiles_root() / "01-nope")],
                     words=("No AGENT_DISPLAY",))
        self.refuses([str(LAB / "parity/launch.py"), "--desktop"], words=("unrecognized arguments",))
        for n in ("zeron", "zeron-zgx"):
            (self.tmp / n).write_text("#!/bin/sh\nexit 0\n")
            (self.tmp / n).chmod(0o755)
        self.refuses([str(LAB / "run.py"), "--profile", str(self.tmp / "p"), "--bin", str(self.tmp)],
                     words=("parity experiment checkout",))
        self.assertFalse((self.tmp / "p").exists())


class RunPyAnywhere(unittest.TestCase):
    """run.py of this branch refuses outside the runner wherever its tree sits, and refuses
    without its checks module (inert: copies of run.py in a scratch folder, fake binaries)."""
    def setUp(self):
        isolate.lane_scratch().mkdir(mode=0o700, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="entry-moved-", dir=isolate.lane_scratch()))
        self.bins = self.tmp / "bin"
        self.bins.mkdir()
        self.marker = self.tmp / "started"
        for n in ("zeron", "zeron-engine", "zeron-zgx"):
            (self.bins / n).write_text(f"#!/bin/sh\ntouch {self.marker}\n")
            (self.bins / n).chmod(0o755)

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def moved(self, with_checks, checks_text=None):
        tree = self.tmp / ("with" if with_checks else "without") / "lab"
        (tree / "parity").mkdir(parents=True)
        shutil.copy(LAB / "run.py", tree / "run.py")
        if with_checks:
            (tree / "parity/isolation_checks.py").write_text(checks_text or (LAB / "parity/isolation_checks.py").read_text())
        return tree

    def run_py(self, tree):
        env = dict(os.environ, PARITY_ISOLATED="1")
        r = subprocess.run([sys.executable, "-B", str(tree / "run.py"), "--profile", str(self.tmp / "profile"),
                            "--bin", str(self.bins)], capture_output=True, text=True, timeout=60, env=env,
                           stdin=subprocess.DEVNULL, cwd=self.tmp)
        self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertFalse(self.marker.exists())
        self.assertFalse((self.tmp / "profile").exists(), "wrote the profile before refusing")
        return r.stdout + r.stderr

    def test_moved_tree_still_requires_the_sandbox(self):
        self.assertIn("not inside the isolated sandbox", self.run_py(self.moved(True)))

    def test_missing_checks_module_refuses(self):
        self.assertIn("is missing", self.run_py(self.moved(False)))

    def test_broken_checks_module_refuses(self):
        self.assertIn("failed to load", self.run_py(self.moved(True, "raise ImportError('broken')\n")))

    def test_checks_module_without_require_refuses(self):
        self.assertIn("failed to load", self.run_py(self.moved(True, "x = 1\n")))


class Static(unittest.TestCase):
    def test_no_self_approval_in_runtime_harnesses(self):
        """A runtime client (anything that talks to an engine over its websocket or starts one) never
        approves the plugin and always goes through isolation_checks; require() also refuses a
        self-approving script at run time. Known offenders are listed by name, so a new one (or one
        coming back in a merge) fails here."""
        runtime = [p for p in tree_files() if p.suffix == ".py" and p.name not in ("isolation_checks.py", "isolate.py")
                   and (RUNTIME_CLIENT.search(p.read_text(errors="replace"))
                        or ENGINE_STARTS.search(p.read_text(errors="replace")))]
        self.assertGreaterEqual(len(runtime), 8, [p.name for p in runtime])
        found = []
        for p in runtime:
            src = p.read_text(errors="replace")
            if p.name not in ("run.py", "launch.py"):
                with self.subTest(p.name):
                    self.assertIn("isolation_checks", src, f"{p.name} talks to an engine without the runner's checks")
                    self.assertTrue("require" in src or "engine_run(" in src, p.name)
            if any(c in src for c in isolation_checks.APPROVAL_CALLS):
                found.append(str(p.relative_to(LAB)))
        # none left: 16's harness and 01's port of 09/18/29 check readiness read-only (parity/plugin_ready.py)
        pending = set()
        self.assertFalse(set(found) - pending, f"new self-approving harness: {sorted(set(found) - pending)}")
        for name in pending & set(found):
            with self.assertRaisesRegex(RuntimeError, "must not approve"):
                isolation_checks.no_self_approval(str(LAB / name))

    def test_every_engine_start_is_guarded(self):
        """Any file that starts an engine goes through engine_run/check_child_env, run.run or isolate."""
        allowed = {"run.py", "isolate.py", "launch.py"}
        for p in tree_files():
            src = p.read_text(errors="replace")
            if p.name in allowed or not ENGINE_STARTS.search(src):
                continue
            with self.subTest(p.name):
                start = ENGINE_STARTS.search(src).start()
                if "isolation_checks.engine_run(" in src:  # the shared entry and child-env check
                    self.assertLess(src.index("isolation_checks.engine_run("), start)
                    self.assertLess(src.rindex("isolation_checks.check_child_env(", 0, start), start)
                else:  # a harness with its own guard: it loads isolation_checks and calls require() first
                    self.assertIn("isolation_checks", src[:start])
                    self.assertIn(".require(", src[:start])


DRIVER = r"""
import json, os, sys
sys.path.insert(0, sys.argv[1])
import isolation_checks as c
claimed, run = c.engine_run("probe-")
home = os.path.join(run, "home")
good = dict(PATH=os.environ["PATH"], HOME=home, ZERON_DATA_DIR=run, ZERON_IPC_TOKEN_FILE=os.path.join(run, "ipc-token"),
            ZERON_EDGE_URL="http://127.0.0.1:1", DBUS_SESSION_BUS_ADDRESS="disabled:")
bad = {
  "real home": dict(good, HOME=sys.argv[2]),
  "token outside run": dict(good, ZERON_IPC_TOKEN_FILE=os.path.join(claimed, "elsewhere", "ipc-token")),
  "data dir outside run": dict(good, ZERON_DATA_DIR=claimed),
  "outside host": dict(good, ZERON_EDGE_URL="https://example.com"),
  "usr/bin first": dict(good, PATH="/usr/bin:" + os.environ["PATH"]),
  "no stubs": dict(good, PATH="/usr/bin:/bin"),
  "session bus": dict(good, DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/1000/bus"),
  "preload": dict(good, LD_PRELOAD=os.path.join(run, "x.so")),
  "secret": dict(good, ZERON_EDGE_TOKEN="t"),
  "path outside": dict(good, ZGX_FONT_DIR=sys.argv[2] + "/.fonts"),
}
out = {}
try:
    c.check_child_env(good, run); out["good"] = "ok"
except RuntimeError as e:
    out["good"] = str(e)
for name, env in bad.items():
    try:
        c.check_child_env(env, run); out[name] = "ok"
    except RuntimeError as e:
        out[name] = "refused"
try:
    c.check_child_env(good, claimed + "/../x"); out["run outside"] = "ok"
except RuntimeError:
    out["run outside"] = "refused"
print(json.dumps(out))
"""


@unittest.skipUnless(os.access(isolate.BWRAP, os.X_OK), "bubblewrap missing")
class ChildEnv(unittest.TestCase):
    def test_child_env_checks_inside_a_real_sandbox(self):
        isolate.lane_scratch().mkdir(mode=0o700, exist_ok=True)
        tmp = Path(tempfile.mkdtemp(prefix="entry-env-", dir=isolate.lane_scratch()))
        profile = isolate.profiles_root() / f"{isolate.lane()}-env{''.join(c for c in tmp.name[-8:].lower() if c.isalnum())}"
        try:
            isolate.claim_profile(profile)
            parity = str(LAB / "parity")
            # the driver is written into the run's scratch, not the profile: nothing it reads is writable inside
            driver = tmp / "driver.py"
            driver.write_text(DRIVER)
            r = isolate.run(isolate.command(profile, ["/usr/bin/python3", "-I", "-B", str(driver), parity,
                                                      str(isolate.REAL_HOME)], ro=[parity, str(tmp)]),
                            capture_output=True, text=True, timeout=120)
            self.assertEqual(r.returncode, 0, r.stderr[-1500:])
            out = json.loads(r.stdout.strip().splitlines()[-1])
            self.assertEqual(out.pop("good"), "ok")
            self.assertEqual(set(out.values()), {"refused"}, out)
        finally:
            shutil.rmtree(tmp)
            shutil.rmtree(profile, ignore_errors=True)
            shutil.rmtree(isolate.state_dir(profile), ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
