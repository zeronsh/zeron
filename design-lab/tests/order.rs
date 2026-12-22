// What a board paints over what (order_patch.py): its drawing order, however
// many times words are covered.
mod order {
    use super::*;
    use zgx::canvas::{CanvasText, TextAnchor, TextBaseline};

    const CARDS: usize = 40;
    const DIALOG: Color = Color(255, 254, 252, 255);

    fn words(x: f32, y: f32) -> CanvasText {
        CanvasText {
            text: "Refund retries".into(),
            x,
            y,
            size: 16.,
            color: Color(20, 20, 160, 255),
            font: Default::default(),
            anchor: TextAnchor::Start,
            baseline: TextBaseline::Top,
            known_size: Default::default(),
            width: f32::INFINITY,
        }
    }
    fn cards(i: usize) -> [f32; 2] {
        [(i % 5) as f32 * 134. + 8., (i / 5) as f32 * 54. + 8.]
    }
    /// Cards whose words a chip covers in part, `odd`'s chip another colour,
    /// `more` further ones, then a dialog over the middle with words of its own.
    fn covered(odd: Option<usize>, more: usize, dialog: bool) -> Arc<Canvas> {
        let mut canvas = Canvas::new();
        for i in 0..CARDS + more {
            let [x, y] = cards(i);
            let mut part = Canvas::new();
            part.fill(Path::rounded_rect(Rect::new(x, y, 126., 46.), 4.).unwrap(), Color(210, 220, 250, 255));
            part.text(words(x + 4., y + 4.));
            let chip = if odd == Some(i) { Color(200, 40, 40, 255) } else { Color(40, 160, 90, 255) };
            part.fill(Path::rounded_rect(Rect::new(x + 40., y, 40., 46.), 0.).unwrap(), chip);
            part.text(words(x + 4., y + 24.));
            canvas.extend(&part);
        }
        if dialog {
            let mut part = Canvas::new();
            part.fill(Path::rounded_rect(Rect::new(150., 100., 400., 250.), 0.).unwrap(), DIALOG);
            part.text(words(160., 110.));
            canvas.extend(&part);
        }
        canvas.raster_text();
        Arc::new(canvas)
    }
    fn at(pixels: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * W as usize + x) * 4;
        pixels[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn a_dialog_covers_every_word_under_it() {
        let canvas = covered(None, 0, true);
        // (As a window's own canvases are cut, some would be over it.)
        assert!(canvas.texts().len() > 8 * 8);
        let pixels = raster(&canvas, view(0., 0., 1.), [0, 0], 1.);
        for y in 140..345 {
            for x in 155..545 {
                assert_eq!(at(&pixels, x, y), [255, 254, 252, 255], "at {x}, {y}");
            }
        }
        // Its own words show, and so do the cards' clear of it.
        let inked = |x0: usize, y0: usize| (y0..y0 + 18).any(|y| (x0..x0 + 34).any(|x| at(&pixels, x, y)[2] < 200 && at(&pixels, x, y)[0] < 100 && at(&pixels, x, y)[1] < 100));
        assert!(inked(160, 110), "the dialog's own words");
        assert!(inked(12, 12), "a card's words");
    }

    #[test]
    fn a_chip_covers_the_words_before_it_and_none_after() {
        let pixels = raster(&covered(None, 0, false), view(0., 0., 1.), [0, 0], 1.);
        for i in 0..CARDS {
            let [x, y] = cards(i).map(|v| v as usize);
            // The first line, under the chip's top half.
            for (px, py) in (x + 42..x + 78).flat_map(|px| (y + 2..y + 22).map(move |py| (px, py))) {
                assert_eq!(at(&pixels, px, py), [40, 160, 90, 255], "card {i} at {px}, {py}");
            }
            let second = (x + 42..x + 78).any(|px| (y + 26..y + 42).any(|py| at(&pixels, px, py) != [40, 160, 90, 255]));
            assert!(second, "card {i}'s second line is over its chip");
        }
    }

    /// Twelve Screens side by side, each a page of words under a dialog.
    fn screens() -> Arc<Canvas> {
        let mut canvas = Canvas::new();
        for i in 0..12 {
            let (x, y) = ((i % 4) as f32 * 172. + 6., (i / 4) as f32 * 146. + 6.);
            let mut part = Canvas::new();
            part.fill(Path::rounded_rect(Rect::new(x, y, 160., 136.), 4.).unwrap(), Color(210, 220, 250, 255));
            for line in 0..6 {
                part.text(words(x + 4., y + 4. + line as f32 * 21.));
            }
            part.fill(Path::rounded_rect(Rect::new(x, y, 160., 136.), 4.).unwrap(), Color(12, 20, 59, 133));
            part.fill(Path::rounded_rect(Rect::new(x + 20., y + 30., 130., 80.), 0.).unwrap(), DIALOG);
            part.text(words(x + 30., y + 34.));
            canvas.extend(&part);
        }
        canvas.raster_text();
        Arc::new(canvas)
    }
    /// Each Screen's dialog, below its own words.
    fn dialogs_are_clear(pixels: &[u8]) {
        for i in 0..12usize {
            let (x, y) = (i % 4 * 172 + 6, i / 4 * 146 + 6);
            for (px, py) in (x + 22..x + 148).flat_map(|px| (y + 60..y + 108).map(move |py| (px, py))) {
                assert_eq!(at(pixels, px, py), [255, 254, 252, 255], "Screen {i}'s dialog at {px}, {py}");
            }
            assert!((x + 30..x + 60).any(|px| (y + 34..y + 52).any(|py| at(pixels, px, py)[0] < 100)), "its own words");
        }
    }

    #[test]
    fn a_dialog_on_every_screen_covers_the_words_under_it() {
        dialogs_are_clear(&raster(&screens(), view(0., 0., 1.), [0, 0], 1.));
    }

    #[test]
    fn a_picture_for_a_file_covers_the_same() {
        let mut text = crate::text::CpuTextRaster::default();
        let image = picture(&screens(), view(0., 0., 1.), W, H, 1., None, &mut text).unwrap();
        dialogs_are_clear(image.pixels());
    }

    #[test]
    fn a_change_or_a_new_part_among_words_repaints_where_it_is() {
        let text = SharedText::default();
        let near = |region: Option<Option<[f32; 4]>>, i: usize| {
            let Some(Some(r)) = region else { panic!("told by its parts: {region:?}") };
            let [x, y] = cards(i);
            assert!(r[0] > x - 20. && r[1] > y - 20. && r[2] < x + 160. && r[3] < y + 80., "{r:?} is card {i}'s");
        };
        let old = covered(None, 0, true);
        near(changed_region(&old, &covered(Some(7), 0, true), &text), 7);
        // One card more, under the dialog and before it.
        let more = covered(None, 1, true);
        near(changed_region(&old, &more, &text), CARDS);
        near(changed_region(&more, &old, &text), CARDS);
        assert_eq!(changed_region(&old, &covered(None, 0, true), &text), Some(None));
        // And it shows as if drawn anew, the rest as it was.
        let node = node();
        let mut cache = CanvasCache::default();
        let v = view(-40.5, -30.25, 1.3);
        settled(&mut cache, node, &old, view(0., 0., 1.), 1.);
        settled(&mut cache, node, &old, v, 1.);
        let after = settled(&mut cache, node, &more, v, 1.);
        assert!(same(&composed(&after, 1.), &raster(&more, v, [0, 0], 1.), 1.));
    }
}
