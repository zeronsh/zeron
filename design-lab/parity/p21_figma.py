"""Lane 21 Figma: native .fig import and Figma clipboard paste (audit 138-140).

Modules (overlay, copied before this runs):
  engine/fig_codec.luau     ZIP, DEFLATE, Zstandard and base64 over strings
  engine/fig_kiwi.luau      fig-kiwi archive, Kiwi binary schema and messages
  engine/fig_convert.luau   Figma scene to a version 2.26 document with a report
  engine/fig_clip.luau      Figma's text/html clipboard buffer
  engine/ext/p21_figma.luau service calls fig_scan/fig_import/fig_paste/fig_report and the agent tool
  tab/fig_flow.luau         window flow: pick, scan, import, paste with fallbacks
  tab/fig_sheet.luau        page picker and import report sheet
  tab/fig_sdk.luau          the plugin SDK binding (require("../zeron")) and service calls
  tab/ext/p21_figma.luau    palette rows, Ctrl+V/Ctrl+Shift+V, Properties section

This file adds the clipboard permission and the agent tool, mounts the sheet in
the editor and lets Designs → Open take a .fig file.
"""
import parity_lib

SHEET_ANCHOR = "\t\tend, shortcuts),\n"
SHEET = SHEET_ANCHOR + """\t\trequire("./fig_sheet").Sheet({
\t\t\tL = L, source = source, left = centred(440),
\t\t\ttoast = function(t: string, b: string?, tone: string?)
\t\t\t\tToast.show({ title = t, body = b, tone = tone :: any })
\t\t\tend,
\t\t}),
"""

OPEN_ANCHOR = '\t\tlocal artifact = if ext == "html" or ext == "htm" then "html"'
OPEN = '''\t\tif ext == "fig" and not (ticket or designFileOnly) then
\t\t\tzeron.toast("Importing " .. filename .. " from Figma…")
\t\t\trequire("./fig_flow").open_new(f, ready, function(why: string)
\t\t\t\tzeron.toast("Figma import failed: " .. why)
\t\t\tend)
\t\t\treturn
\t\tend
''' + OPEN_ANCHOR

TOOL_DESC = ("Import a Figma .fig file (base64 of the raw fig-kiwi file or Figma's ZIP export with images) as editable layers. "
             "list=true returns pages with a ticket and imports nothing. pages picks pages by index, id or name (default all). "
             "destination new (default without did), pages (each Figma page a new page in did) or page (into did's page). "
             "Or pass html (Figma clipboard text/html) with did to paste a Figma selection. "
             "Returns did, version, ids, summary, unresolvedComponents and missingImages.")


def apply(root, patch):
    if parity_lib.has(root, "tab/shell.luau", 'require("./fig_sheet")'):
        return
    for need in ("engine/fig_codec.luau", "engine/fig_kiwi.luau", "engine/fig_convert.luau", "engine/fig_clip.luau",
                 "engine/ext/p21_figma.luau", "tab/fig_flow.luau", "tab/fig_sheet.luau", "tab/fig_sdk.luau", "tab/ext/p21_figma.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "tab/shell", [(SHEET_ANCHOR, SHEET)])
    patch(root, "tab/project_files", [(OPEN_ANCHOR, OPEN)])
    parity_lib.add_permission(root, "clipboard")
    parity_lib.add_tool(root, "design_import_figma", TOOL_DESC, {
        "base64": "string", "html": "string", "name": "string", "list": "boolean",
        "pages": {"type": "array", "items": {"type": ["integer", "string"]}},
        "destination": {"type": "string", "enum": ["new", "pages", "page"]},
        "did": "string", "page": "string",
    })
