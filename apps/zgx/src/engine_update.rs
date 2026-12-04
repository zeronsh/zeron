use std::cell::{Cell, RefCell};
use std::time::Duration;

use serde_json::json;
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Shared, Value};

use crate::engine::{self, manager};

const INTERFACE: &str = "zgx-interface-v1";

fn serves_interface(capabilities: &serde_json::Value) -> bool {
    !cfg!(feature = "beta")
        || capabilities
            .as_array()
            .is_some_and(|all| all.iter().any(|c| c.as_str() == Some(INTERFACE)))
}

fn record(stale: bool, ours: bool) -> Value {
    Value::record([("stale", Value::Bool(stale)), ("ours", Value::Bool(ours))])
}

/// When a build was installed: the seconds after its commit in its id
/// (`<commit>.<exe mtime>`), none when unknown.
fn installed_at(id: &str) -> Option<u64> {
    id.rsplit_once('.')?.1.parse().ok().filter(|t| *t > 0)
}

/// Stale: the engine on disk is a newer build than the running one (a
/// different build whose age can't be told counts as newer). An older one on
/// disk never replaces a newer one running.
pub fn judge(running: Option<&str>, on_disk: Option<&str>, started: Option<&str>) -> (bool, bool) {
    let stale = match (running, on_disk) {
        (_, None) => false,
        (Some(run), Some(disk)) if run == disk => false,
        (Some(run), Some(disk)) => match (installed_at(run), installed_at(disk)) {
            (Some(run), Some(disk)) => disk > run,
            _ => true,
        },
        (None, Some(_)) => true,
    };
    let ours = running.is_some() && running == started;
    (stale, ours)
}

type Stamp = (std::path::PathBuf, u64, Option<std::time::SystemTime>, u64);

fn stamp_of(bin: &std::path::Path) -> Option<Stamp> {
    let meta = std::fs::metadata(bin).ok()?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0;
    Some((bin.to_path_buf(), meta.len(), meta.modified().ok(), inode))
}

thread_local! {
    static ASKED: RefCell<Option<(Stamp, Option<String>)>> = const { RefCell::new(None) };
}

async fn build_of(bin: std::path::PathBuf) -> Option<String> {
    let stamp = stamp_of(&bin);
    if let Some(stamp) = &stamp
        && let Some(known) = ASKED.with(|a| a.borrow().as_ref().filter(|(s, _)| s == stamp).map(|(_, id)| id.clone()))
    {
        return known;
    }
    let (tx, mut rx) = zgx::task::latest::<Option<String>>();
    std::thread::spawn(move || {
        tx.send(manager::build_of(&bin));
    });
    let id = rx.recv().await.flatten();
    if let Some(stamp) = stamp {
        ASKED.with(|a| *a.borrow_mut() = Some((stamp, id.clone())));
    }
    id
}

const RECHECK: Duration = Duration::from_secs(60);

thread_local! {
    static WINDOWS: RefCell<Vec<Shared>> = const { RefCell::new(Vec::new()) };
    static SAID: Cell<(bool, bool)> = const { Cell::new((false, false)) };
    static CHECKING: Cell<bool> = const { Cell::new(false) };
    static INTERFACES: RefCell<Vec<Shared>> = const { RefCell::new(Vec::new()) };
    static SUPPORTED: Cell<bool> = const { Cell::new(true) };
}

fn interface_record(supported: bool) -> Value {
    Value::record([("supported", Value::Bool(supported))])
}

fn tell_interface(supported: bool) {
    if SUPPORTED.with(|s| s.replace(supported)) == supported {
        return;
    }
    if !supported {
        eprintln!("zeron-zgx: engine: doesn't serve this interface ({INTERFACE}): an older engine");
    }
    INTERFACES.with(|w| {
        for shared in w.borrow().iter() {
            shared.set(interface_record(supported));
        }
    });
}

fn tell(judged: (bool, bool)) {
    SAID.with(|s| s.set(judged));
    WINDOWS.with(|w| {
        for shared in w.borrow().iter() {
            shared.set(record(judged.0, judged.1));
        }
    });
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    engine::install(cx);
    let (stale, ours) = SAID.with(Cell::get);
    WINDOWS.with(|w| w.borrow_mut().push(host.shared("engine.update", record(stale, ours))));
    let supported = SUPPORTED.with(Cell::get);
    INTERFACES.with(|w| w.borrow_mut().push(host.shared("engine.interface", interface_record(supported))));
    install_restart(host);
    if CHECKING.with(|c| c.replace(true)) {
        return;
    }
    let generation = std::rc::Rc::new(std::cell::Cell::new(0u64));
    engine::get().on_connect(move |rpc| {
        let (rpc, generation) = (rpc.clone(), generation.clone());
        let mine = generation.get() + 1;
        generation.set(mine);
        engine::get().spawn(async move {
            let engine = engine::get();
            let Some(config) = engine.config() else {
                return;
            };
            let Ok(info) = rpc.call("EngineInfo", json!({})).await else {
                return;
            };
            tell_interface(serves_interface(&info["capabilities"]));
            if config.follows_bundle() {
                return;
            }
            let running = info["build"].as_str().map(str::to_owned);
            let mut said = None::<(bool, bool)>;
            while generation.get() == mine {
                let bin = config.startable().map(std::path::Path::to_path_buf);
                let on_disk = match bin {
                    Some(bin) => {
                        // (The binary may be a wrapper whose stamp stays put
                        // while the engine under it is replaced: a cached
                        // answer that differs is asked again.)
                        let cached = build_of(bin.clone()).await;
                        if cached.is_some() && cached != running {
                            ASKED.with(|a| a.borrow_mut().take());
                            build_of(bin).await
                        } else {
                            cached
                        }
                    }
                    None => None,
                };
                let started = manager::started_build(config);
                let judged = judge(running.as_deref(), on_disk.as_deref(), started.as_deref());
                if said != Some(judged) {
                    let (stale, ours) = judged;
                    if stale {
                        eprintln!(
                            "zeron-zgx: engine: older than the one on disk ({} vs {}){}",
                            running.as_deref().unwrap_or("unknown"),
                            on_disk.as_deref().unwrap_or("?"),
                            if ours { "" } else { "; not this app's to restart" }
                        );
                    }
                    tell(judged);
                    said = Some(judged);
                }
                zgx::timer::sleep(RECHECK).await;
            }
        });
    });
}

fn install_restart(host: &ScriptHost) {
    host.async_action("engine.restart", |_| { let allowed = crate::plugins::preview::refuse("engine.restart"); async move { allowed?;
        let engine = engine::get();
        let Some(config) = engine.config() else {
            return Err("Zeron isn't available here".into());
        };
        let Some(rpc) = engine.current() else {
            return Err("offline".into());
        };
        if config.follows_bundle() {
            eprintln!("zeron-zgx: engine: restarting Zeron's engine");
            engine.stop().await?;
            return Ok(Value::Nil);
        }
        let info = rpc.call("EngineInfo", json!({})).await?;
        let running = info["build"].as_str().map(str::to_owned);
        if config.startable().is_none() || running.is_none() || running != manager::started_build(config) {
            return Err("This engine wasn't started by this app.".into());
        }
        eprintln!("zeron-zgx: engine: starting the engine on disk in place of an older one");
        engine.stop().await?;
        Ok(Value::Nil)
    } });
}

#[cfg(test)]
mod tests {
    use super::judge;

    #[test]
    fn the_beta_asks_for_the_interface_s_capability() {
        let with = serde_json::json!(["message-queue-v1", "zgx-interface-v1"]);
        let without = serde_json::json!(["message-queue-v1"]);
        assert!(super::serves_interface(&with));
        assert_eq!(super::serves_interface(&without), !cfg!(feature = "beta"));
        assert_eq!(super::serves_interface(&serde_json::Value::Null), !cfg!(feature = "beta"));
    }

    #[test]
    fn the_capability_is_the_engine_s() {
        let proto = include_str!("../../../crates/proto/src/workspace.rs");
        assert!(proto.contains(&format!("ZGX_INTERFACE_V1: &str = \"{}\"", super::INTERFACE)));
    }

    #[test]
    fn a_binary_is_asked_again_only_once_it_changes() {
        let dir = std::env::temp_dir().join(format!("zgx-engine-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("zeron-engine");
        std::fs::write(&bin, b"one").unwrap();
        let first = super::stamp_of(&bin).expect("a stamp");
        assert_eq!(super::stamp_of(&bin), Some(first.clone()), "unchanged: the same stamp");
        let next = dir.join("next");
        std::fs::write(&next, b"two, longer").unwrap();
        std::fs::rename(&next, &bin).unwrap();
        assert_ne!(super::stamp_of(&bin), Some(first), "rebuilt: a new stamp");
        assert_eq!(super::stamp_of(&dir.join("gone")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_and_ours_follow_the_builds() {
        assert_eq!(judge(Some("a.1"), Some("a.1"), Some("a.1")), (false, true));
        assert_eq!(judge(Some("a.1"), Some("a.2"), Some("a.1")), (true, true));
        assert_eq!(judge(None, Some("a.2"), Some("a.1")), (true, false));
        assert_eq!(judge(Some("b.9"), Some("a.2"), Some("a.1")), (false, false));
        assert_eq!(judge(Some("b.2"), Some("a.9"), Some("a.1")), (true, false));
        assert_eq!(judge(Some("a.1"), None, None), (false, false));
    }

    #[test]
    fn an_older_engine_on_disk_never_replaces_a_newer_one() {
        let running = "8d4af830902a.1796339146";
        let disk = "46450fa8d611.1796338173";
        assert_eq!(judge(Some(running), Some(disk), Some(running)), (false, true));
        assert_eq!(judge(Some(disk), Some(running), Some(disk)), (true, true));
        // An age that can't be read: a different build still counts as newer.
        assert_eq!(judge(Some("x.5"), Some("y"), Some("x.5")), (true, true));
        assert_eq!(judge(Some("x.0"), Some("y.0"), Some("x.0")), (true, true));
    }
}
