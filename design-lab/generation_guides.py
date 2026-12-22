"""Align every model-facing guide with Design Lab's generation workflow.

integrate(root, patch) runs on the assembled plugin after build.py's guide,
pack and font patches. It rewrites the core guide (engine/guide_text.luau),
derives a new Text.VERSION from the result so chats get the new core guide
once, and adapts each packed guide module (catalog rows of kind "guide") with
adapt(). adapt(key, text, path) is also safe to call from pack.py before a
guide is packed: it is idempotent, so integrate() then leaves it unchanged.

Every file it writes goes through replace_text: unchanged content is not
written at all, and changed content replaces the name with a new file, so an
assembly whose files are hard links to another tree never alters that tree.
"""
import hashlib
import json
import os
from pathlib import Path
import posixpath
import re
import tempfile

SPLIT = 228000  # pack.py's per-module character limit
PEN = "out/skills/pen-dev/"
NOTE = "Zeron Design Lab: a pen.dev reference"
LINK_NOTE = "Links name Design Lab guides: open one with design_guide"

PREAMBLE = (
    f"> {NOTE} for visual direction. Build with design_execute Luau as the core design_guide describes, "
    "translating JavaScript examples to it. Where a step names a tool Design Lab lacks, such as get_style, "
    "import_website or browser nodes, use the nearest Design Lab equivalent or skip it. A shader path like "
    'pencil://shaders/NAME.glsl is the design_library shader used as Material("shader/NAME"). '
    f"{LINK_NOTE} (topic = the link target without guide/) or design_library action=\"read\".\n\n"
)
LINKS_ONLY = f"> {LINK_NOTE} (topic = the link target without guide/) or design_library action=\"read\".\n\n"

GENERATE_MD = '''# Generate: images and vector artwork

`Generate` is a design_execute Luau function in Zeron Design Lab. Read this before calling it.

```luau
Generate(layerId, prompt, "image") -- an art-directed image fill on an existing frame or rectangle
Generate(layerId, prompt, "svg")   -- editable vector artwork inside an existing frame
Generate(layerId, query, "stock")  -- an attributed photo from an approved local source, only as a fallback
Generate(layerId, prompt, "image", {model = "sdxl", variants = 3, seed = 7, references = true, direction = "Risograph, two inks"})
```

- Options: `model` is a provider id from `design_state` `generation.providers` (otherwise the person's choice in `generation.selected` runs), `variants` (1-4, local image models) makes linked versions of one run that the person flips through as Variations, `seed` fixes the first seed, `references` (true by default: the design's enabled reference images; false for none; or a list of media keys) goes only to models marked `references`, and `direction` overrides the design's shared art direction.
- Every request becomes a job on its layer with its brief, provider and the fill it replaced. `design_generation` lists, cancels, retries, iterates with a new prompt, restores the previous fill or uses a result kept aside after a conflict.

- There is no image node. An image is a fill on an existing layer, and SVG artwork becomes vector layers inside its target frame.
- Insert the target first, then pass its id. At most 16 calls per snippet.
- The snippet result lists `generationRequests` with each request's status. `design_state` reports `generation`: worker, localImage, busy, svg and media.

## Generate it or build it

- Default to `"image"` for standalone artwork: a product, mascot, spot illustration, hero graphic, portrait, place or texture. Describe the medium in the prompt, from cut paper or ink to studio photography.
- Use native shapes and paths when their geometry conveys information or supports interaction: annotations, diagrams, charts and controls. On a generated shoe cutout, a translucent highlight can mark the heel cushion and a leader line can connect it to an editable label.
- Choose `"svg"` when the artwork needs editable vector paths, such as a one-ink emblem or a motif to recolour path by path. For a constructed mark, see the logo guide.
- These have a tool that fits them better:
  - icons, arrows, chevrons, checkmarks, UI glyphs: `icon` nodes
  - badges, tags, pills, buttons, cards, dividers: frames, shapes, strokes and layout
  - glows, grain, atmospheric and gradient backgrounds, abstract patterns, materials: gradient fills, `Material("shader/...")` fills or a script from design_library
  - artwork already in the document: `Copy` it or use an Instance
- For an image the person supplies, attach it with design_media. Use real assets for identifiable people, products and brands.

## How requests resolve

- With a configured local model an `"image"` request queues by itself and carries a ticket. Keep building the layout. Check it with `design_generate({ticket})` after finishing a section, never back to back, and never resubmit pending work. The finished image becomes the layer's fill unless someone changed that layer meanwhile.
- A request with status `"needs_agent"` (every `"svg"`, and images without a local model) is yours to fulfil within the brief:
  - SVG: write original markup for the prompt and call `design_svg({did, target, expectedVersion, svg})`. It draws inside the target frame.
  - Image: only with an image tool enabled in this chat that the user has authorized, such as GPT Image. Then `design_media({did, base64, target, expectedVersion})` attaches the file and applies the fill.
  - Nothing calls an external provider by itself. Never send prompts or reference art to a provider the user has not approved. Without any generator, ask the person for a local image, or keep a quiet placeholder with a small label.
  - On a version conflict, read design_state, keep the person's edits and retry with the new version.
  - Without target, `design_svg({svg, name})` creates a new design and `design_media({did, base64})` returns a fill for `Update`. For a large file the Lab CLI may offer `zeron plugin design-image DID FILE`. Don't assume it exists: design_media is the canonical path.
- A failed request comes back with an error. Revise the prompt once and retry it with `design_generation({did, action = "iterate", job, prompt})`. Never resubmit pending work.
- A `"conflict"` job kept its result because someone changed the layer meanwhile. Leave it unless the person asks; `action = "use"` applies it.
- With a configured SVG generator, `"svg"` queues and places itself like an image. Otherwise it is `"needs_agent"` and you write the markup.
- A stock request runs only when the person asks for a photo or after an `"image"` request failed twice, and only with a configured source. Its credit (photographer, source, licence) stays with the asset: mention it when you deliver the design.
- Once it arrives, screenshot its containing frame. Check the subject against its caption, the crop against nearby type and the light against neighbouring images. Replace a mismatched result.

## `"image"`: prompts

- Every new image starts here: heroes, backgrounds, product shots, portraits and avatars, textures, places. A generated image is art-directed to this design: its subject, crop, light and palette come from your prompt, and a set shares one look.
- The generator sees only the prompt. Specify the subject, framing, light and palette. Ask for a clean area where lettering will sit on the canvas, and keep words out of the image.
- For a series, keep one viewpoint and lighting and repeat the same palette hex values in every prompt. Reuse an arrived fill for another crop of the same subject.

```luau
local at = FindEmptySpace({ width = 1440, height = 800, padding = 80 })
local hero = Insert({ type = "frame", name = "Hero image", x = at.x, y = at.y, width = 1440, height = 800, fill = "#16251C" })
Generate(hero, "Tropical jungle canopy, dense green foliage, sunlight filtering through the trees, cinematic aerial view, vibrant greens, moody atmospheric light, nature photography, calm open sky in the upper left for a headline", "image")
```

## `"svg"`: vector artwork

- Plan custom vector artwork while outlining: you write the markup when the request comes back.
- Choose SVG when the paths themselves matter, such as a brand emblem with an adjustable contour or a motif to recolour path by path.
- Drawings in one design are a set. Repeat the same outline weight, fill style, level of detail and palette hex values. When the same subject returns, reuse the drawing as a Component at another size.
- Target a frame with the intended width and height, give the markup a viewBox of the same proportions, and add nothing else to that frame.
- The prompt records the intent: subject, view or pose, composition, line and fill style, level of detail and colours. A specific prompt gives a rich drawing. Write clean paths without scripts, external references or embedded rasters.

```luau
local mark = Insert({ type = "frame", name = "Logo", x = 0, y = 0, width = 400, height = 400 })
Generate(mark, "Symbol for a coastal bird observatory. A skimmer in low side profile, wings swept back, its long lower bill just grazing a short waterline. One solid ink silhouette with an open gap between wing and tail that reads at 24 px. Symbol alone, no lettering or scenery.", "svg")
```

## Cutouts

Use a cutout when the subject's outline does useful work: a title threaded behind a portrait, a product floating on a colour field.

1. Prompt for the isolated subject on a transparent background, with a clear silhouette and room around important edges. When the generator can't make transparency, ask for a plain backdrop in the page's own colour, or draw the subject as SVG.
2. For type behind the subject, set editable type over the ground and place the transparent subject above it, aligned with the scene it belongs to.
3. Screenshot it on its intended ground. Check the silhouette, gaps inside the object and readability where it crosses type.

Use stock photos or a background-removal tool only when this chat has one and the user allows it.
'''

# (key, old, new). A replacement whose new text is present is already applied.
REPLACEMENTS = [
    ("guide/pen-dev",
     "| `generate` | Using the `Generate` function: AI images (stock photos only as their fallback), SVG artwork, and transforming an image already in the document. Read before showing any object, place, person, scene or illustration, since those are generated and not built from shapes. |",
     "| `generate` | Using the `Generate` function: art-directed images, SVG artwork, cutouts and how requests resolve in Design Lab. Read before showing any object, place, person, scene or illustration, since those are generated and not built from shapes. |"),
    ("guide/pen-dev",
     "Generate standalone artwork with `Generate(\"ai\", …)`, including drawn or painted subjects. When the subject sits on the page background, use the cutout workflow in",
     "Generate standalone artwork with `Generate(id, prompt, \"image\")`, including drawn or painted subjects. When the subject sits on the page background, use the cutout steps in"),
    ("guide/pen-dev",
     "`get_style` provides visual style archetypes with configurable fonts, colors, and imagery. For a new design, load one before building.",
     "design_library holds visual style archetypes (kind style) with fonts, colors and imagery, and looks rendered from them (kind look). For a new design, read one before building."),
    ("guide/pen-dev",
     "`get_style()` lists every style with a one-line description, and `start_task` returns the same list when it gets a `direction` or `style` is true. Load one with `get_style({ name: \"...\" })`; if it requires params, the tool returns the options: call it again with all of them filled in.",
     "List them with design_library kind=\"style\" or a query, read one with action=\"read\", and preview a look with action=\"preview\"."),
    ("guide/out-skills-pen-dev-new-design",
     "Start the subject with `Generate(\"ai\", …)` as soon as its frame exists and build the layout while it resolves. For a running-shoe feature, generate the shoe in the intended style, remove its background once the image arrives, then mark",
     "Start the subject with `Generate(id, prompt, \"image\")` as soon as its frame exists and build the layout while it resolves. For a running-shoe feature, generate the shoe in the intended style as a transparent cutout, then mark"),
    ("guide/out-skills-pen-dev-new-design",
     "Load a style with `get_style` before building.",
     "Load a style from design_library (kind style) before building."),
    ("guide/out-skills-pen-dev-execute",
     'function Generate(type: "ai" | "svg", nodeId: string, prompt: string): void; // generate an image fill or an SVG drawing - see generate.md\n'
     'function Generate(type: "stock", nodeId: string, query: string): void;\n'
     'function Generate(type: "vectorize-image", nodeId: string, imageUrl: string): void;\n'
     'function Generate(type: "remove-background", imageUrl: string): string; // returns the new asset url\n'
     'function Generate(type: "replace-background", imageUrl: string, prompt: string): string;\n',
     'function Generate(nodeId: string, prompt: string, kind: "image" | "svg"): void; // Design Lab: an image fill or SVG artwork - see generate.md\n'),
    ("guide/out-skills-pen-dev-execute",
     re.compile(r"### Generate\n\n- Brings imagery.*?- Read \[generate\.md\]\(\./generate\.md\) before calling it\.\n", re.S),
     "### Generate\n\n"
     "- `Generate(nodeId, prompt, \"image\")` requests an art-directed image fill and `Generate(nodeId, prompt, \"svg\")` requests editable vector artwork inside a frame. Insert the target first. `design_state` reports what is available under `generation`.\n"
     "- IMPORTANT: There is NO `image` node type. Images are applied as FILLS to existing nodes; SVG artwork becomes vector layers inside its target frame.\n"
     "- Requests come back in `generationRequests`. A local image request queues by itself: keep designing and check it occasionally with `design_generate({ticket})`. A `needs_agent` request is yours: `design_svg` for SVG, `design_media` for an image from a chat tool the user authorized.\n"
     "- Default to `\"image\"` for standalone artwork, including illustrations. For a cutout, prompt for the subject on a transparent background. Use `\"svg\"` for artwork that needs editable paths. Use native shapes and paths for annotations, diagrams, charts and controls.\n"
     "- Read [generate.md](./generate.md) before calling it.\n"),
    ("guide/out-skills-pen-dev-execute",
     "A picture of something comes from `Generate(\"svg\")`",
     "A picture of something comes from `Generate(id, prompt, \"svg\")`"),
    ("guide/out-skills-pen-dev-whiteboard",
     "Use `Generate` with `\"stock\"` for real places and things and `\"ai\"` for a scene in the palette (see [generate.md](./generate.md)), and `screenshot-to-canvas` for what is on a source page.",
     "Use verified photos of real places and things (attach files with design_media) and `Generate(id, prompt, \"image\")` for a scene in the palette (see [generate.md](./generate.md))."),
    ("guide/out-skills-pen-dev-travel-plan",
     "give every stop, stay, and activity a `\"stock\"` photo.",
     "give every stop, stay, and activity a photo: a verified one attached with design_media, or a generated scene."),
    ("guide/out-skills-pen-dev-guide-composition",
     "3. Put a copy of the photo layer above the text, with the same bounds, and turn it into the cutout as in the `\"remove-background\"` steps of [generate.md](../generate.md). Spreading the source fill into the update keeps the image mode and crop aligned with the back layer.",
     "3. Put the subject above the text as a transparent cutout with the same bounds, image mode and crop as the back layer (see the cutout steps in [generate.md](../generate.md))."),
]

PEN_CALL = re.compile(r'Generate\(\s*"(ai|svg)"\s*,\s*([A-Za-z_][\w.]*)\s*,\s*("(?:[^"\\\n]|\\.)*"|[A-Za-z_]\w*)\s*\)')
LINK = re.compile(r"\]\((?!https?:|mailto:|#)([^)\s]+?\.md)(#[^)\s]*)?\)")
# Calls or tools a Design Lab guide must not ask for.
INCOMPATIBLE = re.compile(
    r'Generate\(\s*"(?:ai|svg|stock|vectorize-image|remove-background|replace-background)"'
    r"|`\"stock\"`|can't generate images|You can't generate"
    r"|public http\(s\) URL|images the person provides|\(by their http\(s\) URLs\)")


def slug(s):
    return re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")


def guide_id(path):
    """The catalog id pack.py gives a guide file at this asset-relative path."""
    p = posixpath.normpath(path)
    if posixpath.basename(p) == "SKILL.md":
        return "guide/" + posixpath.basename(posixpath.dirname(p))
    return "guide/" + slug(posixpath.splitext(p)[0])


def _replace(text, old, new):
    if new in text:
        return text
    if isinstance(old, re.Pattern):
        return old.sub(lambda _: new, text, count=1)
    return text.replace(old, new, 1)


def adapt(key, text, path=None):
    """Return a guide's text adapted for Design Lab. key is the catalog id
    (guide/...), path the asset-relative source path when known."""
    if key == "guide/out-skills-pen-dev-generate":
        text = GENERATE_MD
    for k, old, new in REPLACEMENTS:
        if k == key:
            text = _replace(text, old, new)
    text = PEN_CALL.sub(lambda m: f'Generate({m[2]}, {m[3]}, "{"image" if m[1] == "ai" else "svg"}")', text)
    linked = False
    if path:
        def link(m):
            nonlocal linked
            linked = True
            return "](" + guide_id(posixpath.join(posixpath.dirname(path), m[1])) + ")"
        text = LINK.sub(link, text)
    pen = (path or "").startswith(PEN) or key == "guide/pen-dev" or key.startswith("guide/out-skills-pen-dev-")
    if NOTE not in text and (pen or (linked and LINK_NOTE not in text)):
        note = PREAMBLE if pen else LINKS_ONLY
        head = re.match(r"---\n.*?\n---\n+", text, re.S)
        at = head.end() if head else 0
        text = text[:at] + note + text[at:]
    return text


def _literal(text):
    eq = "="
    while "]" + eq + "]" in text:
        eq += "="
    return f"[{eq}[\n{text}]{eq}]"


def read_blob(pack, key):
    text = (pack / f"{key}.luau").read_text()
    m = re.fullmatch(r"return \[(=*)\[\n(.*)\]\1\]\n", text, re.S)
    if m:
        return m[2]
    parts = re.findall(r'require\("\./(b[0-9a-f]+_\d+)"\)', text)
    if not parts:
        raise ValueError(f"Unreadable pack module {key}")
    return "".join(read_blob(pack, p) for p in parts)


def replace_text(path, text):
    """Give `path` the content `text` without writing through other names for
    its file. Equal content is left alone (bytes and mtime kept); otherwise a
    sibling temporary file takes the name, so a hard-linked source keeps its
    bytes. Refuses a symbolic link. Returns True when the file changed."""
    path = Path(path)
    if path.is_symlink():
        raise ValueError(f"{path} is a link: refusing to write through it")
    data = text.encode("utf-8")
    try:
        if path.read_bytes() == data:
            return False
        mode = path.stat().st_mode & 0o777
    except FileNotFoundError:
        mode = 0o644
    fd, tmp = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        if os.path.exists(tmp):
            os.unlink(tmp)
        raise
    return True


def write_blob(pack, data):
    key = "b" + hashlib.sha256(data.encode()).hexdigest()[:20]
    parts = [data[i:i + SPLIT] for i in range(0, len(data), SPLIT)] or [""]
    for i, part in enumerate(parts):
        ident = key if len(parts) == 1 else f"{key}_{i}"
        replace_text(pack / f"{ident}.luau", "return " + _literal(part) + "\n")
    if len(parts) > 1:
        replace_text(pack / f"{key}.luau", "return " + " .. ".join(f'require("./{key}_{i}")' for i in range(len(parts))) + "\n")
    return key


ROW = re.compile(r'^\{id="(guide/[^"]*)",kind="guide",.*?,body="(b[0-9a-f]+)",.*?path=("(?:[^"\\]|\\.)*")', re.M)


def adapt_pack(root):
    """Adapt every packed guide in place. Returns {id: text} after adaptation."""
    catalog = root / "catalog.luau"
    pack = root / "engine/pack"
    if not catalog.is_file() or not pack.is_dir():
        raise ValueError("generation_guides.integrate needs the packed library: run it after pack()")
    out, changed = {}, {}
    for m in ROW.finditer(catalog.read_text()):
        ident, key, path = m[1], m[2], json.loads(m[3])
        before = read_blob(pack, key)
        after = adapt(ident, before, path)
        out[ident] = after
        if after != before:
            changed[ident] = (key, write_blob(pack, after))
    if not out:
        raise ValueError("No guide rows found in catalog.luau")

    def swap(m):
        row = m[0]
        if m[1] in changed:
            old, new = changed[m[1]]
            row = row.replace(f',body="{old}",', f',body="{new}",', 1)
        return row
    replace_text(catalog, ROW.sub(swap, catalog.read_text()))
    return out


CORE_PATCHES = [
    ("`url` is a public http(s) URL (not a file path or a local server: those can't be reached). A missing image, or one that can't be fetched, draws as a placeholder, with a warning saying why.",
     "`url` is a local `media:` URL that Generate, design_generate and design_media provide. External URLs stay unresolved. A missing image draws as a placeholder, with a warning saying why."),
    (" Leave logos, mascots and illustrations to images the person provides.",
     " Generate mascots, illustrations and pictorial marks rather than assembling them from shapes."),
    (("### Without images\n", "### Charts"),
     "### Imagery\n\nFollow the imagery decisions at the top of this guide: generate pictures of the subject, and build interface, charts and diagrams natively. With no generator and no image from the person, design type-led and colour-block layouts, or reserve the area with a quiet Frame and a small label saying what goes there. Text over an image always gets a scrim or a solid band behind it.\n\n"),
    ("- You can't generate images. Use the person's images (by their http(s) URLs), or build the hero from type and colour: a bold colour block, an oversized number, a product mock made of Frames. Where an image belongs and none is given, reserve the area with a quiet fill and a small label saying what goes there.",
     "- Show the subject: start its image early with `Generate(id, prompt, \"image\")` (or `\"svg\"` for drawn artwork), art-directed to the palette, or attach the person's own images with design_media. Build product mocks and interface fragments from Frames. With no generator, build the hero from type and colour (a bold colour block, an oversized number) or reserve the area with a quiet fill and a small label."),
    ("The photo here is one the person supplied, by its URL.",
     "The photo is generated into its Frame once the hero exists."),
    (('fill = { { type = "image", url = "https://example.com/photos/miso-salmon.jpg"', "TakeScreenshot(G.hero)"),
     'fill = "$band",\n'
     '    children = { { type = "frame", name = "Caption band", layout = "horizontal", padding = { 10, 14 }, cornerRadius = 12, fill = "#000000A6", children = {\n'
     '      { type = "text", name = "Caption", content = "Tuesday: miso salmon, 18 minutes", fontFamily = "$font-text", fontSize = 15, fontWeight = 500, fill = "#FFFFFF" } } } } },\n'
     "} })\n"
     'Generate(FindByName("Photo", G.hero), "Miso-glazed salmon on rice in a shallow stoneware bowl, three-quarter overhead view, warm evening window light from the left, deep charcoal table, burnt-orange accents, quiet dark space along the bottom edge for a caption", "image")\n'),
]


def bump_version(root):
    """Set Text.VERSION (and the core's "Guide version" line) from the guide's
    content, so any guide change reaches chats that already had the core."""
    f = root / "engine/guide_text.luau"
    text = f.read_text()
    norm = re.sub(r"Guide version \d+\.", "Guide version N.", text)
    norm = re.sub(r"^M\.VERSION = \d+$", "M.VERSION = N", norm, flags=re.M)
    # 100+ stays above upstream's small counters; an unchanged guide keeps its number.
    new = 100 + int(hashlib.sha256(norm.encode()).hexdigest()[:8], 16) % 9900
    text = re.sub(r"Guide version \d+\.", f"Guide version {new}.", text)
    replace_text(f, re.sub(r"^M\.VERSION = \d+$", f"M.VERSION = {new}", text, flags=re.M))
    return new


def check(texts):
    bad = sorted(k for k, t in texts.items() if INCOMPATIBLE.search(t))
    if bad:
        raise ValueError("Guides still give incompatible generation instructions: " + ", ".join(bad))


def integrate(root, patch):
    patch(root, "engine/guide_text", CORE_PATCHES)
    bump_version(root)
    texts = adapt_pack(root)
    texts["engine/guide_text"] = (root / "engine/guide_text.luau").read_text()
    check(texts)
