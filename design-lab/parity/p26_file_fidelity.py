"""Lane 26 the file format fidelity (audit 150, 151).

Wraps engine/design_project so every the file format export carries a dependency graph,
a loss report against the imported document and, in a project ZIP,
zeron-dependencies.json with companion hashes. The window checks before
writing a design file or .zip and opens a repair panel under the export buttons
when something is missing or lost. New modules come from the overlay:
engine/design_file_deps.luau, engine/design_file_fidelity.luau, engine/design_file_check.luau,
engine/ext/p26_file_check.luau and tab/ext/p26_file_check.luau.
"""
import parity_lib

MARK = 'require("./design_file_check").wrap_import'

TOOL_DESC = (
    "Check what a file export would write for did: every font, image, shader, script, font file, icon set, linked library "
    "and component reference with status (bundled, linked, missing, unloaded, broken, substitute, remote) and a loss report "
    "against the imported document (edits, dropped metadata, broken references, layout drift). format file or project (default). "
    "Repair with action relink (url plus base64 image, or text for a shader or script), accept or unaccept (dep = kind:ref), undo. "
    "Repairs stay in the Lab and never touch the original files."
)


def apply(root, patch):
    if parity_lib.has(root, "engine/design_project.luau", MARK):
        return  # already applied to this copy
    for need in ("engine/design_file_deps.luau", "engine/design_file_fidelity.luau", "engine/design_file_check.luau",
                 "engine/ext/p26_file_check.luau", "tab/ext/p26_file_check.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "engine/design_project", [
        ("\nreturn M", "\nM.import = require(\"./design_file_check\").wrap_import(M.import)\n"
         "M.export = require(\"./design_file_check\").wrap(M.export)\n"
         "M.forget = require(\"./design_file_check\").wrap_forget(M.forget)\nreturn M"),
    ])
    patch(root, "tab/lab", [
        ("function M.save(source, format)\n",
         "function M.save(source, format, checked)\n"
         "    if not checked and require(\"./ext/p26_file_check\").gate(source, format, M.save) then return true end\n"),
    ])
    patch(root, "tab/shell", [
        ('require("./project_files").exports(source, Kit, L, Look, require("./lab").save),',
         'require("./ext/p26_file_check").around(source, Kit, L, Look, '
         'require("./project_files").exports(source, Kit, L, Look, require("./lab").save), require("./lab").save),'),
    ])
    # Font files from lane 09 arrive as base64 assets.
    patch(root, "tab/project_files", [
        ("\t\telse\n\t\t\twrite(item.text)\n",
         "\t\telseif item.base64 then\n\t\t\twrite({ base64 = item.base64 })\n\t\telse\n\t\t\twrite(item.text)\n"),
    ])
    parity_lib.add_tool(root, "design_file_check", TOOL_DESC, dict(
        did="string", format="string", action="string", url="string", kind="string",
        base64="string", text="string", dep="string"), ["did"])
