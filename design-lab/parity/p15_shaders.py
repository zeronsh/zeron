"""Lane 15: project GLSL shaders (parity IDs 101-107, reports/15.md).

New modules come from the overlay (engine/lab_shader.luau, tab/shader_input.luau,
engine/ext/p15_shaders.luau, tab/ext/p15_shaders.luau, shaders/custom.cjs).
This file only threads them into the assembled plugin with small, anchored
hunks. The library shaders' GPU fast path (tab/gpu.luau) is not touched:
custom shaders use ids ("custom/<key>") that the GPU index never offers, so
they always take the streamed worker path, which compiles them isolated in
a SwiftShader-only headless page with time and size limits.
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
from pathlib import Path
import re

import parity_lib as P

MARK = "lab_shader"


def _scene(root):
    rel = "engine/scene.luau"
    if P.has(root, rel, MARK):
        return
    P.patch_text(root, rel, [
        # A custom paint's live id: every value and sampler binding.
        ('        if live and v[SavedNames.KEY] then live = require("./live_key")(live, v[SavedNames.KEY]) end\n',
         '        if live and v[SavedNames.KEY] then live = require("./live_key")(live, v[SavedNames.KEY]) end\n'
         '        if not live and #url <= 200 and type(v[SavedNames.KEY]) == "table" and type(v[SavedNames.KEY].shader) == "table" then\n'
         '            local ck = require("./lab_shader").key_of_fill(v)\n'
         '            if ck then\n'
         '                live = require("./lab_shader").live_id(ck, v[SavedNames.KEY].shader, images)\n'
         '                require("./lab_shader").note(url, images)\n'
         '            end\n'
         '        end\n'),
        ("local function effects(v: any): { any }?",
         "local function effects(v: any, images: any?): { any }?"),
        ('			elseif e.type == "background_blur" then\n'
         '				table.insert(out, { k = "bgblur", radius = math.max(U.num(e.radius, 0), 0) })\n',
         '			elseif e.type == "background_blur" then\n'
         '				table.insert(out, { k = "bgblur", radius = math.max(U.num(e.radius, 0), 0) })\n'
         '			elseif e.type == "shader" then\n'
         '				local x = require("./lab_shader").scene_effect(e, images)\n'
         '				if x then table.insert(out, x) end\n'),
        ("			item.fx = effects(node.effect)\n",
         "			item.fx = effects(node.effect, opts.images)\n"),
        ('	require("./paint_runtime")(out)\n',
         '	require("./paint_runtime")(out)\n'
         '	require("./lab_shader").scene(out)\n'),
    ])


def _stream(root):
    rel = "engine/stream.luau"
    if P.has(root, rel, MARK):
        return
    P.patch_text(root, rel, [
        ('        if type(args.id) ~= "string" or #args.id > 160 then return nil, nil, invalid("Unknown live shader") end\n',
         '        if type(args.id) ~= "string" or #args.id > 160 then return nil, nil, invalid("Unknown live shader") end\n'
         '        if string.match(args.id, "^custom/%x+[%x%+]*$") then\n'
         '            return require("./lab_shader").request(z, args, require("./images").get)\n'
         '        end\n'),
        ("        if frame.gone then\n"
         "            if reply.base64 then late[frame.key] = {reply=reply, at=os.time()} end\n",
         '        require("./lab_shader").reply(frame.request, args, reply)\n'
         "        if frame.gone then\n"
         "            if reply.base64 then late[frame.key] = {reply=reply, at=os.time()} end\n"),
    ])


def _motion(root):
    rel = "tab/motion.luau"
    if P.has(root, rel, "shader_input"):
        return
    P.patch_text(root, rel, [
        ("                local src = {root=table.clone(root), at=at, layer=layer, token=p.inputId}\n",
         "                local src = {root=table.clone(root), at=at, layer=layer, token=p.inputId, roles=p.labInputs}\n"),
        ("            if not src.sent then args.input = src.png end\n",
         "            if not src.sent then args.input = src.png end\n"
         "            if src.roles then\n"
         "                args.input = nil\n"
         "                if not src.sent then args.inputs = src.pngs end\n"
         "                args.text = src.roles.text == true or nil\n"
         "            end\n"),
        ('                require("./backdrop")(U,src,function(png)\n',
         '                (if src.roles then require("./shader_input") else require("./backdrop"))(U,src,function(png)\n'),
    ])


def _draw(root):
    rel = "tab/draw.luau"
    if P.has(root, rel, "it.fxl"):
        return
    # A shader effect's output layer (engine/lab_shader.luau scene) replaces
    # the subtree while it has a frame or a stored still (`fxs`: exports and
    # screenshots), and is left out while it has neither.
    P.patch_text(root, rel, [
        ("		elseif (hide and hide[it.id]) or it.hidden or (after and i < after and i + (it.n or 0) < after) then\n",
         "		elseif (hide and hide[it.id]) or it.hidden or (after and i < after and i + (it.n or 0) < after)\n"
         "			or (it.fxl ~= nil and (it.fxs or Motion.frame(it.fxl) ~= nil))\n"
         "			or (it.fxo ~= nil and not it.fxs and (it.fill == nil or it.fill[1] == nil or Motion.frame(it.fill[1].live) == nil)) then\n"),
        # (a project shader's paint draws its stored still until it has a frame)
        ("			if p.inputId and not bitmap then continue end\n",
         "			if p.inputId and not bitmap and not p.labInputs then continue end\n"),
    ])


# The two places Export.html builds scene items. Other lanes add options to
# these calls (lane 12 passes `images = p12_sizes`), so each is matched by
# its shape, whatever the options, and must occur exactly once.
EXPORT_SITES = [
    (re.compile(r"^(\t+)local its = Scene\.items\(rt, \{[^\n]*\}\)\n", re.M),
     lambda m: m.group(0) + m.group(1) + 'its = require("./lab_shader").html_items(its, opts)\n'),
    (re.compile(r"^(\t+local items = entry\.items or )(Scene\.items\(root, \{[^\n]*\}\))\n", re.M),
     lambda m: m.group(1) + 'require("./lab_shader").html_items(' + m.group(2) + ", opts)\n"),
]


def _export(root):
    rel = "engine/export.luau"
    if P.has(root, rel, MARK):
        return
    # Export.html writes document nodes: the shader effects' output layers
    # (no node of their own) go through lab_shader.html_items first, which
    # hands them to lane 23's normalizer when the plugin has it and leaves
    # them out otherwise.
    f = Path(root) / rel
    text = f.read_text()
    for pattern, repl in EXPORT_SITES:
        found = pattern.findall(text)
        if len(found) != 1:
            raise ValueError(f"{rel}: Scene.items site found {len(found)} times: {pattern.pattern[:60]!r}")
        text = pattern.sub(repl, text, count=1)
    f.write_text(text)


def _library(root):
    rel = "engine/library.luau"
    if P.has(root, rel, MARK):
        return
    # A custom fill gets a neutral poster until its first still is stored.
    P.patch_text(root, rel, [
        ('        local row = index[string.match(url, "^lab:(.+)$") or ""]\n',
         '        local row = index[string.match(url, "^lab:(.+)$") or ""]\n'
         '        if not row and string.match(url, "^lab:custom/%x+") then\n'
         '            local img = Images.put(require("./lab_shader").PLACEHOLDER)\n'
         '            Images.link(d.did, url, img.key)\n'
         '            links[url] = "img:" .. img.key\n'
         '        end\n'),
    ])


def _design_file(root):
    rel = "engine/design_project.luau"
    if not P.has(root, rel, MARK):
        P.patch_text(root, rel, [
            ("	local design, warnings = DesignFile.fromDesignFile(doc, { shader = shader, preview = Objects.previews(files) })\n",
             '	local labFill, labEffect = require("./lab_shader").importer(shader, files)\n'
             "	local design, warnings = DesignFile.fromDesignFile(doc, { shader = labFill, effect = labEffect, preview = Objects.previews(files) })\n"),
            ("	local sources = if row then z.json.decode(row.sources) else {}\n",
             "	local sources = if row then z.json.decode(row.sources) else {}\n"
             '	for url, text in require("./lab_shader").sources(d.doc) do\n'
             "		sources[url] = text\n"
             "	end\n"
             '	require("./lab_shader").strip(data)\n'),
        ])
    rel = "engine/design_file.luau"
    if not P.has(root, rel, "labKey"):
        P.patch_text(root, rel, [
            ('			if type(x) == "table" and x.type == "shader" then\n'
             '				self.W.add("shader-effect", "shader effect kept inert", id)\n',
             '			if type(x) == "table" and x.type == "shader" then\n'
             "				local labKey = call(self.opts.effect, basename(x.url), copy(x))\n"
             "				if labKey then\n"
             "					x.labKey = labKey\n"
             "				else\n"
             '					self.W.add("shader-effect", "shader effect kept inert", id)\n'
             "				end\n"),
        ])


def _tool(root):
    with P.manifest(root) as m:
        if P.tool(m, "design_shader"):
            return
    P.add_tool(
        root, "design_shader",
        "Project GLSL shaders (WebGL 1 fragment shaders with annotated uniforms). "
        "action=check validates source; list shows the shaders a design uses; read shows a layer's "
        "shader fills/effects with their generated controls; apply adds source, a stored key or a "
        "library shader id as a fill or an effect (one undo step); uniforms sets values (and a fill's "
        f"still time) by index. Samplers take \"{saved_names.SAMPLER_PREFIX}object\", \"{saved_names.SAMPLER_PREFIX}background\" or a picture url.",
        {
            "action": {"type": "string", "enum": ["check", "list", "read", "apply", "uniforms"]},
            "did": "string",
            "target": "string",
            "source": "string",
            "key": "string",
            "library": "string",
            "as": {"type": "string", "enum": ["fill", "effect"]},
            "uniforms": {"type": ["object", "string"]},
            "path": "string",
            "name": "string",
            "index": "integer",
            "time": "number",
            "expectedVersion": "integer",
        },
        ["action"],
    )


def apply(root, patch):
    _scene(root)
    _stream(root)
    _motion(root)
    _draw(root)
    _export(root)
    _library(root)
    _design_file(root)
    _tool(root)
