#[test]
fn motion_levels_are_powers_of_two_and_keep_the_center_fixed() {
    let mut levels = std::collections::HashSet::new();
    let mut held = 0.;
    for i in 0..300 {
        let v = view(-367.25, 72.5, 1. + i as f32 * 0.01);
        let work = motion_view(v, held, W, H, 1.);
        let k = work.scale / v.scale;
        assert!((HOLD[0]..=HOLD[1]).contains(&k), "k={k}");
        assert!(is_pow2(work.scale));
        assert!(on_grid(grid_view(work, 1.)));
        let center = |x: View| [(W * 0.5 - x.x) / x.scale, (H * 0.5 - x.y) / x.scale];
        for (a, b) in center(v).into_iter().zip(center(work)) {
            assert!((a - b).abs() < 0.001);
        }
        held = work.scale;
        levels.insert(work.scale.to_bits());
    }
    // 1 to 4 in one direction: one level per octave.
    assert_eq!(levels.len(), 3);
    // A new gesture starts at or just below display density.
    for z in [0.13, 0.5, 0.94, 1., 1.07, 1.2, 3.99, 4., 17.] {
        let k = motion_view(view(0., 0., z), 0., W, H, 1.).scale / z;
        assert!((NATURAL_BELOW..2. * NATURAL_BELOW).contains(&k), "z={z} k={k}");
    }
}

#[test]
fn fractional_reversals_keep_the_held_level() {
    // Pinch jitter and wheel reversals about the 2x boundary, both ways.
    for (start, path) in [
        (1.6, &[2.1, 1.95, 2.25, 1.9, 2.29, 2.0][..]),
        (1.2, &[0.95, 1.05, 0.91, 1.1, 0.905][..]),
    ] {
        let held = motion_view(view(0., 0., start), 0., W, H, 1.).scale;
        for &z in path {
            assert_eq!(motion_view(view(3., 4., z), held, W, H, 1.).scale, held, "z={z}");
        }
    }
    // Well past either neighbour it moves on, by one octave at a time.
    assert_eq!(motion_level(2.6, 2., W), Some(4.));
    assert_eq!(motion_level(0.85, 2., W), Some(1.));
    // A stale or foreign held value is ignored.
    assert_eq!(motion_level(1.5, 1.7, W), Some(2.));
    assert_eq!(motion_level(1.5, 64., W), Some(2.));
    // A very wide display stays within the work grid's tile span.
    let wide = 6000.;
    let lod = motion_level(1.1, 0., wide).unwrap();
    assert!(is_pow2(lod) && lod / 1.1 * wide <= (MAX_SPAN * TILE) as f32);
    assert!(motion_level(f32::NAN, 0., W).is_none());
    assert_eq!(motion_view(view(1., 2., 0.), 0., W, H, 1.).scale, 0.);
}

#[test]
fn settling_waits_longer_only_after_sustained_rapid_zoom() {
    let ms = |d: Duration| d.as_secs_f32() * 1000.;
    // Precise: small steps a few times a second.
    let mut speed = 0.;
    let mut z = 1.;
    for _ in 0..10 {
        speed = zoom_speed(speed, z, z * 1.03, Duration::from_millis(180));
        z *= 1.03;
        assert!(ms(settle_after(speed)) < 40.);
    }
    // One notch after a pause is still precise.
    let notch = zoom_speed(0., 1., 1.15, Duration::from_millis(900));
    assert_eq!(settle_after(notch), EXACT_AFTER);
    // Sustained rapid: 120 Hz pinch at five octaves per second, and a wheel
    // flick at a notch every 25 ms. Both reach the long wait within ~60 ms.
    for (step, every, samples) in [(2f32.powf(5. / 120.), 8u64, 8), (1.2, 25, 3)] {
        let mut speed = 0.;
        let mut waits = Vec::new();
        for _ in 0..samples + 6 {
            speed = zoom_speed(speed, 1., step, Duration::from_millis(every));
            waits.push(ms(settle_after(speed)));
        }
        assert!(waits.windows(2).all(|w| w[1] >= w[0] - 0.01));
        assert!((80. ..=100.).contains(&waits[samples]), "{waits:?}");
        assert_eq!(settle_after(speed), EXACT_AFTER_RAPID);
    }
    assert_eq!(zoom_speed(f32::NAN, 1., 2., Duration::ZERO), 0.);
    assert_eq!(zoom_speed(0., 0., 2., Duration::ZERO), 0.);
}

#[test]
fn motion_levels_share_one_tile_grid_across_octaves() {
    for scale in [1., 1.5, 2.] {
        for n in -3..4 {
            let parent = View { x: 0., y: 0., scale: 2f32.powi(n) };
            let child = View { x: 0., y: 0., scale: parent.scale * 2. };
            assert!(on_grid(parent) && on_grid(child));
            let scene = |v: View, r: [i32; 4]| r.map(|p| p as f32 / (v.scale * scale));
            for (i, j) in [(0, 0), (3, -2), (-5, 7)] {
                let p = scene(parent, region((i, j)));
                let mut union = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                for (a, b) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let c = scene(child, region((2 * i + a, 2 * j + b)));
                    union = [union[0].min(c[0]), union[1].min(c[1]), union[2].max(c[2]), union[3].max(c[3])];
                }
                for (a, b) in p.into_iter().zip(union) {
                    assert!((a - b).abs() <= a.abs() * 1e-6);
                }
            }
        }
    }
    // A motion level never reuses an exact level at the same scale with the
    // camera's origin, and rest prefers a level a whole pixel away.
    let level = |x: f32, y: f32, scale: f32| Level {
        view: View { x, y, scale },
        painted: [0, 0, 512, 512],
        tiles: HashMap::new(),
        used: 0,
    };
    let levels = vec![level(-10.3, 4.2, 2.), level(0., 0., 2.), level(0.25, 0.75, 1.)];
    assert_eq!(level_for(&levels, view(-61.5, 9., 2.), true, 2.), Some(1));
    assert_eq!(level_for(&levels[..1], view(-61.5, 9., 2.), true, 2.), None);
    assert_eq!(level_for(&levels, view(-10.3 + 40., 4.2 - 5., 2.), false, 1.), Some(0));
    assert_eq!(level_for(&levels, view(7., -3., 2.), false, 1.), Some(1));
    assert_eq!(level_for(&levels, view(7.1, -3., 2.), false, 1.), Some(0));
    assert_eq!(level_for(&levels, view(0., 0., 1.5), false, 1.), None);
    // Far out boards keep the camera's origin: any level at the scale serves.
    assert_eq!(level_for(&levels[..1], view(-9e6, 0., 2.), true, 1.), Some(0));
}

#[test]
fn a_reversing_gesture_keeps_one_aligned_level() {
    let canvas = board(64);
    let node = node();
    let mut cache = CanvasCache::default();
    cache
        .get_tiles(node, &canvas, view(0., 0., 1.), W, H, 1., false, 0, &mut Vec::new())
        .unwrap();
    for (frame, z) in [1.3, 1.42, 1.36, 1.55, 1.33, 1.6, 1.25].into_iter().enumerate() {
        let v = view(-40. * z, -25. * z, z);
        cache
            .get_tiles(node, &canvas, v, W, H, 1., false, frame as u64 + 1, &mut Vec::new())
            .unwrap();
        let p = &cache.pyramids[&node];
        assert_eq!(p.motion, 2.);
        let held: Vec<_> = p.levels.iter().filter(|l| l.view.scale == 2.).collect();
        assert_eq!(held.len(), 1);
        assert!(on_grid(held[0].view));
        assert!(p.levels.iter().all(|l| l.view.scale == 1. || on_grid(l.view)));
    }
    assert!(cache.pyramids[&node].settle > EXACT_AFTER);
}

#[test]
fn a_complete_zoom_waits_for_a_coherent_upload_and_keeps_editing_live() {
    let canvas = board(120);
    let node = node();
    let mut cache = CanvasCache::default();
    let first = view(-10., -10., 1.);
    let zoom = view(-123., -87., 1.18);
    cache
        .get_panned(node, &canvas, first, W, H, 1., false)
        .unwrap();
    cache
        .get_panned(node, &canvas, zoom, W, H, 1., false)
        .unwrap();
    let mut out = Vec::new();
    assert!(
        cache
            .get_tiles(node, &canvas, zoom, W, H, 1., false, 0, &mut out)
            .unwrap()
    );
    assert!(out.iter().any(|(_, p)| p.scaled));
    assert!(cache.pyramids[&node].covered);
    let mut staged = false;
    for frame in 1..240 {
        cache.tile_uploaded(frame, Duration::from_millis(1));
        out.clear();
        let more = cache
            .get_tiles(node, &canvas, zoom, W, H, 1., false, frame, &mut out)
            .unwrap();
        if !more {
            break;
        }
        assert!(out.iter().any(|(_, p)| p.scaled));
        assert!(out.iter().all(|(_, p)| p.scaled || p.rect[2] == 0.));
        staged |= out.iter().any(|(_, p)| p.rect[2] == 0.);
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(staged);
    assert!(same(
        &composed(&out, 1.),
        &raster(&canvas, zoom, [0, 0], 1.),
        1.
    ));
    let edited = board(177);
    let done = settled(&mut cache, node, &edited, zoom, 1.);
    assert!(same(
        &composed(&done, 1.),
        &raster(&edited, zoom, [0, 0], 1.),
        1.
    ));
}

#[test]
fn synchronous_capture_during_a_gesture_is_exact() {
    let canvas = board(51);
    let node = node();
    let mut cache = CanvasCache::default();
    cache
        .get_panned(node, &canvas, view(0., 0., 1.), W, H, 1., false)
        .unwrap();
    for z in [1.2, 1.25, 1.31, 0.89, 1.02] {
        let v = view(-20., -35., z);
        cache.get_panned(node, &canvas, v, W, H, 1., false).unwrap();
        cache
            .get_tiles(node, &canvas, v, W, H, 1., false, 0, &mut Vec::new())
            .unwrap();
    }
    let v = view(-154.5, -107., 1.37);
    let mut out = Vec::new();
    assert!(
        !cache
            .get_tiles(node, &canvas, v, W, H, 1., true, 1, &mut out)
            .unwrap()
    );
    assert!(same(
        &composed(&out, 1.),
        &raster(&canvas, v, [0, 0], 1.),
        1.
    ));
}

#[test]
fn partial_tile_remainders_never_double_paint_translucent_pixels() {
    let mut holes = Vec::new();
    let place = Placement {
        rect: [10., 12., 30., 20.],
        uv: [0.; 4],
        scaled: true,
    };
    remainder([0., 0., 100., 80.], place, 2., &mut holes);
    assert_eq!(holes.len(), 4);
    for x in 0..100 {
        for y in 0..80 {
            let (u, v) = (x as f32 + 0.5, y as f32 + 0.5);
            let painted = (20..80).contains(&x) && (24..64).contains(&y);
            let count = holes
                .iter()
                .filter(|r| (r[0]..r[2]).contains(&u) && (r[1]..r[3]).contains(&v))
                .count();
            assert_eq!(count + usize::from(painted), 1);
        }
    }
}

#[test]
fn large_edit_uploads_in_budget_and_the_visible_change_is_atomic() {
    let mut cache = CanvasCache::default();
    let node = node();
    let first = board(30);
    let next = board(210);
    let v = view(-80., -140., 1.);
    cache
        .get_panned(node, &first, view(0., 0., 1.), W, H, 1., false)
        .unwrap();
    cache.get_panned(node, &first, v, W, H, 1., false).unwrap();
    let original = settled(&mut cache, node, &first, v, 1.);
    let mut uploaded: std::collections::HashSet<_> = original.iter().map(|(r, _)| r.id).collect();
    let visible = |items: &[(Raster, Placement)]| {
        items
            .iter()
            .filter(|(_, p)| p.rect[2] > 0.)
            .map(|(r, _)| r.id)
            .collect::<Vec<_>>()
    };
    let old_ids = visible(&original);
    assert!(old_ids.len() >= 4);
    let mut batches = 0;
    for frame in 1..500 {
        cache.tile_uploaded(frame, Duration::from_millis(1));
        assert_eq!(cache.tile_uploads(frame), 1);
        let mut out = Vec::new();
        let pending = cache
            .get_tiles(node, &next, v, W, H, 1., false, frame, &mut out)
            .unwrap();
        let added = out.iter().filter(|(r, _)| uploaded.insert(r.id)).count();
        assert!(added <= 1, "one upload left but the edit submitted {added}");
        batches += added;
        if !pending {
            assert!(batches >= 4);
            assert!(same(&composed(&out, 1.), &raster(&next, v, [0, 0], 1.), 1.));
            return;
        }
        assert_eq!(visible(&out), old_ids);
        std::thread::sleep(Duration::from_millis(3));
    }
    panic!("the edit never appeared");
}

#[test]
fn moving_the_camera_interrupts_an_edit_and_settles_on_the_latest_drawing() {
    let mut cache = CanvasCache::default();
    let node = node();
    let first = board(30);
    let edited = board(100);
    let newest = board(210);
    let v = view(-80., -140., 1.);
    cache
        .get_panned(node, &first, view(0., 0., 1.), W, H, 1., false)
        .unwrap();
    cache.get_panned(node, &first, v, W, H, 1., false).unwrap();
    let _ = settled(&mut cache, node, &first, v, 1.);
    cache.tile_uploaded(1, Duration::from_millis(3));
    for change in [&edited, &newest] {
        assert!(
            cache
                .get_tiles(node, change, v, W, H, 1., false, 1, &mut Vec::new())
                .unwrap()
        );
        assert!(cache.pyramids[&node].assembling);
    }
    let moved = view(-120., -165., 1.);
    cache
        .get_tiles(node, &newest, moved, W, H, 1., false, 2, &mut Vec::new())
        .unwrap();
    assert!(!cache.pyramids[&node].assembling);
    assert!(Arc::ptr_eq(&cache.pyramids[&node].drawing, &newest));
    let out = settled(&mut cache, node, &newest, moved, 1.);
    assert!(same(
        &composed(&out, 1.),
        &raster(&newest, moved, [0, 0], 1.),
        1.
    ));
}

#[test]
fn forecast_preserves_the_zoom_anchor_in_both_directions() {
    let prev = [W, H, 1., -15., -42., 1.];
    let (px, py) = (W * 0.28, H * 0.79);
    for z in [1.1, 0.91] {
        let v = view(px - (px + 15.) * z, py - (py + 42.) * z, z);
        let ahead = predicted_zoom(prev, v, 0., W, H).unwrap();
        let step = (ahead.scale / motion_view(v, 0., W, H, 1.).scale).log2();
        assert!((step - (z - 1.).signum()).abs() < 0.001);
        assert!(((px - ahead.x) / ahead.scale - (px + 15.)).abs() < 0.001);
        assert!(((py - ahead.y) / ahead.scale - (py + 42.)).abs() < 0.001);
    }
    for z in [0., 0.25, 1., 1.001, 3., f32::NAN] {
        assert!(predicted_zoom(prev, view(12., 30., z), 0., W, H).is_none());
    }
    assert!(predicted_zoom(prev, view(0., 0., 1.1), 0., W + 1., H).is_none());
    assert!(predicted_zoom([0.; 6], view(0., 0., 1.1), 0., W, H).is_none());
    // The neighbour of the held level, not of the natural one.
    let v = view(-30., -20., 2.1);
    assert_eq!(predicted_zoom([W, H, 1., -10., -10., 2.], v, 2., W, H).unwrap().scale, 4.);
    assert_eq!(predicted_zoom([W, H, 1., -10., -10., 2.2], v, 4., W, H).unwrap().scale, 2.);
}

#[test]
fn late_zoom_samples_do_not_start_a_speculative_level() {
    let canvas = board(51);
    let node = node();
    for late in [false, true] {
        let mut cache = CanvasCache::default();
        let (w, h) = (128., 100.);
        let start = view(0., 0., 1.);
        let target = view(4., 4., 0.91);
        cache
            .get_tiles(node, &canvas, start, w, h, 1., false, 0, &mut Vec::new())
            .unwrap();
        let p = cache.pyramids.get_mut(&node).unwrap();
        // Pin the prior sample on either side of the deadline, including
        // when the host preempts this test between the two calls.
        p.zoom.1 = if late {
            Instant::now() - p.settle
        } else {
            Instant::now() + Duration::from_secs(30)
        };
        let next = predicted_zoom(p.viewport, target, p.motion, w, h).unwrap();
        cache
            .get_tiles(node, &canvas, target, w, h, 1., false, 1, &mut Vec::new())
            .unwrap();
        let p = &cache.pyramids[&node];
        assert_eq!(p.levels.iter().any(|l| l.view.scale == next.scale), !late);
        assert!(
            p.tasks
                .keys()
                .filter(|k| k.0 == next.scale.to_bits())
                .count()
                <= 6
        );
    }
}

#[test]
fn shrinking_raster_covers_only_its_part_of_the_cell() {
    let mut cache = CanvasCache::default();
    let node = node();
    let canvas = board(80);
    let initial = view(0., 0., 1.);
    cache.begin_tiles(node, &canvas, initial, 1., None);
    let p = cache.pyramids.get_mut(&node).unwrap();
    p.stand_in = Some(StandIn {
        view: initial,
        region: [0, 0, 200, 200],
        id: 42,
    });
    p.textured.insert(42, 0);
    let mut out = Vec::new();
    let cell = [0., 0., 256., 256.];
    let v = view(25., 50., 0.5);
    assert!(p.stand_in_over(v, 1., cell).is_none());
    let gaps = p.fill_gaps(v, 1., cell, &[], 1, &mut out, &mut 0, 0);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].1.rect, [25., 50., 100., 100.]);
    assert_eq!(out[0].0.id, 42);
    assert_eq!(
        gaps.iter()
            .map(|[l, t, r, b]| (r - l) * (b - t))
            .sum::<f32>(),
        256. * 256. - 10000.
    );
    p.textured.clear();
    assert_eq!(
        p.fill_gaps(v, 1., cell, &[], 1, &mut out, &mut 0, 0),
        vec![cell]
    );
}

#[test]
fn uploaded_play_surfaces_keep_their_handles_across_large_flows() {
    let mut scene = Scene::new(1024., 1024.);
    let mut cache = CanvasCache::default();
    let mut c = Canvas::new();
    c.fill(
        Path::rectangle(Rect::new(0., 0., 1024., 1024.)),
        Color(51, 22, 33, 255),
    );
    let c = Arc::new(c);
    let mut nodes = Vec::new();
    for _ in 0..10 {
        let id = scene.append(
            scene.root(),
            NodeKind::Canvas(c.clone()),
            Default::default(),
        );
        let raster = cache.get(id, &c, 1024., 1024., 1.).unwrap();
        cache.uploaded(id);
        cache.uploaded(id);
        nodes.push((id, raster.id));
    }
    assert!(cache.bytes() < 64 * 1024);
    for (id, texture) in nodes {
        let hit = cache.get(id, &c, 1024., 1024., 1.).unwrap();
        assert_eq!(hit.id, texture);
        assert!(hit.pixels.is_none());
    }
    assert_eq!(cache.rasterizations(), 10);
}

#[test]
fn cluster_query_preserves_clip_stack_and_paint_order() {
    let mut items = vec![
        Detail {
            bounds: [300., 300., 500., 500.],
            kind: Feature::Edge
        };
        200
    ];
    items[0].kind = Feature::Control;
    items[199].kind = Feature::Control;
    items[51].bounds = [-4., -1., 2., 5.];
    items[121].bounds = [-10., -5., 1., 1.];
    let tree = DetailTree::build(items);
    assert_eq!(tree.visible([0., 0., 1., 1.]), vec![0, 51, 121, 199]);
    assert_eq!(tree.importance([30., 40., 55., 78.], 1.), 0);
}

#[test]
fn view_cut_prioritizes_pointer_and_type_while_reusing_parents() {
    let mut cache = CanvasCache::default();
    let id = node();
    let camera = view(0., 0., 1.);
    cache.begin_tiles(id, &board(100), camera, 1., None);
    let p = cache.pyramids.get_mut(&id).unwrap();
    p.detail = Some((
        DetailTree::build(vec![
            Detail {
                bounds: [-100., -100., 3000., 2000.],
                kind: Feature::Flat(1.),
            },
            Detail {
                bounds: [2110., 100., 2130., 122.],
                kind: Feature::Label,
            },
            Detail {
                bounds: [1660., 100., 1700., 122.],
                kind: Feature::Continuous,
            },
        ]),
        DetailTree::default(),
    ));
    let cut = p.refinement(
        0,
        &[(0, 0), (4, 0), (5, 0), (6, 0), (8, 0), (15, 0)],
        &cache.text,
        [4000., 900., 1., 0., 0., 0.9],
        camera,
        [4000, 900],
    );
    assert_eq!(cut[0].1, 0);
    assert_eq!(cut[1], (cut[1].0, cut[2].1, cut[2].2));
    assert_eq!(p.levels[cut[1].1].view.scale, 0.25);
    assert_eq!(p.levels[cut[3].1].view.scale, 0.5);
    assert_eq!(cut[4].1, 0);
    assert_eq!(cut[5].1, usize::MAX);
}

#[test]
fn sampled_images_match_reference_with_clip_and_alpha() {
    let mut src = sk::Pixmap::new(94, 73).unwrap();
    for (i, px) in src.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let a = if i % 3 == 1 { 160 } else { 255 };
        *px = [(i % 131) as u8, (i % 113) as u8, (i % 127) as u8, a];
    }
    let mut mask = sk::Mask::new(302, 282).unwrap();
    for (i, c) in mask.data_mut().iter_mut().enumerate() {
        *c = if i % 302 < 81 {
            0
        } else if i % 302 < 95 {
            145
        } else {
            255
        };
    }
    for radius in [0., 27.] {
        for clip in [None, Some(&mask)] {
            let rect = Rect::new(0., 0., 195., 168.);
            let mut actual = sk::Pixmap::new(302, 282).unwrap();
            actual.fill(sk::Color::from_rgba8(31, 60, 93, 218));
            let mut reference = actual.clone();
            let tr = sk::Transform::from_row(1.37, 0., 0., 1.53, 2.125, 3.25);
            assert!(sample_image(
                &mut actual,
                src.as_ref(),
                rect,
                rect,
                radius,
                tr,
                clip
            ));
            let paint = sk::Paint {
                shader: sk::Pattern::new(
                    src.as_ref(),
                    sk::SpreadMode::Pad,
                    sk::FilterQuality::Bilinear,
                    1.,
                    sk::Transform::from_scale(rect.width / 94., rect.height / 73.),
                ),
                ..Default::default()
            };
            let p = path(&Path::rounded_rect(rect, radius).unwrap()).unwrap();
            reference.fill_path(&p, &paint, sk::FillRule::Winding, tr, clip);
            let diff = actual
                .data()
                .iter()
                .zip(reference.data())
                .map(|(&a, &b)| a.abs_diff(b))
                .collect::<Vec<_>>();
            let peak = diff.iter().max().unwrap();
            let mean = diff.iter().map(|&v| v as usize).sum::<usize>() as f32 / diff.len() as f32;
            assert!(
                *peak <= 2 && mean < 0.05,
                "radius={radius} peak={peak} mean={mean}"
            );
        }
    }
}

#[test]
fn partial_child_uses_one_upload_and_parent_covers_only_the_remainder() {
    let mut cache = CanvasCache::default();
    let id = node();
    let v = view(0., 0., 1.);
    cache.begin_tiles(id, &board(50), v, 1., None);
    let p = cache.pyramids.get_mut(&id).unwrap();
    let tile = || Tile {
        image: Arc::new(ImageData::new(256, 256, vec![128; TILE_BYTES]).unwrap()),
        used: 0,
        stale: false,
        before: None,
    };
    let lo = tile();
    let hi = tile();
    let (parent, child) = (lo.image.id(), hi.image.id());
    p.levels[0].tiles.insert((0, 0), lo);
    p.textured.insert(parent, 0);
    p.levels.push(Level {
        view: view(0., 0., 2.),
        painted: [0, 0, 512, 512],
        used: 0,
        tiles: HashMap::from([((0, 0), hi)]),
    });
    for budget in [0, 1] {
        let mut out = Vec::new();
        let mut fresh = 0;
        let gaps = p.fill_gaps(
            v,
            1.,
            [0., 0., 256., 256.],
            &[1, 0],
            42,
            &mut out,
            &mut fresh,
            budget,
        );
        assert!(gaps.is_empty());
        assert_eq!(fresh, budget);
        assert_eq!(out[0].0.id, if budget == 0 { parent } else { child });
        assert_eq!(
            out.iter().map(|(_, p)| p.rect[2] * p.rect[3]).sum::<f32>(),
            256. * 256.
        );
    }
}

#[test]
fn a_fast_zoom_reserves_a_focal_job_even_with_a_full_foreground() {
    let id = node();
    let mut cache = CanvasCache::default();
    let start = view(0., 0., 1.);
    let next = view(-5., -5., 1.1);
    let c = board(64);
    cache.begin_tiles(id, &c, start, 1., None);
    let p = cache.pyramids.get_mut(&id).unwrap();
    p.viewport = [1200., 960., 1., 0., 0., 1.];
    p.zoom.1 = Instant::now() + Duration::from_secs(30);
    let forecast = predicted_zoom(p.viewport, next, p.motion, 1200., 960.).unwrap();
    cache
        .get_tiles(id, &c, next, 1200., 960., 1., false, 0, &mut vec![])
        .unwrap();
    let p = &cache.pyramids[&id];
    let bits = forecast.scale.to_bits();
    assert!(p.tasks.len() > 6);
    assert_eq!(p.tasks.keys().filter(|k| k.0 == bits).count(), 1);
    assert!(p.tasks.contains_key(&(bits, 0, 0)));
}

#[test]
fn worker_tile_matches_straight_pixels_after_upload() {
    let mut c = Canvas::new();
    for i in 0..=255u8 {
        c.fill(
            Path::rectangle(Rect::new(i as f32, 0., 1., 16.)),
            Color(135, 71, 251, i),
        );
    }
    let c = Arc::new(c);
    let v = view(0., 0., 1.);
    let region = [0, 0, 256, 16];
    let text = SharedText::default();
    let tile = rasterize_pixels(&c, v, 1., region, None, &text, true).unwrap();
    let capture = rasterize_region(&c, v, 1., region, None, &text).unwrap();
    assert!(tile.is_premultiplied());
    assert!(!capture.is_premultiplied());
    let mut expected = capture.pixels().to_vec();
    zgx::image::premultiply(&mut expected);
    assert_eq!(tile.pixels(), expected);
}

#[test]
fn all_tiled_canvases_share_one_edit_wait_per_frame() {
    let mut cache = CanvasCache::default();
    let start = Instant::now();
    let due = cache.edit_deadline(0, start);
    assert_eq!(due, start + CHANGE_WAIT);
    assert_eq!(cache.edit_deadline(0, due + CHANGE_WAIT), due);
    assert_eq!(cache.edit_deadline(1, due), due + CHANGE_WAIT);
}
