#!/usr/bin/env python3
"""font_patch.py on a scratch copy of the assembled plugin, with synthetic fonts.

    python3 -B design-lab/tests/font_patch_test.py

Needs design-lab/build/design-lab (or DESIGN_LAB_PLUGIN). The Luau runtime
check runs when `luau` is on PATH. Scratch goes to $DEVTMP or ~/Documents/dev/tmp.
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
sys.path[:0] = [str(HERE), str(LAB)]
from font_support import make_font  # noqa: E402
import font_patch  # noqa: E402
from build import patch  # noqa: E402

BUILD = Path(os.environ.get("DESIGN_LAB_PLUGIN") or LAB / "build/design-lab")
SCRATCH = Path(os.environ.get("DEVTMP") or Path.home() / "Documents/dev/tmp")
SYSTEM_INTER_SANS = Path("/usr/share/fonts/fake-lab-test/InstSans.ttf")  # never read: faces are given


def copy_plugin(dest):
    for rel in ("service.luau", "init.luau"):
        shutil.copy(BUILD / rel, dest / rel)
    for sub in ("engine", "tab"):
        (dest / sub).mkdir()
        for f in (BUILD / sub).glob("*.luau"):
            shutil.copy(f, dest / sub / f.name)
    unpatch(dest)


GOOGLE_SENTENCE = ("or any Google Fonts family. `Fonts()` lists those ready now; a Google family not listed is fetched "
                   "after the call that first uses it (its text measures in Geist in that call, and the result's "
                   "`fonts` says so), so use a new family first on one small thing, then build and measure. A family "
                   "Google doesn't have draws in Geist, with a warning.")


def unpatch(root):
    """The build may already contain font_patch's changes (build.py runs it): undo them so the
    copy is what integrate sees during assembly."""
    svc = root / "service.luau"
    if "Webfonts.bundled()" not in svc.read_text():
        return
    w = root / "engine/webfonts.luau"
    text = w.read_text()
    if "-- Design Lab: fonts from this computer" in text:  # (older builds kept the stub before it)
        text = text.replace(font_patch.STUB, "")
        i = text.index("-- Design Lab: fonts from this computer")
        j = text.index("function M.wanted(")
        text = text[:i] + font_patch.STUB + text[j:]
    w.write_text(text)
    text = svc.read_text()
    text = text.replace(font_patch.SERVICE_FONTS_AFTER, font_patch.SERVICE_FONTS_BEFORE)
    text = text.replace("isn't installed or in Design Lab's local fonts; its text draws in Geist",
                        "isn't a Google Fonts family Design could fetch; its text draws in Geist")
    text = text.replace('note = "loaded from local fonts during this call: ',
                        'note = "fetched from Google Fonts during this call: ')
    svc.write_text(text)
    a = root / "tab/assets.luau"
    a.write_text(a.read_text().replace(font_patch.ASSETS_AFTER, font_patch.ASSETS_BEFORE))
    g = root / "engine/guide_text.luau"
    text = g.read_text()
    i = text.index("or a family from Design Lab's local fonts.")
    g.write_text(text[:i] + GOOGLE_SENTENCE + text[text.index("\n", i):])
    (root / "engine/font_catalog.luau").unlink(missing_ok=True)


@unittest.skipUnless((BUILD / "engine/webfonts.luau").is_file(), "no assembled plugin")
class FontPatchTest(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="font-patch-test-", dir=SCRATCH))
        self.root = self.tmp / "plugin"
        self.root.mkdir()
        copy_plugin(self.root)
        self.cache = self.tmp / "cache"
        for fam, weights in (("Inter", (400, 700)), ("Geist", (300, 400, 800)), ("Broken Sans", (400,))):
            for w in weights:
                f = self.cache / "google" / font_patch.slug(fam) / f"{font_patch.slug(fam)}-{w}.ttf"
                f.parent.mkdir(parents=True, exist_ok=True)
                f.write_bytes(make_font(fam, w, typo=(800, -200, 100) if fam == "Inter" else None))
        self.home = self.tmp / "homefonts"
        self.home.mkdir()
        (self.home / "Poppins-Regular.ttf").write_bytes(make_font("Poppins", 400))
        (self.home / "Fancy.ttf").write_bytes(make_font("Fancy Script", 400))
        self.machine = [
            (SYSTEM_INTER_SANS, [dict(family="Inst Sans", weight=400, italic=False, lh=1.25, variable=False)]),
            (self.home / "Poppins-Regular.ttf", font_patch.read_faces(self.home / "Poppins-Regular.ttf")),
            (self.home / "Fancy.ttf", font_patch.read_faces(self.home / "Fancy.ttf")),
        ]

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def run_integrate(self, **kw):
        # installed faces come from self.machine (read_faces on the fake system path finds nothing)
        orig = font_patch.read_faces
        given = {str(p): faces for p, faces in self.machine}
        font_patch.read_faces = lambda p: given[str(p)] if str(p) in given else orig(p)
        try:
            kw.setdefault("budget_mb", 10)
            return font_patch.integrate(self.root, patch, cache=self.cache, assets=[self.tmp / "no-assets"],
                                        files=[p for p, _ in self.machine], quiet=True, **kw)
        finally:
            font_patch.read_faces = orig

    def test_read_faces_and_metrics(self):
        f = self.cache / "google/inter/inter-400.ttf"
        [face] = font_patch.read_faces(f)
        self.assertEqual((face["family"], face["weight"], face["italic"]), ("Inter", 400, False))
        self.assertEqual(face["lh"], 1.1)  # typo metrics: (800 + 200 + 100) / 1000
        g = self.tmp / "g.ttf"
        g.write_bytes(make_font("Geist Mono", 300, italic=True))
        [face] = font_patch.read_faces(g)
        self.assertEqual((face["family"], face["weight"], face["italic"], face["lh"]), ("Geist Mono", 300, True, 1.15))
        self.assertEqual(font_patch.read_faces(self.tmp / "missing.ttf"), [])

    def test_integrate_copies_names_and_patches(self):
        s = self.run_integrate()
        copied = {(c["family"], c["weight"]) for c in s["copied"]}
        self.assertIn(("Geist", 800), copied)
        self.assertNotIn(("Geist", 400), copied, "the app has Geist 400")
        self.assertIn(("Poppins", 400), copied, "a common family in the home folder is copied")
        self.assertNotIn(("Fancy Script", 400), copied, "other home fonts stay out")
        self.assertEqual(s["installed_families"], 1)
        for c in s["copied"]:
            self.assertTrue((self.root / c["file"]).is_file())
        cat = (self.root / "engine/font_catalog.luau").read_text()
        self.assertIn('["inst sans"] = { family = "Inst Sans", lh = 1.25, native = { 400 }', cat)
        self.assertIn('["geist"] = { family = "Geist", lh = 1.3, native = { 400, 500, 600, 700 }, native_italic = { 400 }', cat)
        self.assertIn('file = "fonts/lab/inter-700.ttf"', cat)
        svc = (self.root / "service.luau").read_text()
        self.assertIn("Webfonts.bundled()", svc)
        self.assertIn("file = k.file", svc)
        self.assertNotIn("Google Fonts family Design could fetch", svc)
        self.assertIn("ui.load_font, f.file", (self.root / "tab/assets.luau").read_text())
        guide = (self.root / "engine/guide_text.luau").read_text()
        self.assertIn("Design Lab's local fonts", guide)
        self.assertNotIn("or any Google Fonts family", guide)
        self.assertIn("Local fonts here include Geist, Inter, Poppins", guide)
        for f in self.root.rglob("*.luau"):
            self.assertNotIn("zeron.fetch(", f.read_text(), f)

    def test_budget_keeps_geist_first(self):
        one = len(make_font("Geist", 300))
        s = self.run_integrate(budget_mb=(one * 2 + 10) / 1048576)
        self.assertEqual([(c["family"], c["weight"]) for c in s["copied"]], [("Geist", 300), ("Geist", 800)])
        self.assertIn(("Inter", 400), {(c["family"], c["weight"]) for c in s["skipped"]})

    def test_register_mode_copies_nothing_from_cache(self):
        s = self.run_integrate(register=True)
        self.assertEqual([c["source"] for c in s["copied"]], ["home"])
        cat = (self.root / "engine/font_catalog.luau").read_text()
        self.assertIn('["inter"] = { family = "Inter", lh = 1.1, native = { 400, 700 }', cat)
        conf = font_patch.fontconfig(self.tmp / "profile", self.cache)
        text = conf.read_text()
        self.assertIn(f"<dir>{self.cache.resolve()}</dir>", text)
        self.assertIn("<include", text)

    def test_static_face_gets_its_family(self):
        d = self.cache / "google/poppins"
        d.mkdir(parents=True)
        (d / "poppins-500.ttf").write_bytes(make_font("Poppins Medium", 500))
        (d / "meta.json").write_text('{"family": "Poppins"}')
        s = self.run_integrate()
        [c] = [c for c in s["copied"] if c["weight"] == 500 and c["family"] == "Poppins" and c["source"] == "cache"]
        [face] = font_patch.read_faces(self.root / c["file"])
        self.assertEqual((face["family"], face["weight"]), ("Poppins", 500))
        self.assertEqual(font_patch.base_family("DM Mono Medium"), "DM Mono")
        self.assertEqual(font_patch.base_family("Inter Display"), "Inter Display")
        self.assertEqual(font_patch.base_family("Archivo Black", "Archivo Black"), "Archivo Black")
        s = self.run_integrate_again(register=True)
        self.assertIn(("Poppins", 500, "cache"), {(c["family"], c["weight"], c["source"]) for c in s["copied"]})

    def run_integrate_again(self, **kw):
        shutil.rmtree(self.root)
        self.root.mkdir()
        copy_plugin(self.root)
        return self.run_integrate(**kw)

    @unittest.skipUnless(shutil.which("luau"), "no luau")
    def test_unwrap_is_deterministic(self):
        # a WOFF unwrapped on two builds a while apart gives the same bytes (no fresh head.modified)
        try:
            from fontTools.ttLib import TTFont
            from fontTools.ttLib.tables import _h_e_a_d
        except ImportError:
            self.skipTest("fontTools not installed")
        src = next((p for d in ("/usr/share/fonts",) for p in sorted(Path(d).rglob("*.ttf"))), None)
        if src is None:
            self.skipTest("no system TrueType font to wrap")
        woff = self.tmp / "Face.woff"
        f = TTFont(str(src))
        f.flavor = "woff"
        f.save(str(woff))
        first = font_patch.unwrap(woff, self.tmp / "a").read_bytes()
        now = _h_e_a_d.timestampNow
        _h_e_a_d.timestampNow = lambda: now() + 86400
        try:
            second = font_patch.unwrap(woff, self.tmp / "b").read_bytes()
        finally:
            _h_e_a_d.timestampNow = now
        self.assertEqual(first, second)

    def test_runtime(self):
        self.run_integrate()
        shutil.copy(HERE / "font_runtime_test.luau", self.root / "font_runtime_test.luau")
        r = subprocess.run(["luau", "font_runtime_test.luau"], cwd=self.root, capture_output=True, text=True, timeout=120)
        sys.stdout.write(r.stdout[-4000:] + r.stderr[-4000:])
        self.assertEqual(r.returncode, 0)
        self.assertIn("all checks passed", r.stdout)


if __name__ == "__main__":
    unittest.main()
