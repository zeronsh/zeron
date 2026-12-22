/// GPU parent tiles (`canvas::CanvasCache::take_gpu_parent_jobs`): each
/// averaged from its four children's atlas slots, 2 by 2 texels, into a
/// scratch target of a slot's size (a pass can't sample the texture it
/// draws to), then copied into a free slot, its edge texels repeated about
/// it as `atlas_texels` does. Nothing is read back or written from the CPU.
mod gpu_parent {
    use super::*;

    /// Parents made in one submission, at most.
    const BATCH: usize = 16;
    /// A parent's children's slots in its uniform's binding, apart.
    const STRIDE: u64 = 256;
    /// Atlas slots left free for tiles of the frame's own: a parent never
    /// sends one to a texture of its own.
    const RESERVE: usize = 24;

    const SHADER: &str = r#"
struct Children { at: array<vec4<i32>, 4> };
@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var<uniform> children: Children;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // The slot's edge texels repeat the tile's.
    let p = clamp(vec2<i32>(pos.xy) - vec2<i32>(1), vec2<i32>(0), vec2<i32>(255));
    let quarter = p / 128;
    let child = children.at[quarter.y * 2 + quarter.x];
    if child.z == 0 { return vec4<f32>(0.0); }
    let t = child.xy + (p % 128) * 2;
    return 0.25 * (textureLoad(atlas, t, 0) + textureLoad(atlas, t + vec2<i32>(1, 0), 0)
        + textureLoad(atlas, t + vec2<i32>(0, 1), 0) + textureLoad(atlas, t + vec2<i32>(1, 1), 0));
}
"#;

    pub(super) struct Kit {
        pipeline: wgpu::RenderPipeline,
        layout: wgpu::BindGroupLayout,
        params: wgpu::Buffer,
        scratch: wgpu::Texture,
        scratch_view: wgpu::TextureView,
        /// The bind group of the atlas it was made for.
        bound: Option<(wgpu::Texture, wgpu::BindGroup)>,
    }

    /// The renderer's means of making parents: made at the first, or
    /// broken (they are made no more).
    #[derive(Default)]
    pub(super) struct GpuParents {
        kit: Option<Kit>,
        broken: bool,
    }

    impl Kit {
        fn new(device: &wgpu::Device) -> Option<Kit> {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("gpu parents"),
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("gpu parents"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: std::num::NonZeroU64::new(64),
                        },
                        count: None,
                    },
                ],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("gpu parents"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("gpu parents"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(FORMAT.into())],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
            let params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gpu parents"),
                size: STRIDE * BATCH as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let scratch = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("gpu parent"),
                size: wgpu::Extent3d {
                    width: ATLAS_SLOT,
                    height: ATLAS_SLOT,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            if let Some(error) = pollster::block_on(scope.pop()) {
                eprintln!("zgx: GPU parent tiles are off, their pipeline doesn't build: {error}");
                return None;
            }
            let scratch_view = scratch.create_view(&Default::default());
            Some(Kit {
                pipeline,
                layout,
                params,
                scratch,
                scratch_view,
                bound: None,
            })
        }
    }

    impl GpuRenderer {
        /// Whether parents can be made here: not where frames are encoded
        /// past wgpu (Metal directly, macOS; Direct3D 11) or after a failure.
        fn gpu_parents_usable(&self) -> bool {
            if cfg!(target_os = "macos") || self.gpu_parents.broken {
                return false;
            }
            #[cfg(d3d11)]
            if self.d3d11.is_some() {
                return false;
            }
            true
        }

        /// The parents `node`'s canvas asked for this frame, made (shown
        /// from the next) or refused, each told to the cache.
        pub(super) fn run_gpu_parents(&mut self, node: NodeId) {
            let jobs = self.canvases.take_gpu_parent_jobs(node);
            if jobs.is_empty() {
                return;
            }
            if !self.gpu_parents_usable() {
                self.canvases.gpu_parents_unavailable();
                for (id, _) in jobs {
                    self.canvases.gpu_parent_done(node, id, false);
                }
                return;
            }
            for (id, made) in self.make_gpu_parents(&jobs) {
                self.canvases.gpu_parent_done(node, id, made);
            }
        }

        /// `jobs` made into atlas slots, in one submission: whether each
        /// was (not if a child has no slot, or no slot is free but those
        /// kept for tiles).
        pub(super) fn make_gpu_parents(
            &mut self,
            jobs: &[(u64, [Option<u64>; 4])],
        ) -> Vec<(u64, bool)> {
            let mut told: Vec<(u64, bool)> = Vec::with_capacity(jobs.len());
            if self.tile_atlas.is_none() || !self.images.contains_key(&TILE_ATLAS) {
                return jobs.iter().map(|j| (j.0, false)).collect();
            }
            if self.gpu_parents.kit.is_none() {
                self.gpu_parents.kit = Kit::new(&self.device);
                if self.gpu_parents.kit.is_none() {
                    self.gpu_parents.broken = true;
                    self.canvases.gpu_parents_unavailable();
                    return jobs.iter().map(|j| (j.0, false)).collect();
                }
            }
            let frame = self.image_frame;
            let atlas = self.tile_atlas.as_mut().expect("held");
            let corner = |slot: u16| {
                [
                    (slot as u32 % ATLAS_SLOTS * ATLAS_SLOT) as i32,
                    (slot as u32 / ATLAS_SLOTS * ATLAS_SLOT) as i32,
                ]
            };
            let mut made: Vec<(u16, [i32; 16])> = Vec::new();
            for &(id, children) in jobs {
                let mut params = [0i32; 16];
                let mut whole = made.len() < BATCH;
                for (n, child) in children.iter().enumerate() {
                    let Some(child) = child else { continue };
                    match atlas.slots.get(child) {
                        Some(&slot) => {
                            let [x, y] = corner(slot);
                            params[n * 4..n * 4 + 3].copy_from_slice(&[x + 1, y + 1, 1]);
                        }
                        None => whole = false,
                    }
                }
                let free = atlas
                    .free
                    .front()
                    .filter(|&&(at, _)| at == 0 || frame >= at + 3)
                    .map(|&(_, slot)| slot);
                match free {
                    Some(slot) if whole && atlas.free.len() > RESERVE => {
                        atlas.free.pop_front();
                        atlas.slots.insert(id, slot);
                        made.push((slot, params));
                        told.push((id, true));
                    }
                    _ => told.push((id, false)),
                }
            }
            if made.is_empty() {
                return told;
            }
            let texture = atlas.texture.clone();
            let kit = self.gpu_parents.kit.as_mut().expect("made");
            if kit.bound.as_ref().is_none_or(|(t, _)| *t != texture) {
                let view = texture.create_view(&Default::default());
                let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("gpu parents"),
                    layout: &kit.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &kit.params,
                                offset: 0,
                                size: std::num::NonZeroU64::new(64),
                            }),
                        },
                    ],
                });
                kit.bound = Some((texture.clone(), bind));
            }
            let mut bytes = vec![0u8; STRIDE as usize * made.len()];
            for (at, (_, params)) in made.iter().enumerate() {
                for (n, v) in params.iter().enumerate() {
                    let o = at * STRIDE as usize + n * 4;
                    bytes[o..o + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
            self.queue.write_buffer(&kit.params, 0, &bytes);
            let bind = &kit.bound.as_ref().expect("bound").1;
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("gpu parents"),
                });
            for (at, (slot, _)) in made.iter().enumerate() {
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("gpu parent"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &kit.scratch_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    });
                    pass.set_pipeline(&kit.pipeline);
                    pass.set_bind_group(0, bind, &[(at as u64 * STRIDE) as u32]);
                    pass.draw(0..3, 0..1);
                }
                let [x, y] = corner(*slot);
                encoder.copy_texture_to_texture(
                    kit.scratch.as_image_copy(),
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: x as u32,
                            y: y as u32,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: ATLAS_SLOT,
                        height: ATLAS_SLOT,
                        depth_or_array_layers: 1,
                    },
                );
            }
            self.queue.submit([encoder.finish()]);
            told
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn tile(seed: u32) -> Arc<zgx::image::ImageData> {
            let side = canvas::TILE_SIZE.0;
            let mut pixels = Vec::with_capacity((side * side * 4) as usize);
            for y in 0..side {
                for x in 0..side {
                    let a = ((x * 7 + y * 3 + seed * 31) % 256) as u8;
                    let c = |m: u32| ((x * m + y * (m + 5) + seed * 17) % 256) as u8;
                    let (r, g, b) = (c(3), c(11), c(13));
                    // Premultiplied: no channel above alpha.
                    pixels.extend([r.min(a), g.min(a), b.min(a), a]);
                }
            }
            Arc::new(
                zgx::image::ImageData::new_premultiplied(side, side, pixels).expect("a tile"),
            )
        }

        fn slot_texels(gpu: &GpuRenderer, slot: u16) -> Vec<u8> {
            let atlas = &gpu.tile_atlas.as_ref().expect("an atlas").texture;
            let row = (ATLAS_SLOT * 4).next_multiple_of(256);
            let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: (row * ATLAS_SLOT) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: slot as u32 % ATLAS_SLOTS * ATLAS_SLOT,
                        y: slot as u32 / ATLAS_SLOTS * ATLAS_SLOT,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d {
                    width: ATLAS_SLOT,
                    height: ATLAS_SLOT,
                    depth_or_array_layers: 1,
                },
            );
            gpu.queue.submit([encoder.finish()]);
            let slice = buffer.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("mapped");
            let data = slice.get_mapped_range();
            let mut out = Vec::new();
            for y in 0..ATLAS_SLOT as usize {
                let line = &data[y * row as usize..y * row as usize + ATLAS_SLOT as usize * 4];
                // BGRA in the texture: RGBA back.
                for px in line.chunks_exact(4) {
                    out.extend([px[2], px[1], px[0], px[3]]);
                }
            }
            out
        }

        /// A parent's texel is the mean of its 2 by 2 children's, its
        /// slot's edge repeating its own, an absent child transparent;
        /// a child without a slot, or a full atlas, refuses it.
        #[test]
        fn a_parent_is_its_childrens_mean_made_on_the_gpu() {
            let mut gpu = GpuRenderer::new(64, 64).expect("a renderer");
            // The queue's copy: the children are written at once.
            gpu.mapped = None;
            gpu.unified = false;
            let kids = [tile(1), tile(2), tile(3)];
            for kid in &kids {
                assert!(gpu.atlas_tile(kid).is_some());
            }
            let parent = 1u64 << 40;
            let jobs = [(parent, [Some(kids[0].id()), Some(kids[1].id()), Some(kids[2].id()), None])];
            assert_eq!(gpu.make_gpu_parents(&jobs), vec![(parent, true)]);
            let slot = gpu.tile_atlas.as_ref().unwrap().slots[&parent];
            let got = slot_texels(&gpu, slot);
            let side = canvas::TILE_SIZE.0 as usize;
            let slot_side = ATLAS_SLOT as usize;
            let want = |px: usize, py: usize, ch: usize| -> i32 {
                let quarter = (py / 128) * 2 + px / 128;
                let Some(kid) = kids.get(quarter) else { return 0 };
                let (lx, ly) = ((px % 128) * 2, (py % 128) * 2);
                let p = kid.pixels();
                let at = |x: usize, y: usize| p[(y * side + x) * 4 + ch] as i32;
                (at(lx, ly) + at(lx + 1, ly) + at(lx, ly + 1) + at(lx + 1, ly + 1)) as i32
            };
            let mut worst = 0;
            for y in 0..slot_side {
                for x in 0..slot_side {
                    let (px, py) = (x.saturating_sub(1).min(side - 1), y.saturating_sub(1).min(side - 1));
                    for ch in 0..4 {
                        let sum = want(px, py, ch);
                        let g = got[(y * slot_side + x) * 4 + ch] as i32 * 4;
                        worst = worst.max((g - sum).abs());
                    }
                }
            }
            // Within a unit of 8-bit rounding (scaled by the 4 summed).
            assert!(worst <= 4, "worst difference {worst} / 4");
            // A child not in the atlas refuses.
            let other = 1u64 << 41;
            let missing = [(other, [Some(u64::MAX - 7), None, None, None])];
            assert_eq!(gpu.make_gpu_parents(&missing), vec![(other, false)]);
            assert!(!gpu.tile_atlas.as_ref().unwrap().slots.contains_key(&other));
            // Those kept for tiles are never taken.
            let free = gpu.tile_atlas.as_ref().unwrap().free.len();
            let many: Vec<_> = (0..free as u64)
                .map(|n| ((1u64 << 42) + n, [Some(kids[0].id()), None, None, None]))
                .collect();
            let mut taken = 0;
            for chunk in many.chunks(BATCH) {
                taken += gpu.make_gpu_parents(chunk).iter().filter(|r| r.1).count();
            }
            assert_eq!(gpu.tile_atlas.as_ref().unwrap().free.len(), RESERVE);
            assert_eq!(taken, free - RESERVE);
        }
    }
}
