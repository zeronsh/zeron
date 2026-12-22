// Keep a per-window 120 Hz grid. A Wayland grant is permission to draw,
// not a deadline. Early grants wait on the event loop so the UI thread
// can continue handling input. Never accumulate credits during a stall.
#[derive(Default)]
struct LabPacer {
    last_check: Option<std::time::Instant>,
    check_due: Option<std::time::Instant>,
    synthetic: bool,
    advance: bool,
    last_present: Option<std::time::Instant>,
    next: Option<std::time::Instant>,
    granted: Option<std::time::Instant>,
    deferred: Option<std::time::Instant>,
}

impl LabPacer {
    const PERIOD: std::time::Duration = std::time::Duration::from_nanos(8_333_334);

    // The optional layout-warning pass walks the whole UI. Coalesce it
    // during motion and leave a trailing check even if input stops.
    fn check_layout(&mut self, now: std::time::Instant, interactive: bool) -> bool {
        if !interactive && let Some(last) = self.last_check {
            let due = last + std::time::Duration::from_millis(125);
            if now < due {
                self.check_due = Some(due);
                return false;
            }
        }
        self.check_due = None;
        self.last_check = Some(now);
        true
    }

    fn on_redraw(&mut self) {
        if !self.synthetic {
            self.advance = true;
        }
    }

    // One real compositor grant permits at most one replacement when
    // the following callback is delayed. No sustained timer for hidden
    // windows. Lower-refresh displays follow their own cadence.
    fn bridge(&mut self, interval: std::time::Duration) {
        if self.advance
            && interval <= std::time::Duration::from_micros(8400)
            && self.deferred.is_none()
            && self.next.is_some()
        {
            self.deferred = self.next;
            self.advance = false;
        }
    }

    fn grant(&mut self, now: std::time::Instant) -> bool {
        if self.next.is_some_and(|due| now < due) {
            self.deferred = self.next;
            return false;
        }
        self.deferred = None;
        self.granted = Some(now);
        true
    }

    // Sample animation at the scheduled tick, not the variable time spent
    // in input dispatch. Drop the old grid completely on an overrun.
    fn sample(&self, now: std::time::Instant) -> std::time::Instant {
        self.next
            .filter(|&due| now >= due && now < due + Self::PERIOD)
            .unwrap_or(now)
    }

    fn presented(&mut self, now: std::time::Instant) {
        // Use absolute time, not a delay after each render. A compositor
        // callback may drift across the grid by a fraction of a frame.
        // Charge the frame at draw start. Including the GPU submission time
        // here would add an extra frame of idle time on a slow zoom.
        let start = self.granted.take().unwrap_or(now);
        let base = self.sample(start);
        // An overrun has already paid its interval. Do not sleep a
        // second interval after completing it. Discard all older slots.
        self.next = Some(if now.saturating_duration_since(start) >= Self::PERIOD {
            now
        } else {
            base + Self::PERIOD
        });
        if let Some(last) = self.last_present.replace(now) {
            static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *TRACE.get_or_init(|| std::env::var_os("DESIGN_LAB_FRAME_TRACE").is_some()) {
                eprintln!(
                    "lab-frame {} {} {}",
                    (now - last).as_micros(),
                    now.saturating_duration_since(start).as_micros(),
                    start.saturating_duration_since(base).as_micros()
                );
            }
        }
    }
}
