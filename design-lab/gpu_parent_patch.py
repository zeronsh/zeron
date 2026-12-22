"""GPU parent tiles for the private ZGX host: a zoom out shows a coarser
level's tiles averaged on the GPU from the four cached tiles of the level at
twice its zoom, into the tile atlas, until its own tiles land.

native.py appends these last, after every other patch:
    update("lib", ... + gpu_parent_patch.RENDERER, "zgx-gpu")
    update("canvas/tiles", ... + gpu_parent_patch.TILES, "zgx-gpu")
    update("canvas/tiles/tests", ... + gpu_parent_patch.TESTS, "zgx-gpu")
    update("canvas", ... + gpu_parent_patch.CANVAS, "zgx-gpu")   # (none)
Each entry is a function of the source as patched so far, returning
(old, new) pairs whose `old` occurs exactly once.
"""
from pathlib import Path

HERE = Path(__file__).resolve().parent


def _once(source, anchor, what):
    if source.count(anchor) != 1:
        raise ValueError(f"gpu_parent_patch: review {what} ({anchor[:60]!r})")
    return anchor


def _tiles(source):
    end = _once(source, "#[cfg(test)]\nmod tests;", "the tests module at the end of tiles.rs")
    field = _once(source, "    pinned: std::collections::HashSet<u64>,\n}", "Pyramid's last field")
    init = _once(source, "            pinned: Default::default(),\n", "Pyramid's construction")
    get = source.index("    pub fn get_tiles(")
    changed = "        if changed {\n"
    if source.count(changed, get) != 1:
        raise ValueError("gpu_parent_patch: review get_tiles' change of drawing or scale")
    # Each change clears `detail` in that block; keep the hook beside it.
    changed_at = source.index(changed, get)
    changed_block = source[changed_at:changed_at + 200]
    if "p.detail" not in changed_block and "p.failed.clear()" not in changed_block:
        raise ValueError("gpu_parent_patch: review what get_tiles does on a change")
    shown = _once(source, "        self.pyramids.insert(node, p);\n        Ok(awaiting || newer)",
                  "the end of get_tiles")
    if source.index("p.textured.retain(") > source.index(shown):
        raise ValueError("gpu_parent_patch: textures must age before parents are planned")
    return [
        (end, (HERE / "gpu_parent_tiles.rs").read_text() + "\n" + end),
        (field, "    pinned: std::collections::HashSet<u64>,\n    gpu: GpuParents,\n}"),
        (init, init + "            gpu: Default::default(),\n"),
        (changed + source[changed_at + len(changed):changed_at + 200],
         changed + "            p.gpu_parents_changed();\n"
         + source[changed_at + len(changed):changed_at + 200]),
        (shown, "        p.gpu_parents_plan(view, scale, size, frame, clock);\n" + shown),
    ]


def _renderer(source):
    atlas = _once(source, "const TILE_ATLAS: u64 = u64::MAX - 1;\n", "the tile atlas's image key")
    field = _once(source, "    tile_atlas: Option<TileAtlas>,\n", "GpuRenderer's tile atlas field")
    init = _once(source, "            tile_atlas: None,\n", "GpuRenderer's construction")
    start = source.index("    fn canvas_tiles(")
    stop = source.index("\n    fn ", start + 10)
    body = source[start:stop]
    retire = "        self.retire_canvas_images();\n"
    if body.count(retire) != 1 or body.count("self.canvases.get_tiles(") != 1:
        raise ValueError("gpu_parent_patch: review canvas_tiles (get_tiles, then retiring)")
    if body.index(retire) < body.index("self.canvases.get_tiles("):
        raise ValueError("gpu_parent_patch: parents are made after get_tiles asks for them")
    upload = "                let Some(pixels) = raster.pixels else {\n"
    if body.count(upload) != 1:
        raise ValueError("gpu_parent_patch: review canvas_tiles' upload of a new tile")
    # Function-local anchors made unique by their surroundings.
    retire_at = body.index(retire)
    upload_at = body.index(upload)
    new_body = (body[:retire_at] + retire + "        self.run_gpu_parents(item.id);\n"
                + body[retire_at + len(retire):upload_at]
                + "                // A GPU parent has no pixels: its slot lost, it shows no more.\n"
                + "                if self.canvases.gpu_parent_lost(item.id, raster.id) {\n"
                + "                    continue;\n"
                + "                }\n"
                + body[upload_at:])
    _once(source, body, "canvas_tiles")
    return [
        (atlas, atlas + (HERE / "gpu_parent_renderer.rs").read_text()),
        (field, field + "    gpu_parents: gpu_parent::GpuParents,\n"),
        (init, init + "            gpu_parents: Default::default(),\n"),
        (body, new_body),
    ]


def _tests(source):
    use = _once(source, "use super::*;\n", "the tile tests' imports")
    return [(use, use + (HERE / "tests" / "gpu_parent_tiles.rs").read_text() + "\n")]


TILES = [_tiles]
RENDERER = [_renderer]
CANVAS = []
TESTS = [_tests]
