use zeron_engine::{Engine, EngineConfig, HarnessId};

#[tokio::test]
async fn the_restart_hook_reaches_the_live_engine_and_holds_none_after() {
    let dir = tempfile::tempdir().unwrap();
    let config = EngineConfig {
        data_dir: dir.path().to_path_buf(),
        ipc_port: 0,
        default_harness: HarnessId::Mock,
    };
    let runtime = Engine::assemble_runtime(&config).await.unwrap();
    let store = runtime.core().doc_host.store().clone();
    let retired = runtime.core().doc_host.retirement_probe();

    assert!(!store.snapshot_deltas_stopped());
    zeron_update::run_before_restart();
    assert!(
        store.snapshot_deltas_stopped(),
        "the hook prepared the running engine's store"
    );

    runtime.shutdown().await;
    drop(runtime);
    for _ in 0..500 {
        if retired() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(retired(), "the hook (or anything else) kept the engine alive");
    zeron_update::run_before_restart();
}
