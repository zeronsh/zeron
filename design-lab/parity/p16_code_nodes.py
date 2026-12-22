"""Lane 16: script nodes (procedural code on canvas) and project text assets.

New modules (design-lab/overlay): engine/code_js_parse, engine/code_js (the
sandboxed JavaScript runtime), engine/code_assets (version-checked design
assets), engine/code_node (script nodes: header, inputs, runs, conversion),
engine/code_ops (the `code` edit op), engine/code_agent (agent APIs),
engine/ext/p16_code (the design_asset tool) and tab/ext/p16_code
(Properties section, palette and context-menu rows).

This file only wires them into the assembled engine. Every anchor keeps its
original text so later lanes still match it.
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import parity_lib

MARK = "require(\"./code_node\").refresh(d)"

DESIGNS = [
    (
        "function M.commit(d: any, label: string, by: string, chat: string?, join: boolean?, quiet: boolean?): any?\n",
        "function M.commit(d: any, label: string, by: string, chat: string?, join: boolean?, quiet: boolean?): any?\n"
        "\t-- (lane 16) script nodes whose program, size or inputs changed draw\n"
        "\t-- again inside this same undo step\n"
        "\tdo\n"
        "\t\tlocal ok, err = pcall(function() require(\"./code_node\").refresh(d) end)\n"
        "\t\tif not ok then print(\"script nodes: \" .. tostring(err)) end\n"
        "\tend\n",
    ),
    (
        "\texec(\"DELETE FROM hist WHERE did = ?\", { did })\n\tlive[did] = nil\n",
        "\texec(\"DELETE FROM hist WHERE did = ?\", { did })\n"
        "\tpcall(function() require(\"./code_assets\").forget(did) end)\n"
        "\tlive[did] = nil\n",
    ),
]

EDIT = [
    (
        "scroll = true, match = true }",
        "scroll = true, match = true, code = true, codeFrom = true }",
    ),
]

OPS = [
    (
        "function RUN.shape(draft, op, made)",
        "-- (lane 16) script nodes changed by hand: engine/code_ops.luau\n"
        "function RUN.code(draft, op, made)\n"
        "\treturn require(\"./code_ops\").run(draft, op, made)\n"
        "end\n\n"
        "function RUN.shape(draft, op, made)",
    ),
]

AGENT = [
    (
        "\tlocal committed = Designs.commit(d, description, \"agent\", chat)\n",
        "\t-- (lane 16) the call's file writes, saved before its commit draws the nodes\n"
        "\tif draft.code_snapshot then require(\"./code_assets\").flush(draft.code_snapshot) end\n"
        "\tlocal committed = Designs.commit(d, description, \"agent\", chat)\n",
    ),
    (
        "    env.Generate = api(\"Generate\", function(id, prompt, kind)",
        "    require(\"./code_agent\").install(env, api, draft, made, id_of)\n"
        "    env.Generate = api(\"Generate\", function(id, prompt, kind)",
    ),
]

DESIGN_FILE = [
    (
        "function Exp:node(vn: any, ptype: string?): any\n\tif type(vn) ~= \"table\" then\n\t\treturn nil\n\tend\n",
        "function Exp:node(vn: any, ptype: string?): any\n\tif type(vn) ~= \"table\" then\n\t\treturn nil\n\tend\n"
        "\tif type(vn.code) == \"table\" then\n"
        "\t\t-- (lane 16) a script node goes back as the format's `script`, without its drawn layers\n"
        "\t\treturn require(\"./code_node\").to_design_file(vn, self:design_file_id(vn.id), vn[M.STASH])\n"
        "\tend\n",
    ),
    (
        "\telseif t == \"script\" then\n\t\tlocal img = call(self.opts.script, n.scriptUri, copy(n))\n",
        "\telseif t == \"script\" then\n"
        "\t\t-- (lane 16) a live script node, held: an imported program never runs\n"
        "\t\t-- until a person runs it; until then the preview or card below shows\n"
        "\t\tdo\n"
        "\t\t\tlocal okc, code = pcall(function() return require(\"./code_node\").design_file_code(n, out) end)\n"
        "\t\t\tif okc then out.code = code end\n"
        "\t\tend\n"
        "\t\tlocal img = call(self.opts.script, n.scriptUri, copy(n))\n",
    ),
    (
        "\t\tself.W.add(\"script\", \"script node kept inert (not run)\", vid)\n",
        "\t\t-- (lane 16) the card's look is a generated child: the node keeps the file's fields\n"
        "\t\tif type(out.code) == \"table\" then\n"
        "\t\t\trequire(\"./code_node\").design_file_card(n, out, function(key, t) return self:made(p, key, t) end)\n"
        "\t\tend\n"
        "\t\tself.W.add(\"script\", \"script node kept inert (not run)\", vid)\n",
    ),
]

PROJECT = [
    (
        # (01 integration) anchored on the links line alone, so lane 15's shader
        # sources between the two lines may come first
        "\tlocal links = Images.links(d.did)\n",
        "\t-- (lane 16) the design's own assets (scripts written since) go with it\n"
        "\tsources = require(\"./code_assets\").sources(d.did, sources)\n"
        "\tlocal links = Images.links(d.did)\n",
    ),
]

SERVICE = [
    (
        "local draft = Edit.draft(d)\n\tlocal ok, made = pcall(Ops.run, draft, args.ops)",
        "local draft = Edit.draft(d)\n"
        "\t-- (lane 16) the window's edits are the person's: only these approve scripts\n"
        "\tdraft.person = true\n"
        "\tlocal ok, made = pcall(Ops.run, draft, args.ops)",
    ),
]

LIBRARY = [
    (
        "            elseif row.example and args.index and args.index ~= 0 then\n",
        "            elseif row.kind == \"script\" then\n"
        "                -- (lane 16) a goodie as a live script node with an editable copy of its file\n"
        "                local name = assert(string.match(row.id, \"^script/([%w%-_]+)$\"), \"Unknown script\")\n"
        "                local source = read(row.body)\n"
        "                local res = create(args.name or row.title, require(\"./code_node\").library_doc(row.title, name, source))\n"
        "                require(\"./code_node\").library_assets(res.did, name, source)\n"
        "                return res\n"
        "            elseif row.example and args.index and args.index ~= 0 then\n",
    ),
]

ASSET_TOOL = (
    "Read, write or edit a design's text assets (scripts, shaders, SVG, JSON, text) by relative path, "
    "version checked. action: list | read | version | write | edit. write replaces text; "
    "edit applies edits [{find, replace, all?}] where each find must match once unless all. "
    "Pass expectedVersion from read (-1: must not exist) to avoid lost updates. "
    f"{saved_names.ASSET_SCHEME}scripts/<name>.js reads a bundled goodie. Script nodes using the path redraw at once."
)

EXECUTE_NOTE = (
    " Script nodes: InsertScript(parent?, {uri, source?, inputs?, x?, y?, width?, height?}), Insert of the file format script nodes, "
    "SetInputs(id, inputs), Rerun(id), Script(id), ConvertToLayers(id), ReadAsset(path), "
    "WriteAsset(path, text, {expectedVersion}?), EditAsset(path, edits, {expectedVersion}?), AssetVersion(path), ListAssets()."
)


OWN = ("engine/code_sha.luau", "engine/code_js.luau", "engine/code_js_parse.luau", "engine/code_js_regex.luau", "engine/code_node.luau", "engine/code_assets.luau",
       "engine/code_ops.luau", "engine/code_agent.luau", "engine/ext/p16_code.luau", "tab/ext/p16_code.luau")


def _long_open(text, i):
    """Length of a long bracket opener ([[, [=[, ...) at i, or 0."""
    if text[i] != "[":
        return 0
    j = i + 1
    while j < len(text) and text[j] == "=":
        j += 1
    return j - i + 1 if j < len(text) and text[j] == "[" else 0


def shrink(text):
    """Luau without comments, indentation or trailing blanks. Every newline
    stays (error lines keep their numbers) and no string changes: quoted,
    interpolated and long-bracket strings are copied as they are."""
    out, i, n = [], 0, len(text)
    line_start = True
    while i < n:
        c = text[i]
        if line_start and c in " \t":
            i += 1
            continue
        line_start = False
        if c == "\n":
            while out and out[-1] in (" ", "\t"):
                out.pop()
            out.append(c)
            line_start = True
            i += 1
        elif c == "-" and text.startswith("--", i):
            k = _long_open(text, i + 2) if i + 2 < n else 0
            if k:
                close = "]" + "=" * (k - 2) + "]"
                j = text.find(close, i + 2 + k)
                j = n if j < 0 else j + len(close)
                out.append("\n" * text.count("\n", i, j))  # keep line numbers
                if text.count("\n", i, j):
                    line_start = True
                i = j
            else:
                j = text.find("\n", i)
                i = n if j < 0 else j
        elif c in "\"'`":
            j = i + 1
            while j < n and text[j] != c:
                j += 2 if text[j] == "\\" else 1
            out.append(text[i:j + 1])
            i = j + 1
        elif c == "[" and _long_open(text, i):
            k = _long_open(text, i)
            close = "]" + "=" * (k - 2) + "]"
            j = text.find(close, i + k)
            j = n if j < 0 else j + len(close)
            out.append(text[i:j])
            i = j
        else:
            out.append(c)
            i += 1
    return "".join(out)


def apply(root, patch):
    if parity_lib.has(root, "engine/designs.luau", MARK):
        return  # already applied to this copy
    for need in ("engine/code_sha.luau", "engine/code_node.luau", "engine/code_js.luau", "engine/code_js_parse.luau", "engine/code_js_regex.luau",
                 "engine/code_assets.luau", "engine/code_ops.luau", "engine/code_agent.luau",
                 "engine/ext/p16_code.luau", "tab/ext/p16_code.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    for rel in OWN:  # (size budget: the shipped copies only, sources stay commented)
        f = root / rel
        f.write_text(shrink(f.read_text()))
    parity_lib.patch_text(root, "engine/designs.luau", DESIGNS)
    parity_lib.patch_text(root, "engine/edit.luau", EDIT)
    parity_lib.patch_text(root, "engine/ops.luau", OPS)
    parity_lib.patch_text(root, "engine/agent.luau", AGENT)
    parity_lib.patch_text(root, "engine/design_file.luau", DESIGN_FILE)
    parity_lib.patch_text(root, "engine/design_project.luau", PROJECT)
    parity_lib.patch_text(root, "engine/library.luau", LIBRARY)
    parity_lib.patch_text(root, "service.luau", SERVICE)
    parity_lib.add_tool(root, "design_asset", ASSET_TOOL, {
        "did": "string",
        "action": {"type": "string", "enum": ["list", "read", "version", "write", "edit"]},
        "path": "string",
        "text": "string",
        "edits": {"type": ["array", "string"], "description": "[{find, replace, all?}] or that list as JSON"},
        "expectedVersion": "integer",
    }, required=("did",))
    with parity_lib.manifest(root) as m:
        t = parity_lib.tool(m, "design_execute")
        if t and EXECUTE_NOTE not in t.get("description", ""):
            t["description"] = t["description"] + EXECUTE_NOTE
