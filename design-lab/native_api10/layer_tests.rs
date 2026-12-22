
    // Lane 10: layers (render-native.md).
    #[test]
    fn blend_names_round_trip_with_file_and_css_spellings() {
        for blend in Blend::ALL {
            assert_eq!(Blend::from_name(blend.name()), Some(blend));
        }
        assert_eq!(Blend::from_name("light"), Some(Blend::Lighten));
        assert_eq!(Blend::from_name("linearDodge"), Some(Blend::Plus));
        assert_eq!(Blend::from_name("linearBurn"), Some(Blend::Multiply));
        assert_eq!(Blend::from_name("soft-light"), Some(Blend::SoftLight));
        assert_eq!(Blend::from_name("nope"), None);
        assert!(!Blend::Hue.separable() && Blend::Screen.separable());
    }

    #[test]
    fn layers_record_balanced() {
        let red = Color(255, 0, 0, 255);
        let mut canvas = Canvas::new();
        assert!(!canvas.has_layers());
        assert!(!canvas.end_layer() && !canvas.layer_mask());
        canvas.fill(square(0., 0.), red);
        assert!(!canvas.has_layers(), "a plain canvas keeps no order");
        canvas
            .begin_layer(Layer {
                opacity: 0.5,
                ..Default::default()
            })
            .clip(square(0., 0.), FillRule::Winding)
            .fill(square(0., 0.), red);
        assert!(canvas.has_layers());
        assert_eq!(canvas.layer_depth(), 1);
        // The content's clip closes before the mask, the mask's before the end.
        assert!(canvas.layer_mask());
        assert!(!canvas.layer_mask(), "one mask per layer");
        canvas.clip(square(1., 1.), FillRule::Winding).fill(square(0., 0.), red);
        assert!(canvas.end_layer());
        assert_eq!(canvas.layer_depth(), 0);
        let kinds: Vec<&str> = canvas
            .commands()
            .iter()
            .map(|c| match c {
                Draw::Fill { .. } => "fill",
                Draw::Clip { .. } => "clip",
                Draw::Restore => "restore",
                Draw::Layer(_) => "layer",
                Draw::Mask => "mask",
                Draw::EndLayer => "end",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            ["fill", "layer", "clip", "fill", "restore", "mask", "clip", "fill", "restore", "end"]
        );
        // Nested layers left open end innermost first.
        canvas.begin_layer(Layer::default()).begin_layer(Layer::default());
        canvas.fill(square(0., 0.), red);
        assert!(canvas.layer_mask(), "the inner layer's mask");
        canvas.close_layers();
        assert_eq!(canvas.layer_depth(), 0);
        assert!(matches!(canvas.commands().last(), Some(Draw::EndLayer)));
        // As deep as recorders allow, all closed at the end.
        let mut deep = Canvas::new();
        for _ in 0..MAX_LAYER_DEPTH {
            deep.begin_layer(Layer::default()).fill(square(0., 0.), red);
        }
        assert_eq!(deep.layer_depth(), MAX_LAYER_DEPTH);
        deep.close_layers();
        assert_eq!(deep.layer_depth(), 0);
        assert!(!deep.end_layer());
    }

    #[test]
    fn layer_reach_grows_by_blur_and_backdrop_shape() {
        let layer = Layer {
            blur: 2.,
            ..Default::default()
        };
        let reach = layer.reach(Some(Rect::new(0., 0., 10., 10.))).unwrap();
        assert_eq!(reach, Rect::new(-6., -6., 22., 22.));
        let backdrop = Layer {
            backdrop_blur: 4.,
            clip: Some(square(20., 0.)),
            ..Default::default()
        };
        assert_eq!(backdrop.reach(None), Some(Rect::new(20., 0., 10., 10.)));
        assert!(Layer::default().reach(None).is_none());
        assert!(Layer::default().is_plain() && !layer.is_plain());
    }

    #[test]
    fn texts_stay_in_order_around_and_inside_layers() {
        let red = Color(255, 0, 0, 255);
        let mut canvas = Canvas::new();
        canvas
            .text(label("before", 0., 0.))
            .begin_layer(Layer {
                opacity: 0.5,
                ..Default::default()
            })
            .fill(square(0., 0.), red)
            .text(label("inside", 0., 0.))
            // Covers the text inside: still no cut inside the group.
            .fill(square(0., 0.), red);
        canvas.end_layer();
        canvas.text(label("after", 0., 0.));
        let layers = canvas.layers(|_| (20., 10.));
        // (a) the text before goes under the whole group: cut at its start;
        // (b) the group with its own text is one unit; (c) the text after
        // draws over it.
        assert_eq!(layers.len(), 2, "{layers:?}");
        assert_eq!(layers[0].commands, 0..0);
        assert_eq!(layers[0].texts, 0..1);
        assert_eq!(layers[1].commands, 0..4);
        assert_eq!(layers[1].texts, 1..3);
        let group = canvas.layer(&layers[1]);
        assert!(matches!(group.commands().first(), Some(Draw::Layer(_))));
        assert!(matches!(group.commands().last(), Some(Draw::EndLayer)));
        // (d) a group clear of a text before it doesn't cut the run.
        let mut clear = Canvas::new();
        clear.text(label("far", 100., 100.)).begin_layer(Layer::default());
        clear.fill(square(0., 0.), red);
        clear.end_layer();
        clear.text(label("next", 0., 0.));
        assert_eq!(clear.layers(|_| (20., 10.)).len(), 1);
        // A blurred group reaches the text by its blur.
        let mut blurred = Canvas::new();
        blurred.text(label("near", 15., 0.)).begin_layer(Layer {
            blur: 4.,
            ..Default::default()
        });
        blurred.fill(square(0., 0.), red);
        blurred.end_layer();
        assert_eq!(blurred.layers(|_| (5., 5.)).len(), 2);
    }

    #[test]
    fn parts_keep_layers_balanced() {
        let red = Color(255, 0, 0, 255);
        let mut item = Canvas::new();
        item.begin_layer(Layer::default()).fill(square(0., 0.), red);
        item.end_layer();
        let mut open = Canvas::new();
        open.begin_layer(Layer::default()).fill(square(0., 0.), red);
        let mut board = Canvas::new();
        board.extend(&item);
        assert!(board.has_layers());
        assert_eq!(board.parts().len(), 1);
        board.extend(&open);
        assert_eq!(board.parts().len(), 1, "an open layer is no part");
        assert_eq!(board.layer_depth(), 1, "and stays open after it");
        board.close_layers();
        assert_eq!(board.layer_depth(), 0);
        // A restore inside a layer can't close a clip opened outside it.
        let mut crossing = Canvas::new();
        crossing.begin_layer(Layer::default()).restore();
        crossing.end_layer();
        let mut other = Canvas::new();
        other.clip(square(0., 0.), FillRule::Winding).extend(&crossing);
        assert!(other.parts().is_empty());
    }

    #[test]
    fn layer_support_needs_every_path() {
        layer_support::reset();
        assert_eq!(layer_support::active(), 0, "nothing claimed by the API alone");
        layer_support::register_cpu(layer_support::ALL);
        assert_eq!(layer_support::active(), 0);
        layer_support::register_gpu(layer_support::LAYER | layer_support::BLEND);
        assert_eq!(
            layer_support::active(),
            layer_support::LAYER | layer_support::BLEND
        );
        layer_support::reset();
    }
