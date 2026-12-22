// Adjacent wheel and pinch steps share worker jobs. Rendering one of these
// levels never changes the actual camera or the coordinates used for picking.
// Settle on the exact scale this long after a slow, precise zoom...
const EXACT_AFTER: Duration = Duration::from_millis(32);
// ...and this long after a sustained rapid one, so the gaps between wheel
// notches or pinch samples never start exact work that the next step drops.
const EXACT_AFTER_RAPID: Duration = Duration::from_millis(90);
// Zoom speeds, in octaves per second, mapped onto that range.
const PRECISE_SPEED: f32 = 0.5;
const RAPID_SPEED: f32 = 4.;
// Motion densities are powers of two (`motion_level`). A new level samples
// at most 7% below display density. A level already in use is kept while
// it stays within this band of the camera, so a reversal or a jittery pinch
// near a boundary keeps both its tiles and the work queued for them.
const NATURAL_BELOW: f32 = 0.933;
const HOLD: [f32; 2] = [0.87, 2.22];

fn pow2(n: i32) -> f32 {
    2f32.powi(n.clamp(-126, 127))
}

/// The least n with 2^n >= `scale`, exact at powers of two.
fn ceil_log2(scale: f32) -> Option<i32> {
    if !scale.is_normal() || scale <= 0. {
        return None;
    }
    let bits = scale.to_bits();
    Some(((bits >> 23) & 0xff) as i32 - 127 + i32::from(bits & 0x7f_ffff != 0))
}

fn is_pow2(scale: f32) -> bool {
    ceil_log2(scale).is_some_and(|n| pow2(n) == scale)
}

/// Motion levels are drawn on one world grid: origin 0 and a power-of-two
/// zoom (`grid_view`). Device tile (i, j) of zoom z then covers exactly the
/// scene rect of tiles (2i..2i+2, 2j..2j+2) of zoom 2z, at any device scale,
/// so a parent can be built from its four children and either can stand in
/// for the other. Exact rest levels keep the camera's origin and are not.
fn on_grid(v: View) -> bool {
    v.x == 0. && v.y == 0. && is_pow2(v.scale)
}

/// The motion density for `scale`: the level `held` while it stays in its
/// band, else the nearest power of two at or above display density. `span`
/// is the larger viewport side in device pixels; a level must fit it within
/// the work grid's tile limit.
fn motion_level(scale: f32, held: f32, span: f32) -> Option<f32> {
    if !scale.is_normal() || scale <= 0. {
        return None;
    }
    let most = HOLD[1].min((MAX_SPAN * TILE) as f32 / span.max(1.));
    let k = held / scale;
    if is_pow2(held) && k >= HOLD[0] && k <= most {
        return Some(held);
    }
    let mut n = ceil_log2(scale * NATURAL_BELOW)?;
    // A display past the tile limit samples one octave coarser during motion.
    if pow2(n) / scale > most {
        n -= 1;
    }
    let level = pow2(n);
    (level / scale <= most && level.is_normal()).then_some(level)
}

fn motion_view(camera: View, held: f32, width: f32, height: f32, scale: f32) -> View {
    let Some(lod) = motion_level(camera.scale, held, width.max(height) * scale) else {
        return camera;
    };
    let k = lod / camera.scale;
    let center = |size: f32, offset: f32| (offset - size * 0.5) * k + size * 0.5;
    let x = center(width, camera.x);
    let y = center(height, camera.y);
    if !x.is_finite() || !y.is_finite() {
        return camera;
    }
    View { x, y, scale: lod }
}

/// The level to draw `view` from. A motion level must be on the grid unless
/// the board is too far out for one (`grid_view`). An exact view prefers a
/// level a whole number of device pixels away, so rest stays pixel exact.
fn level_for(levels: &[Level], view: View, preview: bool, scale: f32) -> Option<usize> {
    let same = |l: &&Level| l.view.scale == view.scale;
    let fits = |l: &&Level| {
        if preview {
            !on_grid(grid_view(view, scale)) || (l.view.x == 0. && l.view.y == 0.)
        } else {
            let whole = |a: f32, b: f32| {
                let d = (a - b) * scale;
                (d - d.round()).abs() < 0.001
            };
            whole(view.x, l.view.x) && whole(view.y, l.view.y)
        }
    };
    let found = levels.iter().position(|l| same(&l) && fits(&l));
    if preview { found } else { found.or_else(|| levels.iter().position(|l| same(&l))) }
}

/// Smoothed zoom speed in octaves per second after a step from `from` to
/// `to`, `dt` after the previous step. One notch after a pause barely moves
/// it; a sustained flick reaches its rate within a few samples.
fn zoom_speed(speed: f32, from: f32, to: f32, dt: Duration) -> f32 {
    let dt = dt.as_secs_f32().max(0.004);
    let step = (to / from).log2().abs() / dt;
    if !step.is_finite() || !speed.is_finite() {
        return 0.;
    }
    speed + (step - speed) * (1. - (-dt / 0.06).exp())
}

fn settle_after(speed: f32) -> Duration {
    let t = ((speed - PRECISE_SPEED) / (RAPID_SPEED - PRECISE_SPEED)).clamp(0., 1.);
    let range = (EXACT_AFTER_RAPID - EXACT_AFTER).as_micros() as f32;
    EXACT_AFTER + Duration::from_micros((range * t) as u64)
}

// Middle-first order is shared between presentation and the temporary
// higher-density work grid. Clamp both to the same per-axis tile limit.
fn visible_cells(
    painted: [i32; 4],
    shift: [i32; 2],
    size: [i32; 2],
) -> (
    [i32; 4],
    Vec<(i32, i32)>,
    impl Fn(&(i32, i32)) -> f32 + use<>,
) {
    let seen = [-shift[0], -shift[1], size[0] - shift[0], size[1] - shift[1]];
    let mx = seen[0] + size[0] / 2;
    let my = seen[1] + size[1] / 2;
    let half = MAX_SPAN * TILE / 2;
    let shows = intersect(
        intersect(seen, painted),
        [mx - half, my - half, mx + half, my + half],
    );
    let mut cells = Vec::new();
    if !is_empty(shows) {
        for j in div_floor(shows[1], TILE)..div_ceil(shows[3], TILE) {
            for i in div_floor(shows[0], TILE)..div_ceil(shows[2], TILE) {
                cells.push((i, j));
            }
        }
    }
    let distance = move |&(i, j): &(i32, i32)| {
        let x = (i * TILE + TILE / 2) as f32 - mx as f32;
        let y = (j * TILE + TILE / 2) as f32 - my as f32;
        x * x + y * y
    };
    cells.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    (shows, cells, distance)
}

// Visible pieces of a partially resident tile level need not cover the
// whole target cell. Cut out exactly what was drawn so a translucent
// background is never composited twice.
fn remainder(src: [f32; 4], painted: Placement, scale: f32, holes: &mut Vec<[f32; 4]>) {
    let [x, y, w, h] = painted.rect;
    let [l, t, r, b] = src;
    let x0 = (x * scale).clamp(l, r);
    let y0 = (y * scale).clamp(t, b);
    let x1 = ((x + w) * scale).clamp(x0, r);
    let y1 = ((y + h) * scale).clamp(y0, b);
    for rect in [
        [l, t, r, y0],
        [l, y1, r, b],
        [l, y0, x0, y1],
        [x1, y0, r, y1],
    ] {
        if rect[2] - rect[0] > 0.001 && rect[3] - rect[1] > 0.001 {
            holes.push(rect);
        }
    }
}

// At a screen edge even a single missing neighbour used to
// discard the rest of a cell. Keep every already-resident
// piece, then try the next density for the uncovered strips.
impl Pyramid {
    fn fill_gaps(
        &mut self,
        view: View,
        scale: f32,
        c: [f32; 4],
        others: &[usize],
        clock: u64,
        out: &mut Vec<(Raster, Placement)>,
        fresh: &mut usize,
        most: usize,
    ) -> Vec<[f32; 4]> {
        let mut holes = vec![c];
        let mut next = Vec::new();
        for &at in others {
            let level = &mut self.levels[at];
            let k = view.scale / level.view.scale;
            let ox = (view.x - level.view.x * k) * scale;
            let oy = (view.y - level.view.y * k) * scale;
            let r = intersect(
                [
                    ((c[0] - ox) / k).floor() as i32,
                    ((c[1] - oy) / k).floor() as i32,
                    ((c[2] - ox) / k).ceil() as i32,
                    ((c[3] - oy) / k).ceil() as i32,
                ],
                level.painted,
            );
            if is_empty(r) {
                continue;
            }
            for j in div_floor(r[1], TILE)..div_ceil(r[3], TILE) {
                for i in div_floor(r[0], TILE)..div_ceil(r[2], TILE) {
                    let Some(tile) = level.tiles.get_mut(&(i, j)) else {
                        continue;
                    };
                    let id = tile.image.id();
                    if !self.textured.contains_key(&id) && *fresh >= most {
                        continue;
                    }
                    for hole in holes.drain(..) {
                        if let Some(place) =
                            scaled_part(region((i, j)), level.view, view, scale, hole)
                        {
                            if self.textured.insert(id, 0).is_none() {
                                *fresh += 1;
                            }
                            self.shown.push(id);
                            tile.used = clock;
                            level.used = clock;
                            out.push((
                                Raster {
                                    id,
                                    pixels: Some(tile.image.clone()),
                                },
                                place,
                            ));
                            remainder(hole, place, scale, &mut next);
                        } else {
                            next.push(hole);
                        }
                    }
                    std::mem::swap(&mut holes, &mut next);
                }
            }
            if holes.is_empty() {
                break;
            }
        }
        // A shrinking stand-in often only intersects part of a cell.
        // Preserve those pixels while the next level and backdrop load.
        if !holes.is_empty()
            && let Some(s) = self.stand_in
            && self.textured.contains_key(&s.id)
        {
            for hole in holes.drain(..) {
                if let Some(place) = scaled_part(s.region, s.view, view, scale, hole) {
                    self.shown.push(s.id);
                    out.push((
                        Raster {
                            id: s.id,
                            pixels: None,
                        },
                        place,
                    ));
                    remainder(hole, place, scale, &mut next);
                } else {
                    next.push(hole);
                }
            }
            std::mem::swap(&mut holes, &mut next);
        }
        holes
    }
}

// Predict the adjacent power-of-two density in the gesture's direction,
// preserving its stationary point. Stop at a direction change instead of
// continuing down an old path.
fn predicted_zoom(previous: [f32; 6], camera: View, held: f32, width: f32, height: f32) -> Option<View> {
    let [w, h, scale, x, y, z] = previous;
    if w != width || h != height || z <= 0. {
        return None;
    }
    let ratio = camera.scale / z;
    if !(0.66..=1.5).contains(&ratio) || (ratio - 1.).abs() < 0.002 {
        return None;
    }
    let level = motion_level(camera.scale, held, width.max(height) * scale)?;
    let target = if ratio > 1. { level * 2. } else { level * 0.5 };
    let forecast = |a: f32, b: f32, side: f32| {
        let pivot = ((b - ratio * a) / (1. - ratio)).clamp(0., side);
        pivot + (b - pivot) * (target / camera.scale)
    };
    let x = forecast(x, camera.x, width);
    let y = forecast(y, camera.y, height);
    if !x.is_finite() || !y.is_finite() || !target.is_normal() {
        return None;
    }
    Some(View {
        x,
        y,
        scale: target,
    })
}
