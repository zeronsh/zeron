#!/usr/bin/env python3
"""Preview mode of the parity launcher uses only verified, dedicated copies:
python3 -I -B design-lab/tests/parity_preview_test.py

Inert: no engine, window, dialog, display or bwrap runs (the sandbox command and the process
start are recorded, not run). Positive checks read lane 01's draft1 preview package in place
and copy it (reflinks) into a scratch folder. Negative checks use small synthetic packages.
PREVIEW_DRAFT names another draft1 folder; without one those checks are skipped.
"""
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "parity"))
import launch  # noqa: E402
import preview_assets as P  # noqa: E402
import isolate  # noqa: E402

DRAFT = Path(os.environ.get("PREVIEW_DRAFT") or isolate.lane_scratch() / "preview-min" / "draft1")
DRAFT_PINS = {  # draft1 = preview-min-1f89bb7b0 (reports/01-logs/preview-min.md), measured independently
    "revision": "preview-min-1f89bb7b0",
    "plugin": "a20ce3406591830b869e80035134223db74577409fd1da202d9cd418b99a0474",
    "ui": "f5a7ac5884301b6f054809b69d7b19bf22177e14aaf11ef61a52e15bcc4e106b",
    "bin": {"zeron": "5bc56fa43db994c50af8e388b79a63ceff8a2ac1621bcd155b1c13027efc5e4a",
            "zeron-engine": "946e54c27fc95e0d2353be1ca1a23b390c27ac72b4e61c61432393625edbbfff",
            "zeron-zgx": "e5143353995484d3afd5bf62aa05bcfd84b4f9b00d3b592cd204500bc7c8296a"},
    "ask": ["pages.add", "panel.tabs", "service"],
}
MANIFEST = {"id": "design-lab", "name": "Design Lab Preview", "version": "0.0.1", "description": "Preview",
            "entry": "init.luau", "service": "service.luau", "limits": {"memory_mb": 64},
            "permissions": ["service", "panel.tabs", "pages.add"]}
WIDE = ["service", "tools", "eval", "panel.tabs", "ui.add", "windows", "files", "files.write", "sessions.read",
        "fonts", "pages.add", "compose", "navigate", "clipboard", "web", "links.open", "messages.send",
        "messages.read", "models.read"]


def unlock_tree(path):
    if os.path.lexists(path) and not os.path.islink(path):
        for dirpath, dirs, files in os.walk(path):
            os.chmod(dirpath, 0o700)
            for n in files:
                p = os.path.join(dirpath, n)
                if not os.path.islink(p):
                    os.chmod(p, 0o600 | (os.lstat(p).st_mode & 0o100))


def rmtree(path):
    unlock_tree(path)
    shutil.rmtree(path, ignore_errors=True)


def make_package(root, manifest=None, ui_text="ui one\n"):
    root = Path(root)
    lab = root / "design-lab"
    (lab / "engine").mkdir(parents=True)
    (lab / "zeron-plugin.json").write_text(json.dumps(manifest or MANIFEST))
    (lab / "init.luau").write_text("return nil\n")
    (lab / "service.luau").write_text("return nil\n")
    (lab / "engine" / "a.luau").write_text("return 1\n")
    (root / "ui" / "x").mkdir(parents=True)
    (root / "ui" / "x" / "m.luau").write_text(ui_text)
    (root / "bin").mkdir()
    for n in P.BINARIES:
        (root / "bin" / n).write_text(f"#!/bin/sh\necho {n}\nexit 97\n")
        (root / "bin" / n).chmod(0o755)
    (root / "PROVENANCE.txt").write_text("synthetic\n")
    return root


def pins_of(package, revision="synthetic-1", ask=None):
    got = P.measure(package)
    return {"revision": revision, "plugin": got["plugin"], "ui": got["ui"], "bin": got["bin"],
            "ask": ask or ["pages.add", "panel.tabs", "service"]}


class Base(unittest.TestCase):
    def setUp(self):
        isolate.lane_scratch().mkdir(mode=0o700, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="parity-preview-", dir=isolate.lane_scratch()))

    def tearDown(self):
        rmtree(self.tmp)

    def write_pins(self, data, name="pins.json", text=None):
        path = self.tmp / name
        path.write_text(text if text is not None else json.dumps(data))
        path.chmod(0o600)
        return path


@unittest.skipUnless((DRAFT / "design-lab").is_dir(), f"no draft1 at {DRAFT}")
class Draft1(Base):
    def test_draft1_in_place_matches_the_pins(self):
        got = P.verify_source(str(DRAFT), P.check_pins(json.loads(json.dumps(DRAFT_PINS))))
        self.assertEqual(got["plugin"], DRAFT_PINS["plugin"])
        self.assertEqual(got["ui"], DRAFT_PINS["ui"])
        self.assertEqual(got["bin"], DRAFT_PINS["bin"])

    def test_draft1_staged_copies_are_verified_read_only_and_private(self):
        dest = self.tmp / "staged"
        got = P.stage(str(DRAFT), str(dest), DRAFT_PINS)
        self.assertEqual(got["plugin"], DRAFT_PINS["plugin"])
        self.assertEqual(sorted(os.listdir(dest)), sorted(P.PARTS), "provenance and built-ins are not copied")
        for dirpath, dirs, files in os.walk(dest):
            self.assertFalse(os.lstat(dirpath).st_mode & 0o222, dirpath)
            for n in files:
                st = os.lstat(os.path.join(dirpath, n))
                self.assertTrue(stat.S_ISREG(st.st_mode))
                self.assertFalse(st.st_mode & 0o222, n)
                self.assertEqual(st.st_nlink, 1, n)
        self.assertEqual(P.verify_copy(str(dest), DRAFT_PINS)["ui"], DRAFT_PINS["ui"])

    def test_launcher_check_reads_draft1_in_place_and_writes_nothing(self):
        pins = self.write_pins(DRAFT_PINS)
        profile = isolate.profiles_root() / f"{isolate.lane()}-pvcheck-never-made"
        r = subprocess.run([sys.executable, "-I", "-B", str(HERE / "parity/launch.py"), "--check", "--profile",
                            str(profile), "--preview", str(DRAFT), "--preview-pins", str(pins)],
                           capture_output=True, text=True, timeout=120, stdin=subprocess.DEVNULL)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("match the pins", r.stdout)
        self.assertIn(DRAFT_PINS["plugin"], r.stdout)
        self.assertFalse(os.path.lexists(profile))
        self.assertFalse(os.path.lexists(isolate.state_dir(profile)))

    def test_draft1_with_another_revisions_pin_is_refused(self):
        for key, value in (("plugin", "83abb838695acc2721cfe3c2c6852ed186ca58aabff499078eaf6b5334849784"),
                           ("ui", "0" * 64)):
            pins = dict(DRAFT_PINS, **{key: value})
            with self.assertRaisesRegex(P.Refused, key + ".*differ"):
                P.verify_source(str(DRAFT), pins)
        pins = dict(DRAFT_PINS, bin=dict(DRAFT_PINS["bin"], **{"zeron-engine": "1" * 64}))
        with self.assertRaisesRegex(P.Refused, "bin/zeron-engine"):
            P.verify_source(str(DRAFT), pins)


class Pins(Base):
    def good(self):
        return json.loads(json.dumps(DRAFT_PINS))

    def test_shape(self):
        P.check_pins(self.good())
        for change, why in ((lambda d: d.pop("ui"), "exactly the keys"),
                            (lambda d: d.update(extra=1), "exactly the keys"),
                            (lambda d: d.update(plugin=d["plugin"].upper()), "lowercase hex"),
                            (lambda d: d.update(ui="ab"), "lowercase hex"),
                            (lambda d: d["bin"].pop("zeron"), "bin names"),
                            (lambda d: d["bin"].update(sh="0" * 64), "bin names"),
                            (lambda d: d.update(revision="a b"), "plain label"),
                            (lambda d: d.update(ask=[]), "non-empty"),
                            (lambda d: d.update(ask=["service", "service", "panel.tabs"]), "distinct"),
                            (lambda d: d.update(ask=WIDE), "exactly pages.add"),
                            (lambda d: d.update(ask=["service", "panel.tabs"]), "exactly pages.add")):
            d = self.good()
            change(d)
            with self.assertRaisesRegex(P.Refused, why):
                P.check_pins(d)

    def test_file(self):
        path = self.write_pins(self.good())
        self.assertEqual(P.load_pins(str(path))["revision"], "preview-min-1f89bb7b0")
        dup = self.write_pins(None, "dup.json", text='{"revision": "a", "revision": "b"}')
        with self.assertRaisesRegex(P.Refused, "twice"):
            P.load_pins(str(dup))
        link = self.tmp / "link.json"
        link.symlink_to(path)
        with self.assertRaises((P.Refused, OSError)):
            P.load_pins(str(link))
        path.chmod(0o620)
        with self.assertRaisesRegex(P.Refused, "not writable by others"):
            P.load_pins(str(path))
        path.chmod(0o600)
        with self.assertRaisesRegex(P.Refused, "absolute"):
            P.load_pins("pins.json")
        with self.assertRaisesRegex(P.Refused, "inside"):
            P.load_pins(str(path), avoid=(str(self.tmp),))

    def test_launcher_anchors_pins_outside_profiles_and_the_package(self):
        pkg = make_package(self.tmp / "pkg")
        inside_pkg = pkg / "pins.json"
        inside_pkg.write_text(json.dumps(pins_of(pkg)))
        inside_pkg.chmod(0o600)
        rc = launch.main(["--check", "--preview", str(pkg), "--preview-pins", str(inside_pkg)])
        self.assertEqual(rc, 1)
        isolate.profiles_root().mkdir(mode=0o700, exist_ok=True)
        in_profiles = isolate.profiles_root() / f".pv-pins-{self.tmp.name[-8:]}.json"
        try:
            in_profiles.write_text(json.dumps(pins_of(pkg)))
            in_profiles.chmod(0o600)
            self.assertEqual(launch.main(["--check", "--preview", str(pkg), "--preview-pins", str(in_profiles)]), 1)
        finally:
            in_profiles.unlink()
        ok = self.write_pins(pins_of(pkg))
        self.assertEqual(launch.main(["--check", "--preview", str(pkg), "--preview-pins", str(ok)]), 0)


class Package(Base):
    def setUp(self):
        super().setUp()
        self.pkg = make_package(self.tmp / "pkg")
        self.pins = pins_of(self.pkg)

    def refused(self, why, pins=None, package=None):
        package = package or self.pkg
        with self.assertRaisesRegex(P.Refused, why):
            P.verify_source(str(package), pins or self.pins)
        dest = self.tmp / f"dest-{len(os.listdir(self.tmp))}"
        with self.assertRaisesRegex(P.Refused, why):
            P.stage(str(package), str(dest), pins or self.pins)

    def test_synthetic_positive(self):
        P.verify_source(str(self.pkg), self.pins)
        P.stage(str(self.pkg), str(self.tmp / "dest"), self.pins)

    def test_missing_part_never_falls_back(self):
        shutil.rmtree(self.pkg / "ui")
        self.refused("ui is missing.*no fallback")

    def test_links_and_specials(self):
        (self.pkg / "ui" / "x" / "l.luau").symlink_to(self.pkg / "ui" / "x" / "m.luau")
        self.refused("link")
        os.unlink(self.pkg / "ui" / "x" / "l.luau")
        os.mkfifo(self.pkg / "ui" / "fifo")
        self.refused("special file")
        os.unlink(self.pkg / "ui" / "fifo")
        other = make_package(self.tmp / "other")
        shutil.rmtree(self.pkg / "design-lab")
        (self.pkg / "design-lab").symlink_to(other / "design-lab")
        self.refused("design-lab is missing or not a plain folder")

    def test_bin_is_exactly_three_executables(self):
        (self.pkg / "bin" / "sh").write_text("x")
        self.refused("exactly zeron")
        os.unlink(self.pkg / "bin" / "sh")
        (self.pkg / "bin" / "zeron").chmod(0o644)
        self.refused("not executable")

    def test_dot_names_in_the_plugin(self):
        (self.pkg / "design-lab" / ".hidden.luau").write_text("return 2\n")
        self.refused("dot name")

    def test_mutated_and_mixed_revisions(self):
        (self.pkg / "ui" / "x" / "m.luau").write_text("ui changed\n")
        self.refused("ui differ")
        b = make_package(self.tmp / "b", ui_text="ui of b\n")
        mixed = self.tmp / "mixed"
        mixed.mkdir()
        for part, src in (("design-lab", make_package(self.tmp / "a2")), ("ui", b), ("bin", self.tmp / "a2")):
            shutil.copytree(src / part, mixed / part, symlinks=True)
        a_pins = pins_of(self.tmp / "a2")
        self.refused("ui differ", pins=a_pins, package=mixed)

    def test_signed_wider_or_tooled_manifests_even_with_consistent_pins(self):
        for manifest, why in ((dict(MANIFEST, signature={"key": "K", "sig": "S"}), "signed"),
                              (dict(MANIFEST, id="design-lab-preview"), "id"),
                              (dict(MANIFEST, tools=[{"name": "design_state"}]), "tools"),
                              (dict(MANIFEST, mcp=True), "mcp"),
                              (dict(MANIFEST, permissions=WIDE), "permissions"),
                              (dict(MANIFEST, permissions=["service", "panel.tabs"]), "permissions"),
                              (dict(MANIFEST, permissions=["service", "panel.tabs", "pages.add", "pages.add"]),
                               "permissions")):
            pkg = make_package(self.tmp / f"m{len(os.listdir(self.tmp))}", manifest=manifest)
            self.refused(why, pins=pins_of(pkg), package=pkg)

    def test_the_staged_copy_refuses_later_changes(self):
        dest = self.tmp / "dest"
        P.stage(str(self.pkg), str(dest), self.pins)
        with self.assertRaises(FileExistsError):
            P.stage(str(self.pkg), str(dest), self.pins)
        f = dest / "ui" / "x" / "m.luau"
        unlock_tree(dest)
        f.write_text("changed after staging\n")
        with self.assertRaisesRegex(P.Refused, "ui differ"):
            P.verify_copy(str(dest), self.pins)
        f.write_text("ui one\n")
        P.verify_copy(str(dest), self.pins)
        os.link(dest / "bin" / "zeron", self.tmp / "alias")
        with self.assertRaisesRegex(P.Refused, "2 names"):
            P.verify_copy(str(dest), self.pins)
        os.unlink(self.tmp / "alias")
        (dest / "PROVENANCE.txt").write_text("x")
        with self.assertRaisesRegex(P.Refused, "exactly design-lab"):
            P.verify_copy(str(dest), self.pins)


class Launcher(Base):
    """Refusals come before any check, claim or write; the sandboxed half stages, verifies and
    hands only the copies to the inside run (mocked display, command and process start)."""
    def setUp(self):
        super().setUp()
        self.pkg = make_package(self.tmp / "pkg")
        self.pins_path = self.write_pins(pins_of(self.pkg))
        self.profile = isolate.profiles_root() / f"{isolate.lane()}-pv{''.join(c for c in self.tmp.name[-8:].lower() if c.isalnum())}"
        self.saved = (isolate.command, isolate.verify_display, launch.subprocess.Popen, dict(os.environ),
                      launch.PREVIEW, launch.run.UI_DIR, launch.run.GUI_CWD, launch.run.check_plugin_source,
                      launch.run.query_status)
        self.calls = []
        isolate.verify_display = lambda ident, name, **_: isolate.VerifiedDisplay(
            ident, name, "wayland-6", f"/run/user/{isolate.UID}/wayland-6", _token=isolate._TOKEN)
        os.environ.update(AGENT_DISPLAY="ad5", PARITY_DISPLAY_NAME="parity-test", WAYLAND_DISPLAY="wayland-6")
        os.environ.pop("DESIGN_LAB_BIN", None)

        def command(profile, argv, ro=(), display=None, env_extra=None, cwd=None, **kw):
            self.assertFalse(kw)
            self.calls.append(dict(profile=profile, argv=argv, ro=ro))
            return ["true"]

        real_popen = subprocess.Popen

        class Proc:  # only the sandbox start is faked (launch.subprocess is the shared module)
            def __new__(cls, cmd, *args, **kw):
                if cmd != ["true"]:
                    return real_popen(cmd, *args, **kw)
                return super().__new__(cls)

            def __init__(proc, cmd, *args, **kw):
                if cmd == ["true"]:
                    self.assertTrue(kw.get("close_fds"))
                    self.started.append(cmd)
            def wait(self, *_): return 0
            def poll(self): return 0
        self.started = []
        isolate.command = command
        launch.subprocess.Popen = Proc

    def tearDown(self):
        (isolate.command, isolate.verify_display, launch.subprocess.Popen, env, launch.PREVIEW, launch.run.UI_DIR,
         launch.run.GUI_CWD, launch.run.check_plugin_source, launch.run.query_status) = self.saved
        os.environ.clear()
        os.environ.update(env)
        rmtree(self.profile)
        rmtree(isolate.state_dir(self.profile))
        super().tearDown()

    def base(self):
        return ["--profile", str(self.profile), "--preview", str(self.pkg), "--preview-pins", str(self.pins_path)]

    def test_refusals_before_anything(self):
        cases = [["--preview", str(self.pkg)], ["--preview-pins", str(self.pins_path)],
                 self.base() + ["--bin", str(self.pkg / "bin")],
                 self.base() + ["--plugin", str(self.pkg / "design-lab")],
                 self.base() + ["--after-start", "compositor-host", "--expect-hash", "ab" * 32],
                 self.base() + ["--reset"],
                 ["--profile", str(self.profile), "--inside", "--preview-staged", "--bin", str(self.pkg / "bin")],
                 ["--profile", str(self.profile), "--preview-staged"]]
        for argv in cases:
            self.assertEqual(launch.main(argv), 1, argv)
        os.environ["DESIGN_LAB_BIN"] = str(self.pkg / "bin")
        self.assertEqual(launch.main(self.base()), 1)
        os.environ.pop("DESIGN_LAB_BIN")
        self.assertEqual(self.calls, [])
        self.assertFalse(os.path.lexists(self.profile))
        self.assertFalse(os.path.lexists(isolate.state_dir(self.profile)))

    def run_sandboxed(self, reset=False):
        import argparse
        launch.PREVIEW = launch.preview_args(argparse.Namespace(
            preview=str(self.pkg), preview_pins=str(self.pins_path), bin=None, plugin=None, after_start=None,
            reset=False, inside=False))
        return launch.sandboxed(argparse.Namespace(reset=reset), self.profile, None)

    def test_sandboxed_uses_only_the_verified_copies(self):
        self.assertEqual(self.run_sandboxed(), 0)
        self.assertEqual(len(self.calls), 1)
        c = self.calls[0]
        staged = isolate.state_dir(self.profile) / launch.PREVIEW_DIR
        self.assertEqual(list(c["ro"]), [str(HERE.parent)], "no package, build or bin folder is bound")
        argv = c["argv"]
        self.assertEqual(argv[argv.index("--bin") + 1], str(staged / "bin"))
        self.assertIn("--preview-staged", argv)
        self.assertIn("--no-worker", argv)
        self.assertNotIn("--after-start", argv)
        self.assertFalse(any(str(self.pkg) in str(x) for x in argv))
        pins = json.loads((isolate.state_dir(self.profile) / launch.PREVIEW_PINS).read_text())
        P.verify_copy(str(staged), pins)
        P.verify_installed(self.profile / "plugins" / "design-lab", pins)
        # inside: the same copies verified again, then run.py points only at them
        bins = launch.preview_inside(self.profile, staged / "bin")
        self.assertEqual(bins, staged / "bin")
        self.assertEqual(launch.run.UI_DIR, staged / "ui")
        self.assertEqual(launch.run.GUI_CWD, staged)
        self.assertEqual(launch.run.check_plugin_source(launch.run.BUILD / "design-lab"), staged / "design-lab")
        env = launch.run.lab_env({"PATH": "/usr/bin"}, self.profile,
                                 launch.run.check_binaries(bins), 1111, 2222)
        self.assertEqual(env["ZERON_ZGX_UI"], str(staged / "ui"))
        self.assertEqual(env["ZERON_BIN"], str(staged / "bin" / "zeron"))
        with self.assertRaisesRegex(launch.run.LabError, "preview binaries must be"):
            launch.preview_inside(self.profile, self.pkg / "bin")
        installed = self.profile / "plugins" / "design-lab" / "engine" / "a.luau"
        installed.write_text("return 2\n")
        with self.assertRaisesRegex(P.Refused, "installed plugin"):
            launch.preview_inside(self.profile, staged / "bin")

    def test_a_profile_with_prior_grants_is_never_reused(self):
        (self.profile / "plugins").mkdir(parents=True)
        state = self.profile / "plugins" / ".state.json"
        prior = {"decisions": {"design-lab": {"allowed": WIDE, "key": None, "hash": "83" * 32}}}
        state.write_text(json.dumps(prior))
        with self.assertRaisesRegex(launch.run.LabError, "fresh profile"):
            self.run_sandboxed()
        with self.assertRaisesRegex(launch.run.LabError, "never --reset"):
            self.run_sandboxed(reset=True)
        self.assertEqual(json.loads(state.read_text()), prior, "the prior profile is left as it was")
        self.assertFalse(os.path.lexists(isolate.state_dir(self.profile) / launch.PREVIEW_DIR))
        self.assertEqual(self.calls, [])
        self.assertEqual(launch.main(self.base() + ["--reset"]), 1)

    def test_a_used_profile_name_is_never_claimed_again(self):
        self.assertEqual(self.run_sandboxed(), 0)
        rmtree(self.profile)
        with self.assertRaisesRegex(launch.run.LabError, "used before"):
            self.run_sandboxed()


class Status(Base):
    """The only status read in preview mode: `zeron plugin list` (ListPlugins), as evidence."""
    # a fresh profile: unsigned copy, nothing owned -> Author::Unknown -> "someone unknown"
    LINE = "design-lab 0.6.2  by someone unknown  {status}{ask}"

    def fake_zeron(self, text, rc=0):
        z = self.tmp / f"zeron-{len(os.listdir(self.tmp))}"
        z.write_text(f"#!/bin/sh\n[ \"$1 $2\" = \"plugin list\" ] || exit 64\ncat <<'EOF'\n{text}\nEOF\nexit {rc}\n")
        z.chmod(0o755)
        return z

    def test_rows_and_evidence(self):
        profile = self.tmp / "profile"
        profile.mkdir()
        query = launch.preview_status(profile, DRAFT_PINS)
        asks = "  (asks for pages.add, panel.tabs, service)"  # the engine's sorted order
        cases = [(self.LINE.format(status="pending", ask=asks), "pending", True),
                 (self.LINE.format(status="pending", ask="  (asks for files, pages.add, panel.tabs, service)"),
                  "pending", False),
                 (self.LINE.format(status="on", ask=""), "on", False),
                 (self.LINE.format(status="pending", ask=asks) + "\n" + self.LINE.format(status="on", ask=""),
                  None, False),
                 ("git 1.0.0  by Zeron  on", None, False)]
        healthy = self.LINE.format(status="pending", ask=asks)
        cases += [(healthy + "  (sample error)", "pending", False),  # plugin_cli.rs line(): "  ({error})"
                  (healthy + "  (asks for pages.add, panel.tabs, service)", "pending", False),
                  (self.LINE.format(status="pending", ask="  (asks for pages.add, panel.tabs, service, service)"),
                   "pending", False),
                  (self.LINE.format(status="pending", ask="  (asks for pages.add, panel.tabs)") + "  (asks for service)",
                   "pending", False),
                  (healthy.replace("by someone unknown", "by you"), "pending", False),  # owned: not fresh
                  (healthy.replace("by someone unknown", "by @vu"), "pending", False),
                  (self.LINE.format(status="pending", ask="  (asks for service, panel.tabs, pages.add)"),
                   "pending", False),  # not the engine's order
                  (healthy.replace("design-lab 0.6.2", "design-lab"), "pending", False),  # no version
                  (healthy + " ", "pending", False),
                  (healthy.replace("  (asks", "   (asks"), "pending", False),
                  (self.LINE.format(status="pending", ask=""), "pending", False)]
        for text, status, ok in cases:
            self.assertEqual(query(self.fake_zeron(text), {"PATH": "/usr/bin"}), status, text)
        self.assertIsNone(query(self.fake_zeron("", rc=3), {"PATH": "/usr/bin"}))
        rows = [json.loads(x) for x in (profile / launch.PREVIEW_STATUS).read_text().splitlines()]
        self.assertEqual([r["pending_ok"] for r in rows], [True] + [False] * (len(cases) - 1) + [False])
        self.assertEqual([r["rows"] for r in rows], [1, 1, 1, 2, 0] + [1] * 11 + [None])
        # exact = the healthy shape; the wider ask has that shape but not the pinned set
        self.assertEqual([i for i, r in enumerate(rows) if r.get("exact") is True], [0, 1])
        self.assertTrue(all(r["revision"] == "preview-min-1f89bb7b0" for r in rows))
        self.assertNotIn("hash", rows[0], "the CLI listing has no hash field; nothing pretends it does")


if __name__ == "__main__":
    unittest.main(verbosity=1)
