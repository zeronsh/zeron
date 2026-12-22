"""Lane 03 Files: a design as a design file on disk (audit 003, 006–011, 016).

Save in place, Save As (with assets), autosave, external-change checks,
compare and reload, recovery copies, recent files and folders, the workspace
folder and typed drops. See reports/03-contract.md.

New modules (overlay): engine/file_rules, engine/file_link, tab/file_session,
engine/ext/p03_files and tab/ext/p03_files (lane 01 hubs). tab/project_files is
this lane's own file. Shared files get small, anchored insertions only:
init.luau (open a given file, register the opener), gallery.luau (the Recent
menu and a drop zone), tab/shell.luau (editor drops) and tab/board.luau (the
composer's working folder). Without lane 01's
service hub the service is installed directly.
"""
from pathlib import Path

import parity_lib

HERE = Path(__file__).resolve().parent
OVERLAY = HERE.parent / "overlay"
MARK = "-- The title bar's file control (lane 03)"

OWN = [
    "engine/file_rules.luau",
    "engine/file_link.luau",
    "engine/ext/p03_files.luau",
    "tab/file_session.luau",
    "tab/ext/p03_files.luau",
    "tab/project_files.luau",
]

INIT = [
    ("open_file = function(panel: any, done: (() -> ())?)",
     "open_file = function(panel: any, done: (() -> ())?, file: any?)"),
    ('        end)\n    end)\nend\nrequire("./tab/project_files").listen(zeron, KIND)',
     '        end)\n    end, nil, nil, file)\nend\nrequire("./tab/project_files").listen(zeron, KIND)\n'
     '-- (lane 03) Recent files, drops and the palette open through the same path.\n'
     'require("./tab/file_session").opener = open_file'),
]

GALLERY = [
    ('\t\t\t\t\tButton {\n\t\t\t\t\t\tid = "dp-gallery-open-file",',
     '\t\t\t\t\trequire("./tab/file_session").home_button(ctx, panel, { Button = Button, Icon = Icon, ContextMenu = ContextMenu }),\n'
     '\t\t\t\t\tButton {\n\t\t\t\t\t\tid = "dp-gallery-open-file",'),
    ('\t\treturn ui.column {\n\t\t\tid = "dp-gallery",',
     '\t\treturn require("./tab/file_session").drop_zone("home", panel, nil, ui.column {\n\t\t\tid = "dp-gallery",'),
]
GALLERY_TAIL = ("\t\t\t},\n\t\t}\n\tend\nend\n", "\t\t\t},\n\t\t})\n\tend\nend\n")

def shell_patch(ctx):
    """The editor drop: designs open, fonts load, pictures and SVG go to lane 12's placement.
    `ctx` is lane 01's `ext_ctx` when that hook is in, else `nil`."""
    return [
        ('return ui.overlay {\n\t\tid = `design-editor-{props.id or "design"}`,',
         'return ui.overlay {\n\t\tid = `design-editor-{props.id or "design"}`,\n'
         '\t\t-- (lane 03) typed drops, one owner per file (tab/file_session.luau M.drop)\n'
         '\t\ton_file_drop = function(files: any)\n'
         '\t\t\trequire("./file_session").drop(files, "editor", require("../zeron")("design-lab").context("panel"), source, edit, '
         + ctx + ')\n'
         '\t\tend,'),
    ]

BOARD = [
    ('Kit.button(L,{id="lab-attach",',
     'require("./file_session").folder_chip(source, session, L, Look, Kit),\n'
     '                Kit.button(L,{id="lab-attach",'),
]

SERVICE_FALLBACK = [
    ("Library.install(zeron, serve, emit, held, exclusive, tell_changed)\n",
     "Library.install(zeron, serve, emit, held, exclusive, tell_changed)\n"
     'require("./engine/file_link").install({ zeron = zeron, serve = serve, emit = emit, held = held, '
     "exclusive = exclusive, tell_changed = tell_changed })\n"),
]


def copy_own(root):
    """This lane's modules as in the overlay (build.py already copied them;
    a loader run on an older assembled copy may not have)."""
    for rel in OWN:
        src = OVERLAY / rel
        dest = Path(root) / rel
        text = src.read_text()
        if not dest.exists() or dest.read_text() != text:
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(text)


def apply(root, patch):
    root = Path(root)
    copy_own(root)
    if parity_lib.has(root, "init.luau", 'require("./tab/file_session").opener = open_file'):
        return  # already applied to this copy
    patch(root, "init", INIT)
    patch(root, "gallery", GALLERY)
    g = root / "gallery.luau"
    text = g.read_text()
    before, after = GALLERY_TAIL
    if not text.endswith(before):
        raise ValueError("gallery.luau: the gallery's closing anchor moved")
    g.write_text(text[: -len(before)] + after)
    ext_ctx = parity_lib.has(root, "tab/shell.luau", "local ext_ctx = {")
    patch(root, "tab/shell", shell_patch("ext_ctx" if ext_ctx else "nil"))
    patch(root, "tab/board", BOARD)
    hub = parity_lib.has(root, "service.luau", 'require("./engine/parity_ext").install(')
    if not hub:
        patch(root, "service", SERVICE_FALLBACK)
