use crate::{HarnessError, ModelContext};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use zeron_proto::HarnessId;

pub(crate) fn root(variable: &str, fallback: PathBuf) -> PathBuf {
    std::env::var_os(variable)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or(fallback)
}

pub(crate) fn context(
    id: HarnessId,
    binary: &Path,
    extra: &[PathBuf],
) -> Result<ModelContext, HarnessError> {
    let home = crate::executable::home_or_current_dir();
    let files = match id {
        HarnessId::Codex => vec![root("CODEX_HOME", home.join(".codex")).join("auth.json")],
        HarnessId::ClaudeCode => {
            let root = root("CLAUDE_CONFIG_DIR", home.join(".claude"));
            vec![root.join("settings.json")]
        }
        HarnessId::Cursor => vec![home.join(".cursor/sdk/auth.json")],
        HarnessId::Fx => vec![
            home.join(".fx/auth.json"),
            home.join(".fx/settings.json"),
            home.join(".fx/api-key"),
            home.join(".fx/chatgpt-auth.json"),
            home.join(".fx/grok-auth.json"),
        ],
        HarnessId::Opencode => {
            let data = root("XDG_DATA_HOME", home.join(".local/share"));
            let config = root("XDG_CONFIG_HOME", home.join(".config"));
            let cwd = std::env::current_dir()?;
            let mut files = vec![
                data.join("opencode/auth.json"),
                config.join("opencode/opencode.json"),
                config.join("opencode/opencode.jsonc"),
            ];
            for dir in cwd.ancestors() {
                for name in [
                    "opencode.json",
                    "opencode.jsonc",
                    ".opencode/opencode.json",
                    ".opencode/opencode.jsonc",
                ] {
                    files.push(dir.join(name));
                }
            }
            if let Some(path) = std::env::var_os("OPENCODE_CONFIG") {
                files.push(path.into());
            }
            files
        }
        HarnessId::Grok => {
            let root = root("GROK_HOME", home.join(".grok"));
            vec![root.join("auth.json"), root.join("config.toml")]
        }
        HarnessId::Hermes => {
            let root = root("HERMES_HOME", home.join(".hermes"));
            vec![
                root.join("auth.json"),
                root.join(".env"),
                root.join("config.yaml"),
            ]
        }
        HarnessId::Pi => {
            vec![root("PI_CODING_AGENT_DIR", home.join(".pi/agent")).join("auth.json")]
        }
        HarnessId::Antigravity => match crate::acp::antigravity_home() {
            Ok(root) => {
                let acp = root.join("antigravity-acp");
                vec![
                    acp.join("acp_business_token.json"),
                    acp.join("settings.json"),
                ]
            }
            Err(_) => vec![],
        },
        HarnessId::Devin => {
            let data = root("XDG_DATA_HOME", home.join(".local/share"));
            let mut files = vec![data.join("devin/credentials.toml")];
            if cfg!(target_os = "macos") {
                files.push(home.join("Library/Application Support/devin/credentials.toml"));
            }
            if cfg!(windows) {
                files.push(
                    root("APPDATA", home.join("AppData/Roaming")).join("devin/credentials.toml"),
                );
            }
            files
        }
        _ => vec![],
    };
    let binary = binary
        .canonicalize()
        .unwrap_or_else(|_| binary.to_path_buf());
    let version = crate::executable::binary_version(&binary).map(|v| v.to_string());
    let mut hash = Sha256::new();
    field(&mut hash, binary.as_os_str().as_encoded_bytes());
    field(
        &mut hash,
        version.as_deref().unwrap_or("unknown").as_bytes(),
    );
    if let Ok(metadata) = binary.metadata() {
        field(
            &mut hash,
            format!("{:?}:{}", metadata.modified().ok(), metadata.len()).as_bytes(),
        );
    }
    hash_files(&mut hash, files.iter().chain(extra))?;
    if id == HarnessId::ClaudeCode {
        let env_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let config_file = match &env_dir {
            Some(dir) => dir.join(".claude.json"),
            None => home.join(".claude.json"),
        };
        let creds_dir = env_dir.unwrap_or_else(|| home.join(".claude"));
        hash_claude_auth(&mut hash, &creds_dir.join(".credentials.json"), &config_file)?;
    }
    if id == HarnessId::Antigravity
        && let Ok(root) = crate::acp::antigravity_home()
    {
        hash_antigravity_oauth(&mut hash, &root.join("antigravity-acp"))?;
    }
    let prefixes: &[&str] = match id {
        HarnessId::Codex => &["CODEX_", "OPENAI_"],
        HarnessId::ClaudeCode => &["CLAUDE_", "ANTHROPIC_", "AWS_"],
        HarnessId::Opencode => &["OPENCODE_", "OPENAI_", "ANTHROPIC_", "GOOGLE_"],
        HarnessId::Grok => &["GROK_", "XAI_"],
        HarnessId::Hermes => &["HERMES_", "OPENAI_", "ANTHROPIC_"],
        HarnessId::Pi => &["PI_", "OPENAI_", "ANTHROPIC_"],
        HarnessId::Devin => &["DEVIN_"],
        HarnessId::Antigravity => &["GEMINI_", "GOOGLE_"],
        HarnessId::Cursor => &["CURSOR_"],
        HarnessId::Fx => &["FX_", "AI_GATEWAY_", "OPENAI_", "ANTHROPIC_"],
        _ => &[],
    };
    let mut env: Vec<_> = std::env::vars_os()
        .filter(|(key, _)| {
            prefixes
                .iter()
                .any(|prefix| key.to_string_lossy().starts_with(prefix))
        })
        .collect();
    env.sort();
    for (key, value) in env {
        field(&mut hash, key.as_encoded_bytes());
        field(&mut hash, value.as_encoded_bytes());
    }
    crate::catalog_env::hash_into(&mut hash, id);
    Ok(ModelContext {
        hash: format!("{:x}", hash.finalize()),
        binary_path: binary,
        binary_version: version,
    })
}

fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}
fn hash_files<'a>(
    hash: &mut Sha256,
    files: impl Iterator<Item = &'a PathBuf>,
) -> Result<(), HarnessError> {
    for path in files {
        field(hash, path.as_os_str().as_encoded_bytes());
        match crate::bounded_file::read(path, MAX_HASHED_FILE) {
            Ok(bytes) => {
                hash.update([1]);
                field(hash, &bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => hash.update([0]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::InvalidInput | std::io::ErrorKind::FileTooLarge
                ) =>
            {
                hash.update([2]);
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

const CLAUDE_VOLATILE_CREDENTIAL_KEYS: &[&str] = &[
    "claudeAiOauth",
    "trustedDeviceToken",
    "mcpOAuth",
    "mcpOAuthClientConfig",
    "mcpXaaIdp",
    "mcpXaaIdpConfig",
    "pluginSecrets",
];

fn hash_claude_auth(
    hash: &mut Sha256,
    creds_file: &Path,
    config_file: &Path,
) -> Result<(), HarnessError> {
    field(hash, b"claude-auth-identity");
    field(hash, config_file.as_os_str().as_encoded_bytes());
    let mut config_account_uuid: Option<String> = None;
    let mut config_email: Option<String> = None;
    let mut config_org_uuid: Option<String> = None;
    match crate::bounded_file::read(config_file, MAX_HASHED_FILE) {
        Ok(bytes) => {
            if let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&bytes)
                && let Some(oauth) = doc
                    .get("oauthAccount")
                    .and_then(serde_json::Value::as_object)
            {
                hash.update([1]);
                config_account_uuid = oauth
                    .get("accountUuid")
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                config_email = oauth
                    .get("emailAddress")
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                config_org_uuid = oauth
                    .get("organizationUuid")
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                for key in [
                    "accountUuid",
                    "emailAddress",
                    "organizationUuid",
                    "organizationType",
                    "organizationRateLimitTier",
                ] {
                    if let Some(value) = oauth.get(key).and_then(serde_json::Value::as_str) {
                        hash.update([1]);
                        field(hash, key.as_bytes());
                        field(hash, value.as_bytes());
                    } else {
                        hash.update([0]);
                    }
                }
            } else {
                hash.update([0]);
            }
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::InvalidInput
                    | std::io::ErrorKind::FileTooLarge
            ) =>
        {
            hash.update([0]);
        }
        Err(e) => return Err(e.into()),
    }
    field(hash, creds_file.as_os_str().as_encoded_bytes());
    match crate::bounded_file::read(creds_file, MAX_HASHED_FILE) {
        Ok(bytes) => {
            if let Ok(serde_json::Value::Object(map)) =
                serde_json::from_slice::<serde_json::Value>(&bytes)
            {
                hash.update([1]);
                match map.get("claudeAiOauth") {
                    Some(serde_json::Value::Object(oauth)) => {
                        hash.update([1]);
                        let has_access = oauth
                            .get("accessToken")
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|s| !s.is_empty());
                        hash.update([u8::from(has_access)]);
                        let cred_uuid = oauth
                            .get("accountUuid")
                            .or_else(|| oauth.get("account_uuid"))
                            .and_then(serde_json::Value::as_str)
                            .filter(|s| !s.is_empty());
                        let cred_email = oauth
                            .get("emailAddress")
                            .or_else(|| oauth.get("email"))
                            .and_then(serde_json::Value::as_str)
                            .filter(|s| !s.is_empty());
                        let cred_org = oauth
                            .get("organizationUuid")
                            .or_else(|| oauth.get("organization_uuid"))
                            .and_then(serde_json::Value::as_str)
                            .filter(|s| !s.is_empty());
                        let org_ok = match (cred_org, config_org_uuid.as_deref()) {
                            (Some(a), Some(b)) => a == b,
                            _ => true,
                        };
                        let ownership_verified = org_ok
                            && match (cred_uuid, cred_email) {
                                (Some(u), Some(e)) => {
                                    config_account_uuid.as_deref() == Some(u)
                                        && config_email
                                            .as_deref()
                                            .is_some_and(|ce| ce.eq_ignore_ascii_case(e))
                                }
                                (Some(u), None) => config_account_uuid.as_deref() == Some(u),
                                (None, Some(e)) => {
                                    config_account_uuid.is_none()
                                        && config_email
                                            .as_deref()
                                            .is_some_and(|ce| ce.eq_ignore_ascii_case(e))
                                }
                                (None, None) => false,
                            };
                        hash.update([u8::from(ownership_verified)]);
                        if !ownership_verified {
                            for key in ["refreshToken", "accessToken"] {
                                if let Some(value) = oauth
                                    .get(key)
                                    .and_then(serde_json::Value::as_str)
                                    .filter(|s| !s.is_empty())
                                {
                                    hash.update([1]);
                                    field(hash, key.as_bytes());
                                    field(hash, value.as_bytes());
                                } else {
                                    hash.update([0]);
                                }
                            }
                        }
                        for key in [
                            "subscriptionType",
                            "rateLimitTier",
                            "accountUuid",
                            "organizationUuid",
                        ] {
                            if let Some(value) =
                                oauth.get(key).and_then(serde_json::Value::as_str)
                            {
                                hash.update([1]);
                                field(hash, key.as_bytes());
                                field(hash, value.as_bytes());
                            } else {
                                hash.update([0]);
                            }
                        }
                        let mut scopes: Vec<&str> = oauth
                            .get("scopes")
                            .and_then(serde_json::Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(serde_json::Value::as_str)
                            .collect();
                        scopes.sort_unstable();
                        field(hash, &(scopes.len() as u64).to_le_bytes());
                        for scope in scopes {
                            field(hash, scope.as_bytes());
                        }
                    }
                    Some(other) => {
                        hash.update([2]);
                        let encoded = other.to_string();
                        field(hash, encoded.as_bytes());
                    }
                    None => hash.update([0]),
                }
                let mut extra: Vec<(&str, &serde_json::Value)> = map
                    .iter()
                    .filter(|(k, _)| !CLAUDE_VOLATILE_CREDENTIAL_KEYS.contains(&k.as_str()))
                    .map(|(k, v)| (k.as_str(), v))
                    .collect();
                extra.sort_unstable_by_key(|(k, _)| *k);
                field(hash, &(extra.len() as u64).to_le_bytes());
                for (k, v) in extra {
                    field(hash, k.as_bytes());
                    let encoded = v.to_string();
                    field(hash, encoded.as_bytes());
                }
            } else {
                hash.update([2]);
                field(hash, &bytes);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => hash.update([0]),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::InvalidInput | std::io::ErrorKind::FileTooLarge
            ) =>
        {
            hash.update([3]);
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

fn hash_antigravity_oauth(hash: &mut Sha256, acp_dir: &Path) -> Result<(), HarnessError> {
    field(hash, b"antigravity-oauth-identity");
    let candidates = [
        acp_dir.join("antigravity-oauth-token"),
        acp_dir.join("acp_token.json"),
    ];
    let mut fallback_raw: Option<Vec<u8>> = None;
    for path in &candidates {
        match crate::bounded_file::read(path, MAX_HASHED_FILE) {
            Ok(bytes) => {
                if let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    let refresh = doc
                        .pointer("/token/refresh_token")
                        .or_else(|| doc.get("refresh_token"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty());
                    if let Some(rt) = refresh {
                        hash.update([1]);
                        field(hash, b"rt");
                        field(hash, rt.as_bytes());
                        return Ok(());
                    }
                    let access = doc
                        .pointer("/token/access_token")
                        .or_else(|| doc.get("access_token"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty());
                    if let Some(at) = access {
                        hash.update([2]);
                        field(hash, b"at");
                        field(hash, at.as_bytes());
                        return Ok(());
                    }
                }
                if fallback_raw.is_none() {
                    fallback_raw = Some(bytes);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::InvalidInput | std::io::ErrorKind::FileTooLarge
                ) =>
            {
                hash.update([4]);
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        }
    }
    if let Some(raw) = fallback_raw {
        hash.update([3]);
        field(hash, &raw);
    } else {
        hash.update([0]);
    }
    Ok(())
}

const MAX_HASHED_FILE: u64 = 16 * 1024 * 1024;

impl ModelContext {
    pub(crate) fn key(&self) -> [u8; 32] {
        Sha256::digest(self.hash.as_bytes()).into()
    }
    pub(crate) fn log(&self) {
        tracing::info!(binary_path = %self.binary_path.display(), binary_version = self.binary_version.as_deref().unwrap_or("unknown"), "Model discovery binary");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn content_changes_and_missing_files_invalidate_without_exposing_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("auth.json");
        let key = || {
            let mut hash = Sha256::new();
            hash_files(&mut hash, std::iter::once(&file)).unwrap();
            format!("{:x}", hash.finalize())
        };
        let missing = key();
        std::fs::write(&file, "account-one").unwrap();
        let first = key();
        std::fs::write(&file, "account-two").unwrap();
        assert_ne!(first, key());
        assert_ne!(missing, first);
        assert!(!first.contains("account"));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(key(), missing);
    }

    #[test]
    fn antigravity_oauth_hash_is_stable_across_migration_and_access_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let key = || {
            let mut hash = Sha256::new();
            hash_antigravity_oauth(&mut hash, dir.path()).unwrap();
            format!("{:x}", hash.finalize())
        };
        let signed_out = key();

        std::fs::write(
            dir.path().join("acp_token.json"),
            r#"{"refresh_token":"1//acct-a","access_token":"ya29.old","client_id":"cid"}"#,
        )
        .unwrap();
        let legacy_a = key();
        assert_ne!(legacy_a, signed_out);

        std::fs::write(
            dir.path().join("antigravity-oauth-token"),
            r#"{"token":{"refresh_token":"1//acct-a","access_token":"expired","expiry":"2020-01-01T00:00:00Z"},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert_eq!(key(), legacy_a, "migration must keep same account hash");

        std::fs::write(
            dir.path().join("antigravity-oauth-token"),
            r#"{"token":{"refresh_token":"1//acct-a","access_token":"ya29.fresh","expiry":"2099-01-01T00:00:00Z"},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert_eq!(key(), legacy_a, "access_token refresh must keep same hash");

        std::fs::write(
            dir.path().join("antigravity-oauth-token"),
            r#"{"token":{"refresh_token":"1//acct-b","access_token":"ya29.b","expiry":"2099-01-01T00:00:00Z"},"auth_method":"consumer"}"#,
        )
        .unwrap();
        assert_ne!(key(), legacy_a, "different refresh_token must invalidate");

        std::fs::remove_file(dir.path().join("antigravity-oauth-token")).unwrap();
        std::fs::remove_file(dir.path().join("acp_token.json")).unwrap();
        assert_eq!(key(), signed_out);
    }

    #[test]
    fn claude_auth_hash_survives_token_rotation_and_invalidates_on_account_or_plan_change() {
        let dir = tempfile::tempdir().unwrap();
        let creds = dir.path().join(".credentials.json");
        let config = dir.path().join(".claude.json");
        let key = || {
            let mut hash = Sha256::new();
            hash_claude_auth(&mut hash, &creds, &config).unwrap();
            format!("{:x}", hash.finalize())
        };
        let signed_out = key();

        std::fs::write(
            &config,
            r#"{"numStartups":1,"oauthAccount":{"accountUuid":"acc-1","emailAddress":"a@example.com","organizationUuid":"org-1","organizationType":"claude_max","organizationRateLimitTier":"default_claude_max_20x"}}"#,
        )
        .unwrap();
        std::fs::write(
            &creds,
            r#"{"claudeAiOauth":{"accountUuid":"acc-1","accessToken":"sk-ant-oat01-old","refreshToken":"sk-ant-ort01-old","expiresAt":1000,"subscriptionType":"max","rateLimitTier":"default_claude_max_20x","scopes":["user:inference","user:profile"]},"mcpOAuth":{"srv":{"accessToken":"mcp-1"}}}"#,
        )
        .unwrap();
        let initial = key();
        assert_ne!(initial, signed_out);

        std::fs::write(
            &config,
            r#"{"numStartups":42,"tipsHistory":{"a":1},"oauthAccount":{"accountUuid":"acc-1","emailAddress":"a@example.com","organizationUuid":"org-1","organizationType":"claude_max","organizationRateLimitTier":"default_claude_max_20x"}}"#,
        )
        .unwrap();
        std::fs::write(
            &creds,
            r#"{"claudeAiOauth":{"accountUuid":"acc-1","accessToken":"sk-ant-oat01-rotated","refreshToken":"sk-ant-ort01-rotated","expiresAt":9999999,"refreshTokenExpiresAt":19999999,"subscriptionType":"max","rateLimitTier":"default_claude_max_20x","scopes":["user:profile","user:inference"]},"mcpOAuth":{"srv":{"accessToken":"mcp-2"}}}"#,
        )
        .unwrap();
        assert_eq!(key(), initial);

        std::fs::write(
            &creds,
            r#"{"claudeAiOauth":{"accountUuid":"acc-1","accessToken":"sk-ant-oat01-rotated","refreshToken":"sk-ant-ort01-rotated","expiresAt":9999999,"subscriptionType":"pro","rateLimitTier":"default_claude_pro","scopes":["user:inference","user:profile"]}}"#,
        )
        .unwrap();
        let downgraded = key();
        assert_ne!(downgraded, initial);

        std::fs::write(
            &creds,
            r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-a","refreshToken":"sk-ant-ort01-a","expiresAt":1000,"subscriptionType":"max","rateLimitTier":"default_claude_max_20x","scopes":["user:inference","user:profile"]}}"#,
        )
        .unwrap();
        let opaque_a = key();
        std::fs::write(
            &creds,
            r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-b","refreshToken":"sk-ant-ort01-b","expiresAt":2000,"subscriptionType":"max","rateLimitTier":"default_claude_max_20x","scopes":["user:inference","user:profile"]}}"#,
        )
        .unwrap();
        let split_b_creds_a_cfg = key();
        assert_ne!(
            split_b_creds_a_cfg, opaque_a,
            "unverified file credentials must change hash during split credential-before-config switch"
        );
        std::fs::write(
            &config,
            r#"{"oauthAccount":{"accountUuid":"acc-2","emailAddress":"b@example.com","organizationUuid":"org-2","organizationType":"claude_max","organizationRateLimitTier":"default_claude_max_20x"}}"#,
        )
        .unwrap();
        let opaque_b = key();
        assert_ne!(opaque_b, split_b_creds_a_cfg);
        assert_ne!(opaque_b, opaque_a);

        std::fs::write(
            &config,
            r#"{"oauthAccount":{"accountUuid":"acc-1","emailAddress":"a@example.com","organizationUuid":"org-1","organizationType":"claude_max","organizationRateLimitTier":"default_claude_max_20x"}}"#,
        )
        .unwrap();
        std::fs::remove_file(&creds).unwrap();
        let keychain_a = key();
        assert_ne!(keychain_a, signed_out);

        std::fs::write(
            &config,
            r#"{"oauthAccount":{"accountUuid":"acc-2","emailAddress":"b@example.com","organizationUuid":"org-2","organizationType":"claude_max","organizationRateLimitTier":"default_claude_max_20x"}}"#,
        )
        .unwrap();
        assert_ne!(key(), keychain_a);

        std::fs::remove_file(&config).unwrap();
        assert_eq!(key(), signed_out);
    }

    #[cfg(unix)]
    #[test]
    fn a_config_that_is_a_device_or_a_fifo_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let zero = dir.path().join("opencode.json");
        std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
        let fifo = dir.path().join("opencode.jsonc");
        let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut hash = Sha256::new();
            let _ = tx.send(hash_files(&mut hash, [zero, fifo].iter()).is_ok());
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .expect("hashing the project's config hung")
        );
    }
}
