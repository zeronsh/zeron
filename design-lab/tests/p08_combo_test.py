"""Lane 08 in genuine cross-lane assemblies, from pinned git revisions only.

  heavy-run python3 -B design-lab/tests/p08_combo_test.py [-v]
  (heavy-run: ~/Documents/dev/tmp/locks/heavy-run on the swarm machine)

Every input is a git object of this repository, taken with `git archive` into
a private scratch folder; no sibling worktree is read:

  P08_REV01  lane 01's integration: its loader, every merged lane (08 and 15
             included) and its overlay                 default 4231e3a90
  P08_REV12  lane 12 for test_head12, in place of 01's merged copy
                                                       default 562a178ab
  base       the overlay at BASE_REV, read from REV01's loader
  P08_REV08  optional: lane 08 from this revision in place of 01's merged copy

plus the read-only baseline assembly (DESIGN_LAB_SRC). The resolved commits are
printed. Lane 12's own overlay files are OWN12, checked against lane 12's tree:
every listed file must exist at REV12, and every overlay file lane 12 changed
after REV01 must be listed, so a new lane 12 file (tab/p12_host.luau) can't
silently come from 01's older copy or go missing.

Assemblies: solo (01, 08), combo (every lane as integrated), head12 (combo with
lane 12 at REV12), html15 (combo, behind lane 23's real HTML normalizer and two
stand-ins). Each checks that every required hook is in place exactly once
(nothing missing, nothing patched twice, no lane applied twice), then runs lane
08's canvas harness, export test, two-tab harness (the Shell's editor hooks and
lane 14's) and, with lane 12 applied, its clip suite. test_removed_hook_fails
removes required hooks from a combo assembly and shows they are caught. A
missing input fails the run; no case skips. P08_KEEP=1 keeps the scratch
folder; P08_CLIP_MODE=final|control overrides the clip suite's mode.

(p08_acceptance.py and p08_twotab_test.py import this module's helpers.)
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
REPO = LAB.parent
SWARM = REPO.parent
PEER01 = SWARM / "01/design-lab"  # (only importers that pass their own trees use it)
SRC = Path(os.environ.get("DESIGN_LAB_SRC", Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"))
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
REV01 = os.environ.get("P08_REV01", "4231e3a90")
REV12 = os.environ.get("P08_REV12", "562a178ab")
REV08 = os.environ.get("P08_REV08", "")
FAKE_SKIP = ("pan_", "p08_fake", "p08_canvas_harness")
# each lane's own overlay files: a lane's tree also carries older copies of
# 01's modules, which must not shadow 01's current ones
OWN08 = ["engine/icon_catalog_p08.luau", "engine/icon_sets_p08.luau", "tab/canvas_p08.luau", "tab/ext/p08_shapes.luau",
         "tab/icon_browser_p08.luau", "tab/shape_geom_p08.luau", "tab/shape_props_p08.luau"]
OWN12 = ["engine/ext/p12_media.luau", "engine/image_crop.luau", "engine/stroke_dash.luau", "tab/ext/p12_media.luau",
         "tab/image_crop_editor.luau", "tab/image_paint.luau", "tab/media_clipboard.luau", "tab/p12_host.luau",
         "tab/stroke_options.luau", "tab/stroke_paint.luau"]
OWN15 = ["engine/lab_shader.luau"]
OWN = {"08": OWN08, "12": OWN12, "15": OWN15}

# Stand-ins for lane 23's HTML normalizer (engine/shader_html.luau), which
# lane 15's lab_shader.html_items hands Export.html's scene items to: one
# copying every item into a new table, one also dropping shader output
# layers. Lane 08's export anchors must hold behind either, and behind 23's own.
NORMALIZERS = {
    "copying": "local M = {}\nfunction M.items(items, _opts)\n\tlocal out = {}\n\tfor _, it in items do\n"
               "\t\ttable.insert(out, table.clone(it))\n\tend\n\treturn out\nend\nreturn M\n",
    "dropping": "local M = {}\nfunction M.items(items, _opts)\n\tlocal out = {}\n\tfor _, it in items do\n"
                "\t\tif it.fxo == nil then\n\t\t\ttable.insert(out, table.clone(it))\n\t\tend\n\tend\n\treturn out\nend\nreturn M\n",
}

# Required hooks, each exactly once: (file, text, the lane that needs it)
HOOKS = [
    ("tab/canvas.luau", 'local CanvasP08 = require("./canvas_p08")', "08"),
    ("tab/canvas.luau", "editor: any?, on_preview: (() -> ())? }): Node", "08"),
    ("tab/canvas.luau", "CanvasP08.ext_paste(source, k, nil, props.editor) or CanvasP08.paste_svg({ source = source, editor = props.editor,", "08"),
    ("tab/shell.luau", 'local p08_release = require("./canvas_p08").set_ext_ctx(source, ext_ctx)', "08"),
    ("tab/shell.luau", "\t\tp08_release()\n", "08"),
    ("tab/shell.luau", "\t\tCanvas {\n\t\t\tsource = source,\n\t\t\teditor = ext_ctx, -- (design-lab p08)\n", "08"),
    ("tab/shell.luau", "\t\t\t\tk.p08_ext = true\n", "08"),
    ("engine/export.luau", "p08_pins(item)", "08"),
    ("engine/export.luau", 'require("../tab/shape_geom_p08").svg_d(', "08"),
    ("tab/canvas.luau", 'require("./libraries").paste(require("./libraries").for_ctx(props.editor, source),', "14"),
]


def run(cmd, cwd=None, timeout=900):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout + r.stderr


def git(*args) -> bytes:
    return subprocess.run(["git", "-C", str(REPO), *args], capture_output=True, check=True).stdout


def commit(rev: str) -> str:
    return git("rev-parse", "--verify", rev + "^{commit}").decode().strip()


def extract(rev: str, paths, dest: Path) -> Path:
    """`paths` of commit `rev` (committed files only) under `dest`."""
    dest.mkdir(parents=True)
    subprocess.run(["tar", "-x", "-C", str(dest)], input=git("archive", rev, *paths), check=True)
    return dest


def check_own(lane: str, rev: str, rev01: str, own) -> list:
    """Problems with `own` as lane `lane`'s overlay files at `rev`."""
    pre = "design-lab/overlay/"
    have = {n[len(pre):] for n in git("ls-tree", "-r", "--name-only", rev, pre).decode().split()}
    changed = {n[len(pre):] for n in git("log", "--no-merges", "--format=", "--name-only", f"{rev01}..{rev}", "--", pre).decode().split()}
    out = [f"lane {lane}: {f} listed but not in its tree at {rev[:9]}" for f in own if f not in have]
    out += [f"lane {lane}: {f} changed since 01's {rev01[:9]} but not listed" for f in sorted(changed & have) if f not in own]
    return out


def mirror(dest: Path, drop=(), i01: Path = None):
    """A loader home: 01's design-lab (``i01``, default PEER01) with its parity
    and overlay copied (minus the lanes in ``drop``) and everything else
    linked, so the loader takes 01's own folder as the base and lanes passed
    with --lanes on top."""
    i01 = i01 or PEER01
    dest.mkdir(parents=True)
    for e in i01.iterdir():
        if e.name in ("parity", "overlay", "__pycache__", "build", "tests"):
            continue
        (dest / e.name).symlink_to(e)
    shutil.copytree(i01 / "parity", dest / "parity", ignore=shutil.ignore_patterns("__pycache__"))
    shutil.copytree(i01 / "overlay", dest / "overlay")
    for lane in drop:
        mods = list((dest / "parity").glob(f"p{lane}_*.py"))
        if not mods:
            raise FileNotFoundError(f"01 has no lane {lane} module to replace")
        for f in mods:
            f.unlink()
        for rel in OWN.get(lane, ()):
            (dest / "overlay" / rel).unlink(missing_ok=True)


def lane_folder(dest: Path, checkout: Path, lane: str, own):
    """A --lanes folder holding only one lane module, copied from a lane's
    design-lab tree, with copies of that lane's own overlay files beside it
    (the loader copies them before 01's overlay, so they win)."""
    (dest / "parity").mkdir(parents=True)
    mods = list((checkout / "parity").glob(f"p{lane}_*.py"))
    if len(mods) != 1:
        raise FileNotFoundError(f"lane {lane}: expected one module in {checkout}/parity, found {len(mods)}")
    shutil.copy2(mods[0], dest / "parity" / mods[0].name)
    for rel in own:
        (dest / "overlay" / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(checkout / "overlay" / rel, dest / "overlay" / rel)
    return dest / "parity"


def fake_copy(root: Path):
    """In place: every module reading the global `ui` takes the fake host's,
    and engine and service modules reading `zeron` the fake service's (the
    window has none; required modules see no host globals under the luau CLI)."""
    shutil.copy2(HERE / "pan_ui.luau", root / "pan_ui.luau")
    shutil.copy2(HERE / "p08_fake.luau", root / "p08_fake.luau")
    for f in root.rglob("*.luau"):
        if f.name.startswith(FAKE_SKIP):
            continue
        text = f.read_text()
        head = ""
        up = os.path.relpath(root / "p08_fake", f.parent)
        up = up if up.startswith(".") else "./" + up
        if re.search(r"(?<![.\w])ui\b", text) and not re.search(r"^local ui\b", text, re.M):
            head += f'local ui = require("{up}").ui\n'
        # (the window has no global zeron: only engine and service code gets one)
        window = f.relative_to(root).parts[0] == "tab"
        if not window and re.search(r"(?<![.\w])zeron\b", text) and not re.search(r"^local zeron\b", text, re.M):
            head += f'local zeron = require("{up}").zeron\n'
        if head:
            f.write_text(head + text)


def applied_lanes(root: Path) -> list:
    """The lane module names the loader applied, in order."""
    data = json.loads((root.parent / "parity-applied.json").read_text())
    names = []

    def walk(v):
        if isinstance(v, dict):
            if isinstance(v.get("lane"), str):
                names.append(v["lane"])
            for x in v.values():
                walk(x)
        elif isinstance(v, list):
            for x in v:
                walk(x)
    walk(data)
    return names


def hook_problems(root: Path) -> list:
    """Required hooks missing or patched more than once, and lanes applied twice."""
    ids = [m.group(1) for m in (re.match(r"p(\d\d)_", n) for n in applied_lanes(root)) if m]
    out = [f"lane {i} applied {ids.count(i)} times" for i in sorted(set(ids)) if ids.count(i) > 1]
    for rel, text, lane in HOOKS:
        if lane in ids:
            n = (root / rel).read_text().count(text)
            if n != 1:
                out.append(f"{rel}: lane {lane}'s hook found {n} times: {text.strip()[:90]!r}")
    if "15" in ids and "08" in ids and (root / "engine/export.luau").read_text().count('require("./lab_shader").html_items(') < 1:
        out.append("engine/export.luau: lane 15's html_items hook missing")
    return out


class Combo08(unittest.TestCase):
    i01 = None  # (pinned trees: set by setUpClass; an importer may set tmp, base, mine)
    f08 = None
    mine = None

    @classmethod
    def setUpClass(cls):
        missing = [w for w, ok in (("the baseline assembly " + str(SRC), (SRC / "tab/canvas.luau").is_file()),
                                   ("luau", shutil.which("luau") is not None)) if not ok]
        if missing:
            raise RuntimeError("missing inputs: " + ", ".join(missing))
        cls.rev01, cls.rev12 = commit(REV01), commit(REV12)
        cls.rev08 = commit(REV08) if REV08 else None
        SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="p08-combo-", dir=SCRATCH))
        cls.i01 = extract(cls.rev01, ["design-lab"], cls.tmp / "a01") / "design-lab"
        m = re.search(r'^BASE_REV = "([0-9a-f]+)"', (cls.i01 / "parity/loader.py").read_text(), re.M)
        if not m:
            raise RuntimeError(f"no BASE_REV in 01's loader at {cls.rev01}")
        cls.revbase = commit(m.group(1))
        cls.base = extract(cls.revbase, ["design-lab/overlay"], cls.tmp / "base") / "design-lab/overlay"
        cls.i12 = extract(cls.rev12, ["design-lab/parity", "design-lab/overlay"], cls.tmp / "a12") / "design-lab"
        cls.f12 = lane_folder(cls.tmp / "lanes12", cls.i12, "12", OWN12)
        if cls.rev08:
            i08 = extract(cls.rev08, ["design-lab/parity", "design-lab/overlay"], cls.tmp / "a08") / "design-lab"
            cls.f08 = lane_folder(cls.tmp / "lanes08", i08, "08", OWN08)
        print(f"\ninputs: 01 {cls.rev01}, 12 {cls.rev12} (head12), base overlay {cls.revbase}, "
              f"08 {cls.rev08 or 'and 15 as 01 merged them'}; baseline {SRC}", file=sys.stderr)

    @classmethod
    def tearDownClass(cls):
        if os.environ.get("P08_KEEP"):
            print("kept", cls.tmp, file=sys.stderr)
            return
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def assemble(self, name, only=None, extra=(), drop=None):
        """Lane 01's loader over the baseline. Lane 08 comes from P08_REV08
        (or an importer's ``mine``) in place of 01's copy, else as 01 merged it."""
        lanes, drop = list(extra), list(drop or ())
        f08 = self.f08 or self.mine
        if f08:
            lanes.insert(0, f08)
            drop.append("08")
        home = self.tmp / f"home-{name}"
        mirror(home, drop, self.i01)
        out = self.tmp / f"out-{name}"
        cmd = [sys.executable, "-B", str(home / "parity/loader.py"), "--src", str(SRC), "--out", str(out),
               "--overlay-base", str(self.base)]
        for f in lanes:
            cmd += ["--lanes", str(f)]
        if only:
            cmd += ["--only", only]
        code, log = run(cmd)
        self.assertEqual(code, 0, log)
        shutil.rmtree(home)
        return out / "design-lab", log

    def hooks_ok(self, root, name):
        probs = hook_problems(root)
        self.assertEqual(probs, [], f"{name}: required hooks")
        print(f"{name}: lanes {' '.join(sorted({n[:3] for n in applied_lanes(root)}))}; every required hook once")

    def harness(self, root, variant):
        # (fonts and pictures are not needed here)
        for pat in ("*.ttf", "*.otf", "*.woff*", "*.png", "*.jpg"):
            for f in root.rglob(pat):
                f.unlink()
        applied = applied_lanes(root)
        has12 = any(n.startswith("p12_") for n in applied)
        has14 = any(n.startswith("p14_") for n in applied)
        if variant != "solo":
            self.assertTrue(has12 and has14, f"{variant}: lanes 12 and 14 must be applied")
        fake_copy(root)
        dest = root / "tab/p08_canvas_harness.luau"
        shutil.copy2(HERE / "p08_canvas_harness.luau", dest)
        code, out = run(["luau", str(dest), "-a", variant], cwd=root, timeout=300)
        print(out.strip())
        # (lane 08's Pen and HTML export checks with every lane of the variant)
        shutil.copy2(HERE / "p08_export_test.luau", root / "p08_export_test.luau")
        ecode, eout = run(["luau", "p08_export_test.luau"], cwd=root, timeout=300)
        print(f"{variant} {eout.strip()}")
        # (one Design in two tabs: the Shell's editor hooks, and lane 14's)
        shutil.copy2(HERE / "p08_twotab_harness.luau", root / "tab/p08_twotab_harness.luau")
        tcode, tout = run(["luau", "tab/p08_twotab_harness.luau"] + ([] if has14 else ["-a", "no14"]), cwd=root, timeout=300)
        print(f"{variant} " + "\n".join(l for l in tout.splitlines() if l.startswith(("FAIL", "twotab"))))
        clip = self.clip_suite(root, variant) if has12 else None
        if not os.environ.get("P08_KEEP"):
            shutil.rmtree(root.parent)
        self.assertEqual(code, 0, out)
        self.assertNotIn("FAIL", out)
        self.assertEqual(ecode, 0, eout)
        self.assertEqual(tcode, 0, tout)
        if has14:
            self.assertIn(", p14 4/4", tout, "the two-tab harness ran lane 14's checks")
        else:
            self.assertIn("(lane 14 not applied)", tout)
        if variant != "solo":
            self.assertIsNotNone(clip, "the clip suite ran")
            ccode, cout, mode = clip
            self.assertEqual(ccode, 0, cout)
            self.assertIn("RED CONTROL" if mode == "control" else "FINAL RETEST", cout)

    def clip_suite(self, root, variant):
        """Lab clips between two windows with lane 12's real modules. A lane 12
        that still decodes clips in the window (no JSON there) is the red
        control: its decode checks must fail with its known message.
        P08_CLIP_MODE=final forces the final retest."""
        media = (root / "tab/media_clipboard.luau").read_text()
        mode = os.environ.get("P08_CLIP_MODE") or ("control" if "zeron.json.decode" in media else "final")
        dest = root / "tab/p08_clip_harness.luau"
        shutil.copy2(HERE / "p08_clip_harness.luau", dest)
        code, out = run(["luau", str(dest), "-a", variant, mode], cwd=root, timeout=300)
        print(out.strip())
        return code, out, mode

    def test_own12(self):
        """OWN12 matches lane 12's tree at REV12 (p12_host and any later file)."""
        self.assertEqual(check_own("12", self.rev12, self.rev01, OWN12), [])

    def test_solo(self):
        root, _ = self.assemble("solo", only="01,08")
        self.hooks_ok(root, "solo")
        self.harness(root, "solo")

    def test_combo(self):
        root, log = self.assemble("combo")
        applied = applied_lanes(root)
        for lane in ("p04_", "p05_", "p08_", "p12_", "p13_", "p14_", "p15_", "p21_", "p22_", "p23_"):
            self.assertTrue(any(n.startswith(lane) for n in applied), f"{lane} not applied\n{log[-2000:]}")
        self.hooks_ok(root, "combo")
        self.harness(root, "combo")

    def test_head12(self):
        root, log = self.assemble("head12", extra=[self.f12], drop=("12",))
        mod = next((self.i12 / "parity").glob("p12_*.py")).name
        self.assertEqual(applied_lanes(root).count(mod), 1, log[-2000:])
        # lane 12's own files are REV12's, not 01's merged copies
        for rel in OWN12:
            self.assertEqual((root / rel).read_bytes(), (self.i12 / "overlay" / rel).read_bytes(),
                             f"{rel} is not lane 12's at {self.rev12[:9]}")
        self.hooks_ok(root, "head12")
        self.harness(root, "head12")

    def test_html15(self):
        """Lane 08's HTML polygon and include-stroke anchors behind lane 15's
        items hook with lane 23's normalizer, and with two stand-ins."""
        root, _ = self.assemble("html15")
        applied = applied_lanes(root)
        for lane in ("p15_", "p22_", "p23_"):
            self.assertTrue(any(n.startswith(lane) for n in applied), f"{lane} not applied")
        self.hooks_ok(root, "html15")
        self.assertTrue((root / "engine/shader_html.luau").is_file(), "lane 23's normalizer")
        outs = []
        for name in ("lane 23", "copying", "dropping"):
            if name in NORMALIZERS:
                (root / "engine/shader_html.luau").write_text(NORMALIZERS[name])
            shutil.copy2(HERE / "p08_export_test.luau", root / "p08_export_test.luau")
            code, out = run(["luau", "p08_export_test.luau"], cwd=root, timeout=300)
            outs.append(f"{name}: {out.strip()}")
            self.assertEqual(code, 0, out)
            self.assertIn("lane 22's SVG and PDF export checked", out)
            self.assertIn("26 passed, 0 failed", out)
        print("html15 " + "; ".join(outs))
        if not os.environ.get("P08_KEEP"):
            shutil.rmtree(root.parent)

    def test_removed_hook_fails(self):
        """Required hooks removed from a combo assembly are caught: by the hook
        check, and by the harness that needs them."""
        root, _ = self.assemble("mut")
        self.hooks_ok(root, "mut")
        shell, canvas = root / "tab/shell.luau", root / "tab/canvas.luau"
        shell_text, canvas_text = shell.read_text(), canvas.read_text()
        cut_editor = "\t\t\teditor = ext_ctx, -- (design-lab p08)\n"
        cut_route = "CanvasP08.ext_paste(source, k, nil, props.editor) or "
        shell.write_text(shell_text.replace(cut_editor, ""))
        probs = hook_problems(root)
        self.assertTrue(any("design-lab p08" in p for p in probs), f"the Shell's editor hook removed, not caught: {probs}")
        # (patched twice: caught too)
        shell.write_text(shell_text.replace("\t\tp08_release()\n", "\t\tp08_release()\n\t\tp08_release()\n"))
        probs2 = hook_problems(root)
        self.assertTrue(any("found 2 times" in p for p in probs2), f"a doubled hook, not caught: {probs2}")
        shell.write_text(shell_text)
        canvas.write_text(canvas_text.replace(cut_route, ""))
        probs3 = hook_problems(root)
        self.assertTrue(any("ext_paste" in p for p in probs3), f"the Canvas route removed, not caught: {probs3}")
        fake_copy(root)
        shutil.copy2(HERE / "p08_twotab_harness.luau", root / "tab/p08_twotab_harness.luau")
        code, out = run(["luau", "tab/p08_twotab_harness.luau"], cwd=root, timeout=300)
        fails = [l for l in out.splitlines() if l.startswith("FAIL")]
        print(f"removed hooks: hook check {probs[0]!r}; doubled {probs2[0]!r}; "
              f"Canvas route removed: two-tab harness exit {code}, {len(fails)} checks fail, e.g. {fails[:1]}")
        self.assertNotEqual(code, 0, "the two-tab harness passes without the Canvas route")
        if not os.environ.get("P08_KEEP"):
            shutil.rmtree(root.parent)


if __name__ == "__main__":
    unittest.main()
