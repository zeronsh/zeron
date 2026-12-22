"""Build data-only modules for both the window and the headless service."""
import saved_names
import base64
import hashlib
import io
import json
import re
import subprocess
from collections import Counter
from pathlib import Path

from PIL import Image
import search_index

HERE = Path(__file__).resolve().parent


def slug(s):
    return re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")


def literal(text):
    eq = "="
    while "]" + eq + "]" in text:
        eq += "="
    return f"[{eq}[\n{text}]{eq}]"


def kit_info(doc):
    # Swatches always come from the document. Token ordering keeps matching
    # kits and their companion examples visually related.
    tokens = doc.get("variables", {})
    colors = []
    def visit(v):
        if isinstance(v, dict):
            return int(v.get("reusable") is True) + sum(visit(item) for item in v.values())
        if isinstance(v, list):
            return sum(visit(x) for x in v)
        if isinstance(v, str) and re.fullmatch("#[0-9a-fA-F]{6}", v) and v not in colors and len(colors) < 6:
            colors.append(v)
        return 0
    for key in ["--primary", "accent/accent", "--foreground", "--muted-foreground", "--border", "--background"]:
        visit(tokens.get(key))
    components = visit(doc.get("children", []))
    stats = [f"{components} components", f"{len(tokens)} variables"] if components else [f"{len(doc.get('children', []))} top-level layers" if len(doc.get("children", [])) != 1 else "1 top-level layer"]
    return dict(summary=" · ".join(stats), colors=" ".join(colors))


def pack(root, source, renders):
    goods = source / "out/editor/goodies"
    shaders = goods / "shader-library"
    files = root / "engine/pack"
    files.mkdir()
    catalog, seen, blobs = [], set(), {}

    def blob(data):
        digest = hashlib.sha256(data.encode()).hexdigest()
        if digest not in blobs:
            key = "b" + digest[:20]
            blobs[digest] = key
            # Modules larger than the host limit are split on character boundaries.
            parts = [data[i:i+228000] for i in range(0, len(data), 228000)] or [""]
            for i, part in enumerate(parts):
                ident = key if len(parts) == 1 else f"{key}_{i}"
                (files / f"{ident}.luau").write_text("return " + literal(part) + "\n")
            if len(parts) > 1:
                calls = [f'require("./{key}_{i}")' for i in range(len(parts))]
                (files / f"{key}.luau").write_text("return " + " .. ".join(calls) + "\n")
        return blobs[digest]

    adapted = {}

    def add(kind, key, path, *, title=None, preview=None, examples=None, count=0):
        ident = f"{kind}/{key}"
        if ident in seen:
            raise ValueError(ident)
        seen.add(ident)
        rel = path.relative_to(source).as_posix()
        text = path.read_text()
        if kind == "guide":
            from generation_guides import adapt
            text = adapted[rel] = adapt(ident, text, rel)
        row = dict(id=ident, kind=kind, title=title or key.replace("-", " ").title(),
                   body=blob(text), path=rel)
        if examples is not None:
            row.update(example=blob(examples), count=count)
        if preview:
            with Image.open(preview) as im:
                if im.mode == "P":
                    im = im.convert("RGBA")
                im.thumbnail((480, 360))
                if "A" in im.getbands() and im.getchannel("A").getextrema()[0] == 255:
                    im = im.convert("RGB")
                buf = io.BytesIO()
                im.save(buf, "PNG", optimize=False) if "A" in im.getbands() else im.save(buf, "JPEG", quality=82)
                row["picture"] = blob(base64.b64encode(buf.getvalue()).decode())
                row["mime"] = "image/png" if "A" in im.getbands() else "image/jpeg"
        catalog.append(row)

    for path in sorted((source / "out/data").glob(("*" + saved_names.EXT))):
        title = path.stem.replace(saved_names.KIT_PREFIX, "").replace(".lib", " library").title().replace("Heroui", "HeroUI")
        add("kit", slug(path.stem), path, title=title)
        catalog[-1].update(kit_info(json.loads(path.read_text())))
    previews = {p.stem: p for p in (goods / "images/shaders").glob("*.webp")}
    used = set()
    index = renders / "index.json"
    warnings = {w["id"]: w["warnings"][0] for w in json.loads(index.read_text()).get("warnings", [])} if index.is_file() else {}
    examples_seen = set()
    preset_modules = {}
    has_presets = (renders / "presets").is_dir()
    if has_presets:
        import presets
    for path in sorted(source.rglob("*.glsl")):
        if "node_modules" in path.parts:
            continue
        key = path.stem
        if f"shader/{key}" in seen:
            prev = next(r for r in catalog if r["id"] == f"shader/{key}")
            if prev["body"] == blob(path.read_text()):
                continue
            key += "-alternate"
        ex = shaders / f"examples/{path.stem}{saved_names.EXT}.json"
        examples = ex.read_text() if ex.exists() and key == path.stem else None
        poster = renders / f"{'soft-shape-original' if key == 'soft-shape' else key}.png"
        if examples:
            examples_seen.add(ex)
            if has_presets:
                scenes, mapping = presets.prepare(json.loads(examples), key, renders, blob)
                examples = json.dumps(scenes, separators=(",", ":"))
                preset_modules.update(mapping)
        add("shader", key, path, preview=poster if poster.is_file() else previews.get(key),
            examples=examples, count=len(json.loads(examples)) if examples else 0)
        if key in warnings:
            catalog[-1]["warning"] = warnings[key]
        if key in previews and not poster.exists():
            used.add(key)
    for path in sorted((shaders / "examples").glob(("*" + saved_names.EXT + ".json"))):
        if path not in examples_seen:
            key = path.name.removesuffix((saved_names.EXT + ".json"))
            scenes = json.loads(path.read_text())
            if has_presets:
                scenes, mapping = presets.prepare(scenes, key, renders, blob)
                preset_modules.update(mapping)
            add("scene", key, path, examples=json.dumps(scenes, separators=(",", ":")), count=len(scenes))
    for key, path in sorted(previews.items()):
        if key not in used:
            # Source thumbnails can differ from a rendered preset.
            add("poster", key, shaders / "provenance.json", preview=path)
    scripts = json.loads(subprocess.check_output(
        ["node", HERE / "scripts.cjs", goods / "scripts", saved_names.SCRIPT_GLOBAL], text=True))
    for name, nodes in scripts.items():
        add("script", name[:-3], goods / "scripts" / name,
            examples=json.dumps(nodes, separators=(",", ":")), count=1)
    styles = sorted((source / "styles").glob("*.md"))
    shots = sorted((source / "out/editor/images/styles").rglob("*.webp"))
    for path in styles:
        key = slug(path.stem)
        add("style", key, path, title=path.stem,
            preview=next((s for s in shots if s.stem.startswith(key + "-")), None))
    for path in shots:
        md = max((p for p in styles if path.stem.startswith(slug(p.stem) + "-")),
                 key=lambda p: len(p.stem), default=source / "styles/options.json")
        add("look", path.stem, md, preview=path)
    for path in sorted(source.rglob("*")):
        if not path.is_file() or "node_modules" in path.parts or path in styles:
            continue
        rel = path.relative_to(source)
        if path.suffix.lower() == ".md" or rel.parts[0] == "styles" or "skills" in rel.parts:
            named = Path(saved_names.catalog_path(rel.as_posix()))
            key = slug(str(named.with_suffix("")))
            if path.name == "SKILL.md":
                key = named.parent.name
            add("guide", key, path, title=named.parent.name if path.name == "SKILL.md" else path.stem.replace("-", " ").title())

    def row_literal(row):
        return "{" + ",".join(k + "=" + json.dumps(v, ensure_ascii=False) for k, v in row.items()) + "}"

    (root / "catalog.luau").write_text("return {\n" + ",\n".join(map(row_literal, catalog)) + "\n}\n")
    (root / "engine/presets.luau").write_text("return {\n" + "".join(
        f'[{json.dumps(k)}]={json.dumps(v)},\n' for k,v in sorted(preset_modules.items())) + "}\n")
    print(len(preset_modules), "preset images")
    search_index.write(root, catalog, source, adapted=adapted)
    icons = HERE.parent / "assets/icons"
    (root / "engine/local_icons.luau").write_text("return {\n" + "".join(
        f'["{p.stem}"] = {literal(p.read_text())},\n' for p in sorted(icons.glob("*.svg"))) + "}\n")
    print(dict(Counter(r["kind"] for r in catalog)), sum(r.get("count", 0) for r in catalog), "scenes")
    print(len({r["body"] for r in catalog if r["kind"] == "shader" and "picture" in r}), "distinct shader previews")
    return catalog
