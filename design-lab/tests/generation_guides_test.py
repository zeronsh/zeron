#!/usr/bin/env python3
"""generation_guides.py on a scratch copy of the assembled plugin's guides.

    python3 -B design-lab/tests/generation_guides_test.py

The integration cases need design-lab/build/design-lab (or DESIGN_LAB_PLUGIN)
built without this patch. Luau checks run when luau/luau-compile are on PATH.
Scratch goes to $DEVTMP or ~/Documents/dev/tmp.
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
LAB = HERE.parent
sys.path[:0] = [str(LAB)]
import generation_guides as gg  # noqa: E402
from build import patch  # noqa: E402

BUILD = Path(os.environ.get("DESIGN_LAB_PLUGIN") or LAB / "build/design-lab")
SCRATCH = Path(os.environ.get("DEVTMP") or Path.home() / "Documents/dev/tmp")
LUAU, COMPILE = shutil.which("luau"), shutil.which("luau-compile")


VU = "dfd8ab06325f1c3d3d519c20000ceb9eaf103eb4"


def unadapted(plugin):
    """A plugin tree whose packed guides predate generation_guides."""
    catalog = plugin / "catalog.luau"
    if not catalog.is_file():
        return False
    m = re.search(r'id="guide/out-skills-pen-dev-execute".*?body="(b[0-9a-f]+)"', catalog.read_text())
    return bool(m) and 'Generate(type: "stock"' in gg.read_blob(plugin / "engine/pack", m[1])


GUIDES = next((p for p in (BUILD, LAB / "build/check") if unadapted(p)), None)


def core_text():
    """The core guide as build.py leaves it before integrate()."""
    f = BUILD / "engine/guide_text.luau"
    if f.is_file() and "### Without images" in f.read_text():
        return f.read_text()
    try:
        text = subprocess.run(["git", "-C", str(LAB / "build/vu"), "show", f"{VU}:engine/guide_text.luau"],
                              capture_output=True, text=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError):
        return None
    return text.replace("M.CORE = [[", "M.CORE = [[\n" + (LAB / "workflow.md").read_text() + "\n", 1)


CORE = core_text()


def copy_guides(dest):
    """guide_text, catalog and the pack modules guide rows use."""
    (dest / "engine/pack").mkdir(parents=True)
    (dest / "engine/guide_text.luau").write_text(CORE)
    catalog = (GUIDES / "catalog.luau").read_text()
    (dest / "catalog.luau").write_text(catalog)
    for m in gg.ROW.finditer(catalog):
        for f in (GUIDES / "engine/pack").glob(m[2] + "*.luau"):
            shutil.copy(f, dest / "engine/pack" / f.name)


def compiles(path):
    return subprocess.run([COMPILE, "--text", str(path)], capture_output=True, text=True)


class Scratch(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.dir = Path(tempfile.mkdtemp(prefix="lab-gen-guides-", dir=SCRATCH))
        self.addCleanup(shutil.rmtree, self.dir, True)


@unittest.skipUnless(GUIDES and CORE, "needs unadapted packed guides (build/check or build/design-lab) and build/vu")
class Integrate(Scratch):
    def setUp(self):
        super().setUp()
        self.root = self.dir / "design-lab"
        copy_guides(self.root)
        self.before = (self.root / "engine/guide_text.luau").read_text()
        gg.integrate(self.root, patch)
        self.core = (self.root / "engine/guide_text.luau").read_text()
        self.catalog = (self.root / "catalog.luau").read_text()
        self.guides = {m[1]: gg.read_blob(self.root / "engine/pack", m[2]) for m in gg.ROW.finditer(self.catalog)}

    def test_core_has_no_contradictions(self):
        self.assertIsNone(gg.INCOMPATIBLE.search(self.core))
        self.assertIn("### Imagery", self.core)
        self.assertNotIn("example.com/photos", self.core)
        self.assertIn('Generate(FindByName("Photo", G.hero),', self.core)

    def test_version_is_derived_and_stable(self):
        old = int(re.search(r"^M\.VERSION = (\d+)$", self.before, re.M)[1])
        new = int(re.search(r"^M\.VERSION = (\d+)$", self.core, re.M)[1])
        self.assertGreater(new, old)
        self.assertIn(f"Guide version {new}.", self.core)
        self.assertEqual(gg.bump_version(self.root), new)  # same content, same version
        f = self.root / "engine/guide_text.luau"
        f.write_text(f.read_text().replace("### Imagery", "### Imagery and art"))
        self.assertNotEqual(gg.bump_version(self.root), new)

    def test_packed_guides(self):
        self.assertEqual(self.guides["guide/out-skills-pen-dev-generate"], gg.adapt("guide/out-skills-pen-dev-generate", gg.GENERATE_MD, "out/skills/pen-dev/generate.md"))
        self.assertIn("design_svg({did, target, expectedVersion, svg})", self.guides["guide/out-skills-pen-dev-generate"])
        self.assertTrue(self.guides["guide/pen-dev"].split("\n---\n", 1)[1].lstrip().startswith("> " + gg.NOTE))
        execute = self.guides["guide/out-skills-pen-dev-execute"]
        self.assertIn('function Generate(nodeId: string, prompt: string, kind: "image" | "svg")', execute)
        self.assertNotIn("get_app_state` lists `Generate`", execute)
        self.assertIn('Generate(heroId, "Wall of paper tickets', self.guides["guide/out-skills-pen-dev-guide-whiteboard-example"])
        self.assertIn('Generate(frameId, prompt, "svg")', self.guides["guide/out-skills-pen-dev-guide-logo"])
        self.assertNotIn("with `get_style`", self.guides["guide/out-skills-pen-dev-new-design"])
        self.assertNotIn("`get_style()` lists", self.guides["guide/pen-dev"])
        for ident, text in self.guides.items():
            self.assertIsNone(gg.INCOMPATIBLE.search(text), ident)
            for target in re.findall(r"\]\((guide/[^)\s]+)\)", text):
                self.assertIn(target, self.guides, f"{ident} links {target}")

    def test_untouched_guides_keep_their_modules(self):
        old = {m[1]: m[2] for m in gg.ROW.finditer((GUIDES / "catalog.luau").read_text())}
        new = {m[1]: m[2] for m in gg.ROW.finditer(self.catalog)}
        self.assertEqual(old.keys(), new.keys())
        self.assertEqual(old["guide/pencil-skills-better-accessibility-license"], new["guide/pencil-skills-better-accessibility-license"])
        self.assertNotEqual(old["guide/pen-dev"], new["guide/pen-dev"])
        rest = self.catalog.replace("\n", "")
        self.assertEqual(rest.count('kind="guide"'), (GUIDES / "catalog.luau").read_text().replace("\n", "").count('kind="guide"'))

    def test_adapt_is_idempotent(self):
        for m in gg.ROW.finditer(self.catalog):
            ident, path = m[1], m[3].strip('"')
            self.assertEqual(gg.adapt(ident, self.guides[ident], path), self.guides[ident], ident)

    @unittest.skipUnless(COMPILE, "luau-compile not on PATH")
    def test_luau_compiles(self):
        r = compiles(self.root / "engine/guide_text.luau")
        self.assertEqual(r.returncode, 0, r.stderr)
        r = compiles(self.root / "catalog.luau")
        self.assertEqual(r.returncode, 0, r.stderr)
        snippets = re.findall(r"```luau\n(.*?)```", self.core + self.guides["guide/out-skills-pen-dev-generate"], re.S)
        landing = [s for s in snippets if "G.page = Insert" in s or "Generate(" in s]
        self.assertGreaterEqual(len(landing), 3)
        for i, s in enumerate(landing):
            f = self.dir / f"snippet{i}.luau"
            f.write_text(s)
            r = compiles(f)
            self.assertEqual(r.returncode, 0, s + r.stderr)

    @unittest.skipUnless(LUAU, "luau not on PATH")
    def test_luau_loads_guides(self):
        probe = self.root / "probe.luau"
        probe.write_text('''local Text = require("./engine/guide_text")
assert(type(Text.VERSION) == "number" and Text.VERSION > 3)
assert(string.find(Text.CORE, "needs_agent", 1, true))
assert(string.find(Text.TOPICS["landing-pages"], "Generate(FindByName", 1, true))
local n = 0
for _, row in require("./catalog") do
    if row.kind == "guide" then
        local body = require("./engine/pack/" .. row.body)
        assert(type(body) == "string" and #body > 0, row.id)
        n += 1
    end
end
print(n)
''')
        r = subprocess.run([LUAU, str(probe)], capture_output=True, text=True, cwd=self.root)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(int(r.stdout.split()[-1]), len(self.guides))


@unittest.skipUnless((BUILD / "catalog.luau").is_file() and not unadapted(BUILD)
                     and "### Imagery" in (BUILD / "engine/guide_text.luau").read_text(), "build/design-lab is not integrated")
class LiveBuild(unittest.TestCase):
    def test_integrated_build_is_consistent(self):
        core = (BUILD / "engine/guide_text.luau").read_text()
        version = int(re.search(r"^M\.VERSION = (\d+)$", core, re.M)[1])
        self.assertIn(f"Guide version {version}.", core)
        catalog = (BUILD / "catalog.luau").read_text()
        texts = {m[1]: gg.read_blob(BUILD / "engine/pack", m[2]) for m in gg.ROW.finditer(catalog)}
        gg.check(dict(texts, core=core))
        for m in gg.ROW.finditer(catalog):
            self.assertEqual(gg.adapt(m[1], texts[m[1]], m[3].strip('"')), texts[m[1]], m[1])
            for target in re.findall(r"\]\((guide/[^)\s]+)\)", texts[m[1]]):
                self.assertIn(target, texts, f"{m[1]} links {target}")


class LoaderCopy(Scratch):
    """parity/p17_generation.packed_guides on an already packed copy (the parity loader's output)."""

    def packed(self, text):
        root = self.dir / "design-lab"
        (root / "engine/pack").mkdir(parents=True)
        (root / "engine/guide_text.luau").write_text("M.VERSION = 1\n")
        key = gg.write_blob(root / "engine/pack", text)
        (root / "catalog.luau").write_text(
            f'{{id="guide/out-skills-pen-dev-generate",kind="guide",title="Generate",body="{key}",n=1,'
            'path="out/skills/pen-dev/generate.md"}\n')
        return root

    def p17(self):
        sys.path[:0] = [str(LAB / "parity")]
        import p17_generation
        return p17_generation

    def test_readapts_once_and_keeps_the_catalog_in_step(self):
        root = self.packed('Generate("ai", heroId, "Fern, macro")\n')
        self.assertEqual(self.p17().packed_guides(root), 1)
        catalog = (root / "catalog.luau").read_text()
        m = gg.ROW.search(catalog)
        text = gg.read_blob(root / "engine/pack", m[2])
        self.assertIn('Generate(layerId, query, "stock")', text)
        self.assertIn("design_generation", text)
        self.assertEqual(gg.adapt(m[1], text, "out/skills/pen-dev/generate.md"), text)
        self.p17().packed_guides(root)
        self.assertEqual((root / "catalog.luau").read_text(), catalog, "a second pass changes nothing")

    def test_an_unpacked_tree_is_left_to_build_py(self):
        root = self.dir / "design-lab"
        (root / "engine").mkdir(parents=True)
        self.assertIsNone(self.p17().packed_guides(root))

    PATH = "out/skills/pen-dev/generate.md"
    ID = "guide/out-skills-pen-dev-generate"

    def linked_copy(self, src, name):
        """A copy whose every file is a hard link to src's (as cp -al makes)."""
        dest = self.dir / name
        for f in sorted(src.rglob("*")):
            target = dest / f.relative_to(src)
            if f.is_dir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                os.link(f, target)
        return dest

    def state(self, root):
        return {str(f.relative_to(root)): (f.read_bytes(), f.stat().st_mtime_ns, f.stat().st_ino)
                for f in sorted(root.rglob("*")) if f.is_file()}

    def aged(self, root):
        for f in root.rglob("*"):
            if f.is_file():
                os.utime(f, ns=(1_000_000_000_000_000_000, 1_000_000_000_000_000_000))
        return self.state(root)

    def test_a_hard_linked_catalog_and_pack_keep_their_source(self):
        src = self.packed('Generate("ai", heroId, "Fern")\n')
        before = self.aged(src)
        copy = self.linked_copy(src, "copy")
        self.assertEqual((copy / "catalog.luau").stat().st_nlink, 2)
        self.assertEqual(self.p17().packed_guides(copy), 1)
        self.assertEqual(self.state(src), before, "source bytes, mtimes and inodes unchanged")
        self.assertNotEqual((copy / "catalog.luau").read_bytes(), before["catalog.luau"][0], "the copy is adapted")
        self.assertNotEqual((copy / "catalog.luau").stat().st_ino, before["catalog.luau"][2], "by a new file")
        self.assertEqual((src / "catalog.luau").stat().st_nlink, 1)

    def test_a_preexisting_destination_blob_is_left_as_it_is(self):
        text = 'Generate("ai", heroId, "Fern")\n'
        src = self.packed(text)
        adapted = gg.adapt(self.ID, text, self.PATH)
        key = gg.write_blob(src / "engine/pack", adapted)
        before = self.aged(src)
        copy = self.linked_copy(src, "copy")
        self.p17().packed_guides(copy)
        self.assertEqual(self.state(src), before)
        blob = copy / "engine/pack" / f"{key}.luau"
        self.assertEqual(blob.stat().st_ino, before[f"engine/pack/{key}.luau"][2], "the existing blob is not rewritten")
        self.assertIn(f'body="{key}"', (copy / "catalog.luau").read_text())

    def test_repeated_assembly_is_stable(self):
        src = self.packed('Generate("ai", heroId, "Fern")\n')
        before = self.aged(src)
        one = self.linked_copy(src, "one")
        self.p17().packed_guides(one)
        first = self.state(one)
        self.p17().packed_guides(one)
        self.assertEqual(self.state(one), first, "a second pass writes nothing")
        two = self.linked_copy(src, "two")
        self.p17().packed_guides(two)
        self.assertEqual({k: v[0] for k, v in self.state(two).items()}, {k: v[0] for k, v in first.items()},
                         "a fresh assembly from the same source gives the same files")
        self.assertEqual(self.state(src), before)

    def test_replace_text_refuses_a_symbolic_link(self):
        target = self.dir / "target.luau"
        target.write_text("x")
        link = self.dir / "link.luau"
        link.symlink_to(target)
        with self.assertRaises(ValueError):
            gg.replace_text(link, "y")
        self.assertEqual(target.read_text(), "x")

    def test_never_writes_through_a_linked_pack(self):
        shared = self.packed("Generate(\"ai\", a, \"b\")\n")
        root = self.dir / "copy"
        (root / "engine").mkdir(parents=True)
        (root / "engine/pack").symlink_to(shared / "engine/pack")
        shutil.copyfile(shared / "catalog.luau", root / "catalog.luau")
        shutil.copyfile(shared / "engine/guide_text.luau", root / "engine/guide_text.luau")
        before = sorted(f.name for f in (shared / "engine/pack").iterdir())
        with self.assertRaises(ValueError):
            self.p17().packed_guides(root)
        self.assertEqual(sorted(f.name for f in (shared / "engine/pack").iterdir()), before)


class Units(Scratch):
    def test_pen_calls_take_design_lab_signature(self):
        text = 'Generate("ai", heroId, "Fern, macro, soft light")\nGenerate("svg", frameId, prompt)'
        self.assertEqual(gg.adapt("guide/x", text), 'Generate(heroId, "Fern, macro, soft light", "image")\nGenerate(frameId, prompt, "svg")')

    def test_links_become_guide_topics(self):
        text = "See [generate.md](../generate.md#cutouts) and [colors](palette-generation.md) and [site](https://x.dev/a.md)."
        out = gg.adapt("guide/out-skills-pen-dev-guide-logo", text, "out/skills/pen-dev/guide/logo.md")
        self.assertIn("](guide/out-skills-pen-dev-generate)", out)
        self.assertIn("](guide/out-skills-pen-dev-guide-palette-generation)", out)
        self.assertIn("](https://x.dev/a.md)", out)
        self.assertTrue(out.startswith("> " + gg.NOTE))
        other = gg.adapt("guide/better-colors", "---\nname: c\n---\n\nUse [p](palette-generation.md).", "pencil/skills/better-colors/SKILL.md")
        self.assertIn("---\n\n> " + gg.LINK_NOTE, other)
        self.assertIn("](guide/pencil-skills-better-colors-palette-generation)", other)
        self.assertEqual(gg.guide_id("pencil/skills/better-colors/SKILL.md"), "guide/better-colors")

    def test_check_rejects_old_instructions(self):
        for bad in ['Generate("stock", id, "fern")', "You can't generate images.", 'use `"stock"`']:
            with self.assertRaises(ValueError):
                gg.check({"guide/x": bad})
        gg.check({"guide/x": gg.GENERATE_MD})

    def test_split_modules_round_trip(self):
        root = self.dir / "design-lab"
        pack = root / "engine/pack"
        pack.mkdir(parents=True)
        big = "Use Generate(\"ai\", heroId, \"é\")\n" + ("ü]]x" * (gg.SPLIT // 2))
        key = gg.write_blob(pack, big)
        self.assertTrue((pack / f"{key}_1.luau").is_file())
        self.assertEqual(gg.read_blob(pack, key), big)
        (root / "catalog.luau").write_text('return {\n{id="guide/big",kind="guide",title="Big",body="%s",path="notes/big.md"},\n'
                                           '{id="shader/a",kind="shader",title="A",body="%s",path="a.glsl"}\n}\n' % (key, key))
        out = gg.adapt_pack(root)
        self.assertIn('Generate(heroId, "é", "image")', out["guide/big"])
        catalog = (root / "catalog.luau").read_text()
        new = re.search(r'id="guide/big".*?body="(b[0-9a-f]+)"', catalog)[1]
        self.assertNotEqual(new, key)
        self.assertIn(f'id="shader/a",kind="shader",title="A",body="{key}"', catalog)
        self.assertEqual(gg.read_blob(pack, new), out["guide/big"])
        if COMPILE:
            for f in pack.glob("*.luau"):
                self.assertEqual(compiles(f).returncode, 0, f.name)

    def test_workflow(self):
        text = (LAB / "workflow.md").read_text()
        self.assertNotIn("]]", text)  # pasted into a Luau long string
        self.assertIsNone(gg.INCOMPATIBLE.search(text))
        for needed in ['Generate(layer, prompt, "image")', "design_generate({ticket})", 'status="needs_agent"',
                       "design_svg({did, target, expectedVersion, svg})", "design_media({did, base64, target, expectedVersion})",
                       "design_svg({svg, name})", "Do not assume it exists", "GPT Image", "localImage"]:
            self.assertIn(needed, text)
        self.assertNotIn("design_generate with did, prompt", text)


if __name__ == "__main__":
    unittest.main()
