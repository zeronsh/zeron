"""Lane 12 crops in Export.html beside lanes 11 (meshes), 15 (shader effects) and 23, offline.

Three private assemblies of lane 01's integration (tests/p12_assemble.py, P12_I01): 01+12;
01+12+15+23; 01+11+12+15+23 (11 and 15 at their ready commits; 23 as 01 integrated it, checked
equal to its 957ce36ff). In each, tests/p12_export_mix.luau runs the real Export.html in page and
fragment mode over upright, turned, mirrored and Fit crops inside a layer with a shader effect and
beside it, next to an uncropped sibling and two mesh-filled ones. The crop CSS and layers must match
01+12 (whose pixels tests/p12_pixels_test.py checks) and the expected values. Meshes get lane 11's
layer in their own box; without 11 they keep their box and turn but no paint (11's known gap).
No browser, engine or UI.

    python3 -B design-lab/tests/p12_export_mix_test.py

P12_I01, P12_REV11, P12_REV15, P12_REV23 override the commits; P12_KEEP=1 keeps the scratch folder.
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import p12_assemble as A  # noqa: E402

REV11 = os.environ.get("P12_REV11", "d00c643b7")
REV15 = os.environ.get("P12_REV15", "c07cefc6e")
REV23 = os.environ.get("P12_REV23", "957ce36ff")  # checked to be what 01's integration holds
VARIANTS = {
    "base": ({"12": None}, "01,12"),
    "no11": ({"12": None, "15": REV15}, "01,12,15,23"),
    "with11": ({"11": REV11, "12": None, "15": REV15}, "01,11,12,15,23"),
}
# element -> the crop it must export (upright: the background; turned: the layer's matrix)
WANT = {
    "inright": 'url("images/quad.png") -200px -50px / 400px 200px no-repeat',
    "right": 'url("images/quad.png") -200px -50px / 400px 200px no-repeat',
    "fit": 'url("images/quad.png") -50px 0px / 200px 100px no-repeat',
    "plain": 'url("images/quad.png") center / cover no-repeat',
}
LAYERS = {"inturn": "matrix(0,1,-1,0,100,0)", "turn": "matrix(0,1,-1,0,100,0)", "mirror": "matrix(-1,0,0,1,200,0)",
          "turnfit": "matrix(0,1,-1,0,100,0)"}


def rule(html: str, cls: str) -> str:
    m = re.search(r"\.n-" + re.escape(cls) + r" \{([^}]*)\}", html)
    return m.group(1) if m else ""


def element(html: str, cls: str) -> str:
    """The element's markup up to the next element of the export's own classes."""
    i = html.find(f'class="n-{cls}"')
    if i < 0:
        return ""
    j = html.find('class="n-', i + 1)
    return html[i:j if j > 0 else len(html)]


def crop_signature(html: str) -> dict:
    out = {}
    for cls in list(WANT) + list(LAYERS):
        bg = re.search(r"background: ([^;]*);", rule(html, cls))
        out[cls] = (bg.group(1) if bg else None, re.findall(r"matrix\([^)]*\)", element(html, cls)),
                    "content-box" in rule(html, cls))
    return out


@unittest.skipUnless(A.ready(), "no assembled plugin, lane 01 checkout or luau")
class ExportMix(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        A.SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="p12-mix-", dir=A.SCRATCH))
        cls.html = {}
        cls.exports = {}
        for name, (swap, only) in VARIANTS.items():
            root = A.assemble(cls.tmp / name, swap, only)
            cls.exports[name] = (root / "engine/export.luau").read_text()
            shutil.copy2(HERE / "p12_export_mix.luau", root / "engine/p12_export_mix.luau")
            r = subprocess.run(["luau", "p12_export_mix.luau"], cwd=root / "engine", capture_output=True, text=True, timeout=300)
            if r.returncode != 0:
                raise AssertionError(f"{name}: export failed\n{r.stdout}{r.stderr}")
            cases = {}
            for line in r.stdout.splitlines():
                case, _, html = line.partition("\t")
                if html:
                    cases[case] = html
            cls.html[name] = cases

    @classmethod
    def tearDownClass(cls):
        if os.environ.get("P12_KEEP"):
            print("kept", cls.tmp)
            return
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_hooks_all_present(self):
        for name, src in self.exports.items():
            self.assertEqual(src.count('require("./image_crop").export_sizes(doc, opts, screens)'), 2, name)
            self.assertIn("(lane 12)", src, name)
        for name in ("no11", "with11"):
            self.assertEqual(self.exports[name].count('require("./lab_shader").html_items('), 2, name)
        self.assertIn('require("./mesh_scene").begin(opts)', self.exports["with11"])
        self.assertNotIn('require("./mesh_scene").begin(opts)', self.exports["no11"])

    def test_crops_match_expected_in_every_assembly_and_mode(self):
        for name, cases in self.html.items():
            for case in ("page", "fragment", "fragment_no_effect", "page_full_map"):
                sig = crop_signature(cases[case])
                for cls, bg in WANT.items():
                    self.assertEqual(sig[cls][0], bg, f"{name} {case} {cls}")
                    self.assertEqual(sig[cls][1], [], f"{name} {case} {cls}: no layer for an upright crop")
                for cls, m in LAYERS.items():
                    self.assertIn(m, sig[cls][1], f"{name} {case} {cls}: {element(cases[case], cls)[:400]}")
                    self.assertIsNone(sig[cls][0], f"{name} {case} {cls}: a turned crop is no background")
                self.assertTrue(sig["fit"][2], f"{name} {case}: the Fit crop clips to its content box")

    def test_crops_identical_to_lanes_01_and_12_alone(self):
        for name in ("no11", "with11"):
            for case in ("page", "fragment", "fragment_no_effect", "page_full_map", "page_still"):
                if case not in self.html[name]:
                    continue
                ref = self.html["base"].get(case) or self.html["base"]["page"]
                self.assertEqual(crop_signature(self.html[name][case]), crop_signature(ref), f"{name} {case}")

    def test_siblings_layers_and_urls_kept(self):
        for name, cases in self.html.items():
            for case, html in cases.items():
                self.assertIn('class="n-sibling"', html, f"{name} {case}")
                self.assertIn('class="n-card"', html, f"{name} {case}")
                self.assertNotIn("~fx", html, f"{name} {case}: no shader output layer as a node")
                self.assertNotIn("img:", html, f"{name} {case}: urls stay as written (sizes only reach the scene)")
                self.assertNotIn("missing:", html, f"{name} {case}")
                # all eight pictures, inside the effect's layer and beside it
                self.assertEqual(html.count("images/quad.png"), 8, f"{name} {case}")

    def test_meshes_beside_and_inside_the_effect(self):
        geo = re.compile(r"(left|top|width|height|transform): [^;]*;")
        for name, cases in self.html.items():
            for case, html in cases.items():
                for cls, box in (("meshy", "100x200"), ("inmesh", "80x200")):
                    self.assertIn(f'class="n-{cls}"', html, f"{name} {case}")
                    got = [m.group(0) for m in geo.finditer(rule(html, cls))]
                    ref = [m.group(0) for m in geo.finditer(rule(self.html["base"][case], cls))]
                    self.assertEqual(got, ref, f"{name} {case} {cls}: the same box and turn")
                    has = re.search(r"/\*mesh:[0-9a-f]+@" + box + r"\*/url\(\"data:image/png;base64,", rule(html, cls))
                    if name == "with11":
                        self.assertIsNotNone(has, f"{name} {case} {cls}: lane 11's layer in the element's own box")
                    else:
                        # lane 11's known gap without it: 01's export has no mesh paint and no stand-in
                        self.assertIsNone(has, f"{name} {case} {cls}")
                self.assertIn("rotate(-30deg)", rule(html, "meshy"), f"{name} {case}")

    def test_lane_23_as_integrated_is_957ce36ff(self):
        base01 = A.rev01()
        paths = [n for n in A.git("ls-tree", "--name-only", REV23, "design-lab/parity/").decode().split()
                 if re.match(r"design-lab/parity/p23_.*\.py$", n)]
        # (the extension registries parity_ext are shared: 01 merges every lane's entries there)
        paths += ["design-lab/overlay/" + rel for rel in A.own_files("23", REV23, A.REV_BASE)
                  if not rel.endswith("/parity_ext.luau")]
        self.assertTrue(paths)
        self.assertIn("design-lab/overlay/engine/shader_html.luau", paths)
        r = subprocess.run(["git", "-C", str(A.REPO), "diff", "--quiet", REV23, base01, "--", *paths])
        self.assertEqual(r.returncode, 0, f"lane 23's files differ between {REV23} and {base01}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
