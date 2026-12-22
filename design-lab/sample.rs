// Fast path for large, axis-aligned image fills in Play and in canvas
// clusters. Compute the sample grid once per axis. Work on premultiplied
// pixels, including the clipped, antialiased edges of a rounded picture.
fn sample_image(
    target: &mut sk::Pixmap,
    picture: sk::PixmapRef<'_>,
    rect: zgx::scene::Rect,
    placed: zgx::scene::Rect,
    radius: f32,
    tr: sk::Transform,
    clip: Option<&sk::Mask>,
) -> bool {
    if tr.kx != 0. || tr.ky != 0. || tr.sx <= 0. || tr.sy <= 0. {
        return false;
    }
    let (dw, dh) = (target.width(), target.height());
    let (x, y) = (placed.x * tr.sx + tr.tx, placed.y * tr.sy + tr.ty);
    let (w, h) = (placed.width * tr.sx, placed.height * tr.sy);
    if ![x, y, w, h].into_iter().all(f32::is_finite) || w < 1. || h < 1. {
        return false;
    }
    let l = (rect.x * tr.sx + tr.tx).floor() as usize;
    let t = (rect.y * tr.sy + tr.ty).floor() as usize;
    let r = (((rect.x + rect.width) * tr.sx + tr.tx).ceil() as usize).min(dw as usize);
    let b = (((rect.y + rect.height) * tr.sy + tr.ty).ceil() as usize).min(dh as usize);
    if r.saturating_sub(l) * b.saturating_sub(t) < 16384 {
        return false;
    }
    let inner = x <= 0.
        && y <= 0.
        && (rect.x + radius) * tr.sx + tr.tx <= 0.
        && (rect.y + radius) * tr.sy + tr.ty <= 0.
        && (rect.x + rect.width - radius) * tr.sx + tr.tx >= dw as f32
        && (rect.y + rect.height - radius) * tr.sy + tr.ty >= dh as f32;
    let shape;
    let mask = if inner {
        clip
    } else {
        let Some(edge) = Path::rounded_rect(rect, radius.max(0.))
            .ok()
            .as_ref()
            .and_then(path)
        else {
            return false;
        };
        shape = if let Some(clip) = clip {
            let mut m = clip.clone();
            m.intersect_path(&edge, sk::FillRule::Winding, true, tr);
            m
        } else {
            let Some(mut m) = sk::Mask::new(dw, dh) else {
                return false;
            };
            m.fill_path(&edge, sk::FillRule::Winding, true, tr);
            m
        };
        Some(&shape)
    };
    let axis = |i: usize, origin: f32, span: f32, n: u32| {
        let a = ((i as f32 + 0.5 - origin) * (n as f32 / span) - 0.5).clamp(0., (n - 1) as f32);
        let k = a as usize;
        (k, (k + 1).min(n as usize - 1), a - k as f32)
    };
    let columns: Vec<_> = (l..r).map(|i| axis(i, x, w, picture.width())).collect();
    let sw = picture.width() as usize;
    let src = picture.data().as_chunks::<4>().0;
    let dst = target.data_mut().as_chunks_mut::<4>().0;
    for j in t..b {
        let (a, c, v) = axis(j, y, h, picture.height());
        let top = &src[a * sw..(a + 1) * sw];
        let bottom = &src[c * sw..(c + 1) * sw];
        let start = j * dw as usize + l;
        let row = &mut dst[start..start + columns.len()];
        let coverage = mask.map(|m| &m.data()[start..start + columns.len()]);
        for (i, (out, &(u0, u1, u))) in row.iter_mut().zip(&columns).enumerate() {
            let cov = coverage.map_or(255, |m| m[i]);
            if cov == 0 {
                continue;
            }
            let (aa, ab, ba, bb) = (top[u0], top[u1], bottom[u0], bottom[u1]);
            let sample = |k: usize| {
                let a = aa[k] as f32 * (1. - u) + ab[k] as f32 * u;
                let b = ba[k] as f32 * (1. - u) + bb[k] as f32 * u;
                a * (1. - v) + b * v
            };
            if cov == 255 && (aa[3] & ab[3] & ba[3] & bb[3]) == 255 {
                *out = [
                    (sample(0) + 0.5) as u8,
                    (sample(1) + 0.5) as u8,
                    (sample(2) + 0.5) as u8,
                    255,
                ];
            } else {
                let f = cov as f32 * (1. / 255.);
                let remain = 1. - sample(3) * f * (1. / 255.);
                for k in 0..4 {
                    out[k] = (sample(k) * f + out[k] as f32 * remain + 0.5) as u8;
                }
            }
        }
    }
    true
}
