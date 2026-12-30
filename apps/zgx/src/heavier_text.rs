use std::cell::RefCell;
use std::path::Path;

use zgx_desktop::{WindowContext, WindowHandle};
use zgx_gpu::text;
use zgx_script::{ScriptHost, Value};

const KEPT: &str = "screens%2Fsettings%2Fprefs.luau%3A%3Asettings_heavier_text.json";

thread_local! {
    static WINDOWS: RefCell<Vec<WindowHandle>> = const { RefCell::new(Vec::new()) };
}

pub fn start(state: Option<&Path>) {
    apply(state.is_some_and(kept));
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        windows.retain(|window| !window.is_closed());
        windows.push(cx.window.clone());
    });
    host.action("appearance.set_heavier_text", |on| {
        if apply(matches!(on, Value::Bool(true))) {
            WINDOWS.with(|windows| {
                windows.borrow_mut().retain(|window| {
                    window.request_redraw();
                    !window.is_closed()
                })
            });
        }
    });
}

fn kept(state: &Path) -> bool {
    std::fs::read(state.join(KEPT))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

fn smoothing(heavier: bool) -> Option<bool> {
    Some(heavier)
}

fn apply(heavier: bool) -> bool {
    let before = text::font_smoothing_epoch();
    text::set_font_smoothing(smoothing(heavier));
    text::font_smoothing_epoch() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_thin_unless_heavier_text_was_turned_on() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!kept(dir.path()));
        std::fs::write(dir.path().join(KEPT), "true").unwrap();
        assert!(kept(dir.path()));
        std::fs::write(dir.path().join(KEPT), "false").unwrap();
        assert!(!kept(dir.path()));
        std::fs::write(dir.path().join(KEPT), "{").unwrap();
        assert!(!kept(dir.path()));
        assert_eq!(smoothing(false), Some(false));
        assert_eq!(smoothing(true), Some(true));
    }

    #[test]
    fn the_file_read_is_the_one_settings_keeps() {
        let prefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/screens/settings/prefs.luau");
        let source = std::fs::read_to_string(prefs).unwrap();
        assert!(source.contains(r#"ui.persist("settings_heavier_text", false)"#));
    }
}
