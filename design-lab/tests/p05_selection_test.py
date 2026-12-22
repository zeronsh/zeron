#!/usr/bin/env python3
"""Lane 05 (selection, arrange, Scale tool) on a private copy of the plugin.

Run from the checkout root:
    python3 -B design-lab/tests/p05_selection_test.py
The loader applies lanes 01 and 05 to a fresh copy of the assembled plugin
(DESIGN_LAB_SRC, default design-lab/build/design-lab) under $DEVTMP, which
is removed afterwards. Needs `luau` on PATH; luau-analyze is optional.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
sys.path.insert(0, str(LAB))
sys.path.insert(0, str(LAB / "parity"))
import p05_selection  # noqa: E402
from build import patch  # noqa: E402

SRC = Path(os.environ.get("DESIGN_LAB_SRC", LAB / "build" / "design-lab"))
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
OWN = ("tab/p05_select.luau", "tab/p05_scale.luau", "tab/p05_tree.luau", "tab/ext/p05_selection.luau",
       "engine/p05_arrange.luau")


def run(cmd, cwd=None, timeout=180):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout + r.stderr


# the hub harness's Learn sheet checks on the all-lane build: 3 at mount, 3 per
# palette pass of the Learn row (6 selections), 1 before the keys, 6 open-sheet
HUB_LEARN_CHECKS = 28


@unittest.skipUnless((SRC / "tab/canvas.luau").is_file(), f"no assembled plugin at {SRC}")
@unittest.skipUnless(shutil.which("luau"), "no luau")
class Lane05(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="p05-test-", dir=SCRATCH))
        out = cls.tmp / "out"
        code, log = run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(SRC),
                         "--out", str(out), "--only", "01,05"])
        cls.log = log
        assert code == 0, log
        cls.root = out / "design-lab"
        assert (cls.root / "tab/canvas.luau").is_file(), log

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_every_patch_applied(self):
        self.assertNotIn("skip", self.log.lower(), self.log)
        canvas = (self.root / "tab/canvas.luau").read_text()
        for needle in ("P05.box(i, r, true, p05_root_ok)", "p05_key(k)", "op = \"scale\"",
                       "P05.click(d.start, d.p05_hit, d.shift)", "page = p05_page()"):
            self.assertEqual(canvas.count(needle), 1, needle)
        ops = (self.root / "engine/ops.luau").read_text()
        self.assertEqual(ops.count("p05_arrange"), 1)
        shell = (self.root / "tab/shell.luau").read_text()
        self.assertIn("op = \"replace\"", shell)
        self.assertIn("op = \"flip\"", shell)
        service = (self.root / "service.luau").read_text()
        self.assertEqual(service.count("a hidden root asked for goes back empty"), 1)
        self.assertEqual(service.count("a hidden layer (or one inside it): where it would be drawn"), 1)
        for f in OWN:
            self.assertTrue((self.root / f).is_file(), f)

    def test_apply_twice_changes_nothing(self):
        before = {f: f.read_text() for f in self.root.rglob("*.luau")}
        p05_selection.apply(self.root, patch)
        after = {f: f.read_text() for f in self.root.rglob("*.luau")}
        changed = [str(f) for f in before if before[f] != after[f]]
        self.assertEqual(changed, [])

    def luau_in(self, name, where=""):
        dest = self.root / where / name
        shutil.copy2(HERE / name, dest)
        code, out = run(["luau", str(dest)], cwd=self.root)
        print(out.strip().splitlines()[-1] if out.strip() else "")
        self.assertEqual(code, 0, out)
        self.assertNotIn("FAIL", out)
        return out

    def test_engine_ops(self):
        out = self.luau_in("p05_arrange_test.luau")
        self.assertRegex(out, r"p05_arrange: \d+ passed, 0 failed")

    def test_selection_rules(self):
        out = self.luau_in("p05_select_test.luau")
        self.assertRegex(out, r"p05_select: \d+ passed, 0 failed")

    def fake_copy(self, root=None, name="fake"):
        """A second copy: every module reading the global `ui` gets the fake."""
        root = root or self.root
        fake = self.tmp / name
        if not fake.exists():
            shutil.copytree(root, fake, ignore=shutil.ignore_patterns("*.ttf", "*.otf", "*.png", "*.woff*", "*.jpg",
                                                                      "*.webp", "pack"))
            shutil.copy2(HERE / "pan_ui.luau", fake / "pan_ui.luau")
            for f in fake.rglob("*.luau"):
                if f.name.startswith(("pan_", "p05_canvas", "p05_tree_h", "p05_hub", "p05_dup", "p05_owner")):
                    continue
                text = f.read_text()
                if re.search(r"^local ui\b", text, re.M) or not re.search(r"(?<![.\w])ui\b", text):
                    continue
                up = os.path.relpath(fake / "pan_ui", f.parent)
                up = up if up.startswith(".") else "./" + up
                f.write_text(f'local ui = require("{up}").ui\n' + text)
        return fake

    def harness_run(self, name, root, fake, learn=False):
        """Runs tests/<name> from tab/ of the private copy `fake`: (exit code, output, lane 04's hooks found)."""
        dest = fake / "tab" / name
        shutil.copy2(HERE / name, dest)
        flags = []
        # lane 04 counts when its hooks are in the assembled canvas, not when
        # an overlay merely carried tab/cam_prefs.luau along
        if "Cam.attach(" in (root / "tab/canvas.luau").read_text():
            flags.append("lane04")
        # lane 06's Learn sheet (017): its checks in the hub harness are required
        if learn:
            flags.append("learn")
        code, out = run(["luau", str(dest), *(["-a", *flags] if flags else [])], cwd=fake, timeout=300)
        return code, out, "lane04" in flags

    def harness(self, name, root=None, fake_name="fake", learn=False):
        root = root or self.root
        code, out, lane04 = self.harness_run(name, root, self.fake_copy(root, fake_name), learn)
        print(out.strip())
        self.assertEqual(code, 0, out)
        self.assertNotIn("FAIL", out)
        return out, lane04

    @staticmethod
    def ds_stubs(fake):
        """The host's design-system components (`@ds/...`) as p05_ds_stub.luau behind a `.luaurc` alias."""
        names = set()
        for f in fake.rglob("*.luau"):
            names.update(re.findall(r'require\("@ds/(\w+)"\)', f.read_text()))
        (fake / "p05_ds").mkdir(exist_ok=True)
        for n in sorted(names):
            shutil.copy2(HERE / "p05_ds_stub.luau", fake / "p05_ds" / f"{n}.luau")
        (fake / ".luaurc").write_text(json.dumps({"aliases": {"ds": "./p05_ds"}}))
        return names

    def combined(self, only, name):
        """01's integration (BASE_HUB) with lanes 04 and 06 as their heads have them and lane 05 as here."""
        base = os.environ.get("P05_BASE_HUB", "48698bc3c")  # 01's integration
        overlay_base = os.environ.get("P05_OVERLAY_BASE", "734059718")  # what its loader merges against
        heads = {"04": os.environ.get("P05_LANE04", "4b1cf39e3"), "06": os.environ.get("P05_LANE06", "abd2309a9")}
        for c in (base, overlay_base, *heads.values()):
            code, _ = run(["git", "-C", str(LAB), "cat-file", "-e", c + "^{commit}"])
            if code != 0:
                self.skipTest(f"{c} isn't in this repository")
        src = self.tmp / f"base-{name}"
        src.mkdir()

        def archive(rev, paths, into):
            into.mkdir(parents=True, exist_ok=True)
            a = subprocess.run(["git", "-C", str(LAB.parent), "archive", rev, *paths], capture_output=True, timeout=120)
            self.assertEqual(a.returncode, 0, a.stderr)
            subprocess.run(["tar", "-x", "-C", str(into)], input=a.stdout, check=True)
        archive(base, ["design-lab"], src)
        archive(overlay_base, ["design-lab/overlay"], src / "ob")
        for lane, rev in heads.items():
            if lane not in only.split(","):
                continue
            # the lane's own files: what it changed since 01's integration
            names = subprocess.run(["git", "-C", str(LAB.parent), "diff", "--name-only", f"{base}...{rev}", "--",
                                    "design-lab/overlay", "design-lab/parity"], capture_output=True, text=True,
                                   check=True).stdout.split()
            if names:
                archive(rev, names, src)
        lab = src / "design-lab"
        shutil.copy2(LAB / "parity/p05_selection.py", lab / "parity/p05_selection.py")
        for f in (LAB / "overlay").rglob("*p05*"):
            dest = lab / "overlay" / f.relative_to(LAB / "overlay")
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(f, dest)
        out = self.tmp / name
        code, log = run([sys.executable, "-B", str(lab / "parity/loader.py"), "--src", str(SRC), "--out", str(out),
                         "--only", only, "--overlay-base", str(src / "ob/design-lab/overlay")], timeout=600)
        self.assertEqual(code, 0, log)
        return out / "design-lab"

    # Lane 02's page hooks in the service: the page cases run where they are
    # applied (the loader's index and these hooks), not where its files sit.
    PAGE_HOOKS = ('require("./engine/ext/p02_pages").scene(scene0, args)',
                  'require("./engine/ext/p02_pages").tree(d,')

    def pages_applied(self, root):
        """True when the loader applied lane 02 and its service hooks are in
        `root`; a lane applied without its hooks, or hooks with no applied
        lane, fails the test."""
        recs = json.loads((Path(root).parent / "parity-applied.json").read_text())
        lane = any(r["lane"].startswith("p02_") for r in recs)
        index = (Path(root) / "engine/parity_ext_index.luau").read_text()
        service = (Path(root) / "service.luau").read_text()
        hooks = [service.count(h) == 1 for h in self.PAGE_HOOKS] + ['require("./ext/p02_pages")' in index]
        self.assertTrue(all(hooks) if lane else not any(hooks),
                        f"lane 02 applied: {lane}, its hooks (service, service, engine index): {hooks}")
        return lane

    def service_run(self, root, pages):
        """service.luau headless in a copy of `root`: zeron.luau answers the fake host.
        `pages`: whether lane 02's page cases belong to this composition."""
        self.assertEqual(self.pages_applied(root), pages, "lane 02's pages in this composition")
        svc = Path(tempfile.mkdtemp(prefix="svc-", dir=self.tmp)) / "design-lab"
        shutil.copytree(root, svc, ignore=shutil.ignore_patterns("*.ttf", "*.otf", "*.png", "*.woff*", "pack"))
        (svc / "zeron.luau").write_text('return function(_id: string): any\n\treturn require("./p05_service_host")\nend\n')
        (svc / "p05_scope.luau").write_text(f"return {{ pages = {str(pages).lower()} }}\n")
        for name in ("p05_service_test.luau", "p05_service_host.luau", "review_support.luau"):
            shutil.copy2(HERE / name, svc / name)
        code, out = run(["luau", "p05_service_test.luau"], cwd=svc, timeout=300)
        print(out.strip().splitlines()[-1] if out.strip() else "")
        self.assertEqual(code, 0, out)
        self.assertNotIn("FAIL", out)
        return out

    def test_service_direct(self):
        """01+05: lane 02 isn't applied (its files may sit in the copy), so no page cases."""
        out = self.service_run(self.root, pages=False)
        self.assertRegex(out, r"\b5 passed, 0 failed")
        self.assertIn("lane 02 not applied", out)

    def test_service_pages_here(self):
        """The page cases on this checkout's 01+02+05, lane 02's hooks applied."""
        out = self.tmp / "pages-here"
        code, log = run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(SRC), "--out", str(out),
                         "--only", "01,02,05"], timeout=600)
        self.assertEqual(code, 0, log)
        result = self.service_run(out / "design-lab", pages=True)
        self.assertRegex(result, r"\b7 passed, 0 failed")

    def test_service_with_pages(self):
        """With lanes 01, 02 and 04 as 01's integration merged them (BASE01) and lane 05 as here."""
        base = os.environ.get("P05_BASE01", "c28af5be3")
        code, _ = run(["git", "-C", str(LAB), "cat-file", "-e", base + "^{commit}"])
        if code != 0:
            self.skipTest(f"01's integration {base} isn't in this repository")
        src = self.tmp / "base01"
        src.mkdir()
        archive = subprocess.run(["git", "-C", str(LAB.parent), "archive", base, "design-lab"],
                                 capture_output=True, timeout=120)
        self.assertEqual(archive.returncode, 0, archive.stderr)
        subprocess.run(["tar", "-x", "-C", str(src)], input=archive.stdout, check=True)
        lab = src / "design-lab"
        shutil.copy2(LAB / "parity/p05_selection.py", lab / "parity/p05_selection.py")
        for f in (LAB / "overlay").rglob("*p05*"):
            dest = lab / "overlay" / f.relative_to(LAB / "overlay")
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(f, dest)
        out = self.tmp / "combined"
        code, log = run([sys.executable, "-B", str(lab / "parity/loader.py"), "--src", str(SRC), "--out", str(out),
                         "--only", "01,02,04,05"], timeout=600)
        self.assertEqual(code, 0, log)
        result = self.service_run(out / "design-lab", pages=True)
        self.assertRegex(result, r"\b7 passed, 0 failed")

    def test_with_lane06_frozen_host(self):
        """Lanes 01, 02, 04, 05 and 06 in the real shell, host replies read-only (p05_hub_harness)."""
        root = self.combined("01,02,04,05,06", "hub")
        self.assertIn("Draft message from note", (root / "tab/ext/p06_editor_controls.luau").read_text(),
                      "lane 06 as its head has it")
        result, _ = self.harness("p05_hub_harness.luau", root, "hub-fake")
        self.assertRegex(result, r"p05_hub_harness: (\d+)/\1 checks, 0 failed")

    def test_canvas_gestures_with_lane04(self):
        """The canvas harness on 01+04+05: lane 04's hooks found, its preferences checked."""
        root = self.combined("01,04,05", "with04")
        out, lane04 = self.harness("p05_canvas_harness.luau", root, "with04-fake")
        self.assertTrue(lane04, "lane 04's hooks are in the assembled canvas")
        self.assertIn("lane 04 camera preferences checked", out)

    def test_accept30_reproductions(self):
        """Lane 30's rows 019/023/026/028 in its own case format and runner (p05_accept30.py)."""
        rev = os.environ.get("P05_ACCEPT30", "9276e15cb")
        code, _ = run(["git", "-C", str(LAB), "cat-file", "-e", rev + "^{commit}"])
        if code != 0:
            self.skipTest(f"lane 30's {rev} isn't in this repository")
        code, out = run([sys.executable, "-B", str(HERE / "p05_accept30.py"), "--root", str(self.root),
                         "--acceptance-rev", rev], timeout=600)
        print(out.strip().splitlines()[-1] if out.strip() else "")
        self.assertEqual(code, 0, out)
        self.assertIn("{'pass': 8}", out)

    def test_duplicate_selects_copies(self):
        """Rows 027 and 025 through the real shell and Canvas on 01+05 (p05_dup_harness): Ctrl+D, Alt-drag and
        the palette select the copies (the palette asking for Ctrl+D's topmost layers); Delete, undo, delayed
        and refused answers; which Duplicate owns the selection (a pick and a clear, A and B in either order,
        A refused, palette and Canvas, two tabs); a closed tab; Shift pressed on a selected layer drags it
        axis locked, a Shift-click without a drag still takes it out."""
        out, _ = self.harness("p05_dup_harness.luau")
        self.assertRegex(out, r"p05_dup_harness: (\d+)/\1 checks, 0 failed")

    def test_duplicate_owner_real_source(self):
        """Row 027 with the real tab/service_source.luau (p05_owner_harness): every write to the Design's
        selection through any of its sources counts, so a late answer selects or restores only while its
        own empty selection is still the last write; keyed states read as fresh tables, as the runtime's."""
        out, _ = self.harness("p05_owner_harness.luau")
        self.assertRegex(out, r"p05_owner_harness: (\d+)/\1 checks, 0 failed")

    def test_all_lanes_shell(self):
        """Every lane applied (the loader's default, from this checkout): the dup, owner and hub harnesses
        mount the real shell. Plain luau lacks only the host's design-system components (`@ds/...`), which
        lane 25's modules require: in the private fake copy each becomes p05_ds_stub.luau behind a
        `.luaurc` alias."""
        out = self.assembly("all")
        root = out / "design-lab"
        lanes = [r["lane"] for r in json.loads((out / "parity-applied.json").read_text())]
        self.assertTrue(any(lane.startswith("p05_") for lane in lanes), lanes)
        names = self.ds_stubs(self.fake_copy(root, "fake-all"))
        print("@ds stubs:", ", ".join(sorted(names)) or "none")
        # every lane includes lane 06's Learn sheet (017): the hub harness's
        # Learn checks run here, all of them
        self.assertTrue((root / "tab/p06_learn.luau").exists(), "lane 06's Learn sheet is applied")
        for name in ("p05_dup_harness", "p05_owner_harness", "p05_hub_harness"):
            result, _ = self.harness(name + ".luau", root, "fake-all", learn=name == "p05_hub_harness")
            self.assertRegex(result, name + r": (\d+)/\1 checks, 0 failed")
            if name == "p05_hub_harness":
                self.assertIn(f"p05_hub_harness: Learn sheet checks {HUB_LEARN_CHECKS}\n", result)
        # negative controls: the same checks on copies whose Escape order is
        # wrong fail on the open-sheet case only, never on the closed-sheet
        # checks before it (the palette row's sheet is closed again first)
        learn = 'require("./p06_learn").sheet(props.p06_editor)'
        for tag, rel, old, new, expect in (
                ("ui-before-learn", "tab/ext/p06_editor_controls.luau", "sheet and sheet.is_open() then",
                 "sheet and sheet.is_open() and not C.focus(ctx.source):peek() then",
                 "Esc 2 closes the sheet only"),
                ("learn-before-scale", "tab/canvas.luau", 'if a.run == "scale_done" then',
                 f'if a.run == "scale_done" and {learn} and {learn}.is_open() then\n\t\t\treturn false\n\t\tend\n'
                 '\t\tif a.run == "scale_done" then',
                 "Esc 1 stops Scale only")):
            fake = self.fake_copy(root, "fake-all-" + tag)
            self.ds_stubs(fake)
            text = (fake / rel).read_text()
            self.assertEqual(text.count(old), 1, (tag, old))
            (fake / rel).write_text(text.replace(old, new))
            code, out, _ = self.harness_run("p05_hub_harness.luau", root, fake, learn=True)
            fails = [ln for ln in out.splitlines() if ln.startswith("FAIL ")]
            print(f"wrong order ({tag}):", " | ".join(fails))
            self.assertNotEqual(code, 0, out)
            self.assertTrue(fails, out)
            self.assertTrue(all(ln.startswith("FAIL Learn sheet: ") for ln in fails), (tag, fails))
            self.assertTrue(any(ln.startswith("FAIL Learn sheet: " + expect) for ln in fails), (tag, fails))

    def assembly(self, name, only=None):
        """The loader's assembly from this checkout under the class's scratch, made once per name: every lane,
        or `only` (comma separated lane ids)."""
        out = self.tmp / name
        if not (out / "parity-applied.json").is_file():
            code, log = run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(SRC), "--out", str(out),
                             *(["--only", only] if only else [])], timeout=900)
            self.assertEqual(code, 0, log)
            print(log.strip().splitlines()[-1])
        return out

    def test_all_lanes_no_new_drag_or_call_problems(self):
        """Every lane with and without lane 05: in canvas.luau and shell.luau's own lines, lane 05 adds no
        missing-key problem on the Canvas's Drag (a branch refining `d` reaches every branch after it in the
        release chain) and no call of a value the analyzer reads as `~(false?)`."""
        if not shutil.which("luau-analyze"):
            self.skipTest("no luau-analyze")
        ids = sorted({p.name[1:3] for p in (LAB / "parity").glob("p[0-9][0-9]_*.py")})
        self.assertEqual(len(ids), 29, ids)
        drag = re.compile(r"TypeError: Key '\w+' is missing from .* in the type .*\bDrag\b")
        call = "TypeError: Cannot call a value of type ~(false?)"

        def counts(out):
            got = {}
            for rel in ("tab/canvas.luau", "tab/shell.luau"):
                _, text = run(["luau-analyze", rel], cwd=out / "design-lab", timeout=900)
                own = [ln for ln in text.splitlines() if ln.startswith((rel + "(", "./" + rel + "("))]
                got[rel, "drag"] = sum(1 for ln in own if drag.search(ln))
                got[rel, "call"] = sum(1 for ln in own if call in ln)
            return got

        with05 = counts(self.assembly("all"))
        without = counts(self.assembly("no05", ",".join(i for i in ids if i != "05")))
        print("with lane 05:", with05, "without:", without)
        for k in with05:
            self.assertLessEqual(with05[k], without[k], k)

    def test_canvas_gestures(self):
        """01+05: no lane 04 hooks, so its preferences aren't checked."""
        out, lane04 = self.harness("p05_canvas_harness.luau")
        self.assertFalse(lane04)
        self.assertIn("preferences not checked", out)

    def test_layers_tree(self):
        self.harness("p05_tree_harness.luau")

    def test_analyze_own_files(self):
        if not shutil.which("luau-analyze"):
            self.skipTest("no luau-analyze")
        bad = []
        for f in OWN:
            path = self.root / f
            _, out = run(["luau-analyze", str(path)], timeout=300)
            bad += [line for line in out.splitlines() if line.startswith(str(path))]
        self.assertEqual(bad, [], "\n".join(bad))

    def test_no_new_canvas_shell_problems(self):
        if not shutil.which("luau-analyze"):
            self.skipTest("no luau-analyze")

        def problems(tab, name):
            _, out = run(["luau-analyze", f"{name}.luau"], cwd=tab, timeout=300)
            return {re.sub(r"\(\d+,\d+\)", "", line) for line in out.splitlines() if line.startswith(f"{name}.luau(")}

        for name in ("canvas", "shell", "model", "layers"):
            new = problems(self.root / "tab", name) - problems(SRC / "tab", name)
            self.assertEqual(sorted(new), [], name)
        new = problems(self.root, "service") - problems(SRC, "service")
        self.assertEqual(sorted(new), [], "service")


if __name__ == "__main__":
    unittest.main(verbosity=2)
