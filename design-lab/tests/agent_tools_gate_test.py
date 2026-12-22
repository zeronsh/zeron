#!/usr/bin/env python3
"""The e2e never approves its own plugin: python3 -B design-lab/tests/agent_tools_gate_test.py
Inert fake RPC only: no engine, no socket, no launch."""
import asyncio
import inspect
from pathlib import Path
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import agent_tools_e2e as E  # noqa: E402

# built from parts so this file itself carries no approval call name
APPROVAL = tuple(v + "Plugin" for v in ("Review", "Sign", "Decide", "Allow", "Grant", "Trust"))
PIN = "3a" * 32  # an inert pinned hash: no real build is read


class FakeRpc:
    def __init__(self, plugins):
        self.plugins, self.calls = plugins, []

    async def call(self, method, params, timeout=180):
        self.calls.append(method)
        if method == "ListPlugins":
            return {"plugins": self.plugins}
        raise AssertionError(f"unexpected call {method}")


class Gate(unittest.TestCase):
    def gate(self, plugins, want=PIN):
        rpc = FakeRpc(plugins)
        try:
            asyncio.run(E.require_on(rpc, want))
            return rpc, None
        except SystemExit as e:
            return rpc, str(e)

    def test_absent_off_changed_stop_before_actions(self):
        for plugins in ([], [{"id": "other", "status": "on"}], [{"id": E.PLUGIN, "status": "off"}],
                        [{"id": E.PLUGIN, "status": "changed"}], [{"id": E.PLUGIN, "status": "pending"}],
                        [{"id": E.PLUGIN}]):
            rpc, stopped = self.gate(plugins)
            self.assertIsNotNone(stopped, plugins)
            self.assertIn("stopping before any action", stopped)
            self.assertEqual(rpc.calls, ["ListPlugins"], "only the listing is read")

    def test_already_on_continues_without_approval_calls(self):
        rpc, stopped = self.gate([{"id": E.PLUGIN, "status": "on", "hash": PIN}])
        self.assertIsNone(stopped)
        self.assertEqual(rpc.calls, ["ListPlugins"])

    def test_missing_or_unexpected_hash_stops_before_actions(self):
        on = {"id": E.PLUGIN, "status": "on"}
        for row in (dict(on), dict(on, hash=None), dict(on, hash=""), dict(on, hash=7), dict(on, hash="4" * 64),
                    dict(on, hash=PIN.upper()), dict(on, hash=PIN + "0"), dict(on, hash=PIN[:-1])):
            rpc, stopped = self.gate([row])
            self.assertIsNotNone(stopped, row)
            self.assertIn("stopping before any action", stopped)
            self.assertEqual(rpc.calls, ["ListPlugins"])
        rpc, stopped = self.gate([dict(on, hash=PIN), dict(on, hash=PIN)])
        self.assertIn("2 design-lab entries", stopped)

    def test_no_pin_or_a_malformed_pin_stops_before_the_listing(self):
        for want in (None, "", "h", "3" * 63, "3" * 65, "G" * 64, PIN.upper(), " " + PIN, PIN + "\n", 64):
            rpc, stopped = self.gate([{"id": E.PLUGIN, "status": "on", "hash": PIN}], want)
            self.assertIsNotNone(stopped, want)
            self.assertIn("--expect-hash is required", stopped)
            self.assertEqual(rpc.calls, [], "nothing read without a valid pin")

    def test_pin_checked_at_the_start_and_again_after_the_scenario(self):
        body = inspect.getsource(E.main_async)
        first, scen = body.index("require_on(rpc, want_hash)"), body.index("scenario(rpc)")
        self.assertLess(first, scen)
        self.assertGreater(body.rindex("require_on(rpc, want_hash)"), scen)
        main = inspect.getsource(E.main)
        self.assertLess(main.index("pinned_hash(a.expect_hash)"), main.index("if a.inside"))
        self.assertLess(main.index("pinned_hash(a.expect_hash)"), main.index("claim_profile"))
        self.assertIn('"--expect-hash", a.expect_hash', main)

    def test_no_approval_calls_anywhere_and_gate_runs_first(self):
        source = Path(E.__file__).read_text()
        for name in APPROVAL:
            self.assertNotIn(name, source)
        body = inspect.getsource(E.main_async)
        self.assertLess(body.index("require_on(rpc, want_hash)"), body.index("scenario(rpc)"))
        sys.path.insert(0, str(HERE.parent / "parity"))
        import isolation_checks
        isolation_checks.no_self_approval(E.__file__)  # 01's shared entry accepts this harness


class InsideEntry(unittest.TestCase):
    """--inside trusts no environment value: on the host, even with PARITY_ISOLATED=1, it
    refuses before any write and never reaches the (marker) engine. Inert: no sandbox, no engine."""
    def run_inside(self, profile, env_extra=None):
        import os, subprocess, tempfile
        tmp = Path(tempfile.mkdtemp(prefix="p25-gate-", dir=HERE.parents[2] / "scratch-25"
                                    if (HERE.parents[2] / "scratch-25").is_dir() else None))
        try:
            marker = tmp / "engine-ran"
            engine = tmp / "engine"
            engine.write_text(f"#!/bin/sh\ntouch {marker}\n")
            engine.chmod(0o755)
            before = sorted(p.name for p in tmp.iterdir())
            env = {"PATH": "/usr/bin:/bin", "HOME": str(tmp), "PARITY_ISOLATED": "1", **(env_extra or {})}
            r = subprocess.run([sys.executable, "-B", E.__file__, "--inside", "--profile", profile, "--plugin", str(tmp),
                                "--engine", str(engine), "--expect-hash", PIN], capture_output=True, text=True, env=env, timeout=60)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("refused", r.stdout + r.stderr)
            self.assertFalse(marker.exists(), "the engine started")
            self.assertEqual(sorted(p.name for p in tmp.iterdir()), before, "the refused entry wrote something")
            return r
        finally:
            import shutil
            shutil.rmtree(tmp)

    def test_host_with_isolated_flag_is_refused(self):
        self.run_inside(str(HERE.parents[2] / "profiles" / "25-e2e-fake0000"))

    def test_relative_or_unnormalized_profile_is_refused(self):
        for p in ("profiles/25-e2e-x", str(HERE.parents[2] / "profiles") + "/./25-e2e-x"):
            r = self.run_inside(p)
            self.assertIn("exact absolute profile", r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main()
