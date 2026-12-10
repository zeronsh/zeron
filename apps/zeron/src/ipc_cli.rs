pub async fn direct_token(
    command: zeron_cli::DirectTokenCommand,
    port: u16,
    data_dir: &std::path::Path,
) -> anyhow::Result<()> {
    use zeron_cli::DirectTokenCommand::{Issue, Revoke};
    let method = match command {
        Issue => zeron_rpc::direct::ISSUE_TOKEN,
        Revoke => zeron_rpc::direct::REVOKE_TOKEN,
    };
    let client = zeron_rpc::connect_ipc(port, Some(data_dir)).await?;
    let reply = client.call(method, serde_json::json!({})).await?;
    if matches!(command, Issue) {
        let token = reply["token"].as_str().ok_or_else(|| anyhow::anyhow!("Engine did not return a direct token"))?;
        println!("{token}");
    }
    Ok(())
}

pub async fn status(port: u16, data_dir: &std::path::Path) -> anyhow::Result<()> {
    println!("Data dir: {}", data_dir.display());
    println!("Mode:     local only");
    let Some(pid) = zeron_engine::InstanceLock::holder(data_dir) else {
        println!("Engine:   not running");
        return Ok(());
    };
    println!("Engine:   running (pid {pid})");
    let client = zeron_rpc::connect_ipc(port, Some(data_dir)).await?;
    let info: zeron_proto::EngineInfo = client
        .call_as(zeron_rpc::methods::ENGINE_INFO, serde_json::json!({}))
        .await?;
    println!("IPC:      connected to 127.0.0.1:{port}");
    println!("Device:   {}", info.device_id);
    Ok(())
}
