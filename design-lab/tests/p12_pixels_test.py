"""Lane 12 pixel regression: cropped, mirrored and turned pictures in the real HTML export.

Applies lanes 01 and 12 to a private copy of an assembled plugin, runs the real exporter on one
picture per case (tests/p12_pixels.luau), renders the HTML in headless Chromium over a magenta
page (tests/p12_chromium.py: the ELF binary, never a launcher script; a private disposable HOME
and allowlisted environment; sandbox on; no extensions; host names resolve to nothing), and checks which quadrant of a 200 x 100 fixture
(red top left, blue top right, green bottom left, yellow bottom right) shows at known points.
Offline: no Zeron engine, window or network. Run from the repo root:
    python3 -B design-lab/tests/p12_pixels_test.py [--src ASSEMBLED_PLUGIN]
Scratch goes under $DEVTMP (never /tmp) and is removed after.
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "tests"))
import p12_chromium  # noqa: E402
DEFAULT_SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
SRC = Path(os.environ.get("P12_SRC", DEFAULT_SRC))

RED, BLUE, GREEN, YELLOW, PAGE = (255, 0, 0), (0, 0, 255), (0, 160, 0), (255, 200, 0), (255, 0, 255)
CELL = 240  # each case sits in its own cell, top left at (col * CELL, row * CELL)

# case -> [(x, y, colour)] inside the case's box
EXPECT = {
    "plain": [(50, 25, RED), (150, 25, BLUE), (50, 75, GREEN), (150, 75, YELLOW)],
    # the picture's right half, filling a 200 x 100 box: scaled 2x, its middle rows
    "right_cover": [(30, 30, BLUE), (170, 30, BLUE), (30, 70, YELLOW), (170, 70, YELLOW)],
    # Fit: the 100 x 100 crop centred, nothing beside it
    "right_fit": [(25, 50, PAGE), (175, 50, PAGE), (100, 25, BLUE), (100, 75, YELLOW)],
    "right_stretch": [(20, 25, BLUE), (180, 25, BLUE), (20, 75, YELLOW), (180, 75, YELLOW)],
    "mirror": [(50, 25, BLUE), (150, 25, RED), (50, 75, YELLOW), (150, 75, GREEN)],
    # a quarter turn clockwise: red top right, green top left, yellow bottom left, blue bottom right
    "turn": [(25, 50, GREEN), (75, 50, RED), (25, 150, YELLOW), (75, 150, BLUE)],
    "turn_fit": [(25, 100, PAGE), (175, 100, PAGE), (75, 50, GREEN), (125, 50, RED), (75, 150, YELLOW), (125, 150, BLUE)],
    # the turn is clipped to the rounded box: its corner shows the page
    "mirror_round": [(3, 3, PAGE), (197, 97, PAGE), (60, 30, BLUE), (140, 30, RED)],
}


def fixture(path):
    from PIL import Image
    im = Image.new("RGB", (200, 100))
    px = im.load()
    for y in range(100):
        for x in range(200):
            px[x, y] = (RED if x < 100 else BLUE) if y < 50 else (GREEN if x < 100 else YELLOW)
    im.save(path)


def close(a, b, tol=12):
    return all(abs(int(x) - int(y)) <= tol for x, y in zip(a[:3], b))


class Pixels(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not (SRC / "zeron-plugin.json").is_file():
            raise unittest.SkipTest(f"no assembled plugin at {SRC}")
        if not shutil.which("luau"):
            raise unittest.SkipTest("no luau")
        cls.browser = p12_chromium.chromium_binary()
        if not cls.browser:
            raise unittest.SkipTest("no Chromium binary")
        try:
            import PIL  # noqa: F401
        except ImportError:
            raise unittest.SkipTest("no Pillow")
        SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="p12-pixels-", dir=SCRATCH))
        out = cls.tmp / "out"
        r = subprocess.run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(SRC), "--out", str(out),
                            "--only", "01,12"], capture_output=True, text=True)
        if r.returncode != 0:
            raise AssertionError("loader failed:\n" + r.stdout + r.stderr)
        root = out / "design-lab"
        shutil.copy(HERE / "tests/p12_pixels.luau", root / "p12_pixels.luau")
        r = subprocess.run(["luau", "p12_pixels.luau"], capture_output=True, text=True, cwd=root)
        if r.returncode != 0:
            raise AssertionError("export failed:\n" + r.stdout + r.stderr)
        cls.html = {}
        for line in r.stdout.splitlines():
            name, _, html = line.partition("\t")
            cls.html[name] = html
        page = cls.tmp / "page"
        page.mkdir()
        fixture(page / "quad.png")
        cols = 4
        cells = []
        cls.at = {}
        for i, name in enumerate(EXPECT):
            col, row = i % cols, i // cols
            cls.at[name] = (col * CELL, row * CELL)
            body = cls.html[name].replace("media:quad", "quad.png")
            cells.append(f'<div style="position:absolute;left:{col * CELL}px;top:{row * CELL}px">{body}</div>')
        rows = (len(EXPECT) + cols - 1) // cols
        (page / "index.html").write_text(
            '<!DOCTYPE html><html><head><meta charset="utf-8"></head>'
            '<body style="margin:0;background:#ff00ff">' + "".join(cells) + "</body></html>")
        shot = cls.tmp / "shot.png"
        home = cls.tmp / "browser-home"
        home.mkdir()
        argv = p12_chromium.screenshot_command(cls.browser, home, (page / "index.html").as_uri(), shot, cols * CELL, rows * CELL)
        r = subprocess.run(argv, env=p12_chromium.private_env(home), cwd=home, stdin=subprocess.DEVNULL,
                           capture_output=True, text=True, timeout=120)
        if not shot.is_file():
            raise AssertionError("no screenshot:\n" + r.stdout + r.stderr)
        from PIL import Image
        cls.img = Image.open(shot).convert("RGB")

    @classmethod
    def tearDownClass(cls):
        if getattr(cls, "tmp", None):
            shutil.rmtree(cls.tmp, ignore_errors=True)

    def check(self, name):
        ox, oy = self.at[name]
        px = self.img.load()
        for x, y, want in EXPECT[name]:
            got = px[ox + x, oy + y]
            self.assertTrue(close(got, want), f"{name} at ({x},{y}): got {got}, want {want}\n{self.html[name]}")

    def test_uncropped_picture_unchanged(self):
        self.check("plain")

    def test_upright_crop_in_every_mode(self):
        for name in ("right_cover", "right_fit", "right_stretch"):
            self.check(name)

    def test_mirrored_crop(self):
        self.check("mirror")
        self.assertIn("matrix(", self.html["mirror"], "drawn as a layer with its matrix")

    def test_turned_crop_keeps_its_aspect(self):
        self.check("turn")

    def test_turned_fit_crop_is_letterboxed(self):
        self.check("turn_fit")

    def test_turned_crop_clips_to_rounded_corners(self):
        self.check("mirror_round")

    def test_upright_crops_stay_css_backgrounds(self):
        for name in ("plain", "right_cover", "right_fit", "right_stretch"):
            self.assertNotIn("matrix(", self.html[name], name)


class Launcher(unittest.TestCase):
    """The browser start itself, checked without starting it."""

    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="p12-launcher-", dir=SCRATCH))

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_a_launcher_script_is_refused_even_as_an_override(self):
        script = self.tmp / "chromium"
        script.write_text("#!/bin/sh\nexec /usr/lib/chromium/chromium \"$@\"\n")
        script.chmod(0o755)
        self.assertFalse(p12_chromium.is_elf_executable(script))
        with self.assertRaises(RuntimeError):
            p12_chromium.chromium_binary(str(script))
        link = self.tmp / "link"
        link.symlink_to(script)
        with self.assertRaises(RuntimeError):
            p12_chromium.chromium_binary(str(link))
        with self.assertRaises(RuntimeError):
            p12_chromium.chromium_binary(str(self.tmp / "missing"))

    def test_the_binary_found_is_an_elf_executable(self):
        b = p12_chromium.chromium_binary()
        if not b:
            self.skipTest("no Chromium binary")
        self.assertTrue(p12_chromium.is_elf_executable(b))
        self.assertNotEqual(b, "/usr/bin/chromium", "never the distribution's launcher script")

    def test_environment_is_allowlisted_and_private(self):
        env = p12_chromium.private_env(self.tmp / "home")
        self.assertEqual(set(env), {"PATH", "HOME", "LANG", "TZ", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"})
        for k in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"):
            self.assertTrue(Path(env[k]).resolve().is_relative_to(self.tmp.resolve()), k)
        for k in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "http_proxy", "CHROMIUM_USER_FLAGS"):
            self.assertNotIn(k, env)

    def test_arguments_keep_the_sandbox_and_stay_offline(self):
        argv = p12_chromium.screenshot_command("/usr/lib/chromium/chromium", self.tmp, (self.tmp / "p.html").as_uri(), self.tmp / "s.png", 10, 10)
        self.assertNotIn("--no-sandbox", argv)
        self.assertFalse(any("disable-setuid-sandbox" in a for a in argv))
        self.assertIn("--disable-extensions", argv)
        self.assertIn("--host-resolver-rules=MAP * ~NOTFOUND", argv)
        self.assertIn(f"--user-data-dir={self.tmp / 'profile'}", argv)
        with self.assertRaises(ValueError):
            p12_chromium.screenshot_command("/usr/lib/chromium/chromium", self.tmp, "https://example.com/", self.tmp / "s.png", 10, 10)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--src")
    args, rest = ap.parse_known_args()
    if args.src:
        SRC = Path(args.src)
    unittest.main(argv=[sys.argv[0], "-v", *rest])
