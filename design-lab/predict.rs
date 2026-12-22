            // Reserve one focal tile during a fast zoom in. The rest
            // of this queue follows visible tiles across all canvases and
            // has no dedicated memory pool. A reversal drops queued work.
            // Zooming out, each coarser tile covers four finer ones and is
            // the only source for the edges the zoom exposes: queue more
            // of them, the switch footprint around the viewport too, and
            // reserve two central ones during a fast zoom out.
            let rapid = camera.scale > previous[5] * 1.035;
            let outward = camera.scale < previous[5];
            let receding = camera.scale * 1.035 < previous[5];
            let (most, focal) = if outward { (24, 2 * usize::from(receding)) } else { (6, usize::from(rapid)) };
            if let Some(next) = forecast.filter(|_| preview && (visible < 6 || focal > 0) && p.bytes < TILE_BUDGET) {
                let existing = level_for(&p.levels, next, true, scale);
                if existing.is_some() || p.levels.len() < MAX_LEVELS {
                    let idx = existing.unwrap_or_else(|| {
                        let next = grid_view(next, scale);
                        p.levels.push(Level {
                            view: next,
                            painted: device_bounds(p.bounds, next, scale),
                            tiles: HashMap::new(),
                            used: 0,
                        });
                        p.levels.len() - 1
                    });
                    let future = &p.levels[idx];
                    let offset = [
                        super::whole((next.x - future.view.x) * scale),
                        super::whole((next.y - future.view.y) * scale),
                    ];
                    // The coarser level takes over once the held one is past
                    // its band, slightly beyond the forecast viewport.
                    let pad = |side: i32| if outward {
                        (side as f32 * (HOLD[1] * 0.5 - 1.).max(0.) * 0.5).ceil() as i32 + 1
                    } else { 0 };
                    let (px, py) = (pad(size[0]), pad(size[1]));
                    let (_, mut ahead, _) = visible_cells(future.painted,
                        [offset[0] + px, offset[1] + py], [size[0] + 2 * px, size[1] + 2 * py]);
                    if rapid {
                        let k = next.scale / camera.scale;
                        let pivot = |a: f32, b: f32| (b - k*a)*scale/(1.-k);
                        let x = pivot(camera.x,next.x) - offset[0] as f32;
                        let y = pivot(camera.y,next.y) - offset[1] as f32;
                        let dist = |(i,j): &(i32,i32)| {
                            let dx = (*i as f32+0.5)*TILE as f32 - x;
                            let dy = (*j as f32+0.5)*TILE as f32 - y;
                            dx*dx+dy*dy
                        };
                        ahead.sort_unstable_by(|a,b|dist(a).total_cmp(&dist(b)));
                    }
                    let mut promoted = 0;
                    for cell in ahead.iter().take(most) {
                        if promoted > 0 && promoted >= focal && visible >= 6 {break;}
                        let key = (future.view.scale.to_bits(), cell.0, cell.1);
                        if future.tiles.contains_key(cell) || p.failed.contains(&key) { continue; }
                        let task = p.tasks.entry(key).or_insert_with(|| Arc::new(Task {
                            key,
                            canvas: canvas.clone(),
                            view: future.view,
                            scale,
                            region: region(*cell),
                            fonts: fonts.clone(),
                            claimed: AtomicBool::new(false),
                            done: AtomicBool::new(false),
                            cancel: Arc::default(),
                            landed: p.landed.clone(),
                        }));
                        if promoted < focal {
                            wanted.insert(visible.min(2 + promoted), task.clone());
                            visible += 1;
                            promoted += 1;
                        } else if visible < 6 {
                            wanted.push(task.clone());
                        } else { break; }
                    }
                }
            }
