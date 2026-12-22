#!/usr/bin/env python3
"""Inert checks of parity/plugin_ready.py and the three engine harnesses that use it
(p09_typography_e2e, imgedit_e2e, web_workspace_e2e). No engine, window, network or profile:
fake listings, a fake websocket and a Popen that refuses to run.

    python3 -B design-lab/tests/plugin_ready_test.py
"""
import asyncio
import copy
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
sys.path.insert(0, str(LAB / "parity"))
sys.path.insert(0, str(HERE))
import isolation_checks  # noqa: E402
import plugin_ready as R  # noqa: E402

HASH = "ab" * 32
OTHER = "cd" * 32
PERMS = ["pages.add", "panel.tabs", "service"]
HARNESSES = ["p09_typography_e2e.py", "imgedit_e2e.py", "web_workspace_e2e.py"]

# A real (temporary) claimed profile: the installed directory is checked on disk.
import atexit  # noqa: E402
import shutil  # noqa: E402
FIX = Path(tempfile.mkdtemp(prefix="plugin-ready-fix-", dir=os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp")))
atexit.register(shutil.rmtree, FIX, True)
PROFILE = str(FIX / "profile")
DATA = PROFILE + "/data"
RUNDATA = PROFILE + "/run/data"
for d in (DATA + "/plugins/design-lab", DATA + "/plugins/notes", RUNDATA + "/plugins/design-lab",
          PROFILE + "/linked/plugins", PROFILE + "/other/plugins/design-lab"):
    os.makedirs(d)
ALIAS = DATA + "/plugins/design-lab-alias"
os.symlink(DATA + "/plugins/design-lab", ALIAS)  # a link to the real directory
os.symlink(DATA + "/plugins/design-lab", PROFILE + "/linked/plugins/design-lab")  # a data folder whose plugin is a link
LINKED = PROFILE + "/linked"


def row(data, **kw):
    r = {"id": "design-lab", "name": "Design Lab", "hash": HASH, "status": "on", "permissions": list(PERMS),
         "allowed": list(PERMS), "ask": [], "dir": str(Path(data) / "plugins/design-lab"), "author": "unknown"}
    r.update(kw)
    return r


def pending(data, **kw):
    base = dict(status="pending", allowed=[], ask=sorted(PERMS))
    base.update(kw)
    return row(data, **base)


def listing(*rows):
    return {"plugins": list(rows)}


class Approved(unittest.TestCase):
    data = DATA

    def bad(self, lst, reviewed=HASH, perms=PERMS):
        return R.approved_problems(lst, reviewed, self.data, perms)

    def test_ready(self):
        self.assertEqual(self.bad(listing(row(self.data))), [])
        other = {"id": "notes", "hash": OTHER, "status": "on", "dir": DATA + "/plugins/notes"}
        self.assertEqual(self.bad(listing(other, row(self.data))), [], "another plugin beside it is fine")

    def test_every_unexpected_status(self):
        for st in ("off", "pending", "tampered", "broken", "On", "ON", " on", "on ", "", None, 1, True, ["on"], {"on": 1}):
            self.assertTrue(self.bad(listing(row(self.data, status=st))), f"status {st!r} accepted")
        self.assertTrue(self.bad(listing({k: v for k, v in row(self.data).items() if k != "status"})), "no status accepted")

    def test_hash_pinned_exactly(self):
        for h in (OTHER, HASH.upper(), HASH[:-1], HASH + "0", "", None, 5):
            self.assertTrue(self.bad(listing(row(self.data, hash=h))), f"listed hash {h!r} accepted")
        for reviewed in (OTHER, "", None, HASH[:40], HASH.upper()):
            self.assertTrue(self.bad(listing(row(self.data)), reviewed=reviewed), f"reviewed {reviewed!r} accepted")

    def test_inherited_or_unexpected_permissions(self):
        cases = {
            "wider grant": dict(allowed=PERMS + ["files.write"]),
            "narrower grant": dict(allowed=PERMS[:2]),
            "no grant": dict(allowed=[]),
            "grant missing": dict(allowed=None),
            "grant not a list": dict(allowed="pages.add"),
            "duplicate grant": dict(allowed=PERMS + [PERMS[0]]),
            "declares more": dict(permissions=PERMS + ["web"], allowed=PERMS + ["web"]),
            "declares less": dict(permissions=PERMS[:1], allowed=PERMS[:1]),
            "still asks": dict(ask=["web"]),
            "ask not a list": dict(ask=None),
            "error": dict(error="boom"),
            "empty error string": dict(error=""),
            "folder outside": dict(dir="/elsewhere/plugins/design-lab"),
            "folder is data/plugins": dict(dir=DATA + "/plugins"),
        }
        for name, kw in cases.items():
            self.assertTrue(self.bad(listing(row(self.data, **kw))), f"{name} accepted")
        self.assertTrue(self.bad(listing(row(self.data)), perms=[]), "nothing pinned accepted")

    def test_extra_or_ambiguous_entries(self):
        r = row(self.data)
        cases = {
            "two rows": listing(r, copy.deepcopy(r)),
            "look-alike id": listing(r, dict(r, id="Design-Lab", dir=DATA + "/plugins/Design-Lab")),
            "spaced id": listing(r, dict(r, id="design-lab ", dir=DATA + "/plugins/dl2")),
            "other id on its folder": listing(r, dict(r, id="dl-copy")),
            "not listed": listing(dict(r, id="notes")),
            "entry not an object": listing(r, "design-lab"),
            "no plugins": {"items": [r]},
            "plugins not a list": {"plugins": {"design-lab": r}},
            "not an object": [r],
            "none": None,
        }
        for name, lst in cases.items():
            self.assertTrue(self.bad(lst), f"{name} accepted")


class Launcher(unittest.TestCase):
    data = RUNDATA

    def bad(self, lst, perms=PERMS):
        return R.launcher_problems(lst, self.data, perms)

    def test_pending_as_expected(self):
        self.assertEqual(self.bad(listing(pending(self.data))), [])

    def test_every_unexpected_status(self):
        for st in ("on", "off", "tampered", "broken", "Pending", "", None):
            self.assertTrue(self.bad(listing(pending(self.data, status=st))), f"status {st!r} accepted")

    def test_inherited_grants_and_asks(self):
        cases = {
            "inherited grant": dict(allowed=["service"]),
            "inherited all": dict(allowed=sorted(PERMS)),
            "allowed missing": dict(allowed=None),
            "asks less": dict(ask=["pages.add"]),
            "asks more": dict(ask=sorted(PERMS + ["web"])),
            "asks unsorted": dict(ask=list(reversed(sorted(PERMS)))),
            "asks nothing": dict(ask=[]),
            "declares more": dict(permissions=PERMS + ["web"]),
            "short hash": dict(hash="ab"),
            "error": dict(error="x"),
            "folder outside": dict(dir=PROFILE + "/other/plugins/design-lab"),
        }
        for name, kw in cases.items():
            self.assertTrue(self.bad(listing(pending(self.data, **kw))), f"{name} accepted")
        r = pending(self.data)
        self.assertTrue(self.bad(listing(r, copy.deepcopy(r))), "two rows accepted")


class FakeRpc:
    def __init__(self, replies):
        self.replies, self.sent = replies, []

    async def call(self, method, params, timeout=1):
        self.sent.append(method)
        return copy.deepcopy(self.replies.get(method, {"ok": True, "value": {}}))

    async def service(self, method, args):
        return await self.call("CallPluginService", {"method": method, "args": args})


def run(coro):
    return asyncio.run(coro)


class GateRules(unittest.TestCase):
    data = DATA

    def test_nothing_but_list_before_ready(self):
        g = R.Gate("approved", self.data, PERMS, reviewed=HASH, claimed=PROFILE)
        rpc = g.guard(FakeRpc({"ListPlugins": listing(row(self.data, status="off"))}))
        for m in ("CallPluginService", "CallPluginTool", "Anything"):
            with self.assertRaises(R.Refused):
                run(rpc.call(m, {}))
        with self.assertRaises(R.Refused):
            run(g.admit(rpc))
        with self.assertRaises(R.Refused):
            run(rpc.service("state", {}))
        self.assertEqual(rpc.sent, ["ListPlugins"])

    def test_management_never_even_when_ready(self):
        g = R.Gate("approved", self.data, PERMS, reviewed=HASH, claimed=PROFILE)
        rpc = g.guard(FakeRpc({"ListPlugins": listing(row(self.data))}))
        run(g.admit(rpc))
        run(rpc.call("CallPluginService", {"plugin": "design-lab"}))
        run(rpc.call("CallPluginTool", {"plugin": "design-lab"}))
        names = ["Review", "Sign", "Decide"]
        for m in [n + "Plugin" for n in names] + ["InstallPlugin", "UninstallPlugin", "AllowPlugin", "SetPluginStatus",
                                                  "UpdatePlugin", "ReloadPlugins", "PluginGrant", "GrantPluginPermission"]:
            with self.assertRaises(R.Refused):
                run(rpc.call(m, {}))
        self.assertEqual(rpc.sent, ["ListPlugins", "CallPluginService", "CallPluginTool"])

    def test_launcher_never_opens(self):
        data = RUNDATA
        g = R.Gate("launcher", data, PERMS, claimed=PROFILE)
        rpc = g.guard(FakeRpc({"ListPlugins": listing(pending(data))}))
        run(g.admit(rpc))
        for m in ("CallPluginService", "CallPluginTool"):
            with self.assertRaises(R.Refused):
                run(rpc.call(m, {}))
        self.assertEqual(rpc.sent, ["ListPlugins"])
        self.assertEqual(run(g.recheck(rpc)), [])

    def test_routes_never_mix(self):
        class A:
            launcher_only, data, reviewed_hash = False, None, ""
        a = A()
        with self.assertRaises(R.Refused):
            R.route_of(a)
        a.launcher_only, a.data = True, "/d"
        with self.assertRaises(R.Refused):
            R.route_of(a)
        a.data, a.reviewed_hash = None, HASH
        with self.assertRaises(R.Refused):
            R.route_of(a)
        a.launcher_only, a.data, a.reviewed_hash = False, "/d", "x" * 64
        with self.assertRaises(R.Refused):
            R.route_of(a)
        a.reviewed_hash = HASH
        self.assertEqual(R.route_of(a), "approved")
        a.launcher_only, a.data, a.reviewed_hash = True, None, ""
        self.assertEqual(R.route_of(a), "launcher")

    def test_go_signal(self):
        for env in ({}, {R.GO: "0"}, {R.GO: "yes"}, {R.GO: "1 "}):
            with self.assertRaises(R.Refused):
                R.require_go(env)
        R.require_go({R.GO: "1"})


class Tightened(unittest.TestCase):
    """Only the required methods, aimed exactly at design-lab, from the exact installed directory."""

    def ready_gate(self):
        g = R.Gate("approved", DATA, PERMS, reviewed=HASH, claimed=PROFILE)
        rpc = g.guard(FakeRpc({"ListPlugins": listing(row(DATA))}))
        run(g.admit(rpc))
        return g, rpc

    def test_wrong_target_refused_after_readiness(self):
        g, rpc = self.ready_gate()
        for target in ("Design-Lab", "design-lab ", " design-lab", "notes", "", None, 1, ["design-lab"]):
            for m in R.USE:
                with self.assertRaises(R.Refused, msg=f"{m} -> {target!r}"):
                    run(rpc.call(m, {"plugin": target, "method": "state", "args": {}}))
        for m in R.USE:
            with self.assertRaises(R.Refused):
                run(rpc.call(m, {"method": "state"}))  # no target
            with self.assertRaises(R.Refused):
                run(rpc.call(m, None))
        run(rpc.call("CallPluginService", {"plugin": "design-lab", "method": "state", "args": {}}))
        self.assertEqual(rpc.sent, ["ListPlugins", "CallPluginService"])

    def test_unrelated_methods_refused_before_and_after(self):
        unrelated = ["GetChats", "SendMessage", "CreateChat", "CallTool", "RunCommand", "Shutdown", "ReadFile",
                     "SetSetting", "ListPluginsAll", "CallPluginServices", "callPluginService", "listPlugins", ""]
        g = R.Gate("approved", DATA, PERMS, reviewed=HASH, claimed=PROFILE)
        rpc = g.guard(FakeRpc({"ListPlugins": listing(row(DATA))}))
        for m in unrelated:
            with self.assertRaises(R.Refused, msg=f"before: {m}"):
                run(rpc.call(m, {"plugin": "design-lab"}))
        run(g.admit(rpc))
        for m in unrelated:
            with self.assertRaises(R.Refused, msg=f"after: {m}"):
                run(rpc.call(m, {"plugin": "design-lab"}))
        with self.assertRaises(R.Refused):
            run(rpc.call("ListPlugins", {"all": True}))  # ListPlugins only as the harness sends it
        self.assertEqual(rpc.sent, ["ListPlugins"])

    def test_wrong_or_linked_directory(self):
        cases = {
            "sibling plugin folder": DATA + "/plugins/notes",
            "link alias of the real folder": ALIAS,
            "the plugins folder": DATA + "/plugins",
            "a folder beneath it": DATA + "/plugins/design-lab/engine",
            "relative": "plugins/design-lab",
            "dotted spelling of the real folder": DATA + "/plugins/notes/../design-lab",
            "trailing slash": DATA + "/plugins/design-lab/",
            "doubled slash": DATA + "/plugins//design-lab",
            "outside the profile": PROFILE + "/other/plugins/design-lab",
            "missing": None,
            "not a string": ["x"],
        }
        for name, d in cases.items():
            self.assertTrue(R.approved_problems(listing(row(DATA, dir=d)), HASH, DATA, PERMS), f"approved: {name} accepted")
            self.assertTrue(R.launcher_problems(listing(pending(RUNDATA, dir=d)), RUNDATA, PERMS), f"launcher: {name} accepted")
        # the data folder's design-lab is itself a link: refused in the listing and by the gate
        self.assertTrue(R.approved_problems(listing(row(LINKED)), HASH, LINKED, PERMS))
        with self.assertRaises(R.Refused):
            R.Gate("approved", LINKED, PERMS, reviewed=HASH, claimed=PROFILE)
        # a data folder outside the claimed profile, or none claimed
        with self.assertRaises(R.Refused):
            R.Gate("approved", DATA, PERMS, reviewed=HASH, claimed=PROFILE + "/run")
        with self.assertRaises(R.Refused):
            R.Gate("approved", DATA, PERMS, reviewed=HASH, claimed=None)
        with self.assertRaises(R.Refused):
            R.Gate("launcher", PROFILE + "/nowhere", PERMS, claimed=PROFILE)

    def test_alias_row_after_readiness_closes_the_gate(self):
        g = R.Gate("approved", DATA, PERMS, reviewed=HASH, claimed=PROFILE)
        fake = FakeRpc({"ListPlugins": listing(row(DATA))})
        rpc = g.guard(fake)
        run(g.admit(rpc))
        run(rpc.call("CallPluginTool", {"plugin": "design-lab", "tool": "design_state", "args": {}}))
        for extra in (dict(id="design-lab-copy", dir=ALIAS), dict(id="DESIGN-LAB", dir=DATA + "/plugins/x"),
                      dict(id="design-lab")):
            g.ready = True
            fake.replies["ListPlugins"] = listing(row(DATA), row(DATA, **extra))
            self.assertTrue(run(g.recheck(rpc)), f"{extra} accepted at the end")
            with self.assertRaises(R.Refused):
                run(rpc.call("CallPluginTool", {"plugin": "design-lab", "tool": "design_state", "args": {}}))


# ── the three harnesses, driven through a fake websocket ──

def load(name):
    spec = importlib.util.spec_from_file_location(name[:-3] + "_under_test", HERE / name)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


class FakeWs:
    def __init__(self, server):
        self.server, self.q = server, asyncio.Queue()

    async def send(self, text):
        frame = json.loads(text)
        self.server.sent.append(frame["method"])
        if frame["method"] == "ListPlugins":
            reply = {"id": frame["id"], "ok": copy.deepcopy(self.server.listing)}
        else:
            reply = {"id": frame["id"], "ok": {"ok": True, "value": {}}}
        await self.q.put(json.dumps(reply))

    async def recv(self):
        return await self.q.get()

    def __aiter__(self):
        return self

    async def __anext__(self):
        return await self.q.get()


class FakeServer:
    def __init__(self, listing_):
        self.listing, self.sent = listing_, []

    def connect(self, *a, **kw):
        server = self

        class Ctx:
            async def __aenter__(self):
                return FakeWs(server)

            async def __aexit__(self, *e):
                return False
        return Ctx()


class Harnesses(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mods = {}
        for n in HARNESSES:
            try:
                cls.mods[n] = load(n)
            except ImportError as e:  # a missing optional dependency (PIL, websockets)
                cls.mods[n] = e

    def mod(self, n):
        m = self.mods[n]
        if isinstance(m, Exception):
            self.skipTest(f"{n}: {m}")
        return m

    def test_static(self):
        for n in HARNESSES:
            src = (HERE / n).read_text()
            isolation_checks.no_self_approval(str(HERE / n))  # the runner's own guard passes
            self.assertIn("import plugin_ready", src, n)
            self.assertIn("gate.guard(", src, n)
            self.assertIn("await gate.admit(", src, n)
            body = src[src.index("async def main_async"):src.index("\ndef main(")]
            first_use = min(i for i in (body.find("rpc.call("), body.find("rpc.service("), body.find("scenario(")) if i >= 0)
            self.assertLess(body.index("await gate.admit("), first_use, f"{n}: a call before readiness")
            self.assertNotRegex(src, r"Plugin\"\s*,\s*\{\s*\"id\"", f"{n}: a plugin-management call")

    def drive(self, n, route, lst, data):
        m = self.mod(n)
        server = FakeServer(lst)
        seen = []

        async def fake_scenario(rpc, *rest):
            seen.append("scenario")
            await rpc.call("CallPluginService", {"plugin": "design-lab", "method": "state", "args": {}})
        gate = R.Gate(route, data, PERMS, reviewed=HASH if route == "approved" else None, claimed=PROFILE)
        with mock.patch.object(m, "ws_connect", server.connect), mock.patch.object(m, "scenario", fake_scenario):
            m.RESULTS.clear()
            if n == "p09_typography_e2e.py":
                coro = m.main_async(1, "t", Path(data) / "plugins/design-lab", gate)
            elif n == "imgedit_e2e.py":
                coro = m.main_async(1, "t", False, gate)
            else:
                coro = m.main_async(1, "t", None, Path(data), gate)
            err = None
            try:
                asyncio.run(coro)
            except R.Refused as e:
                err = e
        return server.sent, seen, err, list(m.RESULTS)

    def test_unexpected_statuses_refused_before_any_call(self):
        data = DATA
        for n in HARNESSES:
            self.mod(n)
            for st in ("off", "pending", "tampered", "broken", "", None, "ON"):
                sent, seen, err, _ = self.drive(n, "approved", listing(row(data, status=st)), data)
                self.assertIsNotNone(err, f"{n}: approved status {st!r} accepted")
                self.assertEqual(sent, ["ListPlugins"], f"{n}: calls after a refused listing")
                self.assertEqual(seen, [])
            for kw in (dict(hash=OTHER), dict(allowed=PERMS + ["web"]), dict(ask=["web"]), dict(error="x")):
                sent, seen, err, _ = self.drive(n, "approved", listing(row(data, **kw)), data)
                self.assertIsNotNone(err, f"{n}: {kw} accepted")
                self.assertEqual(sent, ["ListPlugins"])
            r = row(data)
            sent, _, err, _ = self.drive(n, "approved", listing(r, copy.deepcopy(r)), data)
            self.assertIsNotNone(err, f"{n}: two rows accepted")
            self.assertEqual(sent, ["ListPlugins"])

    def test_approved_runs_and_rechecks(self):
        data = DATA
        for n in HARNESSES:
            self.mod(n)
            sent, seen, err, results = self.drive(n, "approved", listing(row(data)), data)
            self.assertIsNone(err, n)
            self.assertEqual(seen, ["scenario"], n)
            self.assertEqual(sent, ["ListPlugins", "CallPluginService", "ListPlugins"], n)
            self.assertTrue(all(ok for _, ok in results), (n, results))

    def test_launcher_stops_at_the_listing(self):
        data = RUNDATA
        for n in HARNESSES:
            self.mod(n)
            sent, seen, err, results = self.drive(n, "launcher", listing(pending(data)), data)
            self.assertIsNone(err, n)
            self.assertEqual((sent, seen), (["ListPlugins"], []), n)
            self.assertTrue(results and all(ok for _, ok in results), (n, results))
            for kw in (dict(status="on", allowed=PERMS, ask=[]), dict(status="off"), dict(allowed=["service"]), dict(ask=[])):
                sent, seen, err, _ = self.drive(n, "launcher", listing(pending(data, **kw)), data)
                self.assertIsNotNone(err, f"{n}: launcher {kw} accepted")
                self.assertEqual((sent, seen), (["ListPlugins"], []), n)


class Inert(Exception):
    pass


class Entry(unittest.TestCase):
    """main(): refusals before any engine start, with the isolated runner faked and Popen inert."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="plugin-ready-", dir=os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp")))
        self.claimed = self.tmp / "profile"
        self.claimed.mkdir()
        self.plugin = self.tmp / "assembled/design-lab"
        self.plugin.mkdir(parents=True)
        (self.plugin / "zeron-plugin.json").write_text(json.dumps({"id": "design-lab", "permissions": PERMS}))
        self.started = []

    def tearDown(self):
        subprocess.run(["rm", "-rf", "--", str(self.tmp)], check=False)

    def fakes(self):
        claimed = self.claimed
        started = self.started
        runs = []

        def engine_run(prefix, profile=None):
            r = Path(tempfile.mkdtemp(prefix=prefix, dir=claimed))
            runs.append(r)
            return str(claimed), str(r)

        def require_inside(path, profile=None):
            if not os.path.realpath(str(path)).startswith(str(claimed) + "/"):
                raise RuntimeError(f"{path} is outside the claimed profile")
            return str(claimed)

        real = subprocess.Popen

        def popen(argv, *a, **kw):
            if isinstance(argv, list) and argv[:1] == ["cp"]:
                return real(argv, *a, **kw)  # the launcher route's copy into its own run folder
            started.append((argv,) + a)
            raise Inert("inert test: no engine may start")
        return engine_run, require_inside, popen, runs

    def main(self, n, extra, env):
        m = Harnesses.mods.get(n) if hasattr(Harnesses, "mods") else None
        m = m if m and not isinstance(m, Exception) else None
        if m is None:
            try:
                m = load(n)
            except ImportError as e:
                self.skipTest(f"{n}: {e}")
        engine_run, require_inside, popen, runs = self.fakes()
        base = ["--plugin", str(self.plugin), "--engine", "/nonexistent/engine-binary"]
        if n == "imgedit_e2e.py":
            base.append("--live")
        if n == "web_workspace_e2e.py":
            base += ["--live", "--bridge", "/b", "--playwright", "/p", "--chrome", "/c", "--shots", str(self.claimed / "shots")]
        out = []
        with mock.patch.object(isolation_checks, "engine_run", engine_run), \
                mock.patch.object(isolation_checks, "require_inside", require_inside), \
                mock.patch.object(isolation_checks, "check_child_env", lambda env, run, profile=None: str(self.claimed)), \
                mock.patch.object(m.subprocess, "Popen", popen), \
                mock.patch.dict(os.environ, env, clear=False), \
                mock.patch("builtins.print", lambda *a, **k: out.append(" ".join(map(str, a)))):
            if R.GO not in env:
                os.environ.pop(R.GO, None)
            try:
                m.main(base + extra)
                code = "returned"
            except SystemExit as e:
                code = e.code
            except Inert:
                code = "engine start attempted"
        return code, " ".join(out), runs

    def test_refusals_before_any_start(self):
        go = {R.GO: "1"}
        data = self.claimed / "engine"
        (data / "plugins/design-lab").mkdir(parents=True)
        (data / "plugins/design-lab/zeron-plugin.json").write_text(json.dumps({"permissions": PERMS}))
        outside = self.tmp / "outside"
        (outside / "plugins/design-lab").mkdir(parents=True)
        cases = [
            ("no go signal", ["--launcher-only"], {}),
            ("no route", [], go),
            ("mixed routes", ["--launcher-only", "--data", str(data), "--reviewed-hash", HASH], go),
            ("data without hash", ["--data", str(data)], go),
            ("short hash", ["--data", str(data), "--reviewed-hash", "ab" * 20], go),
            ("data outside the profile", ["--data", str(outside), "--reviewed-hash", HASH], go),
            ("no plugin in data", ["--data", str(self.claimed), "--reviewed-hash", HASH], go),
        ]
        for n in HARNESSES:
            for name, extra, env in cases:
                self.started.clear()
                code, out, runs = self.main(n, extra, env)
                self.assertEqual(code, 2, f"{n} {name}: exit {code} ({out})")
                self.assertIn("refused", out, f"{n} {name}")
                self.assertEqual(self.started, [], f"{n} {name}: an engine start was attempted")
                self.assertFalse(any(r.exists() for r in runs), f"{n} {name}: its run folder stayed")
                self.assertFalse(list(data.glob("ipc-token")), f"{n} {name}: wrote into the approved folder")
            self.assertEqual(sorted(p.name for p in (data / "plugins").iterdir()), ["design-lab"], f"{n}: approved folder changed")

    def test_launcher_route_copies_only_into_its_run(self):
        for n in HARNESSES:
            self.started.clear()
            code, out, runs = self.main(n, ["--launcher-only"], {R.GO: "1"})
            # the inert Popen stops it right at the start: proof the gates before it passed
            self.assertEqual(len(self.started), 1, f"{n}: {out}")
            self.assertEqual(self.started[0][0], ["/nonexistent/engine-binary"], n)
            self.assertFalse(any(r.exists() for r in runs), f"{n}: run folder removed")
            self.assertEqual(code, "engine start attempted", n)


if __name__ == "__main__":
    unittest.main(verbosity=1)
