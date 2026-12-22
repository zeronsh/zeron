"""Present a complete canvas generation while shader frames are streaming."""

EDITS = [
    # A font or image arriving during a gesture used to block for an entire
    # 120 Hz refresh per canvas. Reuse existing tiles while workers catch up.
    ("const CHANGE_WAIT: Duration = Duration::from_millis(8);",
     "const CHANGE_WAIT: Duration = Duration::from_millis(1);"),
    ("const UPLOAD_BUDGET: Duration = Duration::from_millis(4);",
     "const UPLOAD_BUDGET: Duration = Duration::from_millis(2);"),
    ("    drawing: Arc<Canvas>,", """    drawing: Arc<Canvas>,
    // Keep the last complete presentation until every visible tile of a
    // changed drawing has landed. Never block a camera move on those jobs.
    presented: Vec<(Raster, Placement)>,
    viewport: [f32; 6],
    assembling: bool,"""),
    ("        let pyramid = Pyramid {", """        let pyramid = Pyramid {
            presented: Vec::new(),
            viewport: [0.; 6],
            assembling: false,"""),
    ("        let same = Arc::ptr_eq(&p.drawing, canvas) || *p.drawing == **canvas;", """        let viewport = [width, height, scale, view.x, view.y, view.scale];
        let stable = p.viewport == viewport && !p.presented.is_empty() && !wait;
        // Finish work in flight instead of cancelling it for every new
        // decoded bitmap. The next pass picks up the latest requested one.
        let requested = canvas;
        let pending = p.drawing.clone();
        let canvas = if stable && p.assembling { &pending } else { requested };
        let same = Arc::ptr_eq(&p.drawing, canvas) || *p.drawing == **canvas;"""),
    ("        let redrawn = !same && !rescaled;", """        let redrawn = !same && !rescaled;
        p.assembling = stable && (redrawn || p.assembling);
        p.viewport = viewport;"""),
    ("            if redrawn && !wait && hot > 0 {", """            if redrawn && !wait && hot > 0 && !p.assembling {"""),
    ("        // What shows, cell by cell: the level's tile, else another's, else", """        p.assembling = false;
        let newer = !Arc::ptr_eq(canvas, requested);
        if newer { wake_at(now); }
        let first = out.len();
        // What shows, cell by cell: the level's tile, else another's, else"""),
    ("        // The backdrop's pieces not uploaded yet, with what the frame has", """        p.presented.clear();
        for (r, place) in &out[first..] {
            p.presented.push((Raster { id: r.id, pixels: r.pixels.clone() }, *place));
        }
        // The backdrop's pieces not uploaded yet, with what the frame has"""),
    ("        Ok(awaiting)", "        Ok(awaiting || newer)"),
]
