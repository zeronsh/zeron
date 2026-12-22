// Visible layers are instances in document order. A single transparent
// surface feeds the existing scene compositor, including its clipping,
// effects and transforms. Unsupported canvases fall back as one unit.
use super::*;
use crate::{GpuRenderer, GpuStats};
use zgx::scene::{CanvasView, Color, Rect};

const SIDE: u32 = 2048;
type V = [f32; 4];
type Instances = [V; 11];
type Key = (usize, usize, i32);
struct Atlas {
    texture: wgpu::Texture,
    bind: wgpu::BindGroup,
    shelves: Vec<(u32, u32, u32)>,
    next_y: u32,
    glyphs: HashMap<usize, (Weak<cosmic_text::SwashImage>, V)>,
    art: HashMap<Key, (Weak<Canvas>, V, V)>,
    full: bool,
}
impl Atlas {
    fn new(r: &GpuRenderer) -> Self {
        let texture = r.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Design Lab masks"),
            size: wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bind = r.texture_bind(&texture.create_view(&Default::default()), "design masks");
        Self {
            texture,
            bind,
            shelves: Vec::new(),
            next_y: 0,
            glyphs: HashMap::new(),
            art: HashMap::new(),
            full: false,
        }
    }
    fn add(&mut self, r: &GpuRenderer, w: u32, h: u32, bytes: &[u8]) -> Option<V> {
        if w > SIDE - 2 || h > SIDE - 2 || bytes.len() != w as usize * h as usize * 4 {
            return None;
        }
        let row = (h + 2).next_multiple_of(8);
        let (x, y) = if let Some((x, y, _)) = self
            .shelves
            .iter_mut()
            .find(|(x, _, height)| *height == row && *x + w + 2 <= SIDE)
        {
            *x += w + 2;
            (*x - w - 2, *y)
        } else {
            if self.next_y + row > SIDE {
                self.full = true;
                return None;
            }
            let y = self.next_y;
            self.shelves.push((w + 2, y, row));
            self.next_y += row;
            (0, y)
        };
        // Always clear the gutter, including after a shelf reset.
        let stride = (w + 2) * 4;
        let mut padded = vec![0; stride as usize * (h + 2) as usize];
        for (i, row) in bytes.chunks_exact(w as usize * 4).enumerate() {
            let off = (i + 1) * stride as usize + 4;
            padded[off..off + row.len()].copy_from_slice(row)
        }
        r.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &padded,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: w + 2,
                height: h + 2,
                depth_or_array_layers: 1,
            },
        );
        let uv = [x + 1, y + 1, w, h].map(|x| x as f32 / SIDE as f32);

        Some(uv)
    }
    fn glyph(&mut self, r: &GpuRenderer, g: &Arc<cosmic_text::SwashImage>) -> Option<V> {
        let key = Arc::as_ptr(g) as usize;
        if let Some((old, uv)) = self.glyphs.get(&key)
            && old.strong_count() != 0
        {
            return Some(*uv);
        }
        let (w, h) = (g.placement.width, g.placement.height);
        if w > 768 || h > 768 {
            return None;
        }
        let mut p = Vec::with_capacity(w as usize * h as usize * 4);
        match g.content {
            cosmic_text::SwashContent::Mask => {
                for &a in &g.data {
                    p.extend_from_slice(&[a; 4])
                }
            }
            cosmic_text::SwashContent::SubpixelMask => {
                for c in g.data.chunks_exact(4) {
                    p.extend_from_slice(&[c[0]; 4])
                }
            }
            cosmic_text::SwashContent::Color => {
                p.extend_from_slice(&g.data);
                zgx::image::premultiply(&mut p);
            }
        }
        let uv = self.add(r, w, h, &p)?;
        self.glyphs.insert(key, (Arc::downgrade(g), uv));
        Some(uv)
    }
    // Cache complex paths separately from their surroundings. The mask
    // remains useful while the camera moves between adjacent densities.
    fn art(&mut self, r: &GpuRenderer, c: &Arc<Canvas>, index: usize, z: f32) -> Option<(V, V)> {
        // Very soft shadows need only a few texels per standard deviation.
        let density = match &c.commands()[index] {
            Draw::Shadow { blur, .. } if *blur > 0. => z.min(4. / blur),
            _ => z,
        };
        let level = density.log2().ceil() as i32;
        let key = (Arc::as_ptr(c) as usize, index, level);
        if let Some((old, uv, b)) = self.art.get(&key)
            && old.strong_count() != 0
        {
            return Some((*uv, *b));
        }
        let cmd = &c.commands()[index];
        let [x, y, u, v] = commands_bounds(std::slice::from_ref(cmd))?;
        let k = (level as f32).exp2();
        let w = ((u - x) * k).ceil() + 4.;
        let h = ((v - y) * k).ceil() + 4.;
        if !(4. ..=1024.).contains(&w) || !(4. ..=1024.).contains(&h) || w * h > 524288. {
            return None;
        }
        let tr = sk::Transform::from_row(k, 0., 0., k, 2. - x * k, 2. - y * k);
        let p = paint_commands(
            std::iter::once(cmd),
            true,
            sk::Pixmap::new(w as u32, h as u32)?,
            tr,
            &mut Vec::new(),
        )
        .ok()?;
        let uv = self.add(r, w as u32, h as u32, p.data())?;
        let b = [x - 2. / k, y - 2. / k, w / k, h / k];
        self.art.insert(key, (Arc::downgrade(c), uv, b));
        Some((uv, b))
    }
}
pub(crate) struct Engine {
    pipe: wgpu::RenderPipeline,
    atlas: Atlas,
    text: TextRaster,
    stream: wgpu::Buffer,
    targets: HashMap<NodeId, Target>,
    // Remember only the last paint per active view. Streamed images
    // replace the drawing, but almost always keep its labels and paths.
    recent: HashMap<NodeId, (Arc<Canvas>, u64)>,
    quads: Vec<Instances>,
    runs: Vec<(Option<u64>, u32)>,
}
struct Target {
    marker: ImageData,
    drawing: Weak<Canvas>,
    camera: [f32; 5],
    fonts: u64,
}
fn color(Color(r, g, b, a): Color) -> V {
    let a = a as f32 / 255.;
    [
        r as f32 * a / 255.,
        g as f32 * a / 255.,
        b as f32 * a / 255.,
        a,
    ]
}
fn buffer(r: &GpuRenderer, size: u64) -> wgpu::Buffer {
    r.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("board instances"),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        size,
        mapped_at_creation: false,
    })
}
impl Engine {
    fn new(r: &GpuRenderer) -> Self {
        let d = &r.device;
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("board"),
            bind_group_layouts: &[Some(&r.context.inner.texture_layout)],
            immediate_size: 0,
        });
        let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Design Lab board"),
            source: wgpu::ShaderSource::Wgsl(include_str!("draw.wgsl").into()),
        });
        let attrs = wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4,3=>Float32x4,4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Float32x4,8=>Float32x4,9=>Float32x4,10=>Float32x4];
        let pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("board"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instances>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attrs,
                }],
            },
            primitive: crate::QUAD_STRIP,
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipe,
            atlas: Atlas::new(r),
            text: TextRaster::default(),
            stream: buffer(r, 65536),
            targets: HashMap::new(),
            recent: HashMap::new(),
            quads: Vec::new(),
            runs: Vec::new(),
        }
    }
    fn push(&mut self, q: Instances, image: Option<u64>) {
        self.quads.push(q);
        let end = self.quads.len() as u32;
        if let Some(last) = self.runs.last_mut()
            && last.0 == image
        {
            last.1 = end
        } else {
            self.runs.push((image, end))
        }
    }
}

#[derive(Clone, Copy)]
struct Camera {
    z: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl Camera {
    fn rect(&self, r: Rect) -> V {
        [
            r.x * self.z + self.x,
            r.y * self.z + self.y,
            r.width * self.z,
            r.height * self.z,
        ]
    }
    fn visible(&self, b: V) -> bool {
        b[0] + b[2] > -1. && b[1] + b[3] > -1. && b[0] < self.w + 1. && b[1] < self.h + 1.
    }
    fn instance(&self, clip: &[TextClip]) -> Option<Instances> {
        let mut q = [[0.; 4]; 11];
        q[6] = [2. / self.w, -2. / self.h, 0., 0.];
        let mut count = 0;
        let mut limit = [-2., -2., self.w + 4., self.h + 4.];
        for c in clip {
            let b = self.rect(c.rect);
            let rad = c.radius * self.z;
            if rad <= 0. {
                let x = limit[0].max(b[0]);
                let y = limit[1].max(b[1]);
                limit = [
                    x,
                    y,
                    (limit[0] + limit[2]).min(b[0] + b[2]) - x,
                    (limit[1] + limit[3]).min(b[1] + b[3]) - y,
                ];
            }
        }
        if limit[2] <= 0. || limit[3] <= 0. {
            limit = [-20., -20., 1., 1.]
        }
        q[4] = limit;
        q[5] = limit;
        for c in clip {
            let b = self.rect(c.rect);
            let rad = c.radius * self.z;
            if rad <= 0. {
                continue;
            }
            let inside = |a: V, r: f32, t: V| {
                a[0] + r <= t[0]
                    && a[1] + r <= t[1]
                    && a[0] + a[2] - r >= t[0] + t[2]
                    && a[1] + a[3] - r >= t[1] + t[3]
            };
            if inside(b, rad, limit) {
                continue;
            }
            if inside(limit, 0., b) {
                if count == 0 {
                    q[4] = b;
                    q[5] = [-2., -2., self.w + 4., self.h + 4.];
                    q[6][2] = rad;
                    count = 1;
                    continue;
                }
                if count == 1 && inside(q[4], q[6][2], b) {
                    q[4] = b;
                    q[6][2] = rad;
                    continue;
                }
            }
            if count == 0 {
                count = 1
            }
            if count == 2 {
                q[9] = b;
                q[10][0] = rad;
                count += 1;
                continue;
            }
            if count > 2 {
                return None;
            }
            q[5] = b;
            q[6][3] = rad;
            count += 1;
        }
        if count == 0 {
            q[5] = [-2., -2., self.w + 4., self.h + 4.]
        }
        Some(q)
    }
}
fn picture(rect: Rect, image: &ImageData, fit: zgx::style::ObjectFit) -> Option<V> {
    use zgx::style::ObjectFit;
    let (w, h) = (image.width() as f32, image.height() as f32);
    let (a, b) = (rect.width / w, rect.height / h);
    let s = match fit {
        ObjectFit::Fill => return Some([0., 0., 1., 1.]),
        ObjectFit::None => 1.,
        ObjectFit::Cover => a.max(b),
        ObjectFit::ScaleDown => a.min(b).min(1.),
        _ => a.min(b),
    };
    if s <= 0. {
        return None;
    }
    Some([(1. - a / s) * 0.5, (1. - b / s) * 0.5, a / s, b / s])
}
impl Engine {
    fn geometry(
        &mut self,
        r: &mut GpuRenderer,
        c: &Arc<Canvas>,
        m: Camera,
        index: usize,
        clips: &mut Vec<TextClip>,
        stats: &mut GpuStats,
    ) -> Option<()> {
        let cmd = &c.commands()[index];
        let miter = matches!(cmd,Draw::Stroke{style,..} if style.join==LineJoin::Miter);
        let (path, brush, stroke) = match cmd {
            Draw::Clip { path, .. } => {
                let Some(Shape::Rect { rect, radius }) = path.shape() else {
                    return None;
                };
                clips.push(TextClip { rect, radius });
                return Some(());
            }
            Draw::Restore => {
                clips.pop()?;
                return Some(());
            }
            Draw::Image {
                image,
                rect,
                radius,
                opacity,
                fit,
            } => {
                if *opacity <= 0. || rect.width <= 0. || rect.height <= 0. {
                    return Some(());
                }
                if image.gpu_frame().is_some() {
                    return None;
                }
                let mut q = m.instance(clips)?;
                q[0] = m.rect(*rect);
                q[1] = [*opacity; 4];
                q[2] = [2., radius * m.z, 0., 0.];
                q[3] = picture(*rect, image, *fit)?;
                // Stable decode levels: a slow pinch shouldn't ask the decoder
                // for a different bitmap at every intermediate pixel size.
                let w = image.width() as f32;
                let h = image.height() as f32;
                let s = (q[0][2] / q[3][2] / w)
                    .max(q[0][3] / q[3][3] / h)
                    .log2()
                    .ceil()
                    .min(0.)
                    .exp2();
                let s = if w * h <= 262144. { 1. } else { s };
                if !r.ensure_image(image, Some((w * s, h * s)), stats).ok()? {
                    if trace() {
                        eprintln!(
                            "lab-image pending {} {}x{} {}",
                            image.id(),
                            w,
                            h,
                            image.keeps_file()
                        );
                    }
                    return None;
                }
                self.push(q, Some(image.id()));
                return Some(());
            }
            Draw::Fill { path, brush, .. } => (Some(path), Some(brush), 0.),
            Draw::Stroke { path, brush, style } if style.dash.is_empty() && style.width > 0. => {
                (Some(path), Some(brush), style.width)
            }
            _ => (None, None, 0.),
        };
        let mut q = m.instance(clips)?;
        let simple = match brush {
            Some(Brush::Solid(fill)) => {
                q[1] = color(*fill);
                true
            }
            Some(Brush::Linear { start, end, stops })
                if stops.len() == 2 && stops[0].offset == 0. && stops[1].offset == 1. =>
            {
                q[1] = color(stops[0].color);
                q[7] = color(stops[1].color);
                q[8] = [
                    start.x * m.z + m.x,
                    start.y * m.z + m.y,
                    end.x * m.z + m.x,
                    end.y * m.z + m.y,
                ];
                q[2][3] = 1.;
                true
            }
            _ => false,
        };
        match path.and_then(Path::shape).filter(|_| simple) {
            Some(Shape::Rect { rect, radius })
                if rect.width > 0.
                    && rect.height > 0.
                    && (stroke == 0. || radius > 0. || miter) =>
            {
                q[0] = m.rect(rect);
                q[2][1] = radius * m.z;
                if radius == 0. && miter {
                    q[2][0] = 4.;
                }
                q[2][2] = stroke * m.z;
            }
            Some(Shape::Ellipse { rect }) if rect.width > 0. && rect.height > 0. => {
                q[0] = m.rect(rect);
                q[2][0] = 1.;
                q[2][2] = stroke * m.z;
            }
            _ => {
                let (uv, [x, y, w, h]) = self.atlas.art(r, c, index, m.z)?;
                q[0] = m.rect(Rect::new(x, y, w, h));
                q[1] = [1.; 4];
                q[2] = [3., 0., 0., 0.];
                q[3] = uv;
            }
        }
        self.push(q, None);
        Some(())
    }
    fn label(
        &mut self,
        r: &GpuRenderer,
        c: &Canvas,
        m: Camera,
        index: usize,
        b: (f32, f32, (f32, f32)),
        clip: Option<&TextClip>,
    ) -> Option<()> {
        let t = &c.texts()[index];
        let (x, y, (w, h)) = b;
        let tr = c.text_transform(index);
        let reach = t.size + 1.;
        if t.color.3 == 0
            || t.size <= 0.
            || !m.visible(m.rect(tr.bounds(Rect::new(
                x - reach,
                y - reach,
                w + 2. * reach,
                h + 2. * reach,
            ))))
        {
            return Some(());
        }
        let mut q = m.instance(clip.map_or(&[], std::slice::from_ref))?;
        if tr.a * tr.d == tr.b * tr.c {
            return Some(());
        }
        let scale = m.z * tr.a.hypot(tr.b).max(tr.c.hypot(tr.d));
        if !scale.is_finite() || scale * t.size > 512. {
            return None;
        }
        if scale * t.size < 0.65 {
            return Some(());
        }
        let k = (scale * t.size / 16.).log2().ceil().max(0.).exp2() * 16. / t.size;
        let glyphs = rasterize_scaled(
            self.text.raster(),
            &t.text,
            t.size,
            w,
            h,
            &t.font,
            k,
            t.color,
        );
        let z = m.z / k;
        let fill = color(t.color);
        q[2][0] = 3.;
        q[8] = [tr.a, tr.b, tr.c, tr.d];
        for (dx, dy, g) in glyphs {
            let a = g.placement;
            if a.width == 0 || a.height == 0 {
                continue;
            }
            let (u, v) = tr.point(x + (dx + a.left) as f32 / k, y + (dy - a.top) as f32 / k);
            q[0] = [
                u * m.z + m.x,
                v * m.z + m.y,
                a.width as f32 * z,
                a.height as f32 * z,
            ];
            if tr == zgx::affine::Affine::IDENTITY && !m.visible(q[0]) {
                continue;
            }
            q[1] = if g.content == cosmic_text::SwashContent::Color {
                [fill[3]; 4]
            } else {
                fill
            };
            q[2][3] = 2.;
            q[3] = self.atlas.glyph(r, &g)?;
            self.push(q, None);
        }
        Some(())
    }
}

#[derive(Debug, PartialEq)]
enum ResultKind {
    Empty,
    Ready(u64),
}
impl Engine {
    fn submit(
        &mut self,
        r: &mut GpuRenderer,
        id: NodeId,
        c: &Arc<Canvas>,
        m: Camera,
        stats: &mut GpuStats,
    ) -> Option<ResultKind> {
        let camera = [m.x, m.y, m.w, m.h, m.z];
        let fonts = r.context.inner.canvas_fonts.clone();
        let serial = fonts.0.lock().ok()?.0;
        if let Some(old) = self.targets.get(&id)
            && old.camera == camera
            && old.fonts == serial
            && old.drawing.ptr_eq(&Arc::downgrade(c))
            && r.images.contains_key(&old.marker.id())
        {
            // A texture hit is still an active view. Keep its previous drawing
            // available for the next streamed frame, even if several display
            // frames passed between updates. Otherwise large boards repeatedly
            // fall back to tiles while the same labels are measured again.
            if let Some((_, last_seen)) = self.recent.get_mut(&id) {
                *last_seen = r.image_frame;
            }
            r.image_drawn.insert(old.marker.id(), r.image_frame);
            return Some(ResultKind::Ready(old.marker.id()));
        }
        self.targets
            .retain(|_, v| r.images.contains_key(&v.marker.id()));
        self.text.fonts = fonts.clone();
        self.text.raster();
        let key = Arc::as_ptr(c) as usize;
        self.recent
            .retain(|_, (_, at)| r.image_frame.saturating_sub(*at) < 4);
        let (boxes, plan) = if let (Some((_, b)), Some((_, p))) =
            (self.text.boxes.get(&key), self.text.plans.get(&key))
        {
            (b.clone(), p.clone())
        } else {
            let mut reuse = None;
            if let Some((old, _)) = self.recent.get(&id) {
                let prev = Arc::as_ptr(old) as usize;
                if old.texts() == c.texts() {
                    reuse = self.text.boxes.get(&prev).map(|(_, b)| b.clone());
                }
                // Track the identity of each mask across image-only edits.
                for ((ptr, i, level), (ref_old, uv, b)) in self
                    .atlas
                    .art
                    .extract_if(|(ptr, _, _), _| *ptr == prev)
                    .collect::<Vec<_>>()
                {
                    if old.commands().get(i) == c.commands().get(i) {
                        self.atlas
                            .art
                            .insert((key, i, level), (Arc::downgrade(c), uv, b));
                    } else if ref_old.strong_count() > 1 {
                        self.atlas.art.insert((ptr, i, level), (ref_old, uv, b));
                    }
                }
            }
            let b = if let Some(b) = reuse {
                b
            } else {
                let mut text = r.canvases.text.try_lock().ok()?;
                text.fonts = fonts.clone();
                if c.texts().len() > 384 && !text.boxes.contains_key(&key) {
                    return None;
                }
                text.boxes(c)
            };
            self.text.boxes.retain(|_, (d, _)| d.strong_count() > 0);
            self.text.boxes.insert(key, (Arc::downgrade(c), b.clone()));
            let plan = self.text.plan(c, &b);
            (b, plan)
        };
        self.recent.insert(id, (c.clone(), r.image_frame));
        if self.atlas.full {
            self.atlas.shelves.clear();
            self.atlas.next_y = 0;
            self.atlas.full = false;
            self.atlas.glyphs.clear();
            self.atlas.art.clear();
        }
        self.quads.clear();
        self.runs.clear();
        let area = [
            (-m.x - 2.) / m.z,
            (-m.y - 2.) / m.z,
            (m.w - m.x + 2.) / m.z,
            (m.h - m.y + 2.) / m.z,
        ];
        let outside = |tree: &DetailTree| {
            tree.branches
                .first()
                .is_none_or(|n| !overlaps(n.bounds, area))
        };
        if outside(&plan.geometry) && outside(&plan.labels) {
            return Some(ResultKind::Empty);
        }
        let commands = plan.geometry.visible(area);
        let labels = plan.labels.visible(area);
        // An entire zoomed-out document is cheaper in the overview pyramid.
        if labels.len() > 1600 || commands.len() > 9000 {
            return None;
        }
        let (mut ci, mut ti) = (0, 0);
        let mut clips = Vec::new();
        for layer in &plan.layers {
            while ci < commands.len() && commands[ci] < layer.commands.end {
                if self
                    .geometry(r, c, m, commands[ci], &mut clips, stats)
                    .is_none()
                {
                    if trace() {
                        eprintln!(
                            "lab-fallback geometry {} {} clips={} atlas={} kind={:?}",
                            ci,
                            commands[ci],
                            clips.len(),
                            self.atlas.next_y,
                            std::mem::discriminant(&c.commands()[commands[ci]])
                        );
                    }
                    return None;
                }
                ci += 1;
            }
            while ti < labels.len() && labels[ti] < layer.texts.end {
                let i = labels[ti];
                ti += 1;
                self.label(
                    r,
                    c,
                    m,
                    i,
                    boxes[i],
                    plan.clips.get(i).and_then(Option::as_ref),
                )?;
                if self.quads.len() > 32768 {
                    return None;
                }
            }
        }
        if self.quads.is_empty() {
            return Some(ResultKind::Empty);
        }
        let size = (m.w as u32, m.h as u32);
        let bytes = size.0 as usize * size.1 as usize * 4;
        let old = self.targets.get(&id).map(|t| t.marker.id());
        let held: usize = self
            .targets
            .values()
            .filter_map(|t| r.images.get(&t.marker.id()).map(|e| e.1))
            .sum();
        if bytes + held > 96 * 1024 * 1024 + old.and_then(|i| r.images.get(&i)).map_or(0, |v| v.1) {
            return None;
        }
        let texture = old
            .and_then(|key| r.images.get(&key)?.2.as_ref())
            .filter(|t| t.width() == size.0 && t.height() == size.1)
            .cloned()
            .unwrap_or_else(|| crate::texture(&r.device, size.0, size.1, "board"));
        let view = texture.create_view(&Default::default());
        let data = bytemuck::cast_slice(&self.quads);
        if self.stream.size() < data.len() as u64 {
            self.stream = buffer(r, data.len().next_power_of_two() as u64)
        }
        r.queue.write_buffer(&self.stream, 0, data);
        let mut enc = r.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("board"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipe);
            pass.set_vertex_buffer(0, self.stream.slice(..));
            let mut at = 0;
            for &(source, end) in &self.runs {
                let bind = if let Some(key) = source {
                    &r.images.get(&key)?.0
                } else {
                    &self.atlas.bind
                };
                pass.set_bind_group(0, bind, &[]);
                pass.draw(0..4, at..end);
                at = end;
            }
        }
        r.queue.submit([enc.finish()]);
        let marker = ImageData::new(1, 1, vec![0u8; 4]).ok()?;
        let key = marker.id();
        let bind = r.texture_bind(&view, "board");
        r.retire_node_image(id, key);
        r.images.insert(key, (bind, bytes, Some(texture), (0, 0)));
        r.image_holders.insert(key, marker.holders());
        r.image_drawn.insert(key, r.image_frame);
        self.targets.insert(
            id,
            Target {
                marker,
                drawing: Arc::downgrade(c),
                camera,
                fonts: serial,
            },
        );
        stats.canvas_quads += self.quads.len();
        Some(ResultKind::Ready(key))
    }
}
fn trace() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("DESIGN_LAB_BOARD_TRACE").is_some())
}
impl GpuRenderer {
    pub(crate) fn lab_board_draw(
        &mut self,
        id: NodeId,
        c: &Arc<Canvas>,
        view: CanvasView,
        bounds: Rect,
        stats: &mut GpuStats,
    ) -> Option<Option<u64>> {
        if !c.rasters_text() || self.waits_for_shaders() {
            return None;
        }
        static ENABLE: OnceLock<bool> = OnceLock::new();
        if !*ENABLE.get_or_init(|| std::env::var_os("DESIGN_LAB_DIRECT").is_none_or(|x| x != "0")) {
            return None;
        }
        let w = (bounds.width * self.scale).round();
        let h = (bounds.height * self.scale).round();
        let z = self.scale * view.scale;
        let limit = self.device.limits().max_texture_dimension_2d as f32;
        if !(1. ..=limit).contains(&w)
            || !(1. ..=limit).contains(&h)
            || !(0.075..=64.).contains(&z)
            || w * h > 12000000.
        {
            return None;
        }
        // A Play driver is a whole canvas, without retained parts.
        // Small controls and full-screen bases keep their ordinary cached raster.
        // Reject freeform clips before doing any work for the covered images.
        if c.parts().is_empty() && (!(131072. ..=3145728.).contains(&(w*h))
            || c.commands().len()<4
            || c.commands().iter().any(|cmd|matches!(cmd, Draw::Clip{path,..} if !matches!(path.shape(),Some(Shape::Rect{..}))))){
            return None;
        }
        let m = Camera {
            z,
            x: (view.x * self.scale).round(),
            y: (view.y * self.scale).round(),
            w,
            h,
        };
        let mut engine = self
            .lab_board
            .take()
            .unwrap_or_else(|| Box::new(Engine::new(self)));
        let result = engine.submit(self, id, c, m, stats);
        if trace() {
            eprintln!(
                "lab-board {:?} {:.3} {} {} {} {:?}",
                id,
                z,
                c.texts().len(),
                engine.quads.len(),
                engine.runs.len(),
                result
            );
        }
        self.lab_board = Some(engine);
        match result? {
            ResultKind::Empty => Some(None),
            ResultKind::Ready(key) => Some(Some(key)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a headless GPU adapter"]
    fn idle_board_keeps_text_when_a_streamed_image_changes() {
        let mut gpu = GpuRenderer::new(64, 64).unwrap();
        gpu.offscreen_waits = false;
        let id = Scene::new(64., 64.).root();
        let view = CanvasView {
            x: 0.,
            y: 0.,
            scale: 1.,
        };
        let bounds = Rect::new(0., 0., 64., 64.);
        let mut stats = GpuStats::default();
        let frame = |red, label: &str| {
            let mut layer = Canvas::new();
            layer.image(
                Arc::new(ImageData::new(1, 1, vec![red, 0, 0, 255]).unwrap()),
                Rect::new(0., 0., 16., 16.),
                zgx::style::ObjectFit::Fill,
                0.,
                1.,
            );
            // Cross the cold-layout limit, with just one label on screen.
            for i in 0..385 {
                layer.text(CanvasText {
                    text: label.into(),
                    x: 2.,
                    y: 36. + i as f32 * 32.,
                    size: 16.,
                    color: Color(255, 255, 255, 255),
                    font: Default::default(),
                    anchor: TextAnchor::Start,
                    baseline: TextBaseline::Top,
                    width: f32::INFINITY,
                    known_size: KnownSize::NONE,
                });
            }
            let mut c = Canvas::new();
            c.extend(&layer);
            c.raster_text();
            Arc::new(c)
        };
        let first = frame(20, "Market");
        gpu.canvases.text.lock().unwrap().boxes(&first);
        let key = gpu
            .lab_board_draw(id, &first, view, bounds, &mut stats)
            .unwrap()
            .unwrap();
        let pixels = gpu
            .read_texture(gpu.images[&key].2.as_ref().unwrap())
            .unwrap();
        for _ in 0..12 {
            gpu.image_frame += 1;
            assert_eq!(
                gpu.lab_board_draw(id, &first, view, bounds, &mut stats),
                Some(Some(key))
            );
        }
        drop(first);
        gpu.image_frame += 1;
        let next = frame(220, "Market");
        let key2 = gpu
            .lab_board_draw(id, &next, view, bounds, &mut stats)
            .expect("image-only update must stay on the direct path")
            .unwrap();
        let updated = gpu
            .read_texture(gpu.images[&key2].2.as_ref().unwrap())
            .unwrap();
        assert_ne!(&pixels[..4], &updated[..4]);
        assert!(pixels[32 * 64 * 4..].iter().any(|&v| v != 0));
        assert_eq!(&pixels[32 * 64 * 4..], &updated[32 * 64 * 4..]);
        // A real text edit still needs fresh measurements.
        assert!(
            gpu.lab_board_draw(id, &frame(220, "Changed"), view, bounds, &mut stats)
                .is_none()
        );
    }

    #[test]
    fn bounds_and_centred_images() {
        use zgx::style::ObjectFit::*;
        let i = ImageData::new(2, 1, vec![255u8; 8]).unwrap();
        let b = Rect::new(0., 0., 10., 10.);
        assert_eq!(picture(b, &i, Cover), Some([0.25, 0., 0.5, 1.]));
        assert_eq!(picture(b, &i, Contain), Some([0., -0.5, 1., 2.]));
        let m = Camera {
            z: 1.,
            w: 64.,
            h: 64.,
            x: 0.,
            y: 0.,
        };
        let q = m
            .instance(&[
                TextClip {
                    rect: b,
                    radius: 0.,
                },
                TextClip {
                    rect: Rect::new(2., 4., 10., 10.),
                    radius: 0.,
                },
            ])
            .unwrap();
        assert_eq!(q[4], [2., 4., 8., 6.]);
        let clips = [0., 1., 2., 3.].map(|x| TextClip {
            rect: Rect::new(x, 0., 10., 10.),
            radius: if x == 0. { 0. } else { 1. },
        });
        assert_eq!(m.instance(&clips[..3]).unwrap()[10][0], 1.);
        assert!(m.instance(&clips).is_none());
    }
    #[test]
    #[ignore = "requires a headless GPU adapter"]
    fn board_pixels_and_camera() {
        let mut gpu = GpuRenderer::new(64, 64).unwrap();
        gpu.offscreen_waits = false;
        let id = Scene::new(64., 64.).root();
        let mut layer = Canvas::new();
        layer.fill(
            Path::rectangle(Rect::new(0., 0., 64., 64.)),
            Color(13, 25, 45, 255),
        );
        layer.clip(
            Path::rectangle(Rect::new(10., 8., 20., 28.)),
            FillRule::Winding,
        );
        layer.fill(
            Path::ellipse(Rect::new(0., 0., 40., 40.)).unwrap(),
            Color(250, 20, 4, 255),
        );
        layer.restore();
        layer.image(
            Arc::new(ImageData::new(2, 2, [34u8, 252, 56, 255].repeat(4)).unwrap()),
            Rect::new(38., 38., 20., 20.),
            zgx::style::ObjectFit::Fill,
            4.,
            1.,
        );
        layer.text(CanvasText {
            text: "Hi".into(),
            x: 1.,
            y: 40.,
            size: 16.,
            color: Color(255, 255, 255, 255),
            font: Default::default(),
            anchor: TextAnchor::Start,
            baseline: TextBaseline::Top,
            width: f32::INFINITY,
            known_size: KnownSize::NONE,
        });
        let mut c = Canvas::new();
        c.extend(&layer);
        c.raster_text();
        let c = Arc::new(c);
        let mut stats = GpuStats::default();
        let mut previous = None;
        for x in [0., 0., 10.] {
            let view = CanvasView {
                x,
                y: 0.,
                scale: 1.,
            };
            let key = gpu
                .lab_board_draw(id, &c, view, Rect::new(0., 0., 64., 64.), &mut stats)
                .unwrap()
                .unwrap();
            if let Some(k) = previous {
                assert_eq!(k == key, x == 0.)
            }
            previous = Some(key);
            let pixels = gpu
                .read_texture(gpu.images[&key].2.as_ref().unwrap())
                .unwrap();
            let px = |u: usize, v: usize| {
                let i = (v * 64 + u + x as usize) * 4;
                &pixels[i..i + 4]
            };
            assert_eq!(px(20, 20), [250, 20, 4, 255]);
            assert_eq!(px(8, 20), [13, 25, 45, 255]);
            assert_eq!(px(45, 45), [34, 252, 56, 255]);
            let ink = (40..64)
                .flat_map(|v| (0..28).map(move |u| (u, v)))
                .filter(|&(u, v)| px(u, v)[0] > 128)
                .count();
            assert!(ink > 15 && ink < 320, "unexpected text coverage {ink}");
        }
    }
}
#[cfg(test)]
mod driver_test {
    use super::*;
    #[test]
    fn hover_scale_pixels_and_clipped_text() {
        let mut gpu = GpuRenderer::new(512, 512).unwrap();
        gpu.offscreen_waits = false;
        let id = Scene::new(512., 512.).root();
        let mut c = Canvas::new();
        c.fill(
            Path::rectangle(Rect::new(0., 0., 512., 512.)),
            Color(200, 200, 200, 255),
        );
        c.clip(
            Path::rounded_rect(Rect::new(25., 30., 250., 250.), 12.).unwrap(),
            FillRule::Winding,
        );
        c.fill(
            Path::rectangle(Rect::new(0., 0., 512., 512.)),
            Color(40, 40, 40, 255),
        );
        for i in 0..24 {
            c.text(CanvasText {
                text: "Some readable text".into(),
                x: 30.,
                y: 36. + i as f32 * 14.,
                size: 13.,
                color: Color(255, 255, 255, 255),
                font: Default::default(),
                anchor: TextAnchor::Start,
                baseline: TextBaseline::Top,
                width: f32::INFINITY,
                known_size: KnownSize::NONE,
            });
        }
        c.restore();
        c.raster_text();
        let c = Arc::new(c);
        let mut stats = GpuStats::default();
        for scale in [1., 1.003, 1.05, 1.0] {
            let key = gpu
                .lab_board_draw(
                    id,
                    &c,
                    CanvasView {
                        x: 0.,
                        y: 0.,
                        scale,
                    },
                    Rect::new(0., 0., 512., 512.),
                    &mut stats,
                )
                .unwrap()
                .unwrap();
            let p = gpu
                .read_texture(gpu.images[&key].2.as_ref().unwrap())
                .unwrap();
            assert_eq!(p[(350 * 512 + 80) * 4], 200);
            assert_eq!(p[(70 * 512 + 240) * 4], 40);
            assert!(p.chunks_exact(4).filter(|x| x[0] > 220).count() > 200);
        }
    }
}
