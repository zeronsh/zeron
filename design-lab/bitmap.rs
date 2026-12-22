    // Existing decoded GIFs can be sampled by canvas drawing, just like
    // image elements. The board owns its clock, including pause and speed.
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("animation_frame", |_, bitmap, (seconds, previous): (f64, Option<usize>)| {
            let Some(animation) = bitmap.0.animation() else {
                return Ok((None, 0usize, 1.0));
            };
            let cycle = animation.cycle_duration().as_secs_f64();
            let local = if seconds.is_finite() && cycle > 0.0 { seconds.rem_euclid(cycle) } else { 0.0 };
            let (i, left) = animation.at(std::time::Duration::from_secs_f64(local));
            let frame = (Some(i) != previous).then(|| BitmapUd(animation.frame(i)));
            Ok((frame, i, left.map_or(1.0, |d| d.as_secs_f64())))
        });
    }
