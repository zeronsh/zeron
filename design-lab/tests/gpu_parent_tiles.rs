// GPU parent tiles (gpu_parent_tiles.rs): what a frame asks of the renderer,
// and what shows once it made them.
mod gpu_parents {
    use super::*;

    const ONE: u32 = 0x3f80_0000; // 1f32's bits

    fn tile() -> Tile {
        let image = ImageData::new(TILE as u32, TILE as u32, vec![0u8; TILE_BYTES]).unwrap();
        Tile { image: Arc::new(image), used: 0, stale: false, before: None }
    }

    /// A canvas whose level at zoom 2 is all made and held, and an empty
    /// level at zoom 1 on the same grid.
    fn zoomed_out() -> (CanvasCache, NodeId, Arc<Canvas>) {
        let canvas = board(90);
        let node = node();
        let mut cache = CanvasCache::default();
        cache.begin_tiles(node, &canvas, view(0., 0., 2.), 1., None);
        let p = cache.pyramids.get_mut(&node).unwrap();
        let painted = p.levels[0].painted;
        for j in div_floor(painted[1], TILE)..div_ceil(painted[3], TILE) {
            for i in div_floor(painted[0], TILE)..div_ceil(painted[2], TILE) {
                let t = tile();
                p.textured.insert(t.image.id(), 0);
                p.levels[0].tiles.insert((i, j), t);
                p.bytes += TILE_BYTES;
            }
        }
        let parent = view(0., 0., 1.);
        p.levels.push(Level {
            view: parent,
            painted: device_bounds(p.bounds, parent, 1.),
            tiles: HashMap::new(),
            used: 0,
        });
        (cache, node, canvas)
    }

    fn plan(cache: &mut CanvasCache, node: NodeId, camera: View, frame: u64) -> Vec<GpuParentJob> {
        let clock = cache.clock;
        let p = cache.pyramids.get_mut(&node).unwrap();
        p.gpu_parents_plan(camera, 1., [W as i32, H as i32], frame, clock);
        cache.take_gpu_parent_jobs(node)
    }

    #[test]
    fn parents_are_asked_of_held_current_children_nearest_the_middle_first() {
        let (mut cache, node, _) = zoomed_out();
        let camera = view(0., 0., 1.);
        // Children textured only this frame may not be written yet.
        assert!(plan(&mut cache, node, camera, 1).is_empty());
        let jobs = plan(&mut cache, node, camera, 2);
        assert_eq!(jobs.len(), GPU_PARENTS_PER_FRAME);
        let p = &cache.pyramids[&node];
        assert_eq!(p.gpu.asked[0].0, (ONE, 1, 0), "the middle of 700 by 450 first");
        for (key, _, children) in &p.gpu.asked {
            for (n, (a, b)) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().enumerate() {
                let child = p.levels[0].tiles.get(&(2 * key.1 + a, 2 * key.2 + b));
                assert_eq!(children[n], child.map(|t| t.image.id()));
            }
        }
        // A stale child (a change since) is no child.
        let p = cache.pyramids.get_mut(&node).unwrap();
        for t in p.levels[0].tiles.values_mut() {
            t.stale = true;
        }
        assert!(plan(&mut cache, node, camera, 3).is_empty());
    }

    #[test]
    fn a_made_parent_shows_as_a_stale_tile_until_its_own_lands() {
        let (mut cache, node, canvas) = zoomed_out();
        let camera = view(0., 0., 1.);
        plan(&mut cache, node, camera, 1);
        let jobs = plan(&mut cache, node, camera, 2);
        let refused = jobs[0].0;
        for &(id, _) in &jobs {
            cache.gpu_parent_done(node, id, id != refused);
        }
        let p = cache.pyramids.get_mut(&node).unwrap();
        let made: Vec<(Key, u64)> = p.gpu.made.iter().map(|(k, (i, _))| (*k, i.id())).collect();
        assert_eq!(made.len(), jobs.len() - 1);
        for &(key, id) in &made {
            let t = &p.levels[1].tiles[&(key.1, key.2)];
            assert!(t.stale && t.image.id() == id, "its own tile is still made");
            assert!(p.textured.contains_key(&id) && p.gpu.ids.contains(&id));
            // Its own never: no slot means no pixels.
            p.failed.insert(key);
        }
        // Neither the made nor the refused (a while) is asked again.
        let again = plan(&mut cache, node, camera, 3);
        let asked: Vec<u64> = again.iter().map(|j| j.0).collect();
        let p = &cache.pyramids[&node];
        for (key, ..) in &p.gpu.asked {
            assert!(!made.iter().any(|(k, _)| k == key));
            assert_ne!(*key, (ONE, 1, 0));
        }
        assert!(!asked.contains(&refused));
        // Shown at the zoom it was made for, as that zoom's own tiles.
        std::thread::sleep(EXACT_AFTER + Duration::from_millis(5));
        let mut out = Vec::new();
        cache.get_tiles(node, &canvas, camera, W, H, 1., false, 4, &mut out).unwrap();
        for (_, id) in &made {
            let shown: Vec<_> = out.iter().filter(|(r, _)| r.id == *id).collect();
            assert!(!shown.is_empty(), "parent {id} shows");
            assert!(shown.iter().all(|(_, place)| !place.scaled && place.rect[2] > 0.));
        }
        // Its own lands: the parent shows in its place until uploaded, then goes.
        let (key, id) = made[0];
        let p = cache.pyramids.get_mut(&node).unwrap();
        let own = tile();
        p.textured.insert(own.image.id(), 0);
        p.levels[1].tiles.insert((key.1, key.2), own);
        p.gpu_parents_sweep();
        assert!(!p.gpu.made.contains_key(&key));
        assert!(p.gpu.ids.contains(&id), "kept while textured");
    }

    #[test]
    fn a_parent_whose_texture_went_is_forgotten_never_uploaded() {
        let (mut cache, node, _) = zoomed_out();
        let camera = view(0., 0., 1.);
        plan(&mut cache, node, camera, 1);
        let jobs = plan(&mut cache, node, camera, 2);
        for &(id, _) in &jobs {
            cache.gpu_parent_done(node, id, true);
        }
        let bytes = cache.pyramids[&node].bytes;
        // Unshown a while: its slot let go, its tile goes with it.
        let (a, b) = (jobs[0].0, jobs[1].0);
        let p = cache.pyramids.get_mut(&node).unwrap();
        p.textured.remove(&a);
        p.gpu_parents_sweep();
        assert_eq!(p.bytes, bytes - TILE_BYTES);
        assert!(!p.levels[1].tiles.values().any(|t| t.image.id() == a));
        // The atlas lost: told by the renderer, never drawn from pixels.
        assert!(cache.gpu_parent_lost(node, b));
        assert!(!cache.gpu_parent_lost(node, b));
        let p = &cache.pyramids[&node];
        assert!(!p.textured.contains_key(&b));
        assert!(!p.levels[1].tiles.values().any(|t| t.image.id() == b));
        assert_eq!(p.bytes, bytes - 2 * TILE_BYTES);
        // A tile not a parent's is the renderer's to upload.
        let other = p.levels[0].tiles.values().next().unwrap().image.id();
        assert!(!cache.gpu_parent_lost(node, other));
    }

    #[test]
    fn a_change_leaves_parents_stale_never_children_and_makes_them_again() {
        let (mut cache, node, _) = zoomed_out();
        let camera = view(0., 0., 1.);
        plan(&mut cache, node, camera, 1);
        let jobs = plan(&mut cache, node, camera, 2);
        for &(id, _) in &jobs {
            cache.gpu_parent_done(node, id, true);
        }
        // A level at half again: its children are the parents made.
        let p = cache.pyramids.get_mut(&node).unwrap();
        let quarter = view(0., 0., 0.5);
        p.levels.push(Level {
            view: quarter,
            painted: device_bounds(p.bounds, quarter, 1.),
            tiles: HashMap::new(),
            used: 0,
        });
        let far = view(0., 0., 0.5);
        plan(&mut cache, node, far, 3);
        let grand = plan(&mut cache, node, far, 4);
        let made: Vec<u64> = jobs.iter().map(|j| j.0).collect();
        assert!(
            grand.iter().any(|(_, kids)| kids.iter().flatten().any(|k| made.contains(k))),
            "parents of parents"
        );
        // The drawing changed: none of those, but its children made anew.
        cache.pyramids.get_mut(&node).unwrap().gpu_parents_changed();
        let p = cache.pyramids.get_mut(&node).unwrap();
        for t in p.levels[0].tiles.values_mut() {
            t.stale = false;
        }
        assert!(plan(&mut cache, node, far, 5).iter().all(|(_, kids)| {
            !kids.iter().flatten().any(|k| made.contains(k))
        }));
        let anew = plan(&mut cache, node, camera, 6);
        let p = &cache.pyramids[&node];
        assert!(p.gpu.asked.iter().any(|(key, ..)| *key == (ONE, 1, 0)), "{anew:?}");
    }

    #[test]
    fn zooming_out_from_a_held_level_makes_one_at_half_on_its_grid() {
        let (mut cache, node, _) = zoomed_out();
        let p = cache.pyramids.get_mut(&node).unwrap();
        p.levels.pop();
        // The level at rest, on no grid.
        p.levels[0].view = view(-37.5, -12.25, 2.);
        plan(&mut cache, node, view(-37.5, -12.25, 2.), 1);
        assert_eq!(cache.pyramids[&node].levels.len(), 1, "not zooming out");
        let camera = view(-18.75, -6.125, 1.);
        plan(&mut cache, node, camera, 2);
        let p = &cache.pyramids[&node];
        assert_eq!(p.levels.len(), 2);
        assert_eq!(p.levels[1].view, view(-18.75, -6.125, 1.));
        let jobs = plan(&mut cache, node, view(-18.75, -6.125, 0.98), 3);
        assert_eq!(jobs.len(), GPU_PARENTS_PER_FRAME);
        // Zooming out further makes no more for the same level.
        plan(&mut cache, node, view(-18.75, -6.125, 0.95), 4);
        assert_eq!(cache.pyramids[&node].levels.len(), 2);
    }

    #[test]
    fn parents_stop_at_their_most_and_count_to_the_tile_budget() {
        let (mut cache, node, _) = zoomed_out();
        let camera = view(0., 0., 1.);
        plan(&mut cache, node, camera, 1);
        let mut frame = 2;
        loop {
            let jobs = plan(&mut cache, node, camera, frame);
            if jobs.is_empty() {
                break;
            }
            for (id, _) in jobs {
                cache.gpu_parent_done(node, id, true);
            }
            frame += 1;
        }
        assert!(cache.pyramids[&node].gpu.made.len() <= GPU_PARENTS_MOST);
        // (Parents' bytes count to the canvas's tile budget as tiles do.)
        let p = &cache.pyramids[&node];
        let tiles: usize = p.levels.iter().map(|l| l.tiles.len()).sum();
        assert_eq!(p.bytes, tiles * TILE_BYTES);
    }
}
