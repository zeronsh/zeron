use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};

const FILE: &str = "background.json";

pub const QUIET_BEFORE_STOP: Duration = Duration::from_secs(5);
const CHECK_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundSettings {
    #[serde(default = "on")]
    pub keep_running_after_quit: bool,
    #[serde(default)]
    pub auto_continue_after_sleep: bool,
}

fn on() -> bool {
    true
}

impl Default for BackgroundSettings {
    fn default() -> Self {
        Self {
            keep_running_after_quit: true,
            auto_continue_after_sleep: false,
        }
    }
}

// Older templates send only keepRunningAfterQuit. Preserve the other
// preference when either switch is changed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackgroundChange {
    keep_running_after_quit: Option<bool>,
    pub auto_continue_after_sleep: Option<bool>,
}

impl BackgroundSettings {
    pub(crate) fn changed(self, change: BackgroundChange) -> Self {
        Self {
            keep_running_after_quit: change.keep_running_after_quit.unwrap_or(self.keep_running_after_quit),
            auto_continue_after_sleep: change.auto_continue_after_sleep.unwrap_or(self.auto_continue_after_sleep),
        }
    }
}

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

pub fn load(data_dir: &Path) -> BackgroundSettings {
    zeron_harness::bounded_file::read(&path(data_dir), 64 * 1024)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(data_dir: &Path, settings: &BackgroundSettings) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let tmp = data_dir.join(format!(".{FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(settings)?)?;
    std::fs::rename(&tmp, path(data_dir))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuitCheck {
    pub keep_running: bool,
    pub working: usize,
}

pub fn pending(sessions: &crate::sessions::SessionsEngine) -> usize {
    sessions.chats_with_work().len()
}

#[derive(Clone)]
pub struct QuitWhenIdle(Arc<tokio::sync::watch::Sender<bool>>);

impl Default for QuitWhenIdle {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::watch::Sender::new(false)))
    }
}

impl QuitWhenIdle {
    pub fn arm(&self) {
        self.0.send_replace(true);
    }

    pub fn disarm(&self) -> bool {
        self.0.send_replace(false)
    }

    pub fn armed(&self) -> bool {
        *self.0.borrow()
    }
}

pub async fn wait_until_idle_after_quit(quit: QuitWhenIdle, pending: impl Fn() -> usize) {
    let mut quiet_since: Option<tokio::time::Instant> = None;
    let mut armed = quit.0.subscribe();
    let mut tick = tokio::time::interval(CHECK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        if !*armed.borrow_and_update() {
            quiet_since = None;
            let _ = armed.changed().await;
            tick.reset();
            continue;
        }
        tick.tick().await;
        if !quit.armed() || pending() > 0 {
            quiet_since = None;
            continue;
        }
        let since = *quiet_since.get_or_insert_with(tokio::time::Instant::now);
        if since.elapsed() >= QUIET_BEFORE_STOP {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn the_setting_is_on_until_turned_off_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).keep_running_after_quit);
        save(dir.path(), &BackgroundSettings { keep_running_after_quit: false, ..Default::default() }).unwrap();
        assert!(!load(dir.path()).keep_running_after_quit);
        std::fs::write(path(dir.path()), b"not json").unwrap();
        assert!(load(dir.path()).keep_running_after_quit, "unreadable reads as the default");
    }

    #[test]
    fn wake_continuation_is_opt_in_and_legacy_quit_updates_preserve_it() {
        let dir = tempfile::tempdir().unwrap();
        let read = || load(dir.path());
        assert!(!read().auto_continue_after_sleep);
        std::fs::write(path(dir.path()), br#"{"keepRunningAfterQuit":false}"#).unwrap();
        assert!(!read().auto_continue_after_sleep);
        let change = |value| {
            let settings = read().changed(serde_json::from_value(value).unwrap());
            save(dir.path(), &settings).unwrap();
        };
        change(serde_json::json!({"autoContinueAfterSleep":true}));
        assert!(read().auto_continue_after_sleep);
        assert!(!read().keep_running_after_quit);
        change(serde_json::json!({"keepRunningAfterQuit":true}));
        assert!(read().auto_continue_after_sleep);
        change(serde_json::json!({"autoContinueAfterSleep":false}));
        assert!(!read().auto_continue_after_sleep);
        assert!(read().keep_running_after_quit);
    }

    #[cfg(unix)]
    #[test]
    fn a_setting_file_that_is_a_device_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/dev/zero", path(dir.path())).unwrap();
        let started = std::time::Instant::now();
        assert!(load(dir.path()).keep_running_after_quit);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_quit_engine_stops_only_once_its_work_is_done() {
        let quit = QuitWhenIdle::default();
        let work = Arc::new(AtomicUsize::new(2));
        let waiting = {
            let (quit, work) = (quit.clone(), work.clone());
            tokio::spawn(wait_until_idle_after_quit(quit, move || work.load(Ordering::SeqCst)))
        };
        work.store(0, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(!waiting.is_finished());
        work.store(2, Ordering::SeqCst);
        quit.arm();
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert!(!waiting.is_finished(), "stopped with work running");
        work.store(0, Ordering::SeqCst);
        tokio::time::sleep(QUIET_BEFORE_STOP - Duration::from_secs(2)).await;
        assert!(!waiting.is_finished());
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(waiting.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn the_app_coming_back_calls_the_stop_off() {
        let quit = QuitWhenIdle::default();
        let waiting = tokio::spawn(wait_until_idle_after_quit(quit.clone(), || 0));
        quit.arm();
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(quit.disarm());
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert!(!waiting.is_finished());
    }
}
