//! `createChat` answers with the device that hosts the new chat, so a client's
//! first send can upload its files there before its chat list has the row.

use std::sync::Arc;

use serde_json::json;
use zeron_engine::{EngineCore, HarnessRegistry};
use zeron_proto::HarnessId;

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_made_in_a_project_names_the_projects_device() {
    let tmp = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        &tmp.path().join("data"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let rpc = zeron_rpc::memory_client(core.rpc_service());
    rpc.call(
        zeron_rpc::methods::MUTATE,
        json!({ "op": "createSpace", "spaceId": "space-r", "deviceId": "desktop-r", "path": "/work/r" }),
    )
    .await
    .expect("createSpace");

    let reply = rpc
        .call(
            zeron_rpc::methods::MUTATE,
            json!({ "op": "createChat", "chatId": "chat-r", "spaceId": "space-r" }),
        )
        .await
        .expect("createChat");

    assert_eq!(reply["ok"], true);
    assert_eq!(reply["deviceId"], "desktop-r", "the project's device hosts the chat");
    assert_eq!(reply["cwd"], "/work/r");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_made_on_a_device_names_it() {
    let tmp = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        &tmp.path().join("data"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let rpc = zeron_rpc::memory_client(core.rpc_service());

    let reply = rpc
        .call(
            zeron_rpc::methods::MUTATE,
            json!({ "op": "createChat", "chatId": "chat-d", "deviceId": core.device_id, "cwd": "/tmp" }),
        )
        .await
        .expect("createChat");

    assert_eq!(reply["deviceId"], json!(core.device_id));
}
