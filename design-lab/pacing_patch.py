"""Wayland supplies a frame callback only after a surface commit."""

from pathlib import Path

APPLICATION = [
    ("impl Drop for Host {", Path(__file__).with_name("pacer.rs").read_text() + "\nimpl Drop for Host {"),
    ("    frame_paced: bool,", """    frame_paced: bool,
    lab_pacer: LabPacer,"""),
    ("            frame_paced: false,", """            frame_paced: false,
            lab_pacer: LabPacer::default(),"""),
    ("            WindowEvent::RedrawRequested => {\n                self.present_ready = true;", """            WindowEvent::RedrawRequested => {
                if self.frame_paced && !self.lab_pacer.grant(std::time::Instant::now()) {
                    return Ok(());
                }
                self.present_ready = true;"""),
    ("        self.poll_frame_deadline(std::time::Instant::now());", """        if self.lab_pacer.deferred.is_some_and(|due| std::time::Instant::now() >= due) {
            self.window_event(WindowEvent::RedrawRequested)?;
        }
        self.poll_frame_deadline(std::time::Instant::now());"""),
    ("                    host.frame_deadline,", """                    host.frame_deadline,
                    host.lab_pacer.deferred,"""),
    ("                hold_frame(&mut self.held_damage, damage, &scene);\n                window.request_redraw();",
     """                hold_frame(&mut self.held_damage, damage, &scene);
                if self.lab_pacer.deferred.is_none() {
                    window.request_redraw();
                }"""),
    ("// on the shared UI thread. Keep its rendered target and damage.\n                window.request_redraw();",
     """// on the shared UI thread. Keep its rendered target and damage.
                if self.lab_pacer.deferred.is_none() {
                    window.request_redraw();
                }"""),
    ("                    self.present_ready = false;\n                    let now = std::time::Instant::now();", """                    self.present_ready = false;
                    let now = std::time::Instant::now();
                    if self.frame_paced {
                        self.lab_pacer.presented(now);
                    }"""),
    ("// frame, as a GPU present's does.\n                            self.present_ready = false;", """// frame, as a GPU present's does.
                            self.present_ready = false;
                            if self.frame_paced {
                                self.lab_pacer.presented(std::time::Instant::now());
                            }"""),
    ("        self.frame_redraw_requested = false;", """        self.frame_redraw_requested = false;
        self.lab_pacer = LabPacer::default();"""),
    ("if !paced || self.frame_arrived || self.force {", """// Batch layout while a render is already due. A covered surface
        // may stop getting callbacks, so only coalesce for one refresh.
        let awaiting_grant = self.frame_paced && self.frame_redraw_requested
            && !self.present_ready && !self.force
            && self.lab_pacer.next.is_some_and(|at| std::time::Instant::now() < at);
        if !awaiting_grant && self.lab_pacer.deferred.is_none()
            && (!paced || self.frame_arrived || self.force)
        {"""),
    ("let mut frame = self.frame_timer.frame(now, self.frame_interval);", """// wl_surface.enter may arrive after the initial configure. Moving
                    // between outputs at the same scale needn't resize the window either.
                    #[cfg(target_os = "linux")]
                    if let Some(window) = self.window.clone()
                        && let Some(hz) = window.current_monitor().as_ref()
                            .and_then(crate::window_info::refresh_rate_hz)
                        && self.frame_interval != crate::frame_source::interval_for(Some(hz))
                    {
                        self.refresh_frame_interval(&window);
                    }
                    let interval = self.frame_interval.max(LabPacer::PERIOD);
                    let now = self.lab_pacer.sample(now);
                    let mut frame = self.frame_timer.frame(now, interval);
                    // The compositor already paced this redraw. Flooring two grants
                    // onto the same timer tick drops a frame and spins on empty draws.
                    #[cfg(target_os = "linux")]
                    if let Some(last) = self.frames.last() {
                        let elapsed = (now + last.interval).saturating_duration_since(last.time);
                        let ticks = (elapsed.as_secs_f64() / interval.as_secs_f64())
                            .round() as u64;
                        frame.index = last.index.saturating_add(ticks.max(1));
                    }"""),
    ("frame.time = now + self.frame_interval;", "frame.time = now + interval;"),
    ("if !self.frame_redraw_requested\n                && let Some(window) = &self.window",
     """// If the last grant produced no damage (e.g. a capped animation),
            // there was no commit and winit won't wait for another callback.
            // Sleep until the next tick instead of polling with empty redraws.
            #[cfg(target_os = "linux")]
            if self.present_ready
                && let Some(last) = self.frame_heartbeat
                && now < last + self.frame_interval.max(LabPacer::PERIOD)
            {
                self.frame_deadline = Some(last + self.frame_interval.max(LabPacer::PERIOD));
                return;
            }
            if !self.frame_redraw_requested
                && let Some(window) = &self.window"""),
    ("self.frame_deadline = None;\n            #[cfg(target_os = \"macos\")]\n            self.late_sample.start(now);",
     """self.frame_deadline = None;
            // Wayland's deadline only wakes sync_frames. Step once, on redraw.
            #[cfg(target_os = "linux")]
            if self.frame_paced {
                return;
            }
            #[cfg(target_os = "macos")]
            self.late_sample.start(now);"""),
]

BACKDROPS = [
    ("struct Backdrop {", """struct Backdrop {
    // Shrink only evicted zoom previews. Otherwise competing canvases
    // continuously evict and rerasterize each other, even at rest.
    reductions: u8,"""),
    ("oldest.made = None;", """oldest.made = None;
                    oldest.reductions = oldest.reductions.saturating_add(1);"""),
    ("if current || making {", "if current || making || backdrop.reductions > 4 {"),
    ("let done: Arc<Mutex<Option<MadeBackdrop>>> = Arc::default();",
     """let side = BACKDROP_SIDE / (1 << backdrop.reductions) as f32;
        let done: Arc<Mutex<Option<MadeBackdrop>>> = Arc::default();"""),
    ("let k = (BACKDROP_SIDE /", "let k = (side /"),
]

# The template poll asks for a fresh elements report every two seconds.
# Keep the live traversal and privacy checks, but tokenize the host UI only
# when its inputs change. A new Loaded instance starts with an empty cache.
LOADED = [
    ("struct Loaded {", """struct Loaded {
    element_sources: std::cell::RefCell<elements_report::Declarations>,"""),
    ("Ok(Loaded {", """Ok(Loaded {
            element_sources: Default::default(),"""),
    ("elements_report::report(ui, handle, &loaded.root, mounted.as_ref(), &sources)",
     """let mut cache = loaded.element_sources.borrow_mut();
        let declared = cache.update(sources);
        elements_report::report(ui, handle, &loaded.root, mounted.as_ref(), declared)"""),
]

ELEMENTS = [
    ("sources: &[(std::path::PathBuf, String)],", "declared: &crate::hook_targets::Targets,"),
    ("""    let files: Vec<_> = sources
        .iter()
        .map(|(path, source)| (path, crate::lint::tokenize(source).0))
        .collect();
    let files: Vec<_> = files
        .iter()
        .map(|(path, tokens)| crate::token_lint::File { path, tokens })
        .collect();
    let declared = crate::hook_targets::declared(&files);
""", ""),
    ("/// The report for `root`,", """#[derive(Default)]
pub(crate) struct Declarations {
    sources: Vec<(std::path::PathBuf, String)>,
    targets: crate::hook_targets::Targets,
}

impl Declarations {
    pub(crate) fn update(
        &mut self,
        sources: Vec<(std::path::PathBuf, String)>,
    ) -> &crate::hook_targets::Targets {
        if self.sources != sources {
            let files: Vec<_> = sources
                .iter()
                .map(|(path, source)| (path, crate::lint::tokenize(source).0))
                .collect();
            let files: Vec<_> = files
                .iter()
                .map(|(path, tokens)| crate::token_lint::File { path, tokens })
                .collect();
            self.targets = crate::hook_targets::declared(&files);
            self.sources = sources;
        }
        &self.targets
    }
}

/// The report for `root`,"""),
]
