/// `c:layer`'s options (lane 10, render-native.md): `opacity`, `blend` (a
/// name, the format's and CSS's spellings too), `blur` and `backdrop_blur` (CSS's,
/// twice the sigma, as `c:shadow`'s), `clip` (a path), `bounds`
/// (`{x, y, w, h}` or `{x, y, w, h}` by position).
fn layer_arg(options: Option<&Table>) -> mlua::Result<zgx::canvas::Layer> {
    let mut layer = zgx::canvas::Layer::default();
    let Some(o) = options else {
        return Ok(layer);
    };
    let finite = |key: &str, v: f32| -> mlua::Result<f32> {
        if v.is_finite() {
            Ok(v)
        } else {
            Err(mlua::Error::runtime(format!(
                "c:layer(): `{key}` must be a finite number"
            )))
        }
    };
    let number = |key: &str, default: f32| -> mlua::Result<f32> {
        finite(key, o.get::<Option<f32>>(key)?.unwrap_or(default))
    };
    layer.opacity = number("opacity", 1.)?.clamp(0., 1.);
    layer.blur = number("blur", 0.)?.max(0.) / 2.;
    layer.backdrop_blur = number("backdrop_blur", 0.)?.max(0.) / 2.;
    if let Some(name) = o.get::<Option<String>>("blend")? {
        layer.blend = zgx::canvas::Blend::from_name(&name).ok_or_else(|| {
            let names: Vec<&str> = zgx::canvas::Blend::ALL.iter().map(|b| b.name()).collect();
            mlua::Error::runtime(format!(
                "c:layer(): unknown blend \"{name}\", not one of {}",
                names.join(", ")
            ))
        })?;
    }
    if let Some(path) = o.get::<Option<mlua::AnyUserData>>("clip")? {
        layer.clip = Some(path_arg(&path)?);
    }
    if let Some(b) = o.get::<Option<Table>>("bounds")? {
        let at = |key: &str, index: i64| -> mlua::Result<f32> {
            let v = match b.get::<Option<f32>>(key)? {
                Some(v) => v,
                None => b.get::<Option<f32>>(index)?.unwrap_or(0.),
            };
            finite(key, v)
        };
        layer.bounds = Some(zgx::scene::Rect::new(
            at("x", 1)?,
            at("y", 2)?,
            at("w", 3)?.max(0.),
            at("h", 4)?.max(0.),
        ));
    }
    Ok(layer)
}

/// `c:features()`: which layer operations every renderer draws now. A flag
/// is false until both the CPU raster and the GPU paths register it, so a
/// script keeps its own emulation for the rest. `version` tells a host with
/// this API (1) from one without it (no `features` at all).
fn layer_features(lua: &Lua) -> mlua::Result<Table> {
    use zgx::canvas::layer_support as support;
    let active = support::active();
    let features = lua.create_table()?;
    features.set("version", 1)?;
    for (name, bit) in [
        ("layer", support::LAYER),
        ("blend", support::BLEND),
        ("blur", support::BLUR),
        ("backdrop", support::BACKDROP),
        ("mask", support::MASK),
    ] {
        features.set(name, active & bit != 0)?;
    }
    Ok(features)
}

