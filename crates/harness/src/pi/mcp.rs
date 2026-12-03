//! Load the existing Zeron delegation tools into this Pi process only.
//!
//! Each MCP attachment's configuration (including any scoped gateway bearer
//! token or server environment) is written to its own owner-only (`0600`) file
//! inside the run's private (`0700`) scratch directory and referenced directly
//! by its own generated extension module — NEVER placed into Pi's process
//! environment, so neither sibling MCP attachments nor Pi's shell tools inherit
//! other attachments' credentials.
use std::io::Write as _;
use std::path::Path;

use crate::{HarnessError, process::Command, scratch::ScratchDir};

/// Sentinel in `mcp.mjs` replaced with each attachment's private JSON config path.
const CONFIG_FILE_SENTINEL: &str = "const CONFIG_FILE = null;";

fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.flush()
}

fn write_attachment(
    scratch: &ScratchDir,
    index: usize,
    config: &zeron_proto::McpServer,
) -> Result<std::path::PathBuf, HarnessError> {
    let suffix = if index == 0 {
        String::new()
    } else {
        format!("-{index}")
    };
    let config_path = scratch.path().join(format!("zeron-mcp{suffix}.json"));
    let config_json = serde_json::to_vec(config).expect("serializable MCP config");
    write_private_file(&config_path, &config_json)?;

    let config_path_literal = serde_json::to_string(&config_path.to_string_lossy())
        .expect("serializable config path");
    let template = include_str!("mcp.mjs");
    debug_assert!(template.contains(CONFIG_FILE_SENTINEL));
    let source = template.replacen(
        CONFIG_FILE_SENTINEL,
        &format!("const CONFIG_FILE = {config_path_literal};"),
        1,
    );
    let extension = scratch.path().join(format!("zeron-mcp{suffix}.mjs"));
    write_private_file(&extension, source.as_bytes())?;
    Ok(extension)
}

/// Configure Zeron's own server plus any native external/plugin servers
/// ([`zeron_proto::RunRequest::extra_mcp`]) as private per-attachment Pi
/// extensions. Returns `None` when there is no server at all.
pub(super) fn configure_all(
    cmd: &mut Command,
    mcp: Option<&zeron_proto::McpServer>,
    extras: &[zeron_proto::McpServer],
) -> Result<Option<ScratchDir>, HarnessError> {
    let mut servers = mcp.into_iter().chain(extras).peekable();
    if servers.peek().is_none() {
        return Ok(None);
    }
    let scratch = ScratchDir::new("pi-mcp")?;
    for (index, config) in servers.enumerate() {
        let extension = write_attachment(&scratch, index, config)?;
        cmd.arg("--extension").arg(extension);
    }
    Ok(Some(scratch))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn configure_all_loads_one_private_file_backed_bridge_per_server_without_env_leaks() {
        assert!(
            include_str!("mcp.mjs").contains(CONFIG_FILE_SENTINEL),
            "the bridge defines the private CONFIG_FILE sentinel"
        );
        assert!(
            !include_str!("mcp.mjs").contains("ZERON_PI_MCP"),
            "the bridge must never read credentials from Pi's shared process.env"
        );
        let zeron = zeron_proto::McpServer {
            name: "zeron".into(),
            command: "/opt/zeron/zeron".into(),
            args: vec!["mcp-proxy".into()],
            env: [("ZERON_MCP_TOKEN".into(), "tok-zeron-secret".into())]
                .into_iter()
                .collect(),
            http: None,
        };
        let extra = zeron_proto::McpServer {
            name: "linear".into(),
            command: "/opt/zeron/zeron".into(),
            args: vec!["mcp-proxy".into()],
            env: [("ZERON_MCP_TOKEN".into(), "tok-linear-secret".into())]
                .into_iter()
                .collect(),
            http: None,
        };
        let mut cmd = Command::new("pi");
        let scratch = configure_all(&mut cmd, Some(&zeron), std::slice::from_ref(&extra))
            .unwrap()
            .expect("two servers");
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args.iter().filter(|a| *a == "--extension").count(), 2);

        // Pi's process environment MUST NOT carry any attachment configs or bearer tokens.
        for (k, v) in cmd.as_std().get_envs() {
            let key = k.to_string_lossy();
            let val = v.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            assert!(!key.contains("ZERON_PI_MCP"), "unexpected env var {key}");
            assert!(!val.contains("tok-zeron-secret"), "token leaked into env {key}");
            assert!(!val.contains("tok-linear-secret"), "token leaked into env {key}");
        }

        // Each attachment has its own 0600 JSON config file and its extension points ONLY to it.
        let cfg0_path = scratch.path().join("zeron-mcp.json");
        let cfg1_path = scratch.path().join("zeron-mcp-1.json");
        assert_eq!(std::fs::metadata(&cfg0_path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&cfg1_path).unwrap().permissions().mode() & 0o777, 0o600);
        let first: zeron_proto::McpServer =
            serde_json::from_slice(&std::fs::read(&cfg0_path).unwrap()).unwrap();
        assert_eq!(first, zeron);
        let second: zeron_proto::McpServer =
            serde_json::from_slice(&std::fs::read(&cfg1_path).unwrap()).unwrap();
        assert_eq!(second, extra);

        let ext0 = std::fs::read_to_string(scratch.path().join("zeron-mcp.mjs")).unwrap();
        let ext1 = std::fs::read_to_string(scratch.path().join("zeron-mcp-1.mjs")).unwrap();
        assert!(ext0.contains("zeron-mcp.json"));
        assert!(!ext0.contains("zeron-mcp-1.json"));
        assert!(!ext0.contains("tok-zeron-secret"));
        assert!(!ext0.contains("tok-linear-secret"));
        assert!(ext1.contains("zeron-mcp-1.json"));
        assert!(!ext1.contains("zeron-mcp.json"));
        assert!(!ext1.contains("tok-zeron-secret"));
        assert!(!ext1.contains("tok-linear-secret"));

        let mut bare = Command::new("pi");
        assert!(configure_all(&mut bare, None, &[]).unwrap().is_none());
        assert_eq!(bare.as_std().get_args().count(), 0);
    }
}
