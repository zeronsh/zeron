#[cfg(test)]
mod tests {
    use super::*;
    use zgx::canvas::{Canvas, Path};
    use zgx::scene::{CanvasView, Color, Rect, Scene};
    #[test]
    #[ignore = "requires a headless GPU adapter"]
    fn replay_reuses_only_the_same_pixels() {
        let mut r = GpuRenderer::new(160, 160).unwrap();
        r.offscreen_waits = false;
        let scene = Scene::new(160., 160.);
        let node = scene.root();
        let mut stats = GpuStats::default();
        let draw = |r: &mut GpuRenderer, stats: &mut GpuStats, red: u8| {
            let mut c = Canvas::new();
            c.fill(
                Path::rectangle(Rect::new(0., 0., 160., 160.)),
                Color(red, 1, 3, 255),
            );
            c.raster_text();
            let view = CanvasView {
                x: 0.,
                y: 0.,
                scale: 1.,
            };
            let (key, placement) = r
                .play_texture(node, &Arc::new(c), view, 160., 160., stats)
                .unwrap();
            assert!(!placement.scaled);
            let px = r.read_texture(r.images[&key].2.as_ref().unwrap()).unwrap();
            assert_eq!(&px[..4], &[red, 1, 3, 255]);
            key
        };
        draw(&mut r, &mut stats, 251);
        draw(&mut r, &mut stats, 23);
        let before = stats.image_uploads;
        let key = draw(&mut r, &mut stats, 251);
        assert_eq!(stats.image_uploads, before);
        r.images.remove(&key);
        assert_eq!(draw(&mut r, &mut stats, 251), key);
        assert_eq!(stats.image_uploads, before);
        let rev = canvas::lab_font_version(&r.context.inner.canvas_fonts);
        let drawing = r.lab_play.entries.back().unwrap().canvas.clone();
        let view = [0., 0., 1., 160., 160., 1.];
        assert!(r.lab_play.find(&drawing, view, rev + 1, 1).is_none());
        assert!(r.lab_play.find(&drawing, [0.; 6], rev, 1).is_none());
        assert!(r.lab_play.find(&drawing, view, rev, 1).is_some());
        assert!(r.lab_play.find(&drawing, view, rev, 602).is_none());
        assert_eq!(r.lab_play.bytes, 0);
    }
}
