use super::*;

fn png_of(img: &RgbaImage) -> String {
    STANDARD.encode(encode(img).unwrap())
}

fn back(answer: &Json) -> RgbaImage {
    let bytes = STANDARD.decode(answer["base64"].as_str().unwrap()).unwrap();
    image::load_from_memory(&bytes).unwrap().into_rgba8()
}

/// A red disc on a flat green backdrop.
fn disc(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let (dx, dy) = (x as f32 - w as f32 / 2.0, y as f32 - h as f32 / 2.0);
        if (dx * dx + dy * dy).sqrt() < w.min(h) as f32 / 4.0 { image::Rgba([220, 30, 30, 255]) } else { image::Rgba([20, 200, 40, 255]) }
    })
}

fn decoded(plugin: &str, img: &RgbaImage) -> Json {
    op(plugin, &json!({ "action": "decode", "base64": png_of(img) })).unwrap()
}

/// The mask imgops.luau would make for `disc`: inside the disc 1, outside 0.
fn disc_mask(gw: usize, gh: usize) -> Json {
    let mut a = Vec::new();
    for y in 0..gh {
        for x in 0..gw {
            let (dx, dy) = (x as f32 + 0.5 - gw as f32 / 2.0, y as f32 + 0.5 - gh as f32 / 2.0);
            a.push(if (dx * dx + dy * dy).sqrt() < gw.min(gh) as f32 / 4.0 { 1.0 } else { 0.0 });
        }
    }
    let (y, cb, cr) = ycc(20.0, 200.0, 40.0);
    json!({ "w": gw, "h": gh, "a": a, "models": [{ "y": y, "cb": cb, "cr": cr, "rgb": [20, 200, 40], "tol": 20 }],
            "refine": false, "decontaminate": true })
}

#[test]
fn decode_reports_size_and_format() {
    let d = decoded("t1", &disc(64, 48));
    assert_eq!((d["w"].as_u64(), d["h"].as_u64(), d["format"].as_str()), (Some(64), Some(48), Some("png")));
    assert_eq!(d["scale"].as_f64(), Some(1.0));
    let e = op("t1", &json!({ "action": "decode", "base64": STANDARD.encode(b"not a picture") })).unwrap_err();
    assert!(e.contains("PNG, JPEG"), "{e}");
}

#[test]
fn jpeg_orientation_is_applied() {
    // a 40x20 JPEG with EXIF orientation 6 (rotate 90 clockwise) reads as 20x40
    let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(40, 20, image::Rgb([200, 100, 50])));
    let mut jpg = Vec::new();
    img.write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
    let exif: &[u8] = &[
        0xFF, 0xE1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0, 0, b'M', b'M', 0, 0x2A, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6,
        0, 0, 0, 0, 0, 0,
    ];
    let mut with = jpg[..2].to_vec();
    with.extend_from_slice(exif);
    with.extend_from_slice(&jpg[2..]);
    let d = op("t2", &json!({ "action": "decode", "base64": STANDARD.encode(&with) })).unwrap();
    assert_eq!((d["w"].as_u64(), d["h"].as_u64(), d["format"].as_str()), (Some(20), Some(40), Some("jpeg")));
}

#[test]
fn webp_and_gif_decode() {
    for fmt in [image::ImageFormat::WebP, image::ImageFormat::Gif] {
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(disc(32, 32)).write_to(&mut Cursor::new(&mut bytes), fmt).unwrap();
        let d = op("t3", &json!({ "action": "decode", "base64": STANDARD.encode(&bytes) })).unwrap();
        assert_eq!(d["w"].as_u64(), Some(32), "{fmt:?}");
    }
}

#[test]
fn tokens_belong_to_their_plugin() {
    let d = decoded("owner", &disc(16, 16));
    let ask = json!({ "action": "grid", "token": d["token"], "side": 8 });
    assert!(op("owner", &ask).is_ok());
    assert!(op("stranger", &ask).unwrap_err().contains("no longer open"));
}

#[test]
fn grid_means_weigh_colour_by_alpha() {
    // left half opaque blue, right half clear red: the cells over the seam are blue
    let img = RgbaImage::from_fn(4, 2, |x, _| if x < 2 { image::Rgba([0, 0, 255, 255]) } else { image::Rgba([255, 0, 0, 0]) });
    let d = decoded("t4", &img);
    let g = op("t4", &json!({ "action": "grid", "token": d["token"], "side": 2 })).unwrap();
    assert_eq!((g["w"].as_u64(), g["h"].as_u64()), (Some(2), Some(1)));
    assert_eq!(g["b"][0].as_f64(), Some(255.0));
    assert_eq!(g["a"][0].as_f64(), Some(255.0));
    assert_eq!(g["a"][1].as_f64(), Some(0.0));
}

#[test]
fn cutout_keeps_subject_and_clears_backdrop_at_full_size() {
    let src = disc(400, 300);
    let d = decoded("t5", &src);
    let out = op("t5", &json!({ "action": "apply", "token": d["token"], "mask": disc_mask(80, 60) })).unwrap();
    let img = back(&out);
    assert_eq!(img.dimensions(), (400, 300));
    assert_eq!(img.get_pixel(200, 150).0, [220, 30, 30, 255]);
    assert_eq!(img.get_pixel(5, 5).0[3], 0);
}

#[test]
fn source_alpha_is_kept() {
    let mut src = disc(100, 100);
    src.put_pixel(50, 50, image::Rgba([220, 30, 30, 90]));
    let d = decoded("t6", &src);
    let img = back(&op("t6", &json!({ "action": "apply", "token": d["token"], "mask": disc_mask(20, 20) })).unwrap());
    assert_eq!(img.get_pixel(50, 50).0[3], 90);
}

#[test]
fn over_a_colour_and_a_picture_is_opaque() {
    let d = decoded("t7", &disc(120, 90));
    let c = back(&op("t7", &json!({ "action": "apply", "token": d["token"], "mask": disc_mask(40, 30), "over": { "color": "#0000ff" } })).unwrap());
    assert_eq!(c.get_pixel(2, 2).0, [0, 0, 255, 255]);
    assert_eq!(c.get_pixel(60, 45).0, [220, 30, 30, 255]);
    let bg = decoded("t7", &RgbaImage::from_pixel(30, 30, image::Rgba([250, 250, 0, 255])));
    let p = back(&op("t7", &json!({ "action": "apply", "token": d["token"], "mask": disc_mask(40, 30), "over": { "token": bg["token"] } })).unwrap());
    assert_eq!(p.dimensions(), (120, 90));
    assert_eq!(p.get_pixel(2, 2).0, [250, 250, 0, 255]);
}

#[test]
fn edge_band_is_unmixed_and_decontaminated() {
    // a soft edge: 50/50 red and green pixels in the band read as half-opaque red
    let src = RgbaImage::from_fn(40, 10, |x, _| match x {
        0..20 => image::Rgba([20, 200, 40, 255]),
        20 => image::Rgba([120, 115, 35, 255]),
        _ => image::Rgba([220, 30, 30, 255]),
    });
    let d = decoded("t8", &src);
    let (y, cb, cr) = ycc(20.0, 200.0, 40.0);
    let (fy, fcb, fcr) = ycc(220.0, 30.0, 30.0);
    let far = ((fy - y).powi(2) + (fcb - cb).powi(2) + (fcr - cr).powi(2)).sqrt() / 20.0;
    let a: Vec<f32> = (0..40).map(|x| if x < 20 { 0.0 } else if x == 20 { 0.5 } else { 1.0 }).collect();
    let band: Vec<f32> = (0..40).map(|x| if (19..=21).contains(&x) { 1.0 } else { 0.0 }).collect();
    let mask = json!({ "w": 40, "h": 1, "a": a, "band": band, "fgd": vec![far; 40],
        "models": [{ "y": y, "cb": cb, "cr": cr, "rgb": [20, 200, 40], "tol": 20 }], "refine": true, "decontaminate": true });
    let img = back(&op("t8", &json!({ "action": "apply", "token": d["token"], "mask": mask })).unwrap());
    let p = img.get_pixel(20, 5).0;
    assert!((90..=170).contains(&p[3]), "edge alpha {p:?}");
    assert!(p[0] > 180 && p[1] < 90, "edge colour is the subject's, not the backdrop's: {p:?}");
}

#[test]
fn cancel_stops_work_and_release_forgets() {
    let d = decoded("t9", &disc(64, 64));
    op("t9", &json!({ "action": "cancel", "token": d["token"] })).unwrap();
    let e = op("t9", &json!({ "action": "apply", "token": d["token"], "mask": disc_mask(8, 8) })).unwrap_err();
    assert_eq!(e, "cancelled");
    op("t9", &json!({ "action": "release", "token": d["token"] })).unwrap();
    assert!(op("t9", &json!({ "action": "grid", "token": d["token"] })).unwrap_err().contains("no longer open"));
}

#[test]
fn cancel_during_a_pass_stops_it() {
    let img = disc(1600, 1200);
    let mask = Mask::parse(&disc_mask(64, 48)).unwrap();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let stop = || calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 3;
    assert_eq!(apply(&img, &mask, &Over::None, &stop).unwrap_err(), "cancelled");
}

#[test]
fn resize_and_bad_masks() {
    let d = decoded("t10", &disc(300, 200));
    let r = op("t10", &json!({ "action": "resize", "token": d["token"], "max_side": 150 })).unwrap();
    assert_eq!((r["w"].as_u64(), r["h"].as_u64()), (Some(150), Some(100)));
    let e = op("t10", &json!({ "action": "apply", "token": d["token"], "mask": { "w": 4, "h": 4, "a": [1, 1] } })).unwrap_err();
    assert!(e.contains("2 cells"), "{e}");
    assert!(op("t10", &json!({ "action": "fly" })).unwrap_err().contains("can't fly"));
}

#[test]
fn oversized_pictures_are_reduced_and_say_so() {
    // a PNG header promising more than MAX_PIXELS is refused by the decoder's limits or reduced; a
    // real 7000x7000 grey PNG is reduced to fit with scale < 1
    let big = image::GrayImage::from_pixel(7000, 7000, image::Luma([128]));
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, PngFilter::NoFilter)
        .write_image(big.as_raw(), 7000, 7000, image::ExtendedColorType::L8)
        .unwrap();
    let d = op("t11", &json!({ "action": "decode", "base64": STANDARD.encode(&png) })).unwrap();
    assert!(d["scale"].as_f64().unwrap() < 1.0);
    assert!(d["w"].as_u64().unwrap() * d["h"].as_u64().unwrap() <= MAX_PIXELS);
    assert_eq!(d["source_w"].as_u64(), Some(7000));
    op("t11", &json!({ "action": "release", "token": d["token"] })).unwrap();
}
