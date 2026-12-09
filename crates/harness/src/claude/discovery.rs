use crate::HarnessError;
use serde_json::Value;
use std::{future::Future, time::Duration};
use tokio::time::Instant;

#[derive(Default)]
pub(super) struct InitializeCache {
    state: tokio::sync::Mutex<State>,
}
#[derive(Default)]
struct State {
    context: Option<[u8; 32]>,
    completed_at: Option<Instant>,
    response: Option<Result<Value, String>>,
}
impl InitializeCache {
    #[cfg(test)]
    pub(super) async fn get<F, Fut>(
        &self,
        context: impl Fn() -> Result<[u8; 32], HarnessError>,
        probe: F,
    ) -> Result<Value, HarnessError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Value, HarnessError>>,
    {
        let key = context()?;
        self.get_async(key, || std::future::ready(context()), probe)
            .await
    }

    pub(super) async fn get_async<F, Fut, K, KFut>(
        &self,
        key: [u8; 32],
        recheck: K,
        probe: F,
    ) -> Result<Value, HarnessError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Value, HarnessError>>,
        K: Fn() -> KFut,
        KFut: Future<Output = Result<[u8; 32], HarnessError>>,
    {
        let requested_at = Instant::now();
        let waited = self.state.try_lock().is_err();
        let mut state = self.state.lock().await;
        let prechecked = waited || state.context.is_some();
        if prechecked && !matches!(recheck().await, Ok(next) if next == key) {
            return Err(HarnessError::Protocol(
                "Claude credentials changed during initialize; retry".into(),
            ));
        }
        if state.context == Some(key)
            && let (Some(at), Some(response)) = (state.completed_at, &state.response)
            && (at >= requested_at || (response.is_ok() && at.elapsed() < Duration::from_secs(120)))
        {
            return response.clone().map_err(HarnessError::Protocol);
        }
        if state.context != Some(key) {
            *state = State {
                context: Some(key),
                ..Default::default()
            };
        }
        let response = probe().await.map_err(|error| error.to_string());
        if !matches!(recheck().await, Ok(next) if next == key) {
            *state = State::default();
            return Err(HarnessError::Protocol(
                "Claude credentials changed during initialize; retry".into(),
            ));
        }
        state.completed_at = Some(Instant::now());
        state.response = Some(response.clone());
        response.map_err(HarnessError::Protocol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    #[tokio::test(start_paused = true)]
    async fn initialize_coalesces_expires_and_invalidates_with_credentials() {
        let cache = InitializeCache::default();
        let calls = AtomicUsize::new(0);
        let probe = || async {
            calls.fetch_add(1, Relaxed);
            tokio::time::sleep(Duration::from_millis(1)).await;
            Ok(serde_json::json!({"models":[],"commands":[]}))
        };
        let results =
            futures::future::join_all((0..10).map(|_| cache.get(|| Ok([1; 32]), probe))).await;
        assert!(results.iter().all(Result::is_ok));
        assert_eq!(calls.load(Relaxed), 1);
        tokio::time::advance(Duration::from_secs(119)).await;
        cache.get(|| Ok([1; 32]), probe).await.unwrap();
        assert_eq!(calls.load(Relaxed), 1);
        tokio::time::advance(Duration::from_secs(2)).await;
        cache.get(|| Ok([1; 32]), probe).await.unwrap();
        assert_eq!(calls.load(Relaxed), 2);
        cache.get(|| Ok([2; 32]), probe).await.unwrap();
        assert_eq!(calls.load(Relaxed), 3);
    }
    #[tokio::test]
    async fn failed_initialize_retries_and_raced_login_is_not_cached() {
        let cache = InitializeCache::default();
        assert!(
            cache
                .get(
                    || Ok([1; 32]),
                    || async { Err(HarnessError::Protocol("offline".into())) }
                )
                .await
                .is_err()
        );
        assert!(
            cache
                .get(|| Ok([1; 32]), || async { Ok(Value::Null) })
                .await
                .is_ok()
        );
        let key = AtomicUsize::new(2);
        assert!(
            cache
                .get(
                    || Ok([key.load(Relaxed) as u8; 32]),
                    || async {
                        key.store(3, Relaxed);
                        Ok(Value::Null)
                    }
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn queued_initialize_hit_revalidates_credentials_without_clearing_newer_cache() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU8, Ordering::SeqCst};

        let cache = Arc::new(InitializeCache::default());
        let active = Arc::new(AtomicU8::new(1));
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();

        let first = tokio::spawn({
            let cache = cache.clone();
            let active = active.clone();
            async move {
                cache
                    .get_async(
                        [1; 32],
                        || {
                            let active = active.clone();
                            async move {
                                let cur = active.swap(2, SeqCst);
                                Ok([cur; 32])
                            }
                        },
                        || async move {
                            let _ = entered_tx.send(());
                            let _ = release_rx.await;
                            Ok(serde_json::json!({"commands":["from-a"]}))
                        },
                    )
                    .await
            }
        });
        entered_rx.await.unwrap();

        let queued = tokio::spawn({
            let cache = cache.clone();
            let active = active.clone();
            async move {
                cache
                    .get_async(
                        [1; 32],
                        || {
                            let active = active.clone();
                            async move { Ok([active.load(SeqCst); 32]) }
                        },
                        || async { Ok(serde_json::json!({"commands":["unexpected"]})) },
                    )
                    .await
            }
        });
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        let _ = release_tx.send(());
        assert_eq!(first.await.unwrap().unwrap()["commands"][0], "from-a");
        let queued_result = queued.await.unwrap();
        assert!(
            queued_result.is_err(),
            "queued caller carrying stale key A must not receive A's cache hit after switching to B"
        );

        let b_res = cache
            .get_async(
                [2; 32],
                || async { Ok([2; 32]) },
                || async { Ok(serde_json::json!({"commands":["from-b"]})) },
            )
            .await
            .unwrap();
        assert_eq!(b_res["commands"][0], "from-b");
        let stale_after_b = cache
            .get_async(
                [1; 32],
                || async { Ok([2; 32]) },
                || async { Ok(serde_json::json!({"commands":["stale"]})) },
            )
            .await;
        assert!(stale_after_b.is_err());
        let b_cached = cache
            .get_async(
                [2; 32],
                || async { Ok([2; 32]) },
                || async { panic!("newer context B cache entry must stay intact") },
            )
            .await
            .unwrap();
        assert_eq!(b_cached["commands"][0], "from-b");
    }
}
