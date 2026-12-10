use serde_json::{Value as Json, json};
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Value};

use crate::auth::text;
use crate::engine;
use crate::plugins::{json_value, value_json};

const ENGINE_METHODS: &[&str] = &[
    "GetCommitCredit",
    "SetCommitCredit",
    "GetWorktreeSettings",
    "SetWorktreeSettings",
    "GetTitleSettings",
    "SetTitleSettings",
    "GetNativeSubagents",
    "SetNativeSubagents",
    "GetCodeMode",
    "SetCodeMode",
    "GetZeronMcpOnly",
    "SetZeronMcpOnly",
    "GetBackgroundSettings",
    "SetBackgroundSettings",
    "SetViewportFocus",
];

pub fn install(_cx: &mut WindowContext, host: &ScriptHost) {
    host.async_action("notifications.get", |_| async {
        let prefs = match ui_settings_path().map(|path| read_settings_at(&path)) {
            Some(Ok(Some(prefs))) => prefs,
            Some(Ok(None)) => json!({}),
            Some(Err(())) | None => return Err("failed".to_string()),
        };
        let flag = |key: &str| Value::Bool(prefs[key].as_bool().unwrap_or(true));
        Ok(Value::record([
            ("desktop", flag(BANNERS)),
            ("background_only", flag(BACKGROUND_ONLY)),
            ("agent_updates", flag(AGENT_UPDATES)),
        ]))
    });
    host.async_action("notifications.set", |args| {
        let mut changes = serde_json::Map::new();
        for (field, key) in [("desktop", BANNERS), ("background_only", BACKGROUND_ONLY), ("agent_updates", AGENT_UPDATES)] {
            if let Some(Value::Bool(on)) = args.field(field) {
                changes.insert(key.into(), Json::Bool(*on));
            }
        }
        async move { write_ui_settings(changes).map(|()| Value::Nil).map_err(|()| "failed".to_string()) }
    });
    host.async_action("errors.get", |_| async {
        let (enabled, env_disabled) = crate::errors::status();
        Ok(Value::record([
            ("enabled", Value::Bool(enabled)),
            ("envDisabled", Value::Bool(env_disabled)),
        ]))
    });
    host.async_action("errors.set", |on| {
        let allowed = crate::plugins::preview::refuse("errors.set");
        let on = matches!(on, Value::Bool(true));
        async move {
            allowed?;
            let (enabled, env_disabled) = crate::errors::set_enabled(on)?;
            Ok(Value::record([
                ("enabled", Value::Bool(enabled)),
                ("envDisabled", Value::Bool(env_disabled)),
            ]))
        }
    });
    host.action("sound.play", |kind| {
        let data: &'static [u8] = match text(&kind).as_str() {
            "done" => SOUND_DONE,
            "request" => SOUND_REQUEST,
            "attention" => SOUND_ATTENTION,
            _ => return,
        };
        std::thread::spawn(move || play(data));
    });
    host.async_action("wallpaper.keep", |args| {
        let path = args.field("path").map(text).unwrap_or_default();
        async move {
            if !std::path::Path::new(&path).is_absolute() {
                return Err("invalid".to_string());
            }
            let dir = engine::data_dir().ok_or("failed")?.join(WALLPAPER_DIR);
            let kept = off_thread(move || keep_wallpaper(&path, &dir, screen_pixels())).await.ok_or("failed")??;
            Ok(Value::record([
                ("path", Value::from(kept.path.as_str())),
                ("name", Value::from(kept.name.as_str())),
                ("w", Value::from(kept.w as f64)),
                ("h", Value::from(kept.h as f64)),
            ]))
        }
    });
    host.action("wallpaper.forget", |args| {
        let path = args.field("path").map(text).unwrap_or_default();
        if let Some(dir) = engine::data_dir() {
            forget_wallpaper(&path, &dir.join(WALLPAPER_DIR));
        }
    });
    crate::quit_prompt::install(host);
    host.async_action("settings.engine", |args| {
        let method = args.field("method").map(text).unwrap_or_default();
        let params = args.field("params").map(value_json).unwrap_or(json!({}));
        async move {
            if !ENGINE_METHODS.contains(&method.as_str()) {
                return Err("refused".into());
            }
            let params = if params.is_object() { params } else { json!({}) };
            engine::get()
                .call(&method, params)
                .await
                .map(|answer| json_value(&answer))
                .map_err(|error| {
                    if error.to_ascii_lowercase().contains("unknown method") {
                        "outdated".into()
                    } else {
                        engine::outcome(&error).into()
                    }
                })
        }
    });
}

const WALLPAPER_MAX_BYTES: u64 = 64 * 1024 * 1024;
const WALLPAPER_DIR: &str = "new-chat-backgrounds";

#[derive(Debug)]
struct KeptWallpaper {
    path: String,
    name: String,
    w: u32,
    h: u32,
}

fn screen_pixels() -> Option<(u32, u32)> {
    #[cfg(target_os = "macos")]
    {
        use core_graphics::display::CGDisplay;
        let ids = CGDisplay::active_displays().ok()?;
        ids.into_iter()
            .filter_map(|id| CGDisplay::new(id).display_mode())
            .map(|mode| (mode.pixel_width() as u32, mode.pixel_height() as u32))
            .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))
    }
    #[cfg(not(target_os = "macos"))]
    None
}

fn kept_size(w: u32, h: u32, screen: Option<(u32, u32)>) -> Option<(u32, u32)> {
    let (sw, sh) = screen?;
    let scale = (sw as f64 / w.max(1) as f64).max(sh as f64 / h.max(1) as f64);
    (scale < 1.).then(|| (((w as f64 * scale).ceil() as u32).max(1), ((h as f64 * scale).ceil() as u32).max(1)))
}

fn keep_wallpaper(path: &str, dir: &std::path::Path, screen: Option<(u32, u32)>) -> Result<KeptWallpaper, String> {
    let source = std::path::Path::new(path);
    let meta = std::fs::metadata(source).map_err(|_| "not_found".to_string())?;
    if meta.len() > WALLPAPER_MAX_BYTES {
        return Err("invalid".into());
    }
    let bytes = std::fs::read(source).map_err(|_| "failed".to_string())?;
    let image = zgx_gpu::assets::decode_image(&bytes).map_err(|_| "invalid".to_string())?;
    let (mut w, mut h) = (image.width(), image.height());
    std::fs::create_dir_all(dir).map_err(|_| "failed".to_string())?;
    let mut ext = source.extension().and_then(|e| e.to_str()).filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("png").to_ascii_lowercase();
    let mut bytes = bytes;
    if let Some((nw, nh)) = kept_size(w, h, screen) {
        let full = image::RgbaImage::from_raw(w, h, image.pixels().to_vec()).ok_or("invalid")?;
        let small = image::imageops::resize(&full, nw, nh, image::imageops::FilterType::CatmullRom);
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, nw, nh);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().and_then(|mut w| w.write_image_data(small.as_raw())).map_err(|_| "failed".to_string())?;
        }
        (bytes, w, h, ext) = (png, nw, nh, "png".to_string());
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    let target = dir.join(format!("new-chat-{stamp:x}-{}.{ext}", std::process::id()));
    let temp = target.with_extension(format!("{ext}.tmp"));
    if std::fs::write(&temp, &bytes).and_then(|()| std::fs::rename(&temp, &target)).is_err() {
        let _ = std::fs::remove_file(&temp);
        return Err("failed".into());
    }
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(KeptWallpaper { path: target.to_string_lossy().into_owned(), name, w, h })
}

#[cfg(test)]
pub(crate) fn keep_wallpaper_for_tests(path: &str, dir: &std::path::Path, screen: Option<(u32, u32)>) -> (String, u32, u32) {
    let kept = keep_wallpaper(path, dir, screen).unwrap();
    (kept.path, kept.w, kept.h)
}

fn forget_wallpaper(path: &str, dir: &std::path::Path) {
    let path = std::path::Path::new(path);
    if path.parent() == Some(dir) && path.is_file() {
        let _ = std::fs::remove_file(path);
    }
}

async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, mut rx) = zgx::task::latest();
    std::thread::spawn(move || {
        tx.send(work());
    });
    rx.recv().await
}

const BANNERS: &str = "notificationsEnabled";
const BACKGROUND_ONLY: &str = "notificationsBackgroundOnly";
const AGENT_UPDATES: &str = "agentUpdateNotifications";

static SOUND_DONE: &[u8] = include_bytes!("../sounds/done.wav");
static SOUND_REQUEST: &[u8] = include_bytes!("../sounds/request.wav");
static SOUND_ATTENTION: &[u8] = include_bytes!("../sounds/attention.wav");

fn ui_settings_path() -> Option<std::path::PathBuf> {
    engine::get().ipc_endpoint().map(|(_, dir)| dir.join("ui-settings.json"))
}

fn read_settings_at(path: &std::path::Path) -> Result<Option<Json>, ()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    match serde_json::from_slice::<Json>(&bytes) {
        Ok(value) if value.is_object() => Ok(Some(value)),
        _ => Err(()),
    }
}

fn write_ui_settings(changes: serde_json::Map<String, Json>) -> Result<(), ()> {
    write_settings_at(&ui_settings_path().ok_or(())?, changes)
}

fn write_settings_at(path: &std::path::Path, changes: serde_json::Map<String, Json>) -> Result<(), ()> {
    let mut prefs = read_settings_at(path)?.unwrap_or_else(|| json!({}));
    let object = prefs.as_object_mut().ok_or(())?;
    for (key, value) in changes {
        object.insert(key, value);
    }
    let bytes = serde_json::to_vec_pretty(&prefs).map_err(|_| ())?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let next = path.with_extension(format!("json.zgx-{}-{id}", std::process::id()));
    std::fs::write(&next, bytes).map_err(|_| ())?;
    std::fs::rename(&next, path).map_err(|_| {
        let _ = std::fs::remove_file(&next);
    })
}

pub fn play(data: &[u8]) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
        unsafe { PlaySoundW(data.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_SYNC | SND_NODEFAULT) };
    }
    #[cfg(not(windows))]
    play_file(data);
}

#[cfg(not(windows))]
fn play_file(data: &[u8]) {
    let Some(path) = sound_file(data) else {
        return;
    };
    #[cfg(target_os = "macos")]
    if let Err(error) = crate::system_sound::play_file(&path) {
        eprintln!("zeron-zgx: sound: {error}");
    }
    #[cfg(not(target_os = "macos"))]
    let _ = std::process::Command::new("paplay")
        .arg(&path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let _ = std::fs::remove_file(&path);
}

#[cfg(not(windows))]
fn sound_file(data: &[u8]) -> Option<std::path::PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("zeron-zgx-sound-{}-{id}.wav", std::process::id()));
    std::fs::write(&path, data).ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn every_sound_registers_with_the_system_sound_server() {
        for data in [SOUND_DONE, SOUND_REQUEST, SOUND_ATTENTION, crate::appshots::SOUND] {
            let path = sound_file(data).expect("write the sound");
            let registered = crate::system_sound::register(&path);
            let _ = std::fs::remove_file(&path);
            registered.expect("the sound server should take the sound");
        }
    }

    #[test]
    #[ignore = "plays a sound"]
    fn a_chime_plays_and_its_file_goes() {
        let before = std::time::Instant::now();
        play(SOUND_DONE);
        eprintln!("played in {} ms", before.elapsed().as_millis());
        #[cfg(not(windows))]
        {
            let prefix = format!("zeron-zgx-sound-{}-", std::process::id());
            let left = std::fs::read_dir(std::env::temp_dir())
                .unwrap()
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().starts_with(&prefix));
            assert!(!left, "the chime's file should be gone");
        }
    }

    #[test]
    fn a_settings_file_keeps_its_other_keys_and_a_broken_one_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("zgx-ui-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ui-settings.json");
        let mut changes = serde_json::Map::new();
        changes.insert("notificationsEnabled".into(), Json::Bool(false));
        write_settings_at(&path, changes.clone()).unwrap();
        assert_eq!(read_settings_at(&path).unwrap(), Some(json!({ "notificationsEnabled": false })));
        std::fs::write(&path, r#"{"theme":"dark","notificationsEnabled":true}"#).unwrap();
        write_settings_at(&path, changes.clone()).unwrap();
        assert_eq!(read_settings_at(&path).unwrap(), Some(json!({ "theme": "dark", "notificationsEnabled": false })));
        std::fs::write(&path, "{\"theme\": ").unwrap();
        assert!(write_settings_at(&path, changes.clone()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"theme\": ");
        std::fs::write(&path, "[1, 2]").unwrap();
        assert!(write_settings_at(&path, changes).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[1, 2]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_background_image_is_kept_as_a_copy_and_forgotten_only_there() {
        let dir = std::env::temp_dir().join(format!("zgx-wallpaper-test-{}", std::process::id()));
        let kept_dir = dir.join("kept");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Orange.PNG");
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 200, 90);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&[230, 100, 25, 255].repeat(200 * 90)).unwrap();
        }
        std::fs::write(&path, &png).unwrap();
        let kept = keep_wallpaper(path.to_str().unwrap(), &kept_dir, None).unwrap();
        assert_eq!((kept.name.as_str(), kept.w, kept.h), ("Orange.PNG", 200, 90));
        assert!(kept.path.ends_with(".png") && kept.path.starts_with(kept_dir.to_str().unwrap()));
        assert_eq!(std::fs::read(&kept.path).unwrap(), png);
        std::fs::write(dir.join("notes.txt"), "hello").unwrap();
        assert_eq!(keep_wallpaper(dir.join("notes.txt").to_str().unwrap(), &kept_dir, None).unwrap_err(), "invalid");
        assert_eq!(keep_wallpaper(dir.join("gone.png").to_str().unwrap(), &kept_dir, None).unwrap_err(), "not_found");
        assert_eq!(std::fs::read_dir(&kept_dir).unwrap().count(), 1);
        let small = keep_wallpaper(path.to_str().unwrap(), &kept_dir, Some((100, 30))).unwrap();
        assert_eq!((small.w, small.h), (100, 45), "200 × 90 covering 100 × 30");
        assert!(small.path.ends_with(".png"));
        let shrunk = zgx_gpu::assets::decode_image(&std::fs::read(&small.path).unwrap()).unwrap();
        assert_eq!((shrunk.width(), shrunk.height()), (100, 45));
        assert_eq!(&shrunk.pixels()[..4], &[230, 100, 25, 255], "its colours kept");
        forget_wallpaper(&small.path, &kept_dir);
        assert_eq!(kept_size(200, 90, Some((400, 300))), None);
        assert_eq!(kept_size(4000, 3000, Some((3456, 2234))), Some((3456, 2592)));
        forget_wallpaper(path.to_str().unwrap(), &kept_dir);
        assert!(path.is_file());
        forget_wallpaper(&kept.path, &kept_dir);
        assert!(!std::path::Path::new(&kept.path).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

}
