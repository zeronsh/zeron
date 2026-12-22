// Play replaces entire subtrees at transition boundaries. Views can have
// different node ids but equal, immutable canvas contents. Preserve exact
// GPU textures across those remounts. A cache hit needs no readback or copy.
use super::*;
const LIMIT: usize = 96 << 20;
#[derive(Default)]
pub(super) struct Saved {
    entries: std::collections::VecDeque<Entry>,
    bytes: usize,
}
struct Entry {
    canvas: Arc<zgx::canvas::Canvas>,
    view: [f32; 6],
    fonts: u64,
    placed: canvas::Placement,
    texture: ImageTexture,
    marker: zgx::image::ImageData,
    frame: u64,
}
impl Saved {
    fn find(
        &mut self,
        c: &Arc<zgx::canvas::Canvas>,
        view: [f32; 6],
        fonts: u64,
        frame: u64,
    ) -> Option<&Entry> {
        while self
            .entries
            .front()
            .is_some_and(|e| frame.saturating_sub(e.frame) > 600)
        {
            self.drop_first();
        }
        let at = self.entries.iter().rposition(|e| {
            e.view == view
                && e.fonts == fonts
                && (Arc::ptr_eq(&e.canvas, c)
                    || (c.commands().len() == e.canvas.commands().len()
                        && c.texts().len() == e.canvas.texts().len()
                        && e.canvas == *c))
        })?;
        let mut entry = self.entries.remove(at)?;
        entry.frame = frame;
        self.entries.push_back(entry);
        self.entries.back()
    }
    fn drop_first(&mut self) {
        if let Some(e) = self.entries.pop_front() {
            self.bytes -= e.texture.1;
        }
    }
    fn save(&mut self, entry: Entry) {
        let size = entry.texture.1;
        if size > LIMIT / 3 || size < 32768 {
            return;
        }
        while self.bytes + size > LIMIT || self.entries.len() >= 96 {
            self.drop_first();
        }
        self.bytes += size;
        self.entries.push_back(entry);
    }
}
impl GpuRenderer {
    pub(super) fn play_texture(
        &mut self,
        node: NodeId,
        c: &Arc<zgx::canvas::Canvas>,
        view: zgx::scene::CanvasView,
        width: f32,
        height: f32,
        stats: &mut GpuStats,
    ) -> Result<(u64, canvas::Placement), GpuError> {
        let scale = self.scale;
        let wait = self.waits_for_shaders();
        let fonts = self.context.inner.canvas_fonts.clone();
        let key = [view.x, view.y, view.scale, width, height, scale];
        let version = (!wait
            && c.rasters_text()
            && c.parts().is_empty()
            && !self.canvases.tiled(node)
            && c.commands().len() <= 2048
            && width * height * scale * scale >= 8192.)
            .then(|| canvas::lab_font_version(&fonts));
        if let Some(rev) = version
            && let Some(entry) = self.lab_play.find(c, key, rev, self.image_frame)
        {
            let id = entry.marker.id();
            self.images
                .entry(id)
                .or_insert_with(|| entry.texture.clone());
            self.image_drawn.insert(id, self.image_frame);
            self.image_holders.insert(id, entry.marker.holders());
            return Ok((id, entry.placed));
        }
        let began = std::time::Instant::now();
        let mut placed = None;
        let id = self.canvas_texture(node, stats, |cache| {
            cache.set_fonts(&fonts);
            let (raster, placement) =
                cache.get_panned(node, c, view, width, height, scale, wait)?;
            placed = Some(placement);
            Ok(raster)
        })?;
        let placed = placed.expect("placed");
        if began.elapsed().as_millis() >= 4 && std::env::var_os("DESIGN_LAB_BOARD_TRACE").is_some()
        {
            let mut types = [0; 6];
            for cmd in c.commands() {
                use zgx::canvas::Draw::*;
                types[match cmd {
                    Clip { .. } | Restore => 0,
                    Image { .. } => 1,
                    Fill { path, .. } if path.shape().is_some() => 2,
                    Fill { .. } => 3,
                    Stroke { .. } => 4,
                    Shadow { .. } => 5,
                }] += 1;
            }
            eprintln!(
                "lab-paint {} {:?} {}x{} {} z{} t{} {:?} eligible={} scaled={} saved={} bytes={}",
                began.elapsed().as_millis(),
                node,
                width,
                height,
                scale,
                view.scale,
                c.texts().len(),
                types,
                version.is_some(),
                placed.scaled,
                self.lab_play.entries.len(),
                self.lab_play.bytes
            );
        }
        if let Some(rev) = version
            && !placed.scaled
            && !self.canvases.tiled(node)
            && !self.images_softer.contains_key(&id)
            && let Some(texture) = self.images.get(&id)
            && texture.1 >= 32768
            && let Ok(marker) = zgx::image::ImageData::new(1, 1, vec![0u8; 4])
        {
            self.lab_play.save(Entry {
                canvas: c.clone(),
                view: key,
                fonts: rev,
                placed,
                texture: texture.clone(),
                marker,
                frame: self.image_frame,
            });
        }
        Ok((id, placed))
    }
}
