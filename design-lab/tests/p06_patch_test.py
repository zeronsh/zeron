"""Lane 06 on a private copy of an assembled plugin: lanes 01 and 06 apply
through the parity loader, every patched Luau file compiles, the lane's own
modules type-check clean, the patched engine accepts a note node without
warnings and runs an eyedropper edit and a metadata removal as single undo
steps, the whole the file format suite (with test_p06_notes) passes against the copy,
and the Luau unit tests pass.

    python3 -B design-lab/tests/p06_patch_test.py [--src ASSEMBLED_PLUGIN]

The default --src is the read-only baseline assembly. Scratch goes under
$DEVTMP (~/Documents/dev/tmp) and is removed afterwards.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent.parent
BASE = (Path(__file__).resolve().parents[1] / "build/design-lab")
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))

ENGINE = r'''
local Edit = require("./engine/edit")
local Ops = require("./engine/ops")
local C = require("./tab/p06_controls")
local function design(children)
    return { did = "d1", name = "T", version = 1, doc = { version = "1.0", children = children } }
end
-- a note through the edit path the canvas's tool uses
local d = design({})
local dr = Edit.draft(d)
local made = Ops.run(dr, { { op = "insert", node = C.note_node(), at = { x = 10, y = 20 } } })
assert(#made == 1, "one note inserted")
local n = dr:find(made[1]).node
assert(n.note == true and n.fill == "#FEE484" and n.children[1].type == "text", "note stored")
for _, w in dr.warnings do
    error("unexpected warning: " .. tostring(w.message or w))
end
-- metadata on an inserted layer is known too
local d2 = design({})
local dr2 = Edit.draft(d2)
Ops.run(dr2, { { op = "insert", node = { type = "rectangle", width = 10, height = 10, metadata = { type = "dom-import", sourceUrl = "https://a.example/" } } } })
assert(#dr2.warnings == 0, "metadata is a known key")
-- eyedropper ops apply through ops.luau
local d3 = design({ { id = "r", type = "rectangle", width = 10, height = 10, fill = { "#000000", { type = "image", url = "u" } } },
                    { id = "t", type = "text", content = "x" } })
local dr3 = Edit.draft(d3)
local ops = C.eyedrop_ops({ { id = "r", node = d3.doc.children[1] }, { id = "t", node = d3.doc.children[2] } }, "#FF0000")
Ops.run(dr3, ops)
local r = dr3:find("r").node
assert(type(r.fill) == "table" and r.fill[1] == "#FF0000" and r.fill[2].type == "image", "fill replaced under the image")
assert(dr3:find("t").node.fill == "#FF0000", "fill added to the text")
-- metadata removal through the set op used by Remove metadata
local d4 = design({ { id = "m", type = "rectangle", width = 1, height = 1, metadata = { type = "dom-import", sourceUrl = "https://a.example/", vu = { locked = true } } },
                    { id = "m2", type = "rectangle", width = 1, height = 1, metadata = { type = "dom-import", tag = "p" } } })
local dr4 = Edit.draft(d4)
Ops.run(dr4, { { op = "set", id = "m", prop = "metadata", value = C.meta_without(d4.doc.children[1].metadata) },
               { op = "set", id = "m2", prop = "metadata", value = C.meta_without(d4.doc.children[2].metadata) } })
local m = dr4:find("m").node
assert(m.metadata and m.metadata.vu and m.metadata.vu.locked == true and m.metadata.sourceUrl == nil, "visible metadata removed, vu kept")
assert(dr4:find("m2").node.metadata == nil, "metadata cleared")
-- a duplicate keeps metadata and the note mark
local d5 = design({ { id = "n", type = "frame", note = true, width = 10, height = 10, metadata = { type = "dom-import", tag = "div" } } })
local dr5 = Edit.draft(d5)
local dup = Ops.run(dr5, { { op = "duplicate", ids = { "n" } } })
local copy = dr5:find(dup[1]).node
assert(copy.note == true and copy.metadata.tag == "div" and copy.metadata ~= d5.doc.children[1].metadata, "duplicate keeps note and its own metadata")
print("p06 engine checks passed")
'''


def run(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, **kw)
    return r.returncode, (r.stdout + r.stderr)


# The host's globals: luau-analyze has no definitions for them, and the
# plugin's own UI files (gallery.luau) report the same lines.
HOST = ("Unknown global 'ui'", "Unknown type 'Node'", "Unknown type 'Canvas'")
# Learn's modules (017) declare their own types: only the host's global `ui` is unknown there
LEARN_HOST = ("Unknown global 'ui'",)


def analyze_problems(root, rel):
    if not shutil.which("luau-analyze"):
        return []
    _, out = run(["luau-analyze", rel], cwd=root)
    mine = []
    for line in out.splitlines():
        host = LEARN_HOST if rel in ("tab/p06_learn.luau", "tab/p06_learn_view.luau") else HOST
        if (line.startswith(rel) or line.startswith("./" + rel)) and not any(h in line for h in host):
            mine.append(line)
    return mine


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--src", type=Path, default=BASE)
    p.add_argument("--keep", action="store_true")
    a = p.parse_args()
    if not (a.src / "tab/shell.luau").is_file():
        print("skip: no assembled plugin at", a.src)
        return 0
    SCRATCH.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p06-patch-", dir=SCRATCH))
    failures = []

    def check(ok, what, detail=""):
        print(("ok   " if ok else "FAIL ") + what)
        if not ok:
            failures.append(what)
            if detail:
                print(detail[-4000:])

    try:
        # (tests/file_format resolves ../../build/design-lab: the copy lives there)
        out = tmp / "build"
        out.mkdir()
        code, log = run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(a.src),
                         "--out", str(out), "--only", "01,06", "--analyze"])
        check(code == 0 and "all Luau files compile" in log, "lanes 01 and 06 apply and every Luau file compiles", log)
        root = out / "design-lab"
        if not root.is_dir():
            return 1
        applied = json.loads((out / "parity-applied.json").read_text()) if (out / "parity-applied.json").is_file() else {}
        check("p06_editor_controls" in json.dumps(applied), "parity-applied.json lists the lane")

        def text(rel):
            return (root / rel).read_text()
        shell, kit, canvas = text("tab/shell.luau"), text("tab/kit.luau"), text("tab/canvas.luau")
        check(shell.count("P06.gate(") == 2 and "p06_pill," in shell and "P06.index(p06_sheet, palette_actions())" in shell and "Ext.shortcuts(ext_ctx, SHORTCUTS)" in shell,
              "shell: panels gated, pill, keyboard index")
        check("require(\"./p06_calc\").eval(t, o.get())" in kit and "_p06_step" in kit and "ArrowUp" in kit, "kit: expressions, scrub steps, arrow keys")
        check("Add sticky note" in canvas and "P06.note_place(" in canvas, "canvas: note tool")
        check(text("tab/props.luau").count("p06_calc\").number(t)") == 2 and "p06_calc\").number(text)" in text("tab/proto_panel.luau"),
              "props and proto panel fields use the arithmetic")
        check("ALWAYS.note = true" in text("engine/edit.luau"), "edit: note and metadata known")
        doc_file = text("engine/design_file.luau")
        check("function Exp:note_out" in doc_file and "out.note = true" in doc_file and "(lane 06) metadata removed" in doc_file, "file: notes and metadata")
        check("p06_designs\").decorate(" in text("service.luau") and "p06_designs\").mark(" in text("engine/library.luau"), "service and library")
        check("item.note = n.note == true" in text("service.luau"), "service: tree rows say which layers are notes")
        check('if key == "Escape" and #s == 0 and require("./p06_controls").focus(props.source):peek() then\n\t\t\treturn nil' in canvas
              and "p06_playing = function(): boolean" in canvas, "canvas: Escape with the UI hidden and nothing selected goes to the editor")
        check('local p06_learn = require("./p06_learn").sheet(props.p06_editor)' in canvas and "p06_editor = ext_ctx," in shell,
              "canvas: Escape with this editor's Learn sheet open and nothing selected goes to the editor")
        check('truncate = true, max_w = 240, shrink = 0 }' in shell and 'min_w = 0, shrink = 1 },\n\t\t},\n\t\trequire("./project_files")' not in shell,
              "shell: the title keeps its width up to 240")
        check(shell.count('Ext.inspector(ext_ctx, "top")') == 1, "shell: lane 01's top inspector slot (where the Note section goes)")
        gal = text("gallery.luau")
        check("P06G.list_block(" in gal and "P06G.controls(" in gal and "p06_mini" in gal, "gallery: list view and filters")
        check('{value="learn", label="Learn"}' in gal and 'require("./tab/p06_learn_view")(ui).hub({ host = "gallery", inner = function() return width:get() end })' in gal
              and 'which == "library" or which == "learn"' in gal and 'id = "dp-gallery-learn"' in gal,
              "gallery: a Learn tab beside Designs and Library, and Learn the basics when empty")
        check(shell.count('require("./p06_learn_view")(ui).sheet({\n\t\t\teditor = ext_ctx,') == 1, "shell: the editor's Learn sheet")
        # Canvas's props contract (p06_editor declared, passed and read once each; the analyzer agrees)
        code, log = run([sys.executable, "-B", str(HERE / "tests/p06_props_check.py"), "--root", str(root)])
        check(code == 0 and "p06_props_check: passed" in log, "canvas props: p06_editor declared, passed and read once each", log)
        check("Learn Design Lab" in text("tab/ext/p06_editor_controls.luau"), "Help: Learn Design Lab in the palette")
        # (the icons' SVG namespace is a name, not a link)
        learn_src = (text("tab/p06_learn.luau") + text("tab/p06_learn_view.luau")).replace('xmlns="http://www.w3.org/2000/svg"', "").lower()
        check(not any(w in learn_src for w in ("http://", "https://", "open_external", "open-external", "youtube.com", "zeron.service", ".edit(", "ui.call(", "invoke(")),
              "Learn: no links, no service, no edits")
        manifest = json.loads(text("zeron-plugin.json"))
        check("clipboard" in manifest["permissions"] and "network" not in manifest["permissions"], "manifest: clipboard, still no network")
        idx = text("tab/parity_ext_index.luau") if (root / "tab/parity_ext_index.luau").is_file() else ""
        check("p06_editor_controls" in idx, "the hub lists the extension")

        # re-applying to the same copy is a no-op
        sys.path.insert(0, str(HERE / "parity"))
        sys.path.insert(0, str(HERE))
        import importlib.util
        spec = importlib.util.spec_from_file_location("p06", HERE / "parity/p06_editor_controls.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        from build import patch
        before = shell
        mod.apply(root, patch)
        check(text("tab/shell.luau") == before, "apply is idempotent")

        # the lane's own modules type-check clean
        for rel in ("tab/p06_calc.luau", "tab/p06_controls.luau", "p06_gallery.luau", "engine/p06_designs.luau",
                    "tab/ext/p06_editor_controls.luau", "tab/p06_learn.luau", "tab/p06_learn_view.luau"):
            probs = analyze_problems(root, rel)
            check(not probs, f"luau-analyze clean: {rel}", "\n".join(probs))

        # the patched engine
        eng = root / "p06_engine_check.luau"
        eng.write_text(ENGINE)
        code, log = run(["luau", str(eng)])
        check(code == 0 and "p06 engine checks passed" in log, "engine: note insert, eyedropper, metadata removal, duplicate", log)
        eng.unlink()

        # the file format suite (test_p06_notes and the metadata fixture included) on
        # a copy with the lanes its shared tests expect: 01, 06, 11 (mesh
        # gradients) and 13 (components)
        design_file_root = tmp / "file_format"
        (design_file_root / "build").mkdir(parents=True)
        code, plog = run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(a.src),
                          "--out", str(design_file_root / "build"), "--only", "01,06,11,13"])
        check(code == 0, "lanes 01, 06, 11 and 13 apply for the file format suite", plog)
        tests = design_file_root / "tests"
        shutil.copytree(HERE / "tests/file_format", tests / "file_format")
        shutil.copytree(HERE / "tests/fixtures", tests / "fixtures")
        env = dict(os.environ, FORMAT_TEST_TMP=str(tmp / "format-fixtures"))
        code, log = run(["bash", str(tests / "file_format/run.sh")], env=env)
        check(code == 0 and "test_p06_notes:" in log and "test_p06_metadata:" in log, "the file format suite passes on the patched copy (notes, metadata fixture)", log)
        for line in log.splitlines():
            if ": " in line and ("passed" in line or "failed" in line):
                print("     " + line)

        # unit tests
        for t in ("tests/p06_calc_test.luau", "tests/p06_controls_test.luau", "tests/p06_learn_test.luau"):
            code, log = run(["luau", str(HERE / t)])
            check(code == 0, t, log)
            print("     " + log.strip().splitlines()[-1] if log.strip() else "")
        srcs = [(HERE / f).read_text() for f in ("overlay/tab/ext/p06_editor_controls.luau",
                                                 "overlay/tab/p06_controls.luau", "overlay/tab/p06_calc.luau",
                                                 "tests/fixtures/p06_metadata.luau", "tests/file_format/json.luau",
                                                 "overlay/tab/p06_learn.luau")]
        code, log = run(["luau", str(HERE / "tests/p06_ext_test.luau"), "-a", *srcs])
        check(code == 0, "tests/p06_ext_test.luau", log)
        print("     " + log.strip().splitlines()[-1] if log.strip() else "")
    finally:
        if a.keep:
            print("kept", tmp)
        else:
            shutil.rmtree(tmp, ignore_errors=True)
    print(f"p06_patch_test: {len(failures)} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
