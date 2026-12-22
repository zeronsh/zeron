#!/usr/bin/env python3
"""Assemble a local Zeron plugin without publishing either input."""
import saved_names
import argparse
import os
import io
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

from pack import HERE, pack

VU = "dfd8ab06325f1c3d3d519c20000ceb9eaf103eb4"
REMOTE = "https://github.com/hoangvu12/zeron-design.git"


def patch(root, path, replacements):
    f = root / (path + ".luau")
    text = f.read_text()
    for before, after in replacements:
        if isinstance(before, tuple):
            start, end = before
            i = text.index(start)
            j = text.index(end, i + len(start))
            before = text[i:j]
        if text.count(before) != 1:
            raise ValueError(f"{path}: ambiguous or missing anchor {before[:80]}")
        text = text.replace(before, after)
    if "SavedNames." in text and "local SavedNames" not in text:
        rel = os.path.relpath("engine/saved_names", os.path.dirname(path) or ".")
        lines = text.split("\n")
        at = next((i for i, line in enumerate(lines) if not line.startswith("--!")), 0)
        lines.insert(at, f'local SavedNames = require("{rel if rel.startswith(".") else "./" + rel}")')
        text = "\n".join(lines)
    f.write_text(text)


def integrate(root):
    # Keep class-only Tailwind fragments available, use standalone CSS for full documents.
    patch(root, "engine/export", [
        ('local tw = opts.css == "tailwind"', 'local tw = opts.css == "tailwind" and opts.scaffold == false and opts.prototype ~= true'),
        (('if #fams > 0 then', 'if css ~= "" then'),
         """table.insert(head, [=[<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; font-src data:; script-src 'unsafe-inline'; media-src data: blob:; base-uri 'none'; form-action 'none'">]=])
    """)])
    patch(root, "engine/share", [
        (('M.TAILWIND =', 'function M.is_link'), 'M.PRIVACY = "Local HTML file"\n'),
        (("html = replace(html, '<script src=", '-- A title,'), ''),
        (('function M.steps(', 'return M\n'), 'function M.steps() return "Open the saved HTML file locally." end\n\n')])
    patch(root, "engine/resolve", [
        ("if not literal then\n\t\t\t\tself:problem(node,",
         'if not literal and not string.match(v, "^%$%d+%.?%d*$") then\n\t\t\t\tself:problem(node,')])
    patch(root, "engine/webfonts", [
        (("function M.need(", "function M.wanted("), "function M.need() return {}, {} end\n\n")])
    # Multiple scene requests can race while indexing the same content.
    # Only the primary-key conflict is benign. Never replace existing bytes.
    patch(root, "engine/images", [
        (('local there = zeron.db.query("SELECT key FROM images WHERE key = ?', 'return { key = key, mime = mime, w = w'),
         'zeron.db.exec("INSERT INTO images (key, mime, w, h, size, data, at) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(key) DO NOTHING", { key, mime, w or 0, h or 0, size, text, os.time() }):await()\n\t'),
        (("function M.fetch_remote(", "\nreturn M"), "function M.fetch_remote() return {}, {} end\n")])
    patch(root, "engine/icons", [
        (("function M.need(", "function M.used("), '''local local_icons = require("./local_icons")
function M.need(names)
    local missing = {}
    for _, name in names do
        if not mem[name] then
            local svg = local_icons[string.match(name, "[^:]+$") or name]
            if svg then M.put(name, svg) end
            if not mem[name] then table.insert(missing, name) end
        end
    end
    return missing
end

''')])
    patch(root, "service", [
        ('local M = {}', 'local M = {}\nlocal Library = require("./engine/library")'),
        ('serve("import", function(args)', '''Library.install(zeron, serve, emit, held, exclusive, tell_changed)
serve("import", function(args)'''),
        ("local img = Images.put(args.base64)", "local img = Images.put(args.base64)\n    if args.localMedia then args.url = \"media:\" .. img.key end"),
        ('local doc, warnings = Files.read(zeron, args.text)', '''local imported = Library.import(args)
    if imported then return imported end
    local doc, warnings = Files.read(zeron, args.text)'''),
        ('return { text = Files.write(d.doc), name = d.name }', '''return Library.export(d, args.format) or { text = Files.write(d.doc), name = d.name }'''),
        ('return Guide.topic(args.topic, call and call.chat)', '''return Library.topic(args.topic) or Guide.topic(args.topic, call and call.chat)'''),
        ('return Guide.first(chat, { open = open, recent = recent })',
         '''local state = { open = open, recent = recent, generation = Library.generation.state(chat) }
        if type(_args) == "table" and type(_args.did) == "string" then
            if Designs.exists(_args.did) then
                local d = held(_args.did)
                local sel = Designs.kv_get("sel:" .. d.did) or {}
                state.design = {did=d.did, name=d.name, version=d.version, selection=sel.ids or {}}
            else
                state.error = "Design not found"
            end
        end
        return Guide.first(chat, state)'''),
        ('before = d.version\n', '''before = d.version
        if args.expectedVersion ~= nil and args.expectedVersion ~= before then
            return {error="Design changed. Read state and rebase this edit.", version=before, did=d.did}
        end
'''),
        ('if ok and draft and type(result) == "table" and not result.error and draft.comment_ops',
         '''if ok and draft and type(result) == "table" and not result.error and draft.generation then
            result.generationRequests = Library.generation.submit(d, draft, chat)
        end
        if ok and draft and type(result) == "table" and not result.error and draft.comment_ops''')])
    f = root / "service.luau"
    f.write_text(f.read_text().replace("Images.links(d.did)", "Library.bind(d)"))
    patch(root, "engine/agent", [
        ("env.print = env.Print", '''env.print = env.Print
    env.Material = api("Material", require("./library").material)
    env.Generate = api("Generate", function(id, prompt, kind)
        assert(type(id) == "string" and draft:find(id), "Generate needs an existing layer")
        assert(type(prompt) == "string" and #prompt <= 4000 and prompt:find("%S"), "Expected a nonempty prompt")
        assert(not kind or kind == "image" or kind == "svg", "Expected image or svg")
        draft.generation = draft.generation or {}
        assert(#draft.generation < 16, "Use at most 16 Generate calls per snippet")
        table.insert(draft.generation, {layer=id, prompt=prompt, kind=kind or "image"})
    end)''')])
    patch(root, "engine/guide_text", [
        ('M.CORE = [[', 'M.CORE = [[\n' + (HERE / "workflow.md").read_text() + '\n'),
        (("### Sharing a link", "\n]]"), "### Review\nUse a local .zreview file to exchange feedback. Do not publish the prototype.\n")])
    patch(root, "zeron", [
        ('ui.invoke("zeron.compose.insert", text)', '''M.open("home")
        ui.invoke("zeron.compose.insert", {text=text, newDraft=true})''')])
    patch(root, "init", [
        ('require("./tab/dev").register(zeron, Shell, source_of, dark)', 'require("./tab/dev").register(zeron, Shell, source_of, dark, hold)'),
        (('ui.open_files({ title = "Open design"', '-- Agents at work, by Design:'),
         '''require("./tab/project_files").open(zeron, function(made: any)
        if type(made) ~= "table" or not made.did then return end
        open(made.did, made.name, panel)
        if made.warnings and #made.warnings > 0 then zeron.toast(tostring(made.warnings[1])) end
        if done then done() end
        Assets.put_pictures(zeron, made.did, made.images or {}, function(msg: string)
            if msg ~= "" then zeron.toast(`Design: {msg}`) end
        end)
    end)
end
require("./tab/project_files").listen(zeron, KIND)

''')])
    patch(root, "service", [
        ('Designs.delete(did)', 'require("./engine/design_project").forget(did)\n    Designs.delete(did)')])
    patch(root, "tab/shell", [
        ('ui.presence(save_kind,', '''require("./project_files").exports(source, Kit, L, Look, require("./lab").save),
        ui.presence(save_kind,''')])
    patch(root, "gallery", [
        ('label = "Open design…",', 'label = "Open design or design file…",'),
        ('ui.text { "Open…" },', 'ui.text { "Open design file…" },'),
        ("Make one with New, open a .zdesign file, or ask an agent to design something.",
         "Open a design file, .zdesign, SVG or HTML artifact (.html or .zip)."),
        ('local query = ui.use_state("")', '''local query = ui.use_state("")
        local mode = ui.use_state("designs")
        local library = require("./library")(ctx, panel)'''),
        ('Text { "Designs", style = "title", heading = 1, grow = 1, min_w = 0 },', '''Tabs {
                        value = mode, size = "sm", label = "Design Lab",
                        options = { {value="designs", label="Designs"}, {value="library", label="Library"} },
                    },
                    ui.div { grow=1 },'''),
        ('\t\t\t\tui.row {\n\t\t\t\t\tw_full = true,\n\t\t\t\t\tgap = "$space.3",\n\t\t\t\t\titems = "center",\n\t\t\t\t\tui.div {\n\t\t\t\t\t\tw = 280,',
         '''                ui.presence(function() return mode:get() end, function(which)
                    if which == "library" then return ui.div {} end
                    return ui.row {
                    w_full = true, gap = "$space.3", items = "center",
                    ui.div { w = 280,'''),
        ('\t\t\t\t},\n\t\t\t}\n\t\tend\n\t\tlocal function body()', '''                }
                end, { w_full=true }),
            }
        end
        local function body()'''),
        ('\t\t\t\t\t\tbody(),', '''                        ui.presence(function() return mode:get() end, function(which)
                            if which == "library" then return library(width) end
                            return body()
                        end, { w_full=true }),''')])
    patch(root, "tab/shell", [
        ('label = "Share link…"', 'label = "Save review copy…"'),
        ('for _, t in TOOLS do\n\t\t\tlocal name, key', 'require("./lab").actions(source, sel_ids, edit, acts)\n        for _, t in TOOLS do\n\t\t\tlocal name, key')])
    import play_fast
    play_fast.integrate(root, patch)
    import play_input_patch
    play_input_patch.integrate(root, patch)
    import board_patch, pan_patch, comments_patch, live_patch, font_patch, speed_patch, pin_storage_patch, frame_patch, latency_patch, timeline_patch, glyph_patch, gpu_patch, load_patch
    for extension in (board_patch, pan_patch, comments_patch, live_patch, font_patch, speed_patch, pin_storage_patch, frame_patch, latency_patch, timeline_patch, glyph_patch, gpu_patch, load_patch):
        extension.integrate(root, patch)
    play_fast.suspend_editor(root, patch)
    for path in root.rglob("*.luau"):
        if "pack" not in path.parts:
            text = path.read_text().replace("design-pure", "design-lab")
            if "zeron.fetch(" in text:
                raise ValueError(f"Network call remains in {path}")
            path.write_text(text)


def manifest(root):
    file = root / "zeron-plugin.json"
    m = json.loads(file.read_text())
    del m["signature"]
    m.update(id="design-lab", name="Design Lab",
             description="Canvas, local design library, prototypes and review. Based on Vu’s Zeron Design.")
    m["permissions"].remove("network")
    m["permissions"].append("navigate")
    for tool in m["tools"]:
        if tool["name"] == "design_execute":
            tool["input"]["properties"]["expectedVersion"] = {"type": "integer"}
            tool["description"] += ' Use Generate(layer, prompt, "image") for art or "svg" for editable vectors. Check generationRequests for status and follow-up tools.'
            tool["input"]["properties"]["snippet"]["description"] += " Also supports Generate(layer, prompt, kind) and Material(id)."
        if tool["name"] == "design_state":
            tool["input"]["properties"]["did"] = {"type": "string"}
            tool["description"] += " Pass did to get design.version for that board. Check generation for localImage availability, queue activity, SVG and media support and your recent job statuses."
        if tool["name"] == "design_guide":
            tool["description"] += " For local references use lab or an ID from design_library."
    for name, desc, fields, required in [
        ("design_library", "Find local kits, shader scenes, scripts, styles, looks and guides. "
         "Actions list, read (source or examples), preview, create (editable copy, index 1-based, 0 for live fill, -1 for all examples).",
         dict(query="string", kind="string", id="string", action="string", name="string",
              examples="boolean", index="integer", offset="integer", limit="integer"), []),
        ("design_timeline", "Read animation tracks by did. To replace, pass expected=revision and data as timeline JSON (see design_guide).",
         dict(did="string", data="string", expected="string"), ["did"]),
        ("design_import_file", "Open a design file project in this chat. No arguments opens the desktop picker with linked assets. "
         "If pending, call again with ticket. Or pass inline design file JSON as text. For a local path use the bundled CLI zeron plugin design-import FILE. Returns did and version.",
         dict(text="string", name="string", ticket="string"), []),
        ("design_svg", "Insert editable SVG markup inside an existing frame using did, target and expectedVersion. Omit all three to create a design.",
         dict(svg="string", name="string", did="string", target="string", expectedVersion="integer"), ["svg"]),
        ("design_generate", "Poll a Generate ticket for automatic placement status. Or submit prompt to a configured local model, then poll ticket to retrieve a fill (with did) or a new design (without did).",
         dict(did="string", prompt="string", ticket="string", width="integer", height="integer", seed="integer"), []),
        ("design_render", "Get a looping live shader by default. Keep the entire fill. Place one live filter above editable artwork. Avoid stacking a baked copy beneath it, which doubles text. Only use still=true for PNG or gif=true for a short GIF. Supply did to obtain an image fill, or omit to create a design. Requires the optional local worker.",
         dict(did="string", id="string", text="string", time="number", preset="string", uniforms="string", gif="boolean", still="boolean"), ["id"]),
        ("design_media", "Supply did and PNG, JPEG, GIF or WebP base64 to obtain a local image fill. Add target and expectedVersion to apply it to a layer now.",
         dict(did="string", base64="string", target="string", expectedVersion="integer"), ["did", "base64"])]:
        props = {k: {"type": v} for k, v in fields.items()}
        m["tools"].append(dict(name=name, description=desc, input=dict(type="object", properties=props, required=required)))
    file.write_text(json.dumps(m, indent=2) + "\n")


def main():
    import desktop
    desktop.build()
    build = HERE / "build"
    p = argparse.ArgumentParser()
    p.add_argument("--vu", type=Path, default=build / "vu")
    p.add_argument("--fetch-vu", action="store_true", help="Clone the pinned plugin if missing")
    p.add_argument("--assets", type=Path, default=Path.home() / "Documents/dev/design-assets")
    p.add_argument("--renders", type=Path, default=build / "renders")
    args = p.parse_args()
    build.mkdir(exist_ok=True)
    if not args.vu.exists() and args.fetch_vu:
        subprocess.run(["git", "clone", "--no-checkout", REMOTE, args.vu], check=True)
    if not args.vu.is_dir():
        p.error("Supply --vu /path/to/zeron-design or --fetch-vu")
    if not (args.assets / (saved_names.GUIDE_DIR + "/SKILL.md")).is_file():
        p.error("Supply --assets /path/to/design-assets")
    archive = subprocess.check_output(["git", "-C", args.vu, "archive", VU])
    with tempfile.TemporaryDirectory(dir=build) as temp:
        root = Path(temp) / "design-lab"
        with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
            tar.extractall(root, filter="data")
        for path in root.glob(".*"):
            shutil.rmtree(path) if path.is_dir() else path.unlink()
        vu_files = [p.relative_to(root) for p in root.rglob("*") if p.is_file()]
        shutil.copytree(HERE / "overlay", root, dirs_exist_ok=True)
        integrate(root)
        manifest(root)
        pack(root, args.assets, args.renders)
        import generation_guides
        generation_guides.integrate(root, patch)
        shaders = json.loads((args.renders / "index.json").read_text())["shaders"]
        import gpu_build
        gpu_build.build(root,args.assets,shaders)
        stills = sorted("shader/" + k for k, row in shaders.items()
                        if row["kind"] == "Procedural" and row.get("motion") is False)
        patch(root, "tab/motion", [("M.stills = {}", "M.stills = {" +
              ",".join("[" + json.dumps(k) + "]=true" for k in stills) + "}")])
        inputs = sorted(k for k, v in shaders.items() if v["kind"] == "Image" and not v["inputs"]["text"])
        (root/"engine/image_effects.luau").write_text("return {"+",".join("["+json.dumps(k)+"]=true" for k in inputs)+"}\n")
        # parity lanes: design-lab/parity/pNN_*.py, sorted, apply(root, patch)
        from parity.loader import apply_all
        apply_all(root, patch)
        import repairs
        repairs.apply_all(root, patch)
        # Last: Vu's own comments and notes are worded in our terms (rules in saved_names.py).
        saved_names.reword_vu(root, vu_files)
        paths = [f for f in root.rglob("*") if f.is_file()]
        size = sum(f.stat().st_size for f in paths)
        print(len(paths), "files,", round(size/1048576, 2), "MiB")
        if len(paths) > 2000 or size > 50*1048576:
            raise ValueError("Plugin exceeds the host's package limits")
        dest = build / "design-lab"
        if dest.exists():
            shutil.rmtree(dest)
        root.rename(dest)
        print(dest)


if __name__ == "__main__":
    main()
