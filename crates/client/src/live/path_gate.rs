use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

pub(crate) const FIRST_REPORT_PATIENCE: Duration = Duration::from_secs(1);
pub(crate) const OFFLINE_SAFETY: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(crate) struct PathGate {
    path: watch::Receiver<Option<bool>>,
    started: Instant,
}

impl PathGate {
    pub(crate) fn new(path: watch::Receiver<Option<bool>>, started: Instant) -> Self {
        Self { path, started }
    }

    pub(crate) async fn ready(&self) {
        let mut path = self.path.clone();
        let unreported = path.borrow().is_none();
        if unreported {
            let first = self.started + FIRST_REPORT_PATIENCE;
            let _ = tokio::time::timeout_at(first, path.wait_for(Option::is_some))
                .await
                .map(|seen| seen.is_ok());
        }
        let offline = *path.borrow() == Some(false);
        if offline {
            let _ = tokio::time::timeout(OFFLINE_SAFETY, path.wait_for(|p| *p == Some(true)))
                .await
                .map(|seen| seen.is_ok());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn waited(gate: &PathGate) -> Duration {
        let start = Instant::now();
        gate.ready().await;
        start.elapsed()
    }

    #[tokio::test(start_paused = true)]
    async fn a_connect_waits_for_the_first_report_and_no_longer() {
        let (tx, rx) = watch::channel(None);
        let gate = PathGate::new(rx, Instant::now());
        tx.send_replace(Some(true));
        assert_eq!(waited(&gate).await, Duration::ZERO);

        let (tx, rx) = watch::channel(None);
        let gate = PathGate::new(rx, Instant::now());
        let report = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            tx.send_replace(Some(true));
            tx
        });
        assert_eq!(waited(&gate).await, Duration::from_millis(100));
        drop(report.await);

        let (_tx, rx) = watch::channel(None);
        let gate = PathGate::new(rx, Instant::now());
        assert_eq!(waited(&gate).await, FIRST_REPORT_PATIENCE);
    }

    #[tokio::test(start_paused = true)]
    async fn offline_parks_until_the_network_returns_or_the_safety_timer() {
        let (tx, rx) = watch::channel(Some(false));
        let gate = PathGate::new(rx, Instant::now());
        let back = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(7)).await;
            tx.send_replace(Some(true));
            tx
        });
        assert_eq!(waited(&gate).await, Duration::from_secs(7));
        drop(back.await);

        let (_tx, rx) = watch::channel(Some(false));
        let gate = PathGate::new(rx, Instant::now());
        assert_eq!(waited(&gate).await, OFFLINE_SAFETY, "a wrong monitor can't silence it");
    }
}
