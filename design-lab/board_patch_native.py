"""Route supported Design Lab boards through the retained GPU renderer."""

from pathlib import Path


def install(base):
    out = base / "crates/zgx-gpu/src/canvas"
    for name in ("board.rs", "draw.wgsl"):
        source = (Path(__file__).parent / "board" / name).read_bytes()
        target = out / name
        if not target.exists() or target.read_bytes() != source:
            target.write_bytes(source)


CANVAS = [
    ("mod tiles;", 'mod tiles;\n#[cfg(target_os="linux")]\npub(crate) mod board;')
]
RENDERER = [
    (
        "    canvases: canvas::CanvasCache,",
        """    canvases: canvas::CanvasCache,
    #[cfg(target_os="linux")]
    lab_board: Option<Box<canvas::board::Engine>>,""",
    ),
    (
        "            canvases: Default::default(),",
        """            canvases: Default::default(),
            #[cfg(target_os="linux")]
            lab_board: None,""",
    ),
    (
        "                        // Its own opacity and edge fade apply to it as a whole:",
        """                        #[cfg(target_os="linux")]
                        let direct = self.lab_board_draw(item.id, canvas, view, bounds, &mut stats);
                        #[cfg(not(target_os="linux"))]
                        let direct: Option<Option<u64>> = None;
                        if let Some(result) = direct {
                            canvas_clip = Some(bounds);
                            if let Some(id) = result {
                                canvas_image = Some(id);
                                quads.push(Quad {
                                    rect: fade, uv: [0.,0.,1.,1.],
                                    color: [1.,1.,1.,item.effects.opacity], fade,
                                    options: [item.effects.edge_fade,2.,0.,0.],
                                    shape: [0.;4], border: [0.;4], mask: NO_MASK,
                                });
                            }
                        } else
                        // Its own opacity and edge fade apply to it as a whole:""",
    ),
]


# Decode small, time-sensitive frames in the existing off-thread task.
# Full-resolution media still use the demand decoder and its memory limit.
NODE = [
    ('lua.create_function(|lua, encoded: mlua::LuaString| {\n            let encoded = encoded.as_bytes().to_vec();',
     'lua.create_function(|lua, (encoded,live): (mlua::LuaString,Option<bool>)| {\n            let encoded = encoded.as_bytes().to_vec();'),
    ("fn decode_image(encoded: &[u8]) ->", "fn decode_image(encoded: &[u8], live: Option<bool>) ->"),
    ("    crate::gpu::decode_image_kept(Arc::from(bytes)).map_err(|e| format!(\"a picture: {e}\"))",
     """    let file: Arc<[u8]> = bytes.into();
    let image = crate::gpu::decode_image_kept(file.clone()).map_err(|e| format!("a picture: {e}"))?;
    let area = u64::from(image.width()) * u64::from(image.height());
    if live == Some(true) && image.keeps_file() && area <= 960*540 {
        return crate::gpu::decode_image(&file).map_err(|e|e.to_string());
    }
    Ok(image)"""),
    ("            tell.send(decode_image(&encoded));\n            #[cfg(not", "            tell.send(decode_image(&encoded, live));\n            #[cfg(not"),
    ("                tell.send(decode_image(&encoded));", "                tell.send(decode_image(&encoded, live));"),
]

CANVAS += [('pub struct CanvasFonts(Arc<Mutex<FontsGiven>>);',
            '''pub struct CanvasFonts(Arc<Mutex<FontsGiven>>);
pub(super) fn lab_font_version(fonts:&CanvasFonts)->u64 {
    fonts.0.lock().unwrap_or_else(|p|p.into_inner()).0
}''')]


def _play(source):
    start = source.index("                            let wait = self.waits_for_shaders();\n                            let mut placed = None;")
    start = source.rindex("                            let (width, height, scale) = (bounds.width, bounds.height, self.scale);", 0, start)
    end = source.index("                            // Drawn again once that raster is made.", start)
    return [(source[start:end], '''                            let (id, placement) = self.play_texture(item.id, canvas, view, bounds.width, bounds.height, &mut stats)?;
                            stats.canvas_rasterizations +=
                                (self.canvases.rasterizations() - before) as usize;
                            let canvas::Placement { rect, uv, scaled } = placement;
''')]


RENDERER += [
    ('type ImageTexture = (wgpu::BindGroup, usize, Option<wgpu::Texture>, (u32, u32));',
     'type ImageTexture = (wgpu::BindGroup, usize, Option<wgpu::Texture>, (u32, u32));\nmod lab_play {\n' +
     (Path(__file__).parent / "board/play.rs").read_text() + (Path(__file__).parent / "tests/play_texture.rs").read_text() + '\n}'),
    ("    canvases: canvas::CanvasCache,", "    lab_play: lab_play::Saved,\n    canvases: canvas::CanvasCache,"),
    ("            canvases: Default::default(),", "            lab_play: Default::default(),\n            canvases: Default::default(),"),
    _play,
]

# All labels in one paint use the same pixmap, origin and transform.
# Keep the last rounded clip mask instead of filling the entire canvas
# once per text run. Never share masks between paints or tiles.
def _label_mask(source):
    start = source.index("    let mask = clip.and_then(|clip| {")
    end = source.index("    if label.transform == zgx::affine::Affine::IDENTITY {", start)
    original = source[start:end]
    mask = original.replace("    let mask = clip.and_then(|clip| {", """    if let Some(c) = clip && cached.as_ref().is_none_or(|(prev,_)| *prev != c) {
        *cached = clip.and_then(|clip| {""").replace("Some(mask)\n    });", """Some((clip,mask))
        });
    }
    let mask = clip.and_then(|_| cached.as_ref().map(|(_,mask)|mask));""")
    return [
        ("    let clips = &plan.clips;", "    let mut last_mask = None;\n    let clips = &plan.clips;"),
        ("draw_label(&mut pixmap, &label, clip, &at, text);",
         "draw_label(&mut pixmap, &label, clip, &at, text, &mut None);"),
        ("draw_label(&mut pixmap, &label, clip, at, text);",
         "draw_label(&mut pixmap, &label, clip, at, text, &mut last_mask);"),
        ("    at: &Placed,\n    text: &mut crate::text::CpuTextRaster,\n) {",
         "    at: &Placed,\n    text: &mut crate::text::CpuTextRaster,\n    cached: &mut Option<(TextClip,sk::Mask)>,\n) {"),
        (original, mask),
        ("            mask.as_ref(),\n        );\n        return;", "            mask,\n        );\n        return;"),
        ("        mask.as_ref(),\n    );\n}\n/// `v` in whole pixels", "        mask,\n    );\n}\n/// `v` in whole pixels"),
    ]


CANVAS += [_label_mask]
