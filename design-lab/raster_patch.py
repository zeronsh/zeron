"""Lab overrides for the pinned canvas rasterizer. Keep camera input off the raster path."""
from pathlib import Path

# The host normally paints the first viewport synchronously and promotes it
# only on the first pan. A big board can take a second per pass. The ordinary
# tile queue already handles an empty level and prioritizes visible cells.
RENDERER = [
    ('''                        } else if self.canvases.tiled(item.id) {''',
     '''                        } else if self.canvases.tiled(item.id)
                            || (!self.waits_for_shaders()
                                && !canvas.parts().is_empty()
                                && (canvas.commands().len() >= 192 || canvas.texts().len() >= 64))
                        {'''),
]

TILES = [
    ('''        let mut level = Level {
            view: entry.view,''', '''        let stand = entry.panned.map(|p| StandIn {
            view: entry.view, region: p.region, id: entry.id,
        });
        self.begin_tiles(node, canvas, entry.view, entry.scale, stand);
        (raster, none)
    }
    fn begin_tiles(&mut self, node: NodeId, canvas: &Arc<Canvas>, view: View,
                   scale: f32, stand_in: Option<StandIn>) {
        let mut level = Level {
            view,'''),
    ('''        let mut stand_in = None;
        if let Some(panned) = entry.panned {
            // (What the drawing paints, as its raster found it; found anew
            // for a drawing changed since.)
            level.painted = device_bounds(bounds, entry.view, entry.scale);
            stand_in = Some(StandIn {
                view: entry.view,
                region: panned.region,
                id: entry.id,
            });
        }''','''        level.painted = device_bounds(bounds, view, scale);'''),
    ('scale: entry.scale,','scale,'),
    ('zoom: (entry.view.scale, Instant::now()),','zoom: (view.scale, Instant::now()),'),
    ('''        self.pyramids.insert(node, pyramid);
        (raster, none)''','''        self.pyramids.insert(node, pyramid);'''),
    ('''        if !wait {
            self.keep_backdrop(node, canvas, scale);''', '''        if !wait {
            if !self.pyramids.contains_key(&node) {
                if let Some(entry) = self.entries.remove(&node) {
                    self.bytes -= entry.bytes;
                }
                self.zooms.remove(&node);
                self.begin_tiles(node, canvas, view, scale, None);
            }
            self.keep_backdrop(node, canvas, scale);'''),
]

CANVAS = [
    # A font list may contain hundreds of faces. Clone once per revision.
    ('''            (held.0, held.1.clone())''', '''            if self.raster.is_some() && self.loaded.as_ref().is_some_and(|(made, at)|
                Arc::ptr_eq(&made.0, &self.fonts.0) && *at == held.0)
            {
                return self.raster.as_mut().expect("already loaded");
            }
            (held.0, held.1.clone())'''),
    # Alternating text and paths used to replay every preceding command
    # and rebuild all open masks at every text layer boundary.
    ('''    for layer in &layers {
        pixmap = paint_range(canvas, layer.commands.clone(), &skip, pixmap, at.transform)?;''',
     '''    let mut masks = Vec::new();
    for layer in &layers {
        let drawn = layer.commands.clone().filter(|&i| !within(&skip, i))
            .map(|i| &canvas.commands()[i]);
        pixmap = paint_commands(drawn, layer.commands.end == canvas.commands().len(),
                                pixmap, at.transform, &mut masks)?;'''),
    ('paint_commands(drawn, whole, pixmap, transform)', 'paint_commands(drawn, whole, pixmap, transform, &mut Vec::new())'),
    ('''    balanced: bool,
    mut pixmap: sk::Pixmap,
    transform: sk::Transform,''','''    balanced: bool,
    mut pixmap: sk::Pixmap,
    transform: sk::Transform,
    masks: &mut Vec<Clipped>,'''),
    ('    let mut masks: Vec<Clipped> = Vec::new();',''),
    ('/// `image` drawn in `rect` as `fit` fills it, centred, cut to `rect`',
     Path(__file__).with_name("image_cache.rs").read_text() + '\n/// `image` drawn in `rect` as `fit` fills it, centred, cut to `rect`'),
    ('''    let pixels = image.pixels();
    if rect.width <= 0.
        || rect.height <= 0.
        || opacity <= 0.
        || pixels.len() != image.width() as usize * image.height() as usize * 4''',
     '''    if rect.width <= 0.
        || rect.height <= 0.
        || opacity <= 0.'''),
    ('''    let mut premultiplied = pixels.to_vec();
    if !image.is_premultiplied() {
        for p in premultiplied.as_chunks_mut::<4>().0 {
            let alpha = u16::from(p[3]);
            for channel in &mut p[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
    let size = sk::IntSize::from_wh(image.width(), image.height())
        .ok_or_else(|| GpuError("invalid canvas image".into()))?;
    let picture = sk::Pixmap::from_vec(premultiplied, size)
        .ok_or_else(|| GpuError("invalid canvas image".into()))?;''', '''    if sk::Rect::from_xywh(shown.x, shown.y, shown.width, shown.height)
        .and_then(|r| r.transform(transform))
        .is_some_and(|r| r.right() < -1. || r.bottom() < -1.
            || r.left() > pixmap.width() as f32 + 1. || r.top() > pixmap.height() as f32 + 1.) {
        return Ok(());
    }
    let pixels = image.pixels();
    if pixels.len() != image.width() as usize * image.height() as usize * 4 {
        return Ok(());
    }
    let converted;
    let rgba = if image.is_premultiplied() { pixels } else {
        converted = lab_rgba(image, pixels);
        &converted
    };
    let picture = sk::PixmapRef::from_bytes(rgba, image.width(), image.height())
        .ok_or_else(|| GpuError("invalid canvas image".into()))?;'''),
    ('            picture.as_ref(),\n            sk::SpreadMode::Pad,','            picture,\n            sk::SpreadMode::Pad,'),
]

# A tile uses the same text stacking and clip decisions as every other
# tile in the same drawing. Cache each layout per worker and font revision.
CANVAS += [
    ('    parts: HashMap<usize, (Weak<Canvas>, PartBounds)>,',
     '''    parts: HashMap<usize, (Weak<Canvas>, PartBounds)>,
    plans: HashMap<usize, (Weak<Canvas>, Arc<PaintPlan>)>,'''),
    ('            self.parts.clear();', '''            self.parts.clear();
            self.plans.clear();'''),
    ('impl TextRaster {', '''struct PaintPlan {
    layers: Vec<CanvasLayer>,
    clips: Vec<Option<TextClip>>,
}
impl TextRaster {
    fn plan(&mut self, canvas: &Arc<Canvas>, boxes: &Boxes) -> Arc<PaintPlan> {
        let key = Arc::as_ptr(canvas) as usize;
        if let Some((drawing, plan)) = self.plans.get(&key)
            && drawing.strong_count() > 0
        {
            return plan.clone();
        }
        self.plans.retain(|_, (drawing, _)| drawing.strong_count() > 0);
        let mut sizes = boxes.iter().map(|(_, _, size)| *size);
        let plan = Arc::new(PaintPlan {
            layers: canvas.layers(|_| sizes.next().unwrap_or_default()),
            clips: canvas.text_clips(),
        });
        self.plans.insert(key, (Arc::downgrade(canvas), plan.clone()));
        plan
    }
'''),
    ('        (held, boxes)\n    });', '''        let plan = held.plan(canvas, &boxes);
        (held, boxes, plan)
    });'''),
    ('            Some((held, boxes)) => {','            Some((held, boxes, plan)) => {'),
    ('                    held.raster(),\n                    &parts,','                    held.raster(),\n                    plan,\n                    &parts,'),
    ('''    parts: &[Option<[f32; 4]>],
) -> Result<sk::Pixmap, GpuError> {
    let mut sizes = boxes.iter().map(|(_, _, size)| *size);
    let layers = canvas.layers(|_| sizes.next().unwrap_or_default());
    let clips = canvas.text_clips();''','''    plan: &PaintPlan,
    parts: &[Option<[f32; 4]>],
) -> Result<sk::Pixmap, GpuError> {
    let clips = &plan.clips;'''),
    ('    let mut masks = Vec::new();\n    for layer in &layers {',
     '    let mut masks = Vec::new();\n    for layer in &plan.layers {'),
]

TILES += [
    # A change to text stacking can affect even an unchanged part. Only
    # restrict damage if both layouts have exactly the same layer cuts.
    ('    let mut out: Option<[f32; 4]> = None;\n    for (canvas, parts)',
     '''    if first + last < a.len().max(b.len()) && new.rasters_text()
        && (!old.texts().is_empty() || !new.texts().is_empty())
    {
        if a != b { return None; }
        let before = held.boxes(old);
        let after = held.boxes(new);
        if held.plan(old, &before).layers != held.plan(new, &after).layers {
            return None;
        }
    }
    let mut out: Option<[f32; 4]> = None;
    for (canvas, parts)'''),
    ('''            // (Where it paints the same, only texts in layers joined past
            // their most may differ: remade too, but not waited for.)
            if differs != Some(None) {
                for level in &mut p.levels {
                    for tile in level.tiles.values_mut() {
                        tile.stale = true;
                    }
                }
            }''','''            if differs != Some(None) {
                for level in &mut p.levels {
                    let damage = differs.map(|bounds| device_bounds(bounds, level.view, scale));
                    for (&cell, tile) in &mut level.tiles {
                        // Keep any earlier outstanding invalidations too.
                        tile.stale |= damage.is_none_or(|area| !is_empty(intersect(region(cell), area)));
                    }
                }
            }'''),
]

# A nested hover layer temporarily replaces the renderer's target dimensions.
# Keep the image store sized for the entire window throughout the frame.
RENDERER += [
    ("    /// Frames drawn, for `image_drawn`.", """    // On-screen canvases and Play's mounted neighbours coexist with the
    // tile atlas. Capture a single budget before entering nested targets.
    canvas_window_bytes: usize,
    /// Frames drawn, for `image_drawn`."""),
    ("            image_frame: 0,", "            image_frame: 0,\n            canvas_window_bytes: 0,"),
    ("        self.image_frame += 1;", """        self.canvas_window_bytes = self.width as usize * self.height as usize * 4;
        self.image_frame += 1;"""),
    ("(self.width as usize * self.height as usize * 4 * 4).max(IMAGE_TEXTURES)", """{
            let frame = self.canvas_window_bytes.max(self.width as usize * self.height as usize * 4);
            // Existing four frames, plus bounded headroom for cached tiles,
            // independently scaled drivers, and the next transition state.
            // An allocation ceiling only: no eager texture reservation.
            (frame * 4).max(IMAGE_TEXTURES) + (frame * 6).clamp(96 << 20, 192 << 20)
        }"""),
    ("""        self.retire_node_image(node, found.id);
        if !self.images.contains_key(&found.id) {""", """        self.retire_node_image(node, found.id);
        // Canvas rasters bypass ensure_image. Reclaim full detail once
        // pressure subsides instead of keeping a softened copy forever.
        let restore = self.images_softer.get(&found.id).is_some_and(|&want| {
            let held = self.images.get(&found.id).map_or(0, |entry| entry.1);
            want > held && want <= self.image_share && want + self.images_decoding
                + self.images.values().map(|e| e.1).sum::<usize>() <= self.image_budget() + held
        });
        if restore || !self.images.contains_key(&found.id) {"""),
    ("""        self.canvases.uploaded(node);
        Ok(found.id)""", """        self.canvases.uploaded(node);
        if let Some(at) = self.image_drawn.get_mut(&found.id) {
            *at = self.image_frame;
        }
        Ok(found.id)"""),
]

# The GPU has the pixels. Keep the node's view, placement and texture ID
# outside the CPU pixel budget. Counting uploaded rasters against both
# budgets evicts every Play screen on every frame at high display scales.
# Interactive pans promote to tiles using the GPU image as a stand-in.
# A blocking capture or lost texture can still re-rasterize from the scene.
CANVAS += [
    ("Its size in bytes, uploaded or not: what the budget counts.", "CPU charge: pixel buffer until upload, descriptor thereafter."),
    ("The bytes its rasters take, uploaded or not.", "CPU charge of the cached rasters and uploaded descriptors."),
    ("""        // A panned raster's are kept: a pan past it draws what is new
        // beside them.
        if let Some(entry) = self.entries.get_mut(&node)
            && entry.panned.is_none()
        {
            entry.pixels = None;
        }""", """        if let Some(entry) = self.entries.get_mut(&node) {
            // Keep a small charge for the resident descriptor.
            let resident = entry.bytes.min(std::mem::size_of::<Entry>());
            self.bytes -= entry.bytes - resident;
            entry.bytes = resident;
            entry.pixels = None;
        }"""),
]

CANVAS += [
    ("fn draw_image(\n", (Path(__file__).parent / "sample.rs").read_text() + "\nfn draw_image(\n"),
    ("    // Sampled linearly, as the GPU", """    if opacity >= 1. && shown == rect &&
        sample_image(pixmap, picture, rect, placed, radius, transform, clip) {
        return Ok(());
    }
    // Sampled linearly, as the GPU"""),
    ("if alpha > 0 {\n            for channel in &mut p[..3]", "if alpha > 0 && alpha < 255 {\n            for channel in &mut p[..3]"),
]
