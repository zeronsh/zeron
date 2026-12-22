"""Viewport-aware intermediate tile levels for the private ZGX host."""
from pathlib import Path

HERE = Path(__file__).parent


def edits(source):
    if "const TILE: i32 = 256;" not in source:
        raise ValueError("Review tile dimensions in zoom_filter.wgsl")

    def section(first, end):
        i = source.index(first)
        return source[i:source.index(end, i)]

    return [
        ("                        .min_by_key(|(_, l)| l.used)",
         """                        // First discard work that hasn't produced any pixels.
                        // During a fast reversal several newer levels may still be empty.
                        .min_by_key(|(_, l)| (!l.tiles.is_empty(), l.used))"""),
        ("        p.viewport = viewport;", """        let previous = p.viewport;
        // Drop speculative density work when zoom samples are already late.
        // Keep the native three-worker ceiling to leave CPU for presentation.
        let forecast = if !redrawn && !rescaled && !wait && now.duration_since(p.zoom.1) < p.settle {
            predicted_zoom(previous, view, p.motion, width, height)
        } else { None };
        p.viewport = viewport;"""),
        ("                ring.sort_by(|a, b| distance(a).total_cmp(&distance(b)));", """                // Lead the pan by two frames, at most one ring.
                let score = |cell: &(i32, i32)| {
                    let lead = |k: usize| ((previous[k] - viewport[k]) * scale * 2.)
                        .clamp(-TILE as f32, TILE as f32);
                    let f = [cell.0 as f32 * TILE as f32, cell.1 as f32 * TILE as f32];
                    if previous[5] != view.scale || wait { return distance(cell); }
                    distance(cell) - 2. * (f[0]*lead(3) + f[1]*lead(4))
                };
                ring.sort_by(|a, b| score(a).total_cmp(&score(b)));"""),
        ("            // Those no longer wanted, if not begun, go.",
         (HERE/"predict.rs").read_text() + "            // Those no longer wanted, if not begun, go."),
        ('/// A tile: its level\'s zoom (bits), column and row.',
         (HERE / 'lod.rs').read_text() + '\n/// A tile: its level\'s zoom (bits), column and row.'),
        ('const TEXTURE_FRAMES: u8 = 8;', 'const TEXTURE_FRAMES: u8 = 24;'),
        ('    assembling: bool,', '''    assembling: bool,
    covered: bool,
    /// The power-of-two motion level in use, kept within its band.
    motion: f32,
    /// Smoothed zoom speed (octaves per second) and the wait it implies.
    speed: f32,
    settle: Duration,'''),
        ('            assembling: false,', '''            assembling: false,
            covered: false,
            motion: 0.,
            speed: 0.,
            settle: EXACT_AFTER,'''),
        ('        if p.zoom.0 != view.scale {\n            p.zoom = (view.scale, now);', '''        if p.zoom.0 != view.scale {
            p.speed = zoom_speed(p.speed, p.zoom.0, view.scale, now.saturating_duration_since(p.zoom.1));
            p.settle = settle_after(p.speed);
            p.zoom = (view.scale, now);'''),
        (section("        // The level of this zoom:", "                p.levels.insert("), """        // During a gesture render a reusable intermediate density. The
        // last step, synchronous captures and edits need the exact scale.
        let camera = view;
        let due = p.zoom.1 + p.settle;
        let moving = !wait && !changed && now < due
            && !p.levels.iter().any(|l| l.view.scale == camera.scale);
        let view = if moving {
            if p.wake != Some(due) {
                p.wake = Some(due);
                wake_at(due);
            }
            motion_view(camera, p.motion, width, height, scale)
        } else { camera };
        let preview = view.scale != camera.scale;
        if preview {
            p.motion = view.scale;
        }
        let mut current = level_for(&p.levels, view, preview, scale);
        if current.is_none() {
"""),
        (section("            } else if p.wake.is_none_or", "        // The cells to show"), """        }
"""),
        (section("        let seen = [-shift[0]", "        let fonts = self"), """        // Cover the entire logical viewport at the work density, including
        // both edges. Center-first scheduling still handles the focus first.
        let pad = |side: i32| if preview {
            (side as f32 * (view.scale / camera.scale - 1.) * 0.5).ceil() as i32 + 1
        } else { 0 };
        let (x, y) = (pad(size[0]), pad(size[1]));
        let (shows, cells, distance) = visible_cells(painted,
            [shift[0]+x, shift[1]+y], [size[0]+2*x, size[1]+2*y]);
"""),
        ("            if !is_empty(shows) {\n                let [i0, j0, i1, j1]",
         "            if !preview && !is_empty(shows) {\n                let [i0, j0, i1, j1]"),
        ("        p.assembling = false;", """        // Display at the actual zoom. Project intermediate tiles using
        // scaled_part, including the fractional pan and edge clamping.
        let view = camera;
        let (current, shift, cells) = if preview {
            let (_, shown, _) = visible_cells(device_bounds(p.bounds, view, scale), [0, 0], size);
            (None, [0, 0], shown)
        } else { (current, shift, cells) };

        // Stage edits, incoming assets and zoom refinements against the
        // same per-frame budget. Hold the previous presentation until the
        // entire visible replacement is ready. Camera motion interrupts
        // this immediately, and incomplete zoom previews can fill gaps.
        let refine = same && p.covered && p.presented.iter().any(|(_, place)| place.scaled);
        let mut staged = 0;
        if stable && (p.assembling || refine) && let Some(at) = current {
            p.take_landed(clock);
            let start = out.len();
            let level = &p.levels[at];
            let mut budget = self.tile_uploads(frame);
            let mut pending = false;
            for cell in &cells {
                if p.failed.contains(&(view.scale.to_bits(), cell.0, cell.1)) { continue; }
                let Some(tile) = level.tiles.get(cell).filter(|t| !t.stale) else {
                    pending = true;
                    continue;
                };
                let id = tile.image.id();
                if p.textured.contains_key(&id) { continue; }
                if budget == 0 {
                    pending = true;
                    continue;
                }
                budget -= 1;
                p.textured.insert(id, 0);
                out.push((Raster { id, pixels: Some(tile.image.clone()) },
                    Placement { rect: [0.;4], uv: [0.;4], scaled: false }));
            }
            if pending {
                if budget == 0 { wake_at(now); }
                for (r, place) in &p.presented {
                    out.push((Raster { id: r.id, pixels: r.pixels.clone() }, *place));
                }
                self.pyramids.insert(node, p);
                return Ok(true);
            }
            // The last uploads are submitted as visible draws below.
            // Reserve their budget before considering any backdrop work.
            staged = out.len() - start;
            out.truncate(start);
        }
        p.assembling = false;"""),
        ("        let mut fresh = 0;\n        let most", "        let mut fresh = staged;\n        let most"),
        ('        p.shown.clear();\n        let full', '''        p.shown.clear();
        p.covered = true;
        let full'''),
        (section("            // Else the backdrop", "        // Those used least"),
         """            if !covered {
                let holes = p.fill_gaps(view, scale, c, &others, clock, out, &mut fresh, most);
                p.covered &= holes.is_empty();
                for c in holes {
""" + ''.join('        ' + line for line in section("            if !covered && let Some((drawn, pieces))",
            "        }\n        // Those used least").replace("!covered && let", "let").splitlines(True)) + """                }
            }
        }
"""),
        ("                let level = &p.levels[*at];", "                let level = &mut p.levels[*at];"),
        ("                    if let Some(tile) = level.tiles.get(&t)", "                    if let Some(tile) = level.tiles.get_mut(&t)"),
        ("                        fresh += usize::from(!p.textured.contains_key(&tile.image.id()));",
         """                        tile.used = clock;
                        level.used = clock;
                        fresh += usize::from(!p.textured.contains_key(&tile.image.id()));"""),
        ("                for task in wanted.iter().rev() {", """                // Never let the outer ring of a later canvas starve
                // visible jobs of the other shader passes.
                for task in &wanted[visible..] {
                    if !task.claimed.load(Ordering::Acquire) {
                        queue.push_back(task.clone());
                    }
                }
                for task in wanted[..visible].iter().rev() {"""),
        ("        let mut awaiting = false;", "        let mut awaiting = preview;"),
        ('        let off = |at: &usize| (p.levels[*at].view.scale / view.scale).ln().abs();',
         '''        // Downsampling a slightly finer level preserves small type
        // better than enlarging the closest coarse level.
        let off = |at: &usize| {
            let d = (p.levels[*at].view.scale / view.scale).ln();
            if d < 0. { -d * 1.8 } else { d }
        };'''),
    ]


def renderer(source):
    start = source.index("    fn canvas_tiles(")
    quad = source.index("            quads.push(Quad {", start)
    end = source.index("            runs.push(", quad)
    before = source[quad:end]
    if "options: [item.effects.edge_fade, 2., 0., 0.]," not in before:
        raise ValueError("Review zoom sampling for the new canvas tile quad")
    if "const ATLAS_SLOT: u32 = canvas::TILE_SIZE.0 + 2;" not in source:
        raise ValueError("Review atlas padding in zoom_filter.wgsl")
    return [(before, before.replace("options: [item.effects.edge_fade, 2., 0., 0.],",
        """options: [item.effects.edge_fade, if !placement.scaled { 2. }
                    else if slot.is_some() {
                        // Encode source texels per screen pixel above 4 for minification.
                        let texels = placement.uv[2] * canvas::TILE_SIZE.0 as f32;
                        4. + (texels / (rect[2] * self.scale) - 1.3).clamp(0., 2.7)
                    } else { 3. }, 0., 0.],"""))]


FILTER = [
    ("fn shade(input:Out)", (HERE/"zoom_filter.wgsl").read_text() + "\nfn shade(input:Out)"),
    ("tex=textureSample(atlas,tex_sampler,v.uv);}", "tex=zoom_sample(v.uv,v.options.y);}"),
    ("let tex=textureSample(atlas,tex_sampler,v.uv); let a=", "let tex=zoom_sample(v.uv,v.texture); let a="),
]
