//! Energy saver: battery / Low Power Mode, calm animations and
//! opaque surfaces. The choice is local and carries over from the GPUI UI.
//! Shared values are read by motion and material.

use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Shared, Value};

static PREF_LOCK: Mutex<()> = Mutex::new(());
static PREF_SEQ: AtomicU64 = AtomicU64::new(0);
const PREF_FILE: &str = "ui-settings.json";

fn load_prefs(dir: &std::path::Path) -> serde_json::Map<String, serde_json::Value> {
    let Ok(text) = std::fs::read_to_string(dir.join(PREF_FILE)) else {
        return serde_json::Map::new();
    };
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    }
}

fn patch_prefs<'a>(
    dir: &std::path::Path,
    changes: impl IntoIterator<Item = (&'a str, serde_json::Value)>,
) -> Result<(), String> {
    let _guard = PREF_LOCK.lock().map_err(|_| "settings lock poisoned")?;
    let file = dir.join(PREF_FILE);
    let mut values = match std::fs::read_to_string(&file) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(serde_json::Value::Object(values)) => values,
            _ => return Err("Settings file is not valid JSON; nothing was replaced.".into()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(e) => return Err(e.to_string()),
    };
    for (key, value) in changes {
        values.insert(key.into(), value);
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_vec_pretty(&values).map_err(|e| e.to_string())?;
    let seq = PREF_SEQ.fetch_add(1, Ordering::Relaxed);
    let pending = dir.join(format!(".{PREF_FILE}-{}-{seq}", std::process::id()));
    if let Err(e) = std::fs::write(&pending, text) {
        let _ = std::fs::remove_file(&pending);
        return Err(e.to_string());
    }
    if let Err(e) = std::fs::rename(&pending, &file) {
        let _ = std::fs::remove_file(&pending);
        return Err(e.to_string());
    }
    Ok(())
}

fn refuse_in_preview(action: &str) -> Result<(), String> {
    match crate::plugins::preview::current() {
        Some(p) => {
            eprintln!("zeron-zgx: preview: {action} refused while {} isn't kept", p.id);
            Err(format!("{} is a preview. Keep it first, or go back to Zeron v3.", p.name))
        }
        None => Ok(()),
    }
}

/// The user's energy saver preference. Persisted in `ui-settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnergySaver {
    Off,
    /// On while running on battery or in the OS low-power mode.
    #[default]
    OnBattery,
    On,
}

#[cfg(test)]
impl EnergySaver {
    pub const ALL: [Self; 3] = [Self::Off, Self::OnBattery, Self::On];
}

/// What the OS last reported about power.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PowerStatus {
    pub on_battery: bool,
    /// macOS Low Power Mode or Windows battery saver.
    pub low_power: bool,
}

/// Whether energy saver applies for a preference and power status.
pub fn resolve(preference: EnergySaver, status: PowerStatus) -> bool {
    match preference {
        EnergySaver::Off => false,
        EnergySaver::On => true,
        EnergySaver::OnBattery => status.on_battery || status.low_power,
    }
}

struct Energy {
    preference: Cell<EnergySaver>,
    status: Cell<PowerStatus>,
    transparency: Cell<bool>,
    subscribers: RefCell<Vec<(u64, Shared)>>,
    next: Cell<u64>,
}

thread_local! { static ENERGY: Rc<Energy> = Rc::new(Energy::new()); }

struct PowerWatchState {
    poll: bool,
    last: PowerStatus,
    listeners: Vec<(u64, zgx::task::LatestSender<PowerStatus>)>,
}

struct PowerWatcher {
    state: Mutex<PowerWatchState>,
    wake: Condvar,
}

static POWER_WATCHER: OnceLock<PowerWatcher> = OnceLock::new();

fn power_watcher(initial: PowerStatus) -> &'static PowerWatcher {
    POWER_WATCHER.get_or_init(|| {
        let watcher = PowerWatcher {
            state: Mutex::new(PowerWatchState {
                poll: false,
                last: initial,
                listeners: Vec::new(),
            }),
            wake: Condvar::new(),
        };
        let _ = std::thread::Builder::new()
            .name("zeron-power-watch".into())
            .spawn(|| power_watch_loop());
        watcher
    })
}

fn power_watch_loop() {
    const POLL_INTERVAL: Duration = Duration::from_secs(30);
    let Some(watcher) = POWER_WATCHER.get() else {
        return;
    };
    let mut guard = watcher.state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        while !guard.poll || guard.listeners.is_empty() {
            guard = watcher.wake.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        let (next_guard, _) = watcher
            .wake
            .wait_timeout(guard, POLL_INTERVAL)
            .unwrap_or_else(|e| e.into_inner());
        guard = next_guard;
        if !guard.poll || guard.listeners.is_empty() {
            continue;
        }
        drop(guard);
        let now = read_status();
        guard = watcher.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.last != now {
            guard.last = now;
            for (_, tx) in &guard.listeners {
                tx.send(now);
            }
        }
    }
}

async fn read_status_off_thread() -> PowerStatus {
    let (tx, mut rx) = zgx::task::latest();
    std::thread::spawn(move || {
        tx.send(read_status());
    });
    rx.recv().await.unwrap_or_default()
}

impl Energy {
    fn new() -> Self {
        let prefs = crate::engine::data_dir()
            .map(|dir| load_prefs(&dir))
            .unwrap_or_default();
        let preference = prefs
            .get("energySaver")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let transparency = prefs
            .get("energySaverTransparency")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        Self {
            preference: Cell::new(preference),
            status: Cell::new(read_status()),
            transparency: Cell::new(transparency),
            subscribers: RefCell::new(Vec::new()),
            next: Cell::new(0),
        }
    }

    fn value(&self) -> Value {
        let mode = match self.preference.get() {
            EnergySaver::Off => "off",
            EnergySaver::OnBattery => "onBattery",
            EnergySaver::On => "on",
        };
        let status = self.status.get();
        Value::record([
            ("mode", Value::from(mode)),
            ("on_battery", Value::Bool(status.on_battery)),
            ("low_power", Value::Bool(status.low_power)),
            (
                "active",
                Value::Bool(resolve(self.preference.get(), status)),
            ),
            ("transparency", Value::Bool(self.transparency.get())),
        ])
    }

    fn publish(&self) {
        let value = self.value();
        for (_, state) in self.subscribers.borrow().iter() {
            state.set(value.clone());
        }
    }

    fn sync_watcher(&self) {
        let watcher = power_watcher(self.status.get());
        let mut guard = watcher.state.lock().unwrap_or_else(|e| e.into_inner());
        let want = self.preference.get() == EnergySaver::OnBattery;
        guard.last = self.status.get();
        if guard.poll != want {
            guard.poll = want;
            watcher.wake.notify_one();
        }
    }

    fn apply_status(&self, now: PowerStatus) {
        if self.status.replace(now) != now {
            self.publish();
        }
    }
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    let energy = ENERGY.with(Rc::clone);
    let key = energy.next.get();
    energy.next.set(key + 1);
    let state = host.shared("app.energy", energy.value());
    energy.subscribers.borrow_mut().push((key, state));

    let (tx, mut rx) = zgx::task::latest::<PowerStatus>();
    let watcher = power_watcher(energy.status.get());
    {
        let mut guard = watcher.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.poll = energy.preference.get() == EnergySaver::OnBattery;
        guard.listeners.push((key, tx));
        watcher.wake.notify_one();
    }

    let e = energy.clone();
    cx.on_closed(move || {
        e.subscribers.borrow_mut().retain(|(k, _)| *k != key);
        if let Some(watcher) = POWER_WATCHER.get() {
            let mut guard = watcher.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.listeners.retain(|(k, _)| *k != key);
        }
    });

    // Receive power updates pushed by the single shared background watcher.
    let e = energy.clone();
    cx.tasks.spawn(async move {
        while let Some(status) = rx.recv().await {
            e.apply_status(status);
        }
    });

    let e = energy.clone();
    host.async_action("app.energy.get", move |_| {
        let e = e.clone();
        async move {
            let now = read_status_off_thread().await;
            e.apply_status(now);
            Ok(e.value())
        }
    });
    host.async_action("app.energy.set", move |args| {
        let e = energy.clone();
        async move {
            refuse_in_preview("app.energy.set")?;
            let preference = match args.field("mode") {
                Some(mode) => {
                    serde_json::from_value(serde_json::Value::from(crate::auth::text(mode)))
                        .map_err(|_| "invalid")?
                }
                None => e.preference.get(),
            };
            let transparency = match args.field("transparency") {
                Some(Value::Bool(on)) => *on,
                Some(_) => return Err("invalid".into()),
                None => e.transparency.get(),
            };
            let dir = crate::engine::data_dir().ok_or("offline")?;
            patch_prefs(
                &dir,
                [
                    (
                        "energySaver",
                        serde_json::to_value(preference).map_err(|_| "invalid")?,
                    ),
                    (
                        "energySaverTransparency",
                        serde_json::Value::Bool(transparency),
                    ),
                ],
            )?;
            let now = read_status_off_thread().await;
            e.preference.set(preference);
            e.transparency.set(transparency);
            e.status.set(now);
            e.sync_watcher();
            e.publish();
            Ok(e.value())
        }
    });
}

// ---------------------------------------------------------------------------
// Power source
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn read_status() -> PowerStatus {
    use core_foundation::base::{CFRelease, CFTypeRef, TCFType};
    use core_foundation::string::{CFString, CFStringRef};
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, sel};

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
        fn IOPSGetProvidingPowerSourceType(snapshot: CFTypeRef) -> CFStringRef;
    }

    let on_battery = unsafe {
        let snapshot = IOPSCopyPowerSourcesInfo();
        if snapshot.is_null() {
            false
        } else {
            // "Get" rule: the type string belongs to the snapshot.
            let kind = IOPSGetProvidingPowerSourceType(snapshot);
            let battery = !kind.is_null()
                && CFString::wrap_under_get_rule(kind).to_string() == "Battery Power";
            CFRelease(snapshot);
            battery
        }
    };
    // Low Power Mode exists on macOS 12+; older systems simply report off.
    let low_power = unsafe {
        let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
        let responds: Bool = msg_send![info, respondsToSelector: sel!(isLowPowerModeEnabled)];
        responds.as_bool() && {
            let enabled: Bool = msg_send![info, isLowPowerModeEnabled];
            enabled.as_bool()
        }
    };
    PowerStatus {
        on_battery,
        low_power,
    }
}

/// `/sys/class/power_supply`: on battery when a system battery discharges
/// and no mains/USB supply is online. Desktops without a battery read as AC.
#[cfg(target_os = "linux")]
fn read_status() -> PowerStatus {
    let read = |path: std::path::PathBuf| {
        std::fs::read_to_string(path)
            .ok()
            .map(|value| value.trim().to_owned())
    };
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return PowerStatus::default();
    };
    let mut external = false;
    let mut discharging = false;
    for entry in entries.flatten() {
        let path = entry.path();
        match read(path.join("type")).as_deref() {
            Some("Mains" | "USB") => external |= read(path.join("online")).as_deref() == Some("1"),
            // Peripheral batteries (mice, headsets) report scope "Device".
            Some("Battery") if read(path.join("scope")).as_deref() != Some("Device") => {
                discharging |= read(path.join("status")).as_deref() == Some("Discharging");
            }
            _ => {}
        }
    }
    PowerStatus {
        on_battery: discharging && !external,
        low_power: false,
    }
}

#[cfg(windows)]
fn read_status() -> PowerStatus {
    /// `SYSTEM_POWER_STATUS` (winbase.h).
    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    }
    let mut status = SystemPowerStatus::default();
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return PowerStatus::default();
    }
    PowerStatus {
        // 0 = offline, 1 = online, 255 = unknown.
        on_battery: status.ac_line_status == 0,
        // 1 = battery saver on.
        low_power: status.system_status_flag == 1,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn read_status() -> PowerStatus {
    PowerStatus::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_follows_preference_and_power() {
        let ac = PowerStatus::default();
        let battery = PowerStatus {
            on_battery: true,
            low_power: false,
        };
        let low_power = PowerStatus {
            on_battery: false,
            low_power: true,
        };
        assert!(!resolve(EnergySaver::Off, battery));
        assert!(!resolve(EnergySaver::Off, low_power));
        assert!(resolve(EnergySaver::On, ac));
        assert!(!resolve(EnergySaver::OnBattery, ac));
        assert!(resolve(EnergySaver::OnBattery, battery));
        assert!(resolve(EnergySaver::OnBattery, low_power));
    }

    #[test]
    fn preference_round_trips_and_defaults_to_on_battery() {
        assert_eq!(EnergySaver::default(), EnergySaver::OnBattery);
        for preference in EnergySaver::ALL {
            let json = serde_json::to_string(&preference).unwrap();
            assert_eq!(
                serde_json::from_str::<EnergySaver>(&json).unwrap(),
                preference
            );
        }
        assert_eq!(
            serde_json::to_string(&EnergySaver::OnBattery).unwrap(),
            "\"onBattery\""
        );
    }

    #[test]
    fn reading_the_power_source_never_panics() {
        let _ = read_status();
    }

    /// Manual check against `pmset -g batt` / the OS battery indicator:
    /// `cargo test --features beta --bin zeron-zgx energy::tests::prints -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn prints_the_power_source() {
        println!("power status: {:?}", read_status());
    }
}
