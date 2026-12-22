// Select a cut of the tile quadtree for the gesture, in physical pixels.
// Each parent represents four children at half their sampling density.
// Siblings can refine independently. The presentation walk clips overlap,
// so transparent content is never painted twice. Idle views bypass the cut.
fn refinement(
    &mut self,
    at: usize,
    cells: &[(i32, i32)],
    text: &SharedText,
    previous: [f32; 6],
    camera: View,
    size: [i32; 2],
) -> Vec<(i32, usize, (i32, i32))> {
    let work = self.levels[at].view;
    let scale = self.scale;
    let z = work.scale * scale;
    if cells.len() < 4 || !z.is_finite() || z <= 0. {
        return vec![];
    }
    let (geometry, labels) = self.detail.get_or_insert_with(|| {
        let c = &self.drawing;
        let labels = if c.rasters_text() && !c.texts().is_empty() {
            let boxes = text.lock().unwrap_or_else(|p| p.into_inner()).boxes(c);
            DetailTree::labels(c, false, &boxes)
        } else {
            DetailTree::default()
        };
        (DetailTree::commands(c), labels)
    });
    let ratio = camera.scale / previous[5];
    let pivot = |i: usize, offset: f32| {
        let extent = size[i] as f32;
        if ratio.is_finite() && (1. - ratio).abs() > 0.0001 {
            ((offset - previous[i + 3] * ratio) * scale / (1. - ratio)).clamp(0., extent)
        } else {
            extent * 0.5
        }
    };
    let focus = [pivot(0, camera.x), pivot(1, camera.y)];
    let dense = work.scale >= camera.scale * 1.7;
    let mut cut = Vec::with_capacity(cells.len());
    let mut indices = [None; 3];
    indices[0] = Some(at);
    for &cell in cells {
        let [l, t, r, b] = region(cell);
        let x = |v: i32| (v as f32 - work.x * scale) / z;
        let y = |v: i32| (v as f32 - work.y * scale) / z;
        let pad = 3. / z;
        let area = [x(l) - pad, y(t) - pad, x(r) + pad, y(b) + pad];
        let rank = labels
            .importance(area, 1. / z)
            .max(geometry.importance(area, 1. / z));
        if rank == 0 {
            cut.push((0, usize::MAX, cell));
            continue;
        }
        let dx = ((x(l) + x(r)) * 0.5 * camera.scale + camera.x) * scale - focus[0];
        let dy = ((y(t) + y(b)) * 0.5 * camera.scale + camera.y) * scale - focus[1];
        let distance = dx.hypot(dy) / TILE as f32;
        let priority = 100 * rank as i32 - (distance * 40.).min(800.) as i32;
        // A feature subtending less than one pixel may share its
        // parent. Fine edges and type always target full resolution.
        // A work level well above display density (a held power-of-two
        // level) loses nothing visible by stepping one more parent down.
        let depth = if distance < 1.1 || rank >= 3 {
            0
        } else if rank == 1 && distance > 2.5 {
            2
        } else {
            1 + usize::from(dense)
        };
        let mut chosen = (priority, at, cell);
        for d in (1..=depth).rev() {
            let divisor = 1i32 << d;
            let k = 1. / divisor as f32;
            let parent = View {
                x: work.x * k,
                y: work.y * k,
                scale: work.scale * k,
            };
            let idx = if let Some(i) = indices[d] {
                i
            } else if let Some(i) = (self.levels.iter())
                .position(|l| l.view.scale == parent.scale && l.view.x == parent.x && l.view.y == parent.y)
                .or_else(|| self.levels.iter().position(|l| l.view.scale == parent.scale))
            {
                // Prefer the parent on the same grid: its tile is exactly
                // the four children's footprint.
                i
            } else if self.levels.len() < MAX_LEVELS {
                self.levels.push(Level {
                    view: parent,
                    painted: device_bounds(self.bounds, parent, scale),
                    tiles: HashMap::new(),
                    used: 0,
                });
                self.levels.len() - 1
            } else {
                continue;
            };
            indices[d] = Some(idx);
            let layer = &self.levels[idx];
            // A cached level may have originated from a different pivot.
            // Only substitute if the requested child fits one parent.
            let ox = (layer.view.x - parent.x) * scale;
            let oy = (layer.view.y - parent.y) * scale;
            let tile = |x: i32, offset: f32| ((x as f32 * k + offset) / TILE as f32).floor() as i32;
            let key = (tile(l, ox), tile(t, oy));
            let rect = region(key);
            if r as f32 * k + ox > rect[2] as f32 || b as f32 * k + oy > rect[3] as f32 {
                continue;
            }
            if self
                .failed
                .contains(&(layer.view.scale.to_bits(), key.0, key.1))
            {
                continue;
            }
            chosen = (priority, idx, key);
            break;
        }
        cut.push(chosen);
    }
    cut
}
