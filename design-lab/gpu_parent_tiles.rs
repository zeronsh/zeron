// GPU parent tiles. Zooming out, a level at half the zoom of a level whose
// tiles are cached takes its tiles from four of those, averaged on the GPU
// (`GpuRenderer::run_gpu_parents`) into a slot of the tile atlas: no pixels
// on the CPU, none read back. Such a tile holds no pixels of its own (its
// image is made on demand and never asked for) and is marked stale, so its
// cell's own tile is still made: it shows until that lands (`take_landed`
// keeps it as `before` while the frame lacks the upload budget), and at
// rest the exact tiles replace it. Two phases: a frame asks
// (`gpu_parents_plan`), the renderer makes or refuses (`gpu_parent_done`),
// the next frame shows. Its texture is the atlas slot only: let go (unshown
// a while, past the budget, the atlas lost) it is forgotten at once.

/// Parents asked of the renderer a frame, at most.
const GPU_PARENTS_PER_FRAME: usize = 6;
/// Parents a canvas holds at once, at most (each takes an atlas slot).
const GPU_PARENTS_MOST: usize = 64;
/// Frames before a parent refused is asked for again.
const GPU_PARENTS_RETRY: u64 = 30;
/// The zoom of the level shown, about, for which parents are made (a
/// coarser one would show blurred, a finer one is the children's).
const GPU_PARENTS_ZOOMS: std::ops::RangeInclusive<f32> = 0.7..=1.45;

/// Off for the process: the renderer can't (no pipeline, Direct3D 11, macOS
/// Metal frames) or `ZGX_GPU_PARENTS=0`.
static GPU_PARENTS_OFF: AtomicBool = AtomicBool::new(false);

fn gpu_parents_on() -> bool {
    static ENV: OnceLock<bool> = OnceLock::new();
    !GPU_PARENTS_OFF.load(Ordering::Relaxed)
        && *ENV.get_or_init(|| std::env::var_os("ZGX_GPU_PARENTS").is_none_or(|v| v != "0"))
}

/// A parent asked of the renderer: its image id, and its children's (left
/// to right, top to bottom; `None`: one that paints nothing, transparent).
pub type GpuParentJob = (u64, [Option<u64>; 4]);

/// A canvas's GPU parents.
#[derive(Default)]
pub(super) struct GpuParents {
    /// Those made, by tile, and whether still of the drawing (a change
    /// leaves them stale, shown as stale tiles are, never a child).
    made: HashMap<Key, (Arc<ImageData>, bool)>,
    /// Asked of the renderer this frame.
    asked: Vec<(Key, Arc<ImageData>, [Option<u64>; 4])>,
    /// Images of parents whose texture may still be held (as a level's tile
    /// or a tile's `before`): never uploaded from pixels.
    ids: std::collections::HashSet<u64>,
    /// Tiles refused, not asked again before this clock.
    retry: HashMap<Key, u64>,
    /// Textures held at the end of the frame before: a child uploaded this
    /// frame may be written only as the frame is encoded (unified memory).
    seen: std::collections::HashSet<u64>,
    held: std::collections::HashSet<u64>,
    frame: u64,
    /// The zoom shown last: smaller now, the view zooms out.
    zoom: f32,
}

impl Pyramid {
    /// The drawing changed: no parent made stands for it.
    fn gpu_parents_changed(&mut self) {
        for made in self.gpu.made.values_mut() {
            made.1 = false;
        }
        self.gpu.asked.clear();
        self.gpu.retry.clear();
    }

    /// Parents whose texture went are forgotten, their tiles too (none is
    /// ever drawn from its pixels, which it has none of).
    fn gpu_parents_sweep(&mut self) {
        let textured = &self.textured;
        self.gpu.ids.retain(|id| textured.contains_key(id));
        let levels = &mut self.levels;
        let mut freed = 0;
        self.gpu.made.retain(|key, (image, _)| {
            let Some(level) = levels.iter_mut().find(|l| l.view.scale.to_bits() == key.0) else {
                return false;
            };
            let cell = (key.1, key.2);
            if level.tiles.get(&cell).is_none_or(|t| t.image.id() != image.id()) {
                return false;
            }
            if textured.contains_key(&image.id()) {
                return true;
            }
            level.tiles.remove(&cell);
            freed += 1;
            false
        });
        self.bytes -= freed * TILE_BYTES;
    }

    /// Whether `key`'s tile is a parent made of this drawing.
    fn gpu_parent_fresh(&self, key: &Key, id: u64) -> bool {
        self.gpu.made.get(key).is_some_and(|(image, fresh)| *fresh && image.id() == id)
    }

    /// The parents to ask for, the next frame showing them: tiles in view
    /// of a level about at the zoom shown that it lacks (or holds stale),
    /// whose four children, at twice its zoom on the same grid, are held
    /// and current (or paint nothing), nearest the middle first.
    fn gpu_parents_plan(&mut self, camera: View, scale: f32, size: [i32; 2], frame: u64, clock: u64) {
        self.gpu_parents_sweep();
        if self.gpu.frame != frame {
            self.gpu.seen = std::mem::take(&mut self.gpu.held);
            self.gpu.frame = frame;
        }
        self.gpu.held = self.textured.keys().copied().collect();
        self.gpu.asked.clear();
        if !gpu_parents_on() {
            return;
        }
        let out = camera.scale < self.gpu.zoom;
        self.gpu.zoom = camera.scale;
        let room = GPU_PARENTS_MOST.saturating_sub(self.gpu.made.len()).min(GPU_PARENTS_PER_FRAME);
        if room == 0 {
            return;
        }
        // Zooming out from a level held at about twice the zoom (the one at
        // rest too, on no grid of the gesture's), a level at half of it, on
        // its grid, to make parents into: room left for the gesture's own.
        if out && self.levels.len() + 4 < MAX_LEVELS {
            let near = |l: &&Level| (l.view.scale / camera.scale / 2.).ln().abs();
            let held = (self.levels.iter())
                .filter(|l| (1.4..=2.9).contains(&(l.view.scale / camera.scale)) && l.tiles.len() >= 4)
                .min_by(|a, b| near(a).total_cmp(&near(b)))
                .map(|l| l.view);
            if let Some(child) = held {
                let half = View {
                    x: child.x * 0.5,
                    y: child.y * 0.5,
                    scale: child.scale * 0.5,
                };
                if !self.levels.iter().any(|l| l.view.scale == half.scale) {
                    self.levels.push(Level {
                        view: half,
                        painted: device_bounds(self.bounds, half, scale),
                        tiles: HashMap::new(),
                        used: clock,
                    });
                }
            }
        }
        let mut found: Vec<(f32, Key, [Option<u64>; 4])> = Vec::new();
        for parent in &self.levels {
            if !GPU_PARENTS_ZOOMS.contains(&(parent.view.scale / camera.scale)) {
                continue;
            }
            let twice = View {
                x: parent.view.x * 2.,
                y: parent.view.y * 2.,
                scale: parent.view.scale * 2.,
            };
            let Some(child) = self.levels.iter().find(|l| l.view == twice) else {
                continue;
            };
            let k = camera.scale / parent.view.scale;
            let ox = (camera.x - parent.view.x * k) * scale;
            let oy = (camera.y - parent.view.y * k) * scale;
            let seen = intersect(
                [
                    (-ox / k).floor() as i32,
                    (-oy / k).floor() as i32,
                    ((size[0] as f32 - ox) / k).ceil() as i32,
                    ((size[1] as f32 - oy) / k).ceil() as i32,
                ],
                parent.painted,
            );
            if is_empty(seen) {
                continue;
            }
            let middle = [(seen[0] + seen[2]) as f32 * 0.5, (seen[1] + seen[3]) as f32 * 0.5];
            let bits = parent.view.scale.to_bits();
            let child_bits = child.view.scale.to_bits();
            for j in div_floor(seen[1], TILE)..div_ceil(seen[3], TILE) {
                for i in div_floor(seen[0], TILE)..div_ceil(seen[2], TILE) {
                    let key = (bits, i, j);
                    match parent.tiles.get(&(i, j)) {
                        Some(t) if !t.stale || self.gpu_parent_fresh(&key, t.image.id()) => continue,
                        _ => {}
                    }
                    if self.gpu.retry.get(&key).is_some_and(|&at| clock < at) {
                        continue;
                    }
                    let mut children = [None; 4];
                    let mut whole = true;
                    for (n, cell) in [(0, 0), (1, 0), (0, 1), (1, 1)]
                        .map(|(a, b)| (2 * i + a, 2 * j + b))
                        .into_iter()
                        .enumerate()
                    {
                        if is_empty(intersect(region(cell), child.painted)) {
                            continue;
                        }
                        let Some(t) = child.tiles.get(&cell) else {
                            whole = false;
                            break;
                        };
                        let id = t.image.id();
                        let ckey = (child_bits, cell.0, cell.1);
                        let current = match self.gpu.made.contains_key(&ckey) {
                            true => self.gpu_parent_fresh(&ckey, id),
                            false => !t.stale,
                        };
                        if !current || !self.gpu.seen.contains(&id) {
                            whole = false;
                            break;
                        }
                        children[n] = Some(id);
                    }
                    if !whole || children.iter().all(Option::is_none) {
                        continue;
                    }
                    let at = region((i, j));
                    let dx = (at[0] + at[2]) as f32 * 0.5 - middle[0];
                    let dy = (at[1] + at[3]) as f32 * 0.5 - middle[1];
                    found.push((dx * dx + dy * dy, key, children));
                }
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, key, children) in found.into_iter().take(room) {
            // Pixels of its own it never has: it is drawn from the atlas.
            let Ok(image) = ImageData::on_demand_premultiplied(TILE as u32, TILE as u32, || {
                Arc::from(&[][..])
            }) else {
                continue;
            };
            self.gpu.asked.push((key, Arc::new(image), children));
        }
    }

    /// Forget parent `id`, its texture gone: true if it was one.
    fn gpu_parent_forget(&mut self, id: u64) -> bool {
        let known = self.gpu.ids.remove(&id);
        let before = self.gpu.made.len();
        self.gpu.made.retain(|_, (image, _)| image.id() != id);
        if !known && before == self.gpu.made.len() {
            return false;
        }
        self.textured.remove(&id);
        for level in &mut self.levels {
            let gone: Vec<(i32, i32)> = (level.tiles.iter())
                .filter(|(_, t)| t.image.id() == id)
                .map(|(cell, _)| *cell)
                .collect();
            for cell in gone {
                level.tiles.remove(&cell);
                self.bytes -= TILE_BYTES;
            }
            for tile in level.tiles.values_mut() {
                if tile.before.as_ref().is_some_and(|b| b.id() == id) {
                    tile.before = None;
                }
            }
        }
        true
    }
}

impl CanvasCache {
    /// The parents `node`'s canvas asks of the renderer this frame
    /// (`gpu_parent_done` for each).
    pub fn take_gpu_parent_jobs(&self, node: NodeId) -> Vec<GpuParentJob> {
        (self.pyramids.get(&node))
            .map(|p| p.gpu.asked.iter().map(|(_, image, children)| (image.id(), *children)).collect())
            .unwrap_or_default()
    }

    /// The renderer made parent `id` into an atlas slot (`made`), or not
    /// (no slot free, a child not in the atlas): made, it shows from the
    /// next frame; else asked again a while later.
    pub fn gpu_parent_done(&mut self, node: NodeId, id: u64, made: bool) {
        let clock = self.clock;
        let Some(p) = self.pyramids.get_mut(&node) else {
            if made {
                self.retired.push(id);
            }
            return;
        };
        let Some(at) = p.gpu.asked.iter().position(|a| a.1.id() == id) else {
            if made {
                self.retired.push(id);
            }
            return;
        };
        let (key, image, _) = p.gpu.asked.swap_remove(at);
        if !made {
            p.gpu.retry.insert(key, clock + GPU_PARENTS_RETRY);
            return;
        }
        let cell = (key.1, key.2);
        let fresh = |p: &Pyramid, tile: &Tile| !tile.stale || p.gpu_parent_fresh(&key, tile.image.id());
        let wanted = (p.levels.iter())
            .position(|l| l.view.scale.to_bits() == key.0)
            .filter(|&at| p.levels[at].tiles.get(&cell).is_none_or(|t| !fresh(p, t)));
        let Some(at) = wanted else {
            self.retired.push(id);
            return;
        };
        let tile = Tile {
            image: image.clone(),
            used: clock,
            stale: true,
            before: None,
        };
        p.bytes += TILE_BYTES;
        // (The tile it replaces, kept while its texture is: let go with
        // the pyramid's, `ids`.)
        if let Some(old) = p.levels[at].tiles.insert(cell, tile) {
            p.bytes -= TILE_BYTES;
            let before = match p.textured.contains_key(&old.image.id()) {
                true => Some(old.image),
                false => old.before,
            };
            p.levels[at].tiles.get_mut(&cell).expect("inserted").before = before;
        }
        p.levels[at].used = clock;
        p.textured.insert(id, 0);
        p.gpu.ids.insert(id);
        p.gpu.made.insert(key, (image, true));
        wake_at(Instant::now());
    }

    /// Whether image `id` is a parent of `node`'s whose texture went (the
    /// atlas let go): forgotten, and never uploaded from pixels.
    pub fn gpu_parent_lost(&mut self, node: NodeId, id: u64) -> bool {
        self.pyramids.get_mut(&node).is_some_and(|p| p.gpu_parent_forget(id))
    }

    /// The renderer makes no parents: none is asked from now on.
    pub fn gpu_parents_unavailable(&mut self) {
        GPU_PARENTS_OFF.store(true, Ordering::Relaxed);
        for p in self.pyramids.values_mut() {
            p.gpu.asked.clear();
        }
    }
}
