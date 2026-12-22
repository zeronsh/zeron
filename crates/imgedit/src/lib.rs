//! Image work for plugin services, off the service VM's thread.
//!
//! A service calls `zeron.image({ action = …, … })` (the engine's `image` op);
//! the engine runs [`op`] on a blocking thread. Decoded pictures stay here,
//! named by a token that only the plugin that made it can use, so a Luau
//! service never walks pixels: it asks for a small analysis grid, works out a
//! mask on it, and has the full-resolution pass and the PNG done here.
//!
//! Actions (arguments, then the answer):
//! - `ping` -> `{ version, max_pixels }`
//! - `decode {base64}` -> `{ token, w, h, format, source_w, source_h, scale }`:
//!   PNG, JPEG, GIF (first frame) or WebP, EXIF orientation applied. Pictures over
//!   [`MAX_PIXELS`] are reduced to fit and say so with `scale` < 1.
//! - `resize {token, max_side}` -> `{ token, w, h }`, a new picture no larger.
//! - `grid {token, side}` -> `{ w, h, sx, sy, r, g, b, a }`: area means of at
//!   most `side` cells a side; colour weighted by alpha, `a` from 0 to 255.
//! - `apply {token, mask, over?}` -> `{ base64, w, h, bytes }`: the mask (a grid
//!   with background models, see [`Mask`]) applied at full resolution: edges
//!   unmixed and decontaminated, alpha kept, over a colour (`{color}`) or a
//!   picture covered to size (`{token}`) when `over` is given. PNG out.
//! - `release {token}`, `cancel {token}`: forget a picture; stop work on it
//!   (the running call fails with "cancelled").

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Limits, RgbaImage};
use serde_json::{Value as Json, json};

/// The largest picture kept at full size (about 48 MP, 192 MB of RGBA).
pub const MAX_PIXELS: u64 = 48_000_000;
/// Encoded input accepted, in base64 characters.
pub const MAX_INPUT: usize = 96 << 20;
/// Decoded pictures kept at once, in bytes, across plugins.
pub const CACHE_BYTES: usize = 640 << 20;
/// A picture unused this long is dropped.
pub const IDLE: Duration = Duration::from_secs(600);
/// Heavy calls running at once; others wait their turn.
pub const HEAVY: usize = 2;
const MAX_GRID: u32 = 1024;
const VERSION: u32 = 1;

struct Picture {
    img: Arc<RgbaImage>,
    used: Instant,
}

#[derive(Default)]
struct Cache {
    next: u64,
    pictures: HashMap<(String, String), Picture>,
    cancelled: HashSet<(String, String)>,
}

impl Cache {
    fn bytes(&self) -> usize {
        self.pictures.values().map(|p| p.img.as_raw().len()).sum()
    }

    fn sweep(&mut self, room: usize) {
        let now = Instant::now();
        self.pictures.retain(|_, p| now.duration_since(p.used) < IDLE);
        while !self.pictures.is_empty() && self.bytes() + room > CACHE_BYTES {
            let oldest = self.pictures.iter().min_by_key(|(_, p)| p.used).map(|(k, _)| k.clone());
            match oldest {
                Some(k) => self.pictures.remove(&k),
                None => break,
            };
        }
    }
}

fn cache() -> MutexGuard<'static, Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// A turn for heavy work: at most [`HEAVY`] at once.
struct Turn;

impl Turn {
    fn gate() -> &'static (Mutex<usize>, Condvar) {
        static GATE: OnceLock<(Mutex<usize>, Condvar)> = OnceLock::new();
        GATE.get_or_init(|| (Mutex::new(0), Condvar::new()))
    }

    fn take() -> Turn {
        let (lock, cv) = Self::gate();
        let mut busy = lock.lock().unwrap_or_else(|e| e.into_inner());
        while *busy >= HEAVY {
            busy = cv.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        *busy += 1;
        Turn
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let (lock, cv) = Self::gate();
        let mut busy = lock.lock().unwrap_or_else(|e| e.into_inner());
        *busy -= 1;
        cv.notify_one();
    }
}

type Answer = Result<Json, String>;

/// One `zeron.image` call from `plugin`'s service.
pub fn op(plugin: &str, args: &Json) -> Answer {
    let action = args["action"].as_str().unwrap_or_default();
    match action {
        "ping" => Ok(json!({ "version": VERSION, "max_pixels": MAX_PIXELS })),
        "decode" => {
            let text = args["base64"].as_str().ok_or("decode needs the picture as base64")?;
            let _turn = Turn::take();
            decode(plugin, text)
        }
        "resize" => {
            let img = picture(plugin, args)?;
            let side = args["max_side"].as_f64().filter(|s| *s >= 1.0).ok_or("resize needs max_side")? as u32;
            let _turn = Turn::take();
            let (w, h) = fit(img.width(), img.height(), side);
            let out = if (w, h) == img.dimensions() { (*img).clone() } else { image::imageops::resize(&*img, w, h, FilterType::Triangle) };
            let token = keep(plugin, out);
            Ok(json!({ "token": token, "w": w, "h": h }))
        }
        "grid" => {
            let img = picture(plugin, args)?;
            let side = args["side"].as_f64().unwrap_or(512.0).clamp(1.0, MAX_GRID as f64) as u32;
            Ok(grid(&img, side))
        }
        "apply" => {
            let token = token(args)?;
            let img = picture(plugin, args)?;
            let mask = Mask::parse(&args["mask"])?;
            let over = match &args["over"] {
                Json::Null => Over::None,
                o if o["token"].is_string() => Over::Picture(picture(plugin, o)?),
                o => Over::Color(hex(o["color"].as_str().unwrap_or("#ffffff"))),
            };
            let _turn = Turn::take();
            let key = (plugin.to_string(), token.to_string());
            let stop = || cache().cancelled.contains(&key);
            let out = apply(&img, &mask, &over, &stop)?;
            let png = encode(&out)?;
            Ok(json!({ "base64": STANDARD.encode(&png), "w": out.width(), "h": out.height(), "bytes": png.len() }))
        }
        "release" => {
            let key = (plugin.to_string(), token(args)?.to_string());
            let mut c = cache();
            c.pictures.remove(&key);
            c.cancelled.remove(&key);
            Ok(json!({ "released": true }))
        }
        "cancel" => {
            let key = (plugin.to_string(), token(args)?.to_string());
            cache().cancelled.insert(key);
            Ok(json!({ "cancelled": true }))
        }
        "" => Err("zeron.image needs an action".into()),
        other => Err(format!("zeron.image can't {other}")),
    }
}

fn token(args: &Json) -> Result<&str, String> {
    args["token"].as_str().ok_or_else(|| "it needs the picture's token".into())
}

fn picture(plugin: &str, args: &Json) -> Result<Arc<RgbaImage>, String> {
    let key = (plugin.to_string(), token(args)?.to_string());
    let mut c = cache();
    if c.cancelled.contains(&key) {
        return Err("cancelled".into());
    }
    match c.pictures.get_mut(&key) {
        Some(p) => {
            p.used = Instant::now();
            Ok(p.img.clone())
        }
        None => Err("That picture is no longer open: decode it again".into()),
    }
}

fn keep(plugin: &str, img: RgbaImage) -> String {
    let mut c = cache();
    c.sweep(img.as_raw().len());
    c.next += 1;
    let token = format!("p{}", c.next);
    c.pictures.insert((plugin.to_string(), token.clone()), Picture { img: Arc::new(img), used: Instant::now() });
    token
}

fn fit(w: u32, h: u32, side: u32) -> (u32, u32) {
    let k = (side as f64 / w.max(h) as f64).min(1.0);
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

fn decode(plugin: &str, text: &str) -> Answer {
    if text.len() > MAX_INPUT {
        return Err(format!("The picture is too large to edit here ({} MB)", text.len() >> 20));
    }
    let bytes = STANDARD.decode(text.trim().as_bytes()).map_err(|_| "The picture's data is damaged".to_string())?;
    let mut reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| format!("Couldn't read the picture: {e}"))?;
    let format = match reader.format() {
        Some(image::ImageFormat::Png) => "png",
        Some(image::ImageFormat::Jpeg) => "jpeg",
        Some(image::ImageFormat::Gif) => "gif",
        Some(image::ImageFormat::WebP) => "webp",
        _ => return Err("Only PNG, JPEG, GIF and WebP pictures can be edited".into()),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(40_000);
    limits.max_image_height = Some(40_000);
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| format!("Couldn't read the picture: {e}"))?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| format!("Couldn't read the picture: {e}"))?;
    img.apply_orientation(orientation);
    let mut rgba = img.into_rgba8();
    let (sw, sh) = rgba.dimensions();
    let px = sw as u64 * sh as u64;
    if px > MAX_PIXELS {
        let k = (MAX_PIXELS as f64 / px as f64).sqrt();
        let (w, h) = (((sw as f64 * k).floor() as u32).max(1), ((sh as f64 * k).floor() as u32).max(1));
        rgba = image::imageops::resize(&rgba, w, h, FilterType::Triangle);
    }
    let (w, h) = rgba.dimensions();
    let token = keep(plugin, rgba);
    Ok(json!({ "token": token, "w": w, "h": h, "format": format, "source_w": sw, "source_h": sh, "scale": w as f64 / sw as f64 }))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Area means on a grid of at most `side` cells a side.
fn grid(img: &RgbaImage, side: u32) -> Json {
    let (w, h) = img.dimensions();
    let (gw, gh) = fit(w, h, side);
    let n = (gw * gh) as usize;
    let mut sum = vec![[0f64; 4]; n];
    let mut count = vec![0u32; n];
    let raw = img.as_raw();
    let col: Vec<usize> = (0..w).map(|x| ((x as u64 * gw as u64) / w as u64) as usize).collect();
    for y in 0..h {
        let gy = ((y as u64 * gh as u64) / h as u64) as usize;
        let row = &raw[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        for x in 0..w as usize {
            let i = gy * gw as usize + col[x];
            let p = &row[x * 4..x * 4 + 4];
            let a = p[3] as f64;
            let s = &mut sum[i];
            s[0] += p[0] as f64 * a;
            s[1] += p[1] as f64 * a;
            s[2] += p[2] as f64 * a;
            s[3] += a;
            count[i] += 1;
        }
    }
    let (mut r, mut g, mut b, mut a) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let s = sum[i];
        if s[3] > 0.0 {
            r.push(round2(s[0] / s[3]));
            g.push(round2(s[1] / s[3]));
            b.push(round2(s[2] / s[3]));
        } else {
            r.push(0.0);
            g.push(0.0);
            b.push(0.0);
        }
        a.push(round2(s[3] / count[i].max(1) as f64));
    }
    json!({ "w": gw, "h": gh, "sx": w as f64 / gw as f64, "sy": h as f64 / gh as f64, "r": r, "g": g, "b": b, "a": a })
}

fn hex(s: &str) -> [u8; 3] {
    let s = s.trim_start_matches('#');
    let p = |i: usize| s.get(i..i + 2).and_then(|t| u8::from_str_radix(t, 16).ok()).unwrap_or(255);
    if s.len() >= 6 { [p(0), p(2), p(4)] } else { [255, 255, 255] }
}

/// A background colour: its YCbCr centre, RGB and tolerance.
#[derive(Clone, Debug)]
pub struct Model {
    y: f32,
    cb: f32,
    cr: f32,
    rgb: [f32; 3],
    tol: f32,
}

/// imgops.luau's mask: a soft alpha grid with what refines its edges.
#[derive(Debug)]
pub struct Mask {
    w: usize,
    h: usize,
    a: Vec<f32>,
    lock: Option<Vec<f32>>,
    band: Vec<f32>,
    fgd: Option<Vec<f32>>,
    models: Vec<Model>,
    refine: bool,
    decontaminate: bool,
}

fn floats(v: &Json, n: usize, what: &str) -> Result<Vec<f32>, String> {
    let list = v.as_array().ok_or_else(|| format!("the mask needs {what}"))?;
    if list.len() != n {
        return Err(format!("the mask's {what} has {} cells, not {n}", list.len()));
    }
    Ok(list.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect())
}

impl Mask {
    pub fn parse(m: &Json) -> Result<Mask, String> {
        let w = m["w"].as_u64().filter(|v| (1..=MAX_GRID as u64).contains(v)).ok_or("the mask needs w")? as usize;
        let h = m["h"].as_u64().filter(|v| (1..=MAX_GRID as u64).contains(v)).ok_or("the mask needs h")? as usize;
        let n = w * h;
        let a = floats(&m["a"], n, "a")?;
        let lock = if m["lock"].is_array() { Some(floats(&m["lock"], n, "lock")?) } else { None };
        let band = if m["band"].is_array() { floats(&m["band"], n, "band")? } else { vec![0.0; n] };
        let fgd = if m["fgd"].is_array() { Some(floats(&m["fgd"], n, "fgd")?) } else { None };
        let mut models = Vec::new();
        for md in m["models"].as_array().map(Vec::as_slice).unwrap_or_default() {
            let f = |k: &str| md[k].as_f64().unwrap_or(0.0) as f32;
            let rgb = md["rgb"].as_array().map(Vec::as_slice).unwrap_or_default();
            let c = |i: usize| rgb.get(i).and_then(Json::as_f64).unwrap_or(255.0) as f32;
            models.push(Model { y: f("y"), cb: f("cb"), cr: f("cr"), rgb: [c(0), c(1), c(2)], tol: f("tol").max(1e-3) });
        }
        let refine = m["refine"].as_bool().unwrap_or(false) && fgd.is_some() && !models.is_empty();
        let decontaminate = m["decontaminate"].as_bool().unwrap_or(false) && !models.is_empty();
        Ok(Mask { w, h, a, lock, band, fgd, models, refine, decontaminate })
    }
}

enum Over {
    None,
    Color([u8; 3]),
    Picture(Arc<RgbaImage>),
}

#[inline]
fn ycc(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    (y * 0.6, (b - y) * 0.564, (r - y) * 0.713)
}

#[inline]
fn bgdist(models: &[Model], r: f32, g: f32, b: f32) -> (f32, usize) {
    let (y, cb, cr) = ycc(r, g, b);
    let mut best = (f32::INFINITY, 0);
    for (i, m) in models.iter().enumerate() {
        let d = ((y - m.y).powi(2) + (cb - m.cb).powi(2) + (cr - m.cr).powi(2)).sqrt() / m.tol;
        if d < best.0 {
            best = (d, i);
        }
    }
    best
}

#[inline]
fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

const LO: f32 = 0.65;
const HI: f32 = 1.35;

#[inline]
fn smooth(x: f32) -> f32 {
    let t = clamp01((x - LO) / (HI - LO));
    t * t * (3.0 - 2.0 * t)
}

/// Bilinear sampling positions of `n` output cells over `g` grid cells.
fn taps(n: u32, g: usize) -> Vec<(usize, f32)> {
    let k = g as f32 / n as f32;
    (0..n)
        .map(|x| {
            let gx = (x as f32 + 0.5) * k - 0.5;
            let i0 = gx.floor();
            if i0 < 0.0 {
                (0, 0.0)
            } else if i0 as usize >= g.saturating_sub(1) {
                (g.saturating_sub(2), if g > 1 { 1.0 } else { 0.0 })
            } else {
                (i0 as usize, gx - i0)
            }
        })
        .collect()
}

/// The picture covered to `w` x `h` (centred crop), bilinear, one row at a time.
struct Cover<'a> {
    src: &'a RgbaImage,
    k: f32,
    oy: f32,
    cols: Vec<(u32, u32, f32)>,
}

impl<'a> Cover<'a> {
    fn new(src: &'a RgbaImage, w: u32, h: u32) -> Self {
        let (sw, sh) = (src.width() as f32, src.height() as f32);
        let k = (w as f32 / sw).max(h as f32 / sh);
        let (ox, oy) = ((sw * k - w as f32) / 2.0, (sh * k - h as f32) / 2.0);
        let cols = (0..w)
            .map(|x| {
                let s = (x as f32 + 0.5 + ox) / k - 0.5;
                let i0 = s.floor().clamp(0.0, sw - 1.0);
                (i0 as u32, (i0 as u32 + 1).min(src.width() - 1), clamp01(s - i0))
            })
            .collect();
        Cover { src, k, oy, cols }
    }

    fn row(&self, y: u32, out: &mut [u8]) {
        let sh = self.src.height();
        let s = (y as f32 + 0.5 + self.oy) / self.k - 0.5;
        let j0 = s.floor().clamp(0.0, (sh - 1) as f32);
        let fy = clamp01(s - j0);
        let (j0, j1) = (j0 as u32, (j0 as u32 + 1).min(sh - 1));
        for (x, &(i0, i1, fx)) in self.cols.iter().enumerate() {
            let (a, b, c, d) = (self.src.get_pixel(i0, j0).0, self.src.get_pixel(i1, j0).0, self.src.get_pixel(i0, j1).0, self.src.get_pixel(i1, j1).0);
            for ch in 0..3 {
                let top = a[ch] as f32 * (1.0 - fx) + b[ch] as f32 * fx;
                let bot = c[ch] as f32 * (1.0 - fx) + d[ch] as f32 * fx;
                out[x * 4 + ch] = (top * (1.0 - fy) + bot * fy).round() as u8;
            }
            out[x * 4 + 3] = 255;
        }
    }
}

/// imgops.luau's full-resolution pass, row by row over a few threads.
fn apply(img: &RgbaImage, m: &Mask, over: &Over, stop: &(dyn Fn() -> bool + Sync)) -> Result<RgbaImage, String> {
    let (w, h) = img.dimensions();
    let cols = taps(w, m.w);
    let rows = taps(h, m.h);
    let cover = match over {
        Over::Picture(p) => Some(Cover::new(p, w, h)),
        _ => None,
    };
    let mut out = RgbaImage::new(w, h);
    let stride = w as usize * 4;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
    let chunk = (h as usize).div_ceil(threads).max(1);
    let src = img.as_raw();
    let failed = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        for (part, block) in out.chunks_mut(chunk * stride).enumerate() {
            let (cols, rows, cover, failed) = (&cols, &rows, &cover, &failed);
            s.spawn(move || {
                let mut arow = vec![0f32; m.w];
                let mut lrow = vec![0f32; m.w];
                let mut brow = vec![0f32; m.w];
                let mut frow = vec![1f32; m.w];
                let mut bg = vec![0u8; stride];
                if let Over::Color(c) = over {
                    for px in bg.chunks_mut(4) {
                        px.copy_from_slice(&[c[0], c[1], c[2], 255]);
                    }
                }
                for (ry, dst) in block.chunks_mut(stride).enumerate() {
                    let y = part * chunk + ry;
                    if ry % 32 == 0 && (failed.load(std::sync::atomic::Ordering::Relaxed) || stop()) {
                        failed.store(true, std::sync::atomic::Ordering::Relaxed);
                        return;
                    }
                    let (j0, ty) = rows[y];
                    let j1 = (j0 + 1).min(m.h - 1);
                    for gx in 0..m.w {
                        let (i0, i1) = (j0 * m.w + gx, j1 * m.w + gx);
                        arow[gx] = m.a[i0] * (1.0 - ty) + m.a[i1] * ty;
                        if let Some(l) = &m.lock {
                            lrow[gx] = l[i0] * (1.0 - ty) + l[i1] * ty;
                        }
                        if m.refine {
                            brow[gx] = m.band[i0].max(m.band[i1]);
                            if let Some(f) = &m.fgd {
                                frow[gx] = f[i0] * (1.0 - ty) + f[i1] * ty;
                            }
                        }
                    }
                    if let Some(c) = cover {
                        c.row(y as u32, &mut bg);
                    }
                    let row = &src[y * stride..(y + 1) * stride];
                    pixels(m, cols, &arow, &lrow, &brow, &frow, row, if matches!(over, Over::None) { None } else { Some(&bg) }, dst);
                }
            });
        }
    });
    if failed.into_inner() {
        return Err("cancelled".into());
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn pixels(m: &Mask, cols: &[(usize, f32)], arow: &[f32], lrow: &[f32], brow: &[f32], frow: &[f32], row: &[u8], bg: Option<&[u8]>, dst: &mut [u8]) {
    let single = m.w == 1;
    let lerp = |v: &[f32], i0: usize, f: f32| if single { v[0] } else { v[i0] * (1.0 - f) + v[i0 + 1] * f };
    for (x, &(i0, f)) in cols.iter().enumerate() {
        let o = x * 4;
        let ag = lerp(arow, i0, f);
        let lk = if m.lock.is_some() { lerp(lrow, i0, f) } else { 0.0 };
        let inband = m.refine && lk < 0.99 && (brow[i0] > 0.0 || (!single && brow[i0 + 1] > 0.0));
        let (r0, g0, b0, sa) = (row[o] as f32, row[o + 1] as f32, row[o + 2] as f32, row[o + 3] as f32);
        if !inband && ag >= 0.985 {
            match bg {
                None => dst[o..o + 4].copy_from_slice(&row[o..o + 4]),
                Some(bg) => {
                    let al = sa / 255.0;
                    for c in 0..3 {
                        dst[o + c] = (row[o + c] as f32 * al + bg[o + c] as f32 * (1.0 - al)).round() as u8;
                    }
                    dst[o + 3] = 255;
                }
            }
            continue;
        }
        if !inband && ag <= 0.015 {
            match bg {
                None => dst[o..o + 4].fill(0),
                Some(bg) => {
                    dst[o..o + 3].copy_from_slice(&bg[o..o + 3]);
                    dst[o + 3] = 255;
                }
            }
            continue;
        }
        let mut a = ag;
        if inband {
            let (d, _) = bgdist(&m.models, r0, g0, b0);
            let fd = lerp(frow, i0, f);
            let mut ar = clamp01((d - 0.35) / (fd - 0.35).max(0.65));
            if ag <= 0.015 {
                ar = ar.min(smooth(d));
            }
            a = ar * (1.0 - lk) + ag * lk;
        }
        let alpha = a * sa / 255.0;
        let (mut r, mut g, mut b) = (r0, g0, b0);
        if m.decontaminate && alpha > 0.004 && alpha < 0.996 && a < 0.996 {
            let (_, bi) = bgdist(&m.models, r0, g0, b0);
            let bc = m.models[bi].rgb;
            let aa = a.max(0.15);
            r = ((r - (1.0 - aa) * bc[0]) / aa).clamp(0.0, 255.0);
            g = ((g - (1.0 - aa) * bc[1]) / aa).clamp(0.0, 255.0);
            b = ((b - (1.0 - aa) * bc[2]) / aa).clamp(0.0, 255.0);
        }
        match bg {
            Some(bg) => {
                dst[o] = (r * alpha + bg[o] as f32 * (1.0 - alpha)).round() as u8;
                dst[o + 1] = (g * alpha + bg[o + 1] as f32 * (1.0 - alpha)).round() as u8;
                dst[o + 2] = (b * alpha + bg[o + 2] as f32 * (1.0 - alpha)).round() as u8;
                dst[o + 3] = 255;
            }
            None => {
                let a8 = (alpha * 255.0).round();
                if a8 <= 0.0 {
                    dst[o..o + 4].fill(0);
                } else {
                    dst[o] = r.round() as u8;
                    dst[o + 1] = g.round() as u8;
                    dst[o + 2] = b.round() as u8;
                    dst[o + 3] = a8 as u8;
                }
            }
        }
    }
}

fn encode(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, PngFilter::Adaptive)
        .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("Couldn't save the picture: {e}"))?;
    Ok(png)
}

#[cfg(test)]
mod tests;
