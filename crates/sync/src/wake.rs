use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::{broadcast, watch};

const TICK: Duration = Duration::from_secs(1);
const JUMP_THRESHOLD: Duration = Duration::from_secs(5);

static CHANNEL: OnceLock<broadcast::Sender<()>> = OnceLock::new();
static ONLINE: OnceLock<broadcast::Sender<()>> = OnceLock::new();
static PATH_OFFLINE: AtomicBool = AtomicBool::new(false);

static RESTING: OnceLock<watch::Sender<bool>> = OnceLock::new();

static OS_EVENTS: AtomicBool = AtomicBool::new(false);

pub fn subscribe() -> broadcast::Receiver<()> {
    CHANNEL
        .get_or_init(|| {
            let (tx, _) = broadcast::channel(4);
            if !OS_EVENTS.load(Ordering::Acquire) {
                spawn_detector(tx.clone());
            }
            tx
        })
        .subscribe()
}

pub fn use_os_wake_events() {
    OS_EVENTS.store(true, Ordering::Release);
}

// Only an OS resume and a satisfied path qualify. Neither a clock jump nor
// a successful relay dial is sufficient evidence for a local agent turn.
fn resume_path() -> &'static watch::Sender<(Option<tokio::time::Instant>, bool)> {
    static STATE: OnceLock<watch::Sender<(Option<tokio::time::Instant>, bool)>> = OnceLock::new();
    STATE.get_or_init(|| watch::channel((None, false)).0)
}

pub fn subscribe_resume_path() -> watch::Receiver<(Option<tokio::time::Instant>, bool)> {
    resume_path().subscribe()
}

#[cfg(target_os = "macos")]
pub(crate) fn set_path_satisfied(satisfied: bool) {
    resume_path()
        .send_if_modified(|(_, previous)| std::mem::replace(previous, satisfied) != satisfied);
}

pub fn notify_wake() {
    resume_path().send_modify(|(wake, _)| *wake = Some(tokio::time::Instant::now()));
    tracing::info!("wake: system resumed from sleep");
    if let Some(tx) = CHANNEL.get() {
        let _ = tx.send(());
    }
}

fn spawn_detector(detector: broadcast::Sender<()>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await;
        let mut wall = SystemTime::now();
        let mut mono = Instant::now();
        loop {
            interval.tick().await;
            if OS_EVENTS.load(Ordering::Acquire) {
                return;
            }
            let wall_elapsed = SystemTime::now()
                .duration_since(wall)
                .unwrap_or(Duration::ZERO);
            let mono_elapsed = mono.elapsed();
            if wall_elapsed > mono_elapsed + JUMP_THRESHOLD {
                tracing::info!(
                    slept_s = wall_elapsed.as_secs(),
                    "wake: system resumed from suspend"
                );
                let _ = detector.send(());
            }
            wall = SystemTime::now();
            mono = Instant::now();
        }
    });
}

pub fn beat_interval(period: Duration) -> tokio::time::Interval {
    let mut interval = tokio::time::interval_at(next_beat(period), period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

pub fn next_beat(period: Duration) -> tokio::time::Instant {
    let now = tokio::time::Instant::now();
    let period_ns = period.as_nanos().max(1);
    let wall_ns = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_nanos();
    let mut wait = period_ns - wall_ns % period_ns;
    if wait < 100_000_000 && period_ns > 200_000_000 {
        wait += period_ns;
    }
    now + Duration::from_nanos(wait.min(u64::MAX as u128) as u64)
}

fn online_channel() -> &'static broadcast::Sender<()> {
    ONLINE.get_or_init(|| broadcast::channel(4).0)
}

pub fn subscribe_online() -> broadcast::Receiver<()> {
    online_channel().subscribe()
}

pub fn notify_online() {
    let _ = online_channel().send(());
}

pub fn set_path_online(online: bool) {
    let was_offline = PATH_OFFLINE.swap(!online, Ordering::Relaxed);
    if online && was_offline {
        tracing::info!("wake: network path restored");
        notify_online();
    } else if !online && !was_offline {
        tracing::info!("wake: network path lost; parking reconnect backoffs");
    }
}

pub fn path_is_offline() -> bool {
    PATH_OFFLINE.load(Ordering::Relaxed)
}

fn resting() -> &'static watch::Sender<bool> {
    RESTING.get_or_init(|| watch::channel(false).0)
}

pub fn set_resting(rest: bool) {
    let was = resting().send_replace(rest);
    if was && !rest {
        notify_online();
    }
}

pub fn is_resting() -> bool {
    *resting().borrow()
}

pub async fn until_resting() {
    let _ = resting().subscribe().wait_for(|rest| *rest).await.is_ok();
}

pub async fn until_awake() {
    let _ = resting().subscribe().wait_for(|rest| !*rest).await.is_ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn beats_fall_on_the_wall_clock_grid() {
        for period in [Duration::from_secs(10), Duration::from_secs(15)] {
            let at = next_beat(period);
            let wait = at - tokio::time::Instant::now();
            assert!(
                wait >= Duration::from_millis(99) && wait <= period + Duration::from_millis(100)
            );
            let wall = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                + wait;
            let off = (wall.as_millis() % period.as_millis()) as i64;
            let off = off.min(period.as_millis() as i64 - off);
            assert!(off < 20, "{period:?} beat {off} ms off the grid");
        }
    }
}
