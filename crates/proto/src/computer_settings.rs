//! Opt-in local preferences for macOS Computer Use (cua-driver) and its
//! agent cursor appearance, stored in the engine's data directory.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Opt-in marker file: absent means Computer Use is off by default.
pub const COMPUTER_ENABLED_MARKER: &str = "computer-use-enabled";

/// Saved agent cursor and computer-use driver preferences.
pub const CURSOR_STYLE_FILE: &str = "computer-use-cursor.json";

/// Saved agent cursor appearance and cua-driver runtime preferences.
/// Absent file (or all-None fields) preserves stock defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorStyle {
    /// Installed dotLottie cursor theme id, e.g. `sh.zeron.cursor.aurora` or `cua.default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Show the agent cursor overlay (`false` passes `--no-overlay`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<bool>,
    /// Cursor motion curve (`signature_arc`, `spring_settle`, `magnetic`, `comet_swoop`, `adaptive`, `classic`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_style: Option<String>,
    /// Cursor move timing (`snappy`, `fitts`, `relaxed`, `steady`, `calm`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<String>,
    /// Agent cursor badge mode (`minimal`, `verbose`, `off`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badges: Option<String>,
    /// Soft glow halo behind the agent cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halo: Option<bool>,
    /// Gentle resting/moving float sway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub float: Option<bool>,
    /// Cursor rotation while moving (`heading`, `lean`, `off`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate: Option<String>,
    /// Screenshot long-edge cap in px (`Some(0)` = native, `None` = driver default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_image_dimension: Option<u32>,
    /// Target guard / fast path (`off`, `guard`, `on`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_path: Option<String>,
    /// Opt-in typed `computer_browser_*` CDP tools (env `ZERON_COMPUTER_BROWSER` still overrides).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<bool>,
}

fn clean_choice(value: Option<String>, allowed: &[&str]) -> Option<String> {
    let trimmed = value?.trim().to_ascii_lowercase();
    allowed.contains(&trimmed.as_str()).then_some(trimmed)
}

impl CursorStyle {
    /// Normalize and validate all fields; returns `None` when every field is empty/default.
    pub fn normalized(self) -> Option<Self> {
        let theme = self.theme.map(|v| v.trim().to_owned()).filter(|v| {
            !v.is_empty()
                && v.len() <= 128
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        });
        let motion_style = clean_choice(
            self.motion_style,
            &[
                "signature_arc",
                "spring_settle",
                "magnetic",
                "comet_swoop",
                "adaptive",
                "classic",
            ],
        );
        let timing = clean_choice(
            self.timing,
            &[
                "snappy",
                "native",
                "fitts",
                "relaxed",
                "steady",
                "calm",
                "deliberate",
            ],
        );
        let badges = clean_choice(self.badges, &["minimal", "verbose", "off"]);
        let rotate = clean_choice(self.rotate, &["heading", "lean", "off"]);
        let fast_path = clean_choice(self.fast_path, &["off", "shadow", "guard", "on"]);
        let max_image_dimension = self
            .max_image_dimension
            .filter(|&px| px == 0 || (256..=8192).contains(&px));
        let normalized = Self {
            theme,
            overlay: self.overlay,
            motion_style,
            timing,
            badges,
            halo: self.halo,
            float: self.float,
            rotate,
            max_image_dimension,
            fast_path,
            browser: self.browser,
        };
        if normalized == Self::default() {
            None
        } else {
            Some(normalized)
        }
    }
}

pub fn settings_dir(data_dir: Option<&Path>) -> Option<PathBuf> {
    data_dir.map(Path::to_path_buf).or_else(|| {
        std::env::var_os("ZERON_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".zeron")))
    })
}

/// Opt-in preference on this device (`false` until enabled in Settings -> MCP).
pub fn computer_preference(data_dir: Option<&Path>) -> bool {
    settings_dir(data_dir).is_some_and(|dir| dir.join(COMPUTER_ENABLED_MARKER).exists())
}

pub fn set_computer_preference(data_dir: &Path, enabled: bool) -> std::io::Result<()> {
    let marker = data_dir.join(COMPUTER_ENABLED_MARKER);
    if enabled {
        std::fs::create_dir_all(data_dir)?;
        std::fs::write(marker, b"")
    } else {
        match std::fs::remove_file(marker) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

/// Whether Computer Use is enabled after applying `ZERON_COMPUTER_USE` override.
pub fn computer_enabled(data_dir: Option<&Path>) -> bool {
    if let Ok(value) = std::env::var("ZERON_COMPUTER_USE") {
        let trimmed = value.trim();
        if matches!(trimmed, "0" | "false" | "off" | "no") {
            return false;
        }
        if matches!(trimmed, "1" | "true" | "on" | "yes") {
            return true;
        }
    }
    computer_preference(data_dir)
}

/// Saved computer-use cursor and driver preferences, if any.
pub fn cursor_style(data_dir: Option<&Path>) -> Option<CursorStyle> {
    let text = std::fs::read_to_string(settings_dir(data_dir)?.join(CURSOR_STYLE_FILE)).ok()?;
    serde_json::from_str::<CursorStyle>(&text)
        .ok()?
        .normalized()
}

/// Save computer-use cursor and driver preferences; `None` (or empty) clears the file.
pub fn set_cursor_style(data_dir: &Path, style: Option<CursorStyle>) -> std::io::Result<()> {
    let path = data_dir.join(CURSOR_STYLE_FILE);
    match style.and_then(CursorStyle::normalized) {
        Some(style) => {
            std::fs::create_dir_all(data_dir)?;
            let json = serde_json::to_vec_pretty(&style).map_err(std::io::Error::other)?;
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let pending =
                data_dir.join(format!(".{CURSOR_STYLE_FILE}-{}-{seq}", std::process::id()));
            if let Err(err) = std::fs::write(&pending, json) {
                let _ = std::fs::remove_file(&pending);
                return Err(err);
            }
            if let Err(err) = std::fs::rename(&pending, &path) {
                let _ = std::fs::remove_file(&pending);
                return Err(err);
            }
            Ok(())
        }
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computer_preference_is_opt_in_and_persists() {
        let dir = std::env::temp_dir().join(format!("zeron-cu-pref-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!computer_preference(Some(&dir)));
        set_computer_preference(&dir, true).unwrap();
        assert!(computer_preference(Some(&dir)));
        set_computer_preference(&dir, false).unwrap();
        assert!(!computer_preference(Some(&dir)));
        set_computer_preference(&dir, false).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cursor_style_roundtrip_normalizes_and_clears() {
        let dir = std::env::temp_dir().join(format!("zeron-cursor-style-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(cursor_style(Some(&dir)), None);
        set_cursor_style(
            &dir,
            Some(CursorStyle {
                theme: Some(" sh.zeron.cursor.aurora ".into()),
                overlay: Some(true),
                motion_style: Some("Spring_Settle".into()),
                timing: Some("snappy".into()),
                badges: Some("off".into()),
                halo: Some(false),
                float: Some(false),
                rotate: Some("lean".into()),
                max_image_dimension: Some(1440),
                fast_path: Some("guard".into()),
                browser: Some(true),
            }),
        )
        .unwrap();
        let saved = cursor_style(Some(&dir)).unwrap();
        assert_eq!(saved.theme.as_deref(), Some("sh.zeron.cursor.aurora"));
        assert_eq!(saved.motion_style.as_deref(), Some("spring_settle"));
        assert_eq!(saved.timing.as_deref(), Some("snappy"));
        assert_eq!(saved.badges.as_deref(), Some("off"));
        assert_eq!(saved.halo, Some(false));
        assert_eq!(saved.float, Some(false));
        assert_eq!(saved.rotate.as_deref(), Some("lean"));
        assert_eq!(saved.max_image_dimension, Some(1440));
        assert_eq!(saved.fast_path.as_deref(), Some("guard"));
        assert_eq!(saved.browser, Some(true));

        let invalid = CursorStyle {
            theme: Some("bad theme!".into()),
            motion_style: Some("warp_speed".into()),
            max_image_dimension: Some(10),
            ..Default::default()
        };
        assert_eq!(invalid.normalized(), None);

        set_cursor_style(&dir, None).unwrap();
        assert_eq!(cursor_style(Some(&dir)), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
