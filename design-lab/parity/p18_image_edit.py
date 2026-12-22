"""Lane 18 Image editing: local background removal and replacement, vectorize.

New overlay modules (copied by build.py): engine/imgcodec.luau (PNG/JPEG in,
PNG out), engine/imgops.luau (mask, composite, trace), engine/imgedit.luau
(jobs, lineage, restore), engine/ext/p18_image_edit.luau (service calls and the
design_image_edit tool), tab/imgedit_sheet.luau and tab/ext/p18_image_edit.luau
(Image section, palette and context menu rows).

Anchored edits here, each keeping its anchor so later lanes still match:
  engine/library.luau  exposes the render controller for prompt backdrops
  engine/agent.luau    Generate(layer, input, "remove-background" | "replace-background" | "vectorize-image")
                       and the file format order Generate(kind, layer, input)
  service.luau         queues those after design_execute commits
  zeron-plugin.json    design_image_edit tool, Generate kinds in design_execute
"""
import re

import parity_lib

GENERATE = '''
    -- (lane 18) image edits: Generate(layer, input, kind) or the format's Generate(kind, layer, input)
    do
        local ImageEdit = require("./imgedit")
        local base = env.Generate
        env.Generate = api("Generate", function(a, b, c, opts)
            local r = ImageEdit.parse_generate(a, b, c, opts)
            if not r then
                return base(a, b, c, opts)
            end
            assert(type(r.layer) == "string" and draft:find(r.layer), "Generate needs an existing layer that shows the image")
            if r.params.target ~= nil then
                local t = draft:find(r.params.target)
                assert(t and t.node.type == "frame", "Generate needs an existing frame to trace into")
            end
            draft.imageEdits = draft.imageEdits or {}
            assert(#draft.imageEdits < 16, "Use at most 16 image edits per snippet")
            table.insert(draft.imageEdits, r)
            return nil
        end)
    end
'''

SUBMIT = '''
		if ok and draft and type(result) == "table" and not result.error and draft.imageEdits then
			result.imageEditRequests = require("./engine/imgedit").submit(d, draft, chat)
		end'''

TOOL_DESC = (
    "Edit an image layer locally, without any network service. action: remove_background (cutout with alpha, "
    "params tolerance 1-100, feather, edge, contiguous, decontaminate, strokes), replace_background (keeps the "
    "subject; provider color with color #rrggbb, image with params.backgroundKey, local with prompt for the "
    "configured local image model, or agent: then supply the PNG with action=background, ticket, base64), "
    "vectorize (traced colour paths beside or over the image, params colors 2-24, detail 1-10, smooth 0-10, "
    "placement replace|beside), restore (back to the original picture or raster), info (sizes, image models), "
    "status, cancel, retry (a failed, cancelled or conflicting ticket again). For provider local, model picks "
    "one of info's image models; without it the first configured one. "
    "Give did, target or ids (up to 16) and expectedVersion. Each layer returns a ticket; poll with "
    "action=status. A result applies itself as one undo step unless the layer changed meanwhile (status "
    "conflict). The original image is always kept for restore. Full resolution where the engine can (up to 48 MP, "
    "also WebP and GIF); otherwise PNG and JPEG up to 4.2 MP, larger ones reduced (the job says scale).")

GENERATE_DOC = (
    ' Generate(layer, "", "remove-background"), Generate(layer, prompt, "replace-background") and '
    'Generate(frame, imageLayer, "vectorize-image") edit an existing image locally; see design_image_edit for status.')


def _insert_after_line(text, needle, block, what):
    i = text.find(needle)
    if i < 0:
        raise ValueError(f"lane 18: anchor for {what} not found: {needle[:60]!r}")
    if text.find(needle, i + 1) >= 0:
        raise ValueError(f"lane 18: anchor for {what} is ambiguous")
    j = text.index("\n", i)
    return text[:j] + block + text[j:]


def apply(root, patch):
    if parity_lib.has(root, "engine/agent.luau", "(lane 18) image edits"):
        return
    for need in ("engine/imgcodec.luau", "engine/imgops.luau", "engine/imgedit.luau",
                 "engine/ext/p18_image_edit.luau", "tab/imgedit_sheet.luau", "tab/ext/p18_image_edit.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")

    # The render controller, for prompt-made backdrops (queue, status, cancel).
    lib = root / "engine/library.luau"
    text = lib.read_text()
    anchor = '    serve("library", library)'
    if text.count(anchor) != 1:
        raise ValueError("lane 18: library.luau serve(\"library\") anchor")
    text = text.replace(anchor, "    M.image_controller = function() return controller end\n" + anchor)
    lib.write_text(text)

    # Generate kinds: wrap after the last definition of env.Generate, before `return env`.
    agent = root / "engine/agent.luau"
    text = agent.read_text()
    start = text.rfind("env.Generate = api(\"Generate\"")
    if start < 0:
        raise ValueError("lane 18: env.Generate not found in agent.luau")
    m = re.compile(r"\n\treturn env\nend\n").search(text, start)
    if not m:
        raise ValueError("lane 18: `return env` after Generate not found")
    text = text[:m.start()] + GENERATE + text[m.start():]
    agent.write_text(text)

    # Queue the snippet's image edits once design_execute has committed.
    svc = root / "service.luau"
    text = svc.read_text()
    start = text.find("pcall(Agent.execute, zeron, d, snippet")
    if start < 0:
        raise ValueError("lane 18: Agent.execute call not found in service.luau")
    off = text.find('emit("working", { did = d.did, chat = chat, on = false })', start)
    if off < 0:
        raise ValueError("lane 18: working-off emit after Agent.execute not found")
    text = text[:off] + _insert_after_line(text[off:], 'emit("working", { did = d.did, chat = chat, on = false })', SUBMIT, "execute hook")
    svc.write_text(text)

    parity_lib.add_tool(root, "design_image_edit", TOOL_DESC, dict(
        action="string", did="string", target="string", ids={"type": "array", "items": {"type": "string"}},
        expectedVersion="integer", prompt="string", provider="string", color="string", placement="string",
        params="string", ticket="string", base64="string", model="string"), ["action"])
    with parity_lib.manifest(root) as man:
        for t in man["tools"]:
            if t["name"] == "design_execute":
                t["description"] += GENERATE_DOC
