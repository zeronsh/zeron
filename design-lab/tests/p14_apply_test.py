#!/usr/bin/env python3
"""Lane 14 on a private copy of an assembled plugin.

Applies lanes 01 and 14 with parity/loader.py to a fresh directory, checks
the patched call sites and the manifest, compiles every Luau file, then runs
tests/linked_test.luau (engine) and tests/linked_service_test.luau (service
over an in-memory database) inside the copy. The kit bodies the service test
links are copied from the source's engine/pack (read only, ~1 MiB).

    python3 -B design-lab/tests/p14_apply_test.py [--src ASSEMBLED] [--keep]
"""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
DEFAULT_SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"


def run(cmd, cwd=None, timeout=600):
    p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    out = (p.stdout + p.stderr).strip()
    print(out[-4000:])
    if p.returncode != 0:
        raise SystemExit(f"FAILED: {' '.join(map(str, cmd))}")
    return out



def write_lanes(root, tests):
    """p14_tests/lanes.luau: which lanes this copy applied (its generated
    extension index), so lane 13 cases run only where lane 13 is applied
    rather than where its files merely exist."""
    idx = (root / "engine/parity_ext_index.luau").read_text()
    applied = sorted(set(re.findall(r'require\("\./ext/(p\d\d)_', idx)))
    (tests / "lanes.luau").write_text("return {" + "".join(f" {p} = true," for p in applied) + " }\n")
    return applied

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", type=Path, default=DEFAULT_SRC)
    ap.add_argument("--keep", action="store_true", help="leave the private copy for inspection")
    ap.add_argument("--overlay-base", type=Path, help="for a copy outside git: the overlay at the loader's BASE_REV")
    a = ap.parse_args()
    base = Path.home() / "Documents/dev/tmp"
    base.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="p14-apply-", dir=base))
    try:
        run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(a.src), "--out", str(out),
             "--only", "01,14", "--analyze"] + (["--overlay-base", str(a.overlay_base)] if a.overlay_base else []))
        root = out / "design-lab"
        checks = {
            "engine/ops.luau": ['require("./linked").clip_extend(', 'require("./linked_ops").install(RUN, M)'],
            "engine/resolve.luau": ["an alias: follow it"],
            "engine/pen.luau": ['require("./linked").from_pen_imports(design, stash.imports)'],
            "service.luau": ['require("./engine/linked").local_roots(d.doc)'],
            "tab/service_source.luau": ["source.lib_call = function", 'service:on("library_changed"',
                                         'require("./library_files")', "source.lib_files_load()"],
            "tab/shell.luau": ['tab_btn("libraries", "Libraries", "folder")', 'require("./libraries").Tab',
                               'require("./libraries").Dialogs', 'require("./libraries").paste('],
            "tab/canvas.luau": ['require("./libraries").paste('],
            "tab/components.luau": ['require("./components_all")', "return All.extend(source, out)",
                                    'require("./components_all").reveal(source, c, api)',
                                    'require("./components_all").label(L, c)'],
            "engine/parity_ext_index.luau": ["p14_libraries"],
            "tab/parity_ext_index.luau": ["p14_libraries"],
        }
        for rel, needles in checks.items():
            text = (root / rel).read_text()
            for n in needles:
                assert n in text, f"{rel} lacks {n!r}"
        # every original paste call stays inside its fallback
        shell = (root / "tab/shell.luau").read_text()
        assert shell.count('require("./libraries").paste(') == 2, "both shell paste sites routed"
        # each Shell passes its own ctx: two tabs on one Design share the source
        assert shell.count('require("./libraries").paste(require("./libraries").for_ctx(ext_ctx, source),') == 2
        assert 'require("./libraries").Dialogs { L = L, source = source, editor = ext_ctx,' in shell
        assert shell.count("\t\t\t\t\teditor = ext_ctx,\n") == 1, "the Libraries tab gets the editor"
        assert shell.index("local ext_ctx = {") < shell.index('require("./libraries").Tab'), "ext_ctx in scope"
        m = json.loads((root / "zeron-plugin.json").read_text())
        tool = next(t for t in m["tools"] if t["name"] == "design_libraries")
        assert tool["input"]["required"] == ["action"], tool
        assert "network" not in m["permissions"]
        # protected relative requires keep their module context in Zeron
        for rel in ("engine/ext/p14_libraries.luau", "engine/linked.luau", "engine/linked_ops.luau",
                    "tab/libraries.luau", "tab/ext/p14_libraries.luau", "tab/components_all.luau",
                    "engine/library_files.luau", "tab/library_files.luau", "tab/library_nav.luau"):
            assert not re.search(r"pcall\(\s*require\s*,", (root / rel).read_text()), rel
        print("patched call sites and manifest: ok")
        # every op literal lane 14 sends matches its documented fields (engine/linked_ops M.FIELDS)
        ops_src = (root / "engine/linked_ops.luau").read_text()
        block = ops_src[ops_src.index("M.FIELDS = {"):ops_src.index("\n}\n", ops_src.index("M.FIELDS = {"))]
        fields = {}
        for m in re.finditer(r"(\w+) = \{ required = \{([^}]*)\}(?:, optional = \{([^}]*)\})?(?:, alias = \{([^}]*)\})?", block):
            req = re.findall(r'"(\w+)"', m.group(2))
            opt = re.findall(r'"(\w+)"', m.group(3) or "")
            alias = re.findall(r"(\w+) =", m.group(4) or "")
            fields[m.group(1)] = (set(req), set(req) | set(opt) | set(alias))
        assert "duplicateToken" in fields and len(fields) == 13, sorted(fields)
        seen = 0
        for rel in ("tab/libraries.luau", "tab/ext/p14_libraries.luau", "engine/ext/p14_libraries.luau", "tab/library_files.luau"):
            text = (root / rel).read_text()
            for m in re.finditer(r'\{ op = "(\w+)"((?:[^{}]|\{[^{}]*\})*)\}', text):
                name = m.group(1)
                if name not in fields:
                    continue
                flat = re.sub(r"\{[^{}]*\}", "{}", m.group(2))  # (keys of nested tables aren't the op's)
                keys = set(re.findall(r"(?:^|,)\s*(\w+) =", flat))
                req, allowed = fields[name]
                assert req <= keys, f"{rel}: {name} lacks {req - keys}: {m.group(0)[:120]}"
                assert keys <= allowed, f"{rel}: {name} sends unknown {keys - allowed}: {m.group(0)[:120]}"
                seen += 1
        assert seen >= 15, seen
        print(f"op literals checked against M.FIELDS: {seen}")

        # several Design tabs share module state: nothing in the Libraries
        # tab may keep one window's dialog, view or open_tab globally
        libs = (root / "tab/libraries.luau").read_text()
        for bad in ('ui.state("p14.libraries.dialog"', 'ui.state("p14.libraries.view"', "M.open_tab = props",
                    "Nav.on_linked = function"):
            assert bad not in libs, f"tab/libraries.luau keeps {bad} across tabs"
        assert "LNav.mount(props.source, props.open_tab, props.editor or props.ext)" in libs
        assert "LNav.for_ctx(props.editor or props.ext, props.source)" in libs
        assert "Libraries.open_tab" not in (root / "tab/ext/p14_libraries.luau").read_text()

        tests = root / "p14_tests"
        tests.mkdir()
        print("lanes applied:", " ".join(write_lanes(root, tests)))
        for name in ("linked_test.luau", "linked_service_test.luau", "review_support.luau"):
            shutil.copy(HERE / name, tests / name)
        # kit bodies for the kit test, real files (the CLI doesn't follow a linked folder)
        pack_src = a.src / "engine/pack"
        pack = root / "engine/pack"
        if pack.is_symlink():
            pack.unlink()
        if pack_src.is_dir() and not pack.exists():
            pack.mkdir()
            catalog = (root / "catalog.luau").read_text()
            for body in re.findall(r'kind="kit",title="[^"]*",body="([^"]+)",path="[^"]*",summary="[^"]*component', catalog):
                f = pack_src / f"{body}.luau"
                if f.is_file():
                    shutil.copy(f, pack / f.name)
        engine = run(["luau", "p14_tests/linked_test.luau"], cwd=root)
        assert re.search(r"linked_test: \d+ passed, 0 failed", engine)
        service = run(["luau", "p14_tests/linked_service_test.luau"], cwd=root)
        assert re.search(r"\d+ passed, 0 failed", service)
        print("p14_apply_test: ok")
    finally:
        if a.keep:
            print("kept", out)
        else:
            shutil.rmtree(out, ignore_errors=True)


if __name__ == "__main__":
    main()
