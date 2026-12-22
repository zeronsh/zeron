"""Pace Luau updates and share the native frame budget across tiled canvases."""

HOST = [
    (
        "timers.set_tasks(cx.tasks());",
        """timers.set_frames(cx.try_service::<zgx::frame::FrameClock>()
                    .map(|f| (*f).clone()));
                timers.set_tasks(cx.tasks());""",
    ),
]

TIMERS = [
    (
        "    clocks: Rc<Clocks>,",
        """    clocks: Rc<Clocks>,
    frames: RefCell<Option<zgx::frame::FrameClock>>,""",
    ),
    (
        "    pub fn set_tasks(",
        """    pub fn set_frames(&self, frames: Option<zgx::frame::FrameClock>) {
        *self.frames.borrow_mut() = frames;
    }

    // Like after(), an unmounted owner cancels the callback. There is
    // no background loop. A task waiting on a hidden window sleeps.
    pub fn next_frame(&self, fire: impl FnOnce(f64, f64) + 'static) -> Option<Stop> {
        let frames = self.frames.borrow().clone()?;
        if self.clocks.test.borrow().is_some() || zgx::clock::is_virtual() {
            return None;
        }
        let running = Rc::new(Cell::new(true));
        let stop = Stop(running.clone());
        self.spawn(async move {
            let frame = frames.next().await;
            if running.replace(false) {
                fire(frame.index as f64, frame.interval.as_secs_f64() * 1000.);
            }
        });
        Some(stop)
    }

    pub fn set_tasks(""",
    ),
]

NODE = [
    (
        "    // Timers: `ui.every(ms, fn)`",
        """    // Returns false for unmounted and virtual hosts, where the caller
    // can use a timer instead. Callback receives index and interval in ms.
    ui.set("next_frame", lua.create_function(|lua, f: Function| {
        let env = env(lua)?;
        let vm = env.vm.clone();
        let Some(stop) = env.timers.next_frame(move |index, ms| {
            if let Some(vm) = vm.upgrade()
                && let Err(e) = vm.call::<()>(&f, (index, ms))
            {
                vm.report(e);
            }
        }) else { return Ok(false); };
        retain(&env, Box::new(stop));
        Ok(true)
    })?)?;
    // Timers: `ui.every(ms, fn)`""",
    ),
]

# A late Wayland callback need not lose a refresh when the surface is
# already animating. Limit the advance to a single outstanding frame.
APPLICATION = [
    (
        "        if self.context.inspector.active() {",
        """        if self.context.inspector.active()
            && self.lab_pacer.check_layout(std::time::Instant::now(),
                !self.frame_paced || self.context.inspector.enabled()
                    || !self.context.inspector.warnings_enabled())
        {""",
    ),
    (
        "                    host.lab_pacer.deferred,",
        """                    host.lab_pacer.deferred,
                    host.lab_pacer.check_due,""",
    ),
    (
        "                if self.frame_paced && !self.lab_pacer.grant",
        """                self.lab_pacer.on_redraw();
                if self.frame_paced && !self.lab_pacer.grant""",
    ),
    (
        "            self.window_event(WindowEvent::RedrawRequested)?;",
        """            self.lab_pacer.synthetic = true;
            let result = self.window_event(WindowEvent::RedrawRequested);
            self.lab_pacer.synthetic = false;
            result?;""",
    ),
    (
        "        self.sync_frames();\n        Ok(self.tasks.has_ready()",
        """        self.sync_frames();
        // Flush pending diagnostics after draw so an idle wake cannot re-arm itself.
        let now = std::time::Instant::now();
        if self.lab_pacer.check_due.is_some_and(|due| now >= due)
            && self.lab_pacer.check_layout(now, false)
            && self.context.inspector.warnings_enabled() && !self.context.inspector.enabled()
        {
            self.context.inspector.update(&self.context.ui, None);
        }
        if self.frame_paced && !self.present_ready && self.frames_presented()
            && (self.frame_redraw_requested || !self.held_damage.is_empty())
        {
            self.lab_pacer.bridge(self.frame_interval);
        }
        Ok(self.tasks.has_ready()""",
    ),
]

# Tile workers already produce premultiplied colors. Keep those through
# cropping, the atlas and standalone uploads. Exports remain straight RGBA.
CANVAS = [
    (
        "    uploads: (f32, u64, f32, usize),",
        """    uploads: (f32, u64, f32, usize),
    tile_deadline: Option<(u64, std::time::Instant)>,""",
    ),
    (
        "    if is_empty(region) {\n        // Nothing shows:",
        """    rasterize_pixels(canvas, view, scale, region, old, text, false)
}

fn rasterize_pixels(
    canvas: &Arc<Canvas>,
    view: zgx::scene::CanvasView,
    scale: f32,
    region: [i32; 4],
    old: Option<([i32; 4], &ImageData)>,
    text: &SharedText,
    tile: bool,
) -> Result<ImageData, GpuError> {
    let finish = |pixmap: sk::Pixmap| {
        if !tile { return straight(pixmap); }
        debug_assert!(old.is_none());
        ImageData::new_premultiplied(pixmap.width(), pixmap.height(), pixmap.take())
            .map_err(|e| GpuError(e.into()))
    };
    if is_empty(region) {
        // Nothing shows:""",
    ),
    ("straight(paint_range(canvas, all,", "finish(paint_range(canvas, all,"),
    ("straight(paint_with_text(", "finish(paint_with_text("),
]

TILES = [
    (
        "impl CanvasCache {",
        """impl CanvasCache {
    // Tiled canvases share one edit wait per submitted frame. Restarting
    // the full timeout per layer can consume the entire refresh interval.
    fn edit_deadline(&mut self, frame: u64, now: Instant) -> Instant {
        if let Some((at, deadline)) = self.tile_deadline && frame == at {
            return deadline;
        }
        let deadline = now + CHANGE_WAIT;
        self.tile_deadline = Some((frame, deadline));
        deadline
    }""",
    ),
    (
        "let deadline = Instant::now() + CHANGE_WAIT;",
        "let deadline = self.edit_deadline(frame, Instant::now());",
    ),
    (
        "rasterize_region(&self.canvas, self.view, self.scale, grown, None, text)",
        "rasterize_pixels(&self.canvas, self.view, self.scale, grown, None, text, true)",
    ),
    (
        "ImageData::new(w as u32, (y1 - y0) as u32, out)",
        "ImageData::new_premultiplied(w as u32, (y1 - y0) as u32, out)",
    ),
]

TESTS = [
    (
        "                image[dst..dst + 4].copy_from_slice(&pixels.pixels()[src..src + 4]);",
        """                image[dst..dst + 4].copy_from_slice(&pixels.pixels()[src..src + 4]);
                // Compare actual uploaded tiles to the straight-alpha reference.
                let a = image[dst+3] as u32;
                if pixels.is_premultiplied() && (1..255).contains(&a) {
                    for c in &mut image[dst..dst+3] {
                        *c = ((*c as u32 * 255 + a/2) / a).min(255) as u8;
                    }
                }""",
    ),
]
