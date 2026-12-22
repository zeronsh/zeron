#!/usr/bin/env python3
"""Lane 16 (script nodes) on a private copy of an assembled plugin.

Applies lanes 01 and 16 with parity/loader.py (fresh output folder under
$DEVTMP), checks every lane-16 anchor landed once, that a second apply is a
no-op and that all Luau compiles, then runs tests/code_nodes_test.luau against
the patched engine with every the file format goodie script as a fixture.

    python3 -B design-lab/tests/code_nodes_patch_test.py [--src ASSEMBLED] [--goodies DIR]

--src defaults to design-lab/build/design-lab; it is only read.
"""
import argparse
import hashlib
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "parity"))
sys.path.insert(0, str(HERE))

EXPECT = {
    "engine/designs.luau": ['require("./code_node").refresh(d)', 'require("./code_assets").forget(did)'],
    "engine/edit.luau": ["code = true, codeFrom = true }"],
    "engine/ops.luau": ["function RUN.code(draft, op, made)"],
    "engine/agent.luau": ['require("./code_agent").install(env, api, draft, made, id_of)',
                          'require("./code_assets").flush(draft.code_snapshot)'],
    "engine/design_file.luau": ['require("./code_node").to_design_file(', 'require("./code_node").design_file_code(n, out)',
                        'require("./code_node").design_file_card(n, out, '],
    "engine/design_project.luau": ['require("./code_assets").sources(d.did, sources)'],
    "engine/library.luau#doc": ['require("./code_node").library_doc('],
    "tab/parity_ext_index.luau": ['require("./ext/p16_code")'],
    "engine/parity_ext_index.luau": ['require("./ext/p16_code")'],
    "service.luau": ["draft.person = true"],
    "engine/library.luau": ['require("./code_node").library_assets(res.did, name, source)'],
}


def digest(root):
    h = hashlib.sha256()
    for f in sorted(root.rglob("*")):
        if f.is_file() and not f.is_symlink():
            h.update(str(f.relative_to(root)).encode())
            h.update(f.read_bytes())
    return h.hexdigest()


def long_string(text):
    eq = "=="
    while f"]{eq}]" in text:
        eq += "="
    return f"[{eq}[\n{text}]{eq}]"


BARE_PCALL_REQUIRE = re.compile(r'pcall\(\s*require\s*,')
LUAU_COMMENT = re.compile(r'--\[(=*)\[.*?\]\1\]|--[^\n]*', re.S)


def code_of(path):
    """Luau source without comments (a comment may name pcall(require, ...) to explain its absence)."""
    text = path.read_text()
    return LUAU_COMMENT.sub("", text) if path.suffix == ".luau" else text


def check_pcall_require(src, root):
    """pcall(require, "./x") resolves from the plugin root in Zeron, so lane 16 never writes it:
    none in its own files, and no assembled file gains one over the pristine source."""
    own = [HERE / "parity/p16_code_nodes.py"] + sorted((HERE / "overlay").rglob("*.luau"))
    bad = [str(f.relative_to(HERE)) for f in own if BARE_PCALL_REQUIRE.search(code_of(f))]
    assert not bad, f"bare pcall(require, ...) in lane 16 files: {bad}"
    grew = []
    for f in root.rglob("*.luau"):
        rel = f.relative_to(root)
        if f.is_symlink() or "pack" in rel.parts:
            continue
        orig = src / rel
        before = len(BARE_PCALL_REQUIRE.findall(LUAU_COMMENT.sub("", orig.read_text(errors="replace")))) \
            if orig.is_file() else 0
        if len(BARE_PCALL_REQUIRE.findall(LUAU_COMMENT.sub("", f.read_text(errors="replace")))) > before:
            grew.append(str(rel))
    assert not grew, f"assembly added bare pcall(require, ...) in: {grew}"
    print("pcall(require) guard ok:", len(own), "overlay and patch files clean, no assembled file gained one")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--src", type=Path, default=HERE / "build/design-lab")
    p.add_argument("--goodies", type=Path, default=Path.home() / "Documents/dev/design-assets/out/editor/goodies/scripts")
    p.add_argument("--keep", type=Path, help="use this empty folder and keep it (debugging)")
    p.add_argument("--overlay-base", type=Path, help="the loader's baseline overlay, for a tree outside a git checkout")
    a = p.parse_args()
    if not (a.src / "zeron-plugin.json").is_file():
        print(f"SKIP: no assembled plugin at {a.src}")
        return
    scratch = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    scratch.mkdir(parents=True, exist_ok=True)
    if a.keep:
        a.keep.mkdir(parents=True, exist_ok=True)
        run(a, a.keep)
    else:
        with tempfile.TemporaryDirectory(dir=scratch, prefix="code-nodes-") as tmp:
            run(a, Path(tmp))
    print("code_nodes_patch_test ok")


def run(a, tmp):
    if True:
        extra = ["--overlay-base", str(a.overlay_base)] if a.overlay_base else []
        r = subprocess.run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(a.src),
                            "--out", str(tmp), "--only", "01,16", "--analyze", *extra], capture_output=True, text=True)
        print(r.stdout, end="")
        if r.returncode != 0:
            print(r.stderr, end="")
            raise SystemExit("loader failed")
        root = tmp / "design-lab"
        for rel, wants in EXPECT.items():
            text = (root / rel.split("#")[0]).read_text()
            for w in wants:
                assert text.count(w) == 1, f"{rel}: {w!r} found {text.count(w)} times"
        import json
        m = json.loads((root / "zeron-plugin.json").read_text())
        names = [t["name"] for t in m["tools"]]
        assert names.count("design_asset") == 1, "design_asset tool registered once"
        assert "InsertScript" in next(t for t in m["tools"] if t["name"] == "design_execute")["description"]
        # a second apply on the same copy changes nothing
        import p16_code_nodes
        from build import patch
        before = digest(root)
        p16_code_nodes.apply(root, patch)
        assert digest(root) == before, "second apply changed the plugin"
        check_pcall_require(a.src, root)

        tests = tmp / "tests"
        tests.mkdir()
        for name in ("review_support.luau", "code_nodes_test.luau"):
            shutil.copy(HERE / "tests" / name, tests / name)
        rows = []
        if a.goodies.is_dir():
            for f in sorted(a.goodies.glob("*.js")):
                rows.append(f'\t["{f.stem}"] = {long_string(f.read_text())},\n')
        (tests / "code_fixtures.luau").write_text("return { goodies = {\n" + "".join(rows) + "} }\n")
        tab_rows = []
        for name, rel in (("kit", "tab/kit.luau"), ("look", "tab/look.luau"), ("icon_paths", "tab/icon_paths.luau"),
                          ("p16_code", "tab/ext/p16_code.luau")):
            tab_rows.append(f'\t["{name}"] = {long_string((root / rel).read_text())},\n')
        (tests / "code_tab_sources.luau").write_text("return {\n" + "".join(tab_rows) + "}\n")
        shutil.copy(HERE / "tests" / "code_tab_test.luau", tests / "code_tab_test.luau")
        r = subprocess.run(["luau", "tests/code_tab_test.luau"], cwd=tmp, capture_output=True, text=True, timeout=120)
        print(r.stdout, end="")
        if r.returncode != 0:
            print(r.stderr, end="")
            raise SystemExit("code_tab_test.luau failed")
        r = subprocess.run(["luau", "tests/code_nodes_test.luau"], cwd=tmp, capture_output=True, text=True, timeout=600)
        print(r.stdout, end="")
        if r.returncode != 0:
            print(r.stderr, end="")
            raise SystemExit("code_nodes_test.luau failed")


if __name__ == "__main__":
    main()
