"""Lane 17 Generation: model choice for raster and SVG, the per-layer generation
queue (cancel, retry, iterate, restore, use), reference images and art
direction for a run, linked variants and attributed stock photos.

The engine and window code are overlay modules (engine/generation.luau,
engine/gen_jobs.luau, engine/render.luau, engine/ext/p17_generation.luau,
tab/ext/p17_generation.luau). This module only teaches the agent API about the
new options, registers the design_generation tool and, on an assembly that
is already packed (the parity loader's copy of an assembled plugin), adapts
the packed guides with generation_guides, as build.py does after pack().
"""
import sys
from pathlib import Path

import parity_lib

GENERATE_OLD = '''    env.Generate = api("Generate", function(id, prompt, kind)
        assert(type(id) == "string" and draft:find(id), "Generate needs an existing layer")
        assert(type(prompt) == "string" and #prompt <= 4000 and prompt:find("%S"), "Expected a nonempty prompt")
        assert(not kind or kind == "image" or kind == "svg", "Expected image or svg")
        draft.generation = draft.generation or {}
        assert(#draft.generation < 16, "Use at most 16 Generate calls per snippet")
        table.insert(draft.generation, {layer=id, prompt=prompt, kind=kind or "image"})
    end)'''

GENERATE_NEW = '''    env.Generate = api("Generate", function(id, prompt, kind, opts)
        assert(type(id) == "string" and draft:find(id), "Generate needs an existing layer")
        assert(type(prompt) == "string" and #prompt <= 4000 and prompt:find("%S"), "Expected a nonempty prompt")
        assert(not kind or kind == "image" or kind == "svg" or kind == "stock", "Expected image, svg or stock")
        assert(opts == nil or type(opts) == "table", "Options are a table: {model, variants, seed, references, direction}")
        local o = {}
        if opts then
            assert(opts.model == nil or type(opts.model) == "string", "model is a provider id from design_state generation.providers")
            assert(opts.variants == nil or (type(opts.variants) == "number" and opts.variants >= 1 and opts.variants <= 4), "variants is 1 to 4")
            assert(opts.seed == nil or type(opts.seed) == "number", "seed is a whole number")
            assert(opts.references == nil or type(opts.references) == "boolean" or type(opts.references) == "table", "references is true, false or a list of media keys")
            assert(opts.direction == nil or (type(opts.direction) == "string" and #opts.direction <= 600), "direction is up to 600 characters")
            o = {model=opts.model, variants=opts.variants, seed=opts.seed, references=opts.references, direction=opts.direction}
        end
        draft.generation = draft.generation or {}
        assert(#draft.generation < 16, "Use at most 16 Generate calls per snippet")
        table.insert(draft.generation, {layer=id, prompt=prompt, kind=kind or "image", opts=o})
    end)'''

FORGET_OLD = 'require("./engine/design_project").forget(did)'
FORGET_NEW = ('pcall(function() require("./engine/library").generation.jobs.forget(did) end)\n    '
              'require("./engine/design_project").forget(did)')


def packed_guides(root):
    """Re-adapt the packed guides in an assembly copied from an already built
    plugin; build.py itself runs generation_guides.integrate after pack(), so
    an unpacked tree is left alone. Idempotent. Never writes a shared pack."""
    root = Path(root)
    pack, catalog = root / "engine/pack", root / "catalog.luau"
    if not pack.is_dir() or not catalog.is_file() or 'kind="guide"' not in catalog.read_text():
        return None
    real = root.resolve()
    for p in (root / "engine", pack, catalog):
        if p.is_symlink() or not p.resolve().is_relative_to(real):
            raise ValueError(f"{p} is linked from elsewhere: refusing to adapt guides in a shared pack")
    if any(f.is_symlink() for f in pack.iterdir()):
        raise ValueError(f"{pack} holds links: refusing to adapt guides in a shared pack")
    lab = str(Path(__file__).resolve().parent.parent)
    if lab not in sys.path:
        sys.path.insert(0, lab)
    import generation_guides as gg
    texts = gg.adapt_pack(root)
    texts["engine/guide_text"] = (root / "engine/guide_text.luau").read_text()
    gg.check(texts)
    return len(texts) - 1


def apply(root, patch):
    if parity_lib.has(root, "engine/agent.luau", "function(id, prompt, kind, opts)"):
        packed_guides(root)
        return  # already applied
    for need in ("engine/generation.luau", "engine/gen_jobs.luau", "engine/ext/p17_generation.luau",
                 "tab/ext/p17_generation.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "engine/agent", [(GENERATE_OLD, GENERATE_NEW)])
    patch(root, "service", [(FORGET_OLD, FORGET_NEW)])
    with parity_lib.manifest(root) as m:
        for tool in m["tools"]:
            if tool["name"] == "design_execute":
                tool["description"] = tool["description"].replace(
                    ' Use Generate(layer, prompt, "image") for art or "svg" for editable vectors.',
                    ' Use Generate(layer, prompt, "image") for art, "svg" for editable vectors or "stock" for an attributed photo '
                    'search (only when asked or after image generation failed). Optional 4th argument '
                    '{model, variants=1-4, seed, references, direction}.')
                props = tool["input"]["properties"]["snippet"]
                props["description"] = props["description"].replace(
                    "Generate(layer, prompt, kind)", "Generate(layer, prompt, kind, opts)")
            if tool["name"] == "design_state":
                tool["description"] += (" generation.providers lists image models, SVG providers and stock sources "
                                        "(route local or agent); generation.selected is the person's choice.")
            if tool["name"] == "design_generate":
                tool["description"] += " For per-layer jobs (cancel, retry, restore) use design_generation."
    parity_lib.add_tool(
        root, "design_generation",
        "Manage a design's generation jobs. action: list (did, optional layer), cancel|retry|iterate|discard|restore|use "
        "(did, job; iterate takes prompt), clear (did, optional layer), prefs (kind image|svg|stock, model), "
        "references (did; add=layer id with an image fill, or key with remove=true or on=bool), direction (did, text). "
        "Jobs keep their brief, provider, prior fill and result. restore puts back the fill a job replaced.",
        {"did": "string", "action": "string", "job": "string", "layer": "string", "prompt": "string", "model": "string",
         "kind": "string", "add": "string", "key": "string", "remove": "boolean", "on": "boolean", "text": "string",
         "variants": "integer"},
        ["action"])
    packed_guides(root)
