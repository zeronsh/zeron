//! Exercises the real OMP adapter, session engine, panel chip references and
//! child documents using the benign native RPC test executable (no provider).
//! cargo build -p zeron-harness --features native-fixture --bin harness-omp-fixture
//! ZERON_OMP_WORKER_FIXTURE=<absolute path to that binary> cargo test -p zeron-engine --test omp_worker_documents -- --ignored
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};
use zeron_doc::{MessagePart, SubagentStatus};
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_harness::OmpHarness;
use zeron_proto::{HarnessId, RunRequest, ToolCall};
fn lanes(core: &EngineCore, chat: &str) -> BTreeMap<String, (String, SubagentStatus)> {
    core.doc_host
        .open(chat)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap()
        .into_iter()
        .flat_map(|m| m.parts)
        .filter_map(|p| match p {
            MessagePart::Tool {
                call:
                    ToolCall::Unknown {
                        name,
                        input: Some(input),
                    },
                subagent_ref: Some(r),
                subagent_status: Some(status),
                ..
            } if input["subagent_type"] == "Reviewer" => {
                // The document deliberately drops raw worker/tool inputs. Assert
                // against the title and role actually visible in the native UI.
                Some((
                    name.strip_prefix("Agent: Reviewer · ")?.to_owned(),
                    (r, status),
                ))
            }
            _ => None,
        })
        .collect()
}
fn verify(core: &EngineCore, chat: &str) -> bool {
    let rows = lanes(core, chat);
    if rows.len() != 2 {
        return false;
    }
    for (id, want, state) in [
        ("Alfa", "first", SubagentStatus::Done),
        ("Beta", "second", SubagentStatus::Failed),
    ] {
        let Some((doc, status)) = rows.get(id) else {
            return false;
        };
        if *status != state {
            return false;
        }
        let parts = core
            .doc_host
            .open(doc)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap()
            .into_iter()
            .flat_map(|e| e.parts);
        let text: String = parts
            .filter_map(|p| match p {
                MessagePart::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        if text != want {
            return false;
        }
    }
    true
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires locally built harness-omp-fixture; no real provider, device, or credentials"]
async fn parallel_omp_child_documents_survive_a_complete_engine_restart() {
    let exe = std::env::var_os("ZERON_OMP_WORKER_FIXTURE")
        .expect("set absolute ZERON_OMP_WORKER_FIXTURE");
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let core = |registered: bool| {
        let registry = HarnessRegistry::new();
        if registered {
            registry.register(Arc::new(
                OmpHarness::new()
                    .with_executable(Path::new(&exe))
                    .with_agent_dir(dir.path().join("agent"))
                    .with_session_store(dir.path().join("index")),
            ));
        }
        EngineCore::assemble(&data, Arc::new(registry), HarnessId::Omp, None).unwrap()
    };
    let chat = "chat-omp-workers";
    let first = core(true);
    let request: RunRequest = serde_json::from_value(
        serde_json::json!({"prompt":"worker-demo","cwd":work,"sandbox":"workspace-write"}),
    )
    .unwrap();
    first
        .sessions
        .dispatch(chat, HarnessId::Omp, request, None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while !verify(&first, chat) {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("two isolated child docs with terminal states");
    let before = lanes(&first, chat);
    first.shutdown().await;
    drop(first);
    let reopened = core(false);
    assert_eq!(lanes(&reopened, chat), before);
    assert!(
        verify(&reopened, chat),
        "reopening finished transcripts needs no OMP process"
    );
    reopened.shutdown().await;
}
