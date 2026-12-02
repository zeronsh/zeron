//! Settings → MCP → Computer use: opt-in toggle and cua-driver cursor/runtime
//! preferences stored in the engine's data folder (`zeron_proto::computer_settings`).
//!
//! ```text
//! call  computer.get         { supported, enabled, theme, overlay, motion_style, timing, badges, halo, float, rotate, max_image_dimension, fast_path, browser }
//! call  computer.set({ ... })  the same, as it now is
//! ```

use std::path::Path;

use zeron_proto::computer_settings;
use zgx_script::{ScriptHost, Value};

pub fn install(host: &ScriptHost) {
    host.async_action("computer.get", |_| async {
        let dir = crate::engine::data_dir().ok_or("offline")?;
        Ok(state(&dir))
    });
    host.async_action("computer.set", |args| {
        let in_preview = crate::plugins::preview::current().is_some();
        async move {
            if in_preview {
                return Err("preview".to_string());
            }
            let dir = crate::engine::data_dir().ok_or("offline")?;
            if let Some(enabled) = flag(&args, "enabled") {
                computer_settings::set_computer_preference(&dir, enabled).map_err(|_| "failed")?;
            }
            let style = apply_patch(&dir, &args).map_err(|_| "failed")?;
            let enabled = computer_settings::computer_preference(Some(&dir));
            Ok(state_from(enabled, &style))
        }
    });
}

fn flag(args: &Value, key: &str) -> Option<bool> {
    match args.field(key) {
        Some(Value::Bool(on)) => Some(*on),
        _ => None,
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    match args.field(key) {
        Some(Value::Str(value)) => Some(value.as_ref()),
        _ => None,
    }
}

fn state(dir: &Path) -> Value {
    let enabled = computer_settings::computer_preference(Some(dir));
    let style = computer_settings::cursor_style(Some(dir)).unwrap_or_default();
    state_from(enabled, &style)
}

fn state_from(enabled: bool, style: &computer_settings::CursorStyle) -> Value {
    let max_image_dimension = match style.max_image_dimension {
        Some(px) => px.to_string(),
        None => "auto".into(),
    };
    Value::record([
        ("supported", Value::Bool(cfg!(target_os = "macos"))),
        ("enabled", Value::Bool(enabled)),
        (
            "theme",
            Value::Str(style.theme.as_deref().unwrap_or("default").into()),
        ),
        ("overlay", Value::Bool(style.overlay.unwrap_or(true))),
        (
            "motion_style",
            Value::Str(
                style
                    .motion_style
                    .as_deref()
                    .unwrap_or("signature_arc")
                    .into(),
            ),
        ),
        (
            "timing",
            Value::Str(style.timing.as_deref().unwrap_or("snappy").into()),
        ),
        (
            "badges",
            Value::Str(style.badges.as_deref().unwrap_or("minimal").into()),
        ),
        ("halo", Value::Bool(style.halo.unwrap_or(true))),
        ("float", Value::Bool(style.float.unwrap_or(true))),
        (
            "rotate",
            Value::Str(style.rotate.as_deref().unwrap_or("heading").into()),
        ),
        (
            "max_image_dimension",
            Value::Str(max_image_dimension.into()),
        ),
        (
            "fast_path",
            Value::Str(style.fast_path.as_deref().unwrap_or("off").into()),
        ),
        ("browser", Value::Bool(style.browser.unwrap_or(false))),
    ])
}

fn apply_patch(dir: &Path, args: &Value) -> std::io::Result<computer_settings::CursorStyle> {
    let mut style = computer_settings::cursor_style(Some(dir)).unwrap_or_default();
    if let Some(theme) = text(args, "theme") {
        style.theme = (theme != "default").then(|| theme.to_owned());
    }
    if let Some(overlay) = flag(args, "overlay") {
        style.overlay = (!overlay).then_some(false);
    }
    if let Some(motion_style) = text(args, "motion_style") {
        style.motion_style = (motion_style != "signature_arc").then(|| motion_style.to_owned());
    }
    if let Some(timing) = text(args, "timing") {
        style.timing = (timing != "snappy").then(|| timing.to_owned());
    }
    if let Some(badges) = text(args, "badges") {
        style.badges = (badges != "minimal").then(|| badges.to_owned());
    }
    if let Some(halo) = flag(args, "halo") {
        style.halo = (!halo).then_some(false);
    }
    if let Some(float) = flag(args, "float") {
        style.float = (!float).then_some(false);
    }
    if let Some(rotate) = text(args, "rotate") {
        style.rotate = (rotate != "heading").then(|| rotate.to_owned());
    }
    if let Some(dim) = text(args, "max_image_dimension") {
        style.max_image_dimension = if dim == "auto" {
            None
        } else {
            dim.parse::<u32>().ok()
        };
    }
    if let Some(fast_path) = text(args, "fast_path") {
        style.fast_path = (fast_path != "off").then(|| fast_path.to_owned());
    }
    if let Some(browser) = flag(args, "browser") {
        style.browser = browser.then_some(true);
    }
    let normalized = style.normalized();
    computer_settings::set_cursor_style(dir, normalized.clone())?;
    Ok(normalized.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computer_style_patch_roundtrips_and_clears_back_to_defaults() {
        let dir = std::env::temp_dir().join(format!("zeron-computer-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let initial = state(&dir);
        assert_eq!(flag(&initial, "enabled"), Some(false));
        assert_eq!(text(&initial, "theme"), Some("default"));
        assert_eq!(flag(&initial, "overlay"), Some(true));
        assert_eq!(text(&initial, "timing"), Some("snappy"));
        assert_eq!(text(&initial, "max_image_dimension"), Some("auto"));
        assert_eq!(flag(&initial, "browser"), Some(false));

        computer_settings::set_computer_preference(&dir, true).unwrap();
        apply_patch(
            &dir,
            &Value::record([
                ("theme", Value::Str("sh.zeron.cursor.aurora".into())),
                ("motion_style", Value::Str("spring_settle".into())),
                ("timing", Value::Str("fitts".into())),
                ("badges", Value::Str("off".into())),
                ("halo", Value::Bool(false)),
                ("float", Value::Bool(false)),
                ("rotate", Value::Str("lean".into())),
                ("max_image_dimension", Value::Str("1440".into())),
                ("fast_path", Value::Str("guard".into())),
                ("browser", Value::Bool(true)),
            ]),
        )
        .unwrap();

        let saved = state(&dir);
        assert_eq!(flag(&saved, "enabled"), Some(true));
        assert_eq!(text(&saved, "theme"), Some("sh.zeron.cursor.aurora"));
        assert_eq!(text(&saved, "motion_style"), Some("spring_settle"));
        assert_eq!(text(&saved, "timing"), Some("fitts"));
        assert_eq!(text(&saved, "badges"), Some("off"));
        assert_eq!(flag(&saved, "halo"), Some(false));
        assert_eq!(flag(&saved, "float"), Some(false));
        assert_eq!(text(&saved, "rotate"), Some("lean"));
        assert_eq!(text(&saved, "max_image_dimension"), Some("1440"));
        assert_eq!(text(&saved, "fast_path"), Some("guard"));
        assert_eq!(flag(&saved, "browser"), Some(true));

        apply_patch(
            &dir,
            &Value::record([
                ("theme", Value::Str("default".into())),
                ("overlay", Value::Bool(true)),
                ("motion_style", Value::Str("signature_arc".into())),
                ("timing", Value::Str("snappy".into())),
                ("badges", Value::Str("minimal".into())),
                ("halo", Value::Bool(true)),
                ("float", Value::Bool(true)),
                ("rotate", Value::Str("heading".into())),
                ("max_image_dimension", Value::Str("auto".into())),
                ("fast_path", Value::Str("off".into())),
                ("browser", Value::Bool(false)),
            ]),
        )
        .unwrap();
        assert_eq!(computer_settings::cursor_style(Some(&dir)), None);
        assert!(!dir.join(computer_settings::CURSOR_STYLE_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
