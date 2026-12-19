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
    context_salted(id, binary, extra, &[])
}

pub(crate) fn context_salted(
    id: HarnessId,
    binary: &Path,
    extra: &[PathBuf],
    salt: &[u8],
) -> Result<ModelContext, HarnessError> {
    context_with(id, binary, extra, std::time::Duration::from_secs(3), salt)?
        .ok_or_else(|| HarnessError::Protocol("model discovery context unavailable".into()))
}

pub(crate) fn context_opt(
    id: HarnessId,
    binary: &Path,
    extra: &[PathBuf],
) -> Result<Option<ModelContext>, HarnessError> {
    context_opt_with_budget(id, binary, extra, std::time::Duration::from_secs(3))
}

pub(crate) fn context_opt_with_budget(
    id: HarnessId,
    binary: &Path,
    extra: &[PathBuf],
    keychain_budget: std::time::Duration,
) -> Result<Option<ModelContext>, HarnessError> {
    context_with(id, binary, extra, keychain_budget, &[])
}

fn context_with(
    id: HarnessId,
    binary: &Path,
    extra: &[PathBuf],
    keychain_budget: std::time::Duration,
    salt: &[u8],
) -> Result<Option<ModelContext>, HarnessError> {
    let home = crate::executable::home_or_current_dir();
    let claude_env_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let claude_root = claude_env_dir
        .clone()
        .unwrap_or_else(|| home.join(".claude"));
    let claude_config_file = claude_env_dir
        .as_ref()
        .map(|dir| dir.join(".claude.json"))
        .unwrap_or_else(|| home.join(".claude.json"));
    let files = match id {
        HarnessId::Codex => vec![root("CODEX_HOME", home.join(".codex")).join("auth.json")],
        HarnessId::ClaudeCode => vec![claude_root.join("settings.json")],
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
    if id == HarnessId::Hermes {
        hash_hermes_files(&mut hash, &root("HERMES_HOME", home.join(".hermes")))?;
    }
    hash_files(&mut hash, files.iter().chain(extra))?;
    let mut cacheable = true;
    let mut sample_hash = (id == HarnessId::ClaudeCode).then(|| hash.clone());
    if id == HarnessId::ClaudeCode {
        match hash_claude_auth(
            &mut hash,
            sample_hash.as_mut(),
            &claude_root,
            &claude_config_file,
            read_claude_keychain(claude_env_dir.as_deref(), keychain_budget),
        )? {
            ClaudeAuthHash::Cacheable { has_oauth_sample } => {
                if !has_oauth_sample {
                    sample_hash = None;
                }
            }
            ClaudeAuthHash::UncacheableSample => {
                cacheable = false;
            }
            ClaudeAuthHash::Uncheckable => return Ok(None),
        }
    }
    if id == HarnessId::Antigravity
        && let Ok(root) = crate::acp::antigravity_home()
    {
        hash_antigravity_oauth(&mut hash, &root.join("antigravity-acp"))?;
    }
    field(&mut hash, salt);
    let prefixes: &[&str] = match id {
        HarnessId::Codex => &["CODEX_", "OPENAI_"],
        HarnessId::ClaudeCode => &["CLAUDE_", "ANTHROPIC_", "AWS_"],
        HarnessId::Opencode => &["OPENCODE_", "OPENAI_", "ANTHROPIC_", "GOOGLE_"],
        HarnessId::Grok => &["GROK_", "XAI_"],
        HarnessId::Hermes => &["HERMES_", "OPENAI_", "ANTHROPIC_"],
        HarnessId::Pi => &["PI_", "OPENAI_", "ANTHROPIC_"],
        HarnessId::Omp => &["PI_", "OMP_", "OPENAI_", "ANTHROPIC_"],
        HarnessId::Devin => &["DEVIN_"],
        HarnessId::Antigravity => &["GEMINI_", "GOOGLE_", "AGY_ACP_"],
        HarnessId::Cursor => &["CURSOR_"],
        HarnessId::Fx => &["FX_", "AI_GATEWAY_", "OPENAI_", "ANTHROPIC_"],
        _ => &[],
    };
    let exact_env: &[&str] = match id {
        HarnessId::Antigravity => &[
            "ANTIGRAVITY_ACP_EXECUTABLE",
            "ANTIGRAVITY_HARNESS_PATH",
            "CLOUD_CODE_URL",
        ],
        _ => &[],
    };
    let mut env: Vec<_> = std::env::vars_os()
        .filter(|(key, _)| {
            let name = key.to_string_lossy();
            prefixes.iter().any(|prefix| name.starts_with(prefix))
                || exact_env.iter().any(|exact| name == *exact)
        })
        .collect();
    env.sort();
    for (key, value) in env {
        field(&mut hash, key.as_encoded_bytes());
        field(&mut hash, value.as_encoded_bytes());
        if let Some(sample) = sample_hash.as_mut() {
            field(sample, key.as_encoded_bytes());
            field(sample, value.as_encoded_bytes());
        }
    }
    crate::catalog_env::hash_into(&mut hash, id);
    if let Some(sample) = sample_hash.as_mut() {
        crate::catalog_env::hash_into(sample, id);
    }
    Ok(Some(ModelContext {
        hash: format!("{:x}", hash.finalize()),
        sample_fingerprint: sample_hash.map(|sample| format!("{:x}", sample.finalize())),
        binary_path: binary,
        binary_version: version,
        cacheable,
    }))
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
        hash_file(hash, path, field)?;
    }
    Ok(())
}

fn hash_file(
    hash: &mut Sha256,
    path: &Path,
    hash_contents: impl FnOnce(&mut Sha256, &[u8]),
) -> Result<(), HarnessError> {
    field(hash, path.as_os_str().as_encoded_bytes());
    match crate::bounded_file::read(path, MAX_HASHED_FILE) {
        Ok(bytes) => {
            hash.update([1]);
            hash_contents(hash, &bytes);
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
    Ok(())
}

fn hash_hermes_files(hash: &mut Sha256, home: &Path) -> Result<(), HarnessError> {
    hash_file(hash, &home.join("auth.json"), hash_hermes_auth)?;
    hash_files(hash, [home.join(".env"), home.join("config.yaml")].iter())
}

fn hash_hermes_auth(hash: &mut Sha256, bytes: &[u8]) {
    use serde_json::Value;
    let Ok(mut auth) = serde_json::from_slice::<Value>(bytes) else {
        hash.update([0]);
        field(hash, bytes);
        return;
    };
    // A credential pick updates the pool row and re-stamps the store during discovery.
    if let Some(store) = auth.as_object_mut() {
        store.remove("updated_at");
    }
    if let Some(pool) = auth
        .get_mut("credential_pool")
        .and_then(Value::as_object_mut)
    {
        for row in pool
            .values_mut()
            .filter_map(Value::as_array_mut)
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            row.remove("request_count");
            row.remove("updated_at");
        }
    }
    hash.update([1]);
    hash_canonical_json(hash, &auth);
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
                    fn non_expired(value: Option<&serde_json::Value>) -> Option<&str> {
                        value
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty() && *s != "expired")
                    }
                    let access = non_expired(doc.pointer("/token/access_token"))
                        .or_else(|| non_expired(doc.get("access_token")))
                        .or_else(|| non_expired(doc.get("token")));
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
const MAX_VERIFIED_BINDINGS: usize = 32;

#[derive(Clone, PartialEq, Eq)]
struct VerifiedClaudeIdentity {
    account: String,
    org: Option<String>,
}

fn verified_bindings()
-> &'static std::sync::Mutex<std::collections::VecDeque<([u8; 32], VerifiedClaudeIdentity)>> {
    static TABLE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::VecDeque<([u8; 32], VerifiedClaudeIdentity)>>,
    > = std::sync::OnceLock::new();
    TABLE.get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::new()))
}

fn token_digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

pub fn remember_verified_claude_binding(
    credentials: &serde_json::Value,
    account_key: &str,
    org_uuid: Option<&str>,
) -> bool {
    if account_key.is_empty() {
        return false;
    }
    let Some(oauth) = credentials.get("claudeAiOauth").and_then(|v| v.as_object()) else {
        return false;
    };
    let identity = VerifiedClaudeIdentity {
        account: account_key.to_owned(),
        org: org_uuid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    };
    let mut table = verified_bindings()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut changed = false;
    for key in ["accessToken", "refreshToken"] {
        if let Some(token) = oauth
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            let digest = token_digest(token);
            let already_same = table
                .iter()
                .rev()
                .find(|(d, _)| *d == digest)
                .is_some_and(|(_, existing)| *existing == identity);
            if !already_same {
                changed = true;
            }
            table.retain(|(d, _)| *d != digest);
            if table.len() >= MAX_VERIFIED_BINDINGS {
                table.pop_front();
            }
            table.push_back((digest, identity.clone()));
        }
    }
    changed
}

fn lookup_verified_claude_binding(
    oauth: &serde_json::Map<String, serde_json::Value>,
) -> Option<VerifiedClaudeIdentity> {
    let table = verified_bindings()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let lookup = |key: &str| {
        oauth
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .and_then(|token| {
                let digest = token_digest(token);
                table
                    .iter()
                    .rev()
                    .find(|(d, _)| *d == digest)
                    .map(|(_, id)| id.clone())
            })
    };
    match (lookup("accessToken"), lookup("refreshToken")) {
        (Some(a), Some(r)) if a == r => Some(a),
        (Some(_), Some(_)) => None,
        (Some(id), None) | (None, Some(id)) => Some(id),
        (None, None) => None,
    }
}

#[doc(hidden)]
pub fn verified_claude_binding_for_test(
    credentials: &serde_json::Value,
) -> Option<(String, Option<String>)> {
    let oauth = credentials.get("claudeAiOauth")?.as_object()?;
    let id = lookup_verified_claude_binding(oauth)?;
    Some((id.account, id.org))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeychainRead {
    Present(Vec<u8>),
    Absent,
    Unverified,
}

#[cfg(any(target_os = "macos", test))]
fn claude_keychain_service(config_dir: Option<&Path>) -> String {
    match config_dir {
        None => "Claude Code-credentials".to_string(),
        Some(dir) => {
            let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
            let mut hex = String::with_capacity(8);
            for byte in &digest[..4] {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{byte:02x}");
            }
            format!("Claude Code-credentials-{hex}")
        }
    }
}

#[cfg(any(target_os = "macos", all(unix, test)))]
#[derive(Debug, PartialEq, Eq)]
enum KeychainExec {
    Ok(Vec<u8>),
    NotFound,
    Failed,
}

#[cfg(any(target_os = "macos", all(unix, test)))]
fn run_security_bin(bin: &Path, args: &[&str], timeout: std::time::Duration) -> KeychainExec {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    const MAX_SECRET: usize = 256 * 1024;
    const ITEM_NOT_FOUND: i32 = 44;

    let deadline = Instant::now() + timeout;
    let mut child = loop {
        match std::process::Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => break child,
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return KeychainExec::Failed,
        }
    };
    let kill_reap = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    let Some(pipe) = child.stdout.take() else {
        kill_reap(&mut child);
        return KeychainExec::Failed;
    };
    if !crate::shell_env::set_fd_nonblocking(pipe.as_raw_fd()) {
        drop(pipe);
        kill_reap(&mut child);
        return KeychainExec::Failed;
    }
    let mut stdout = Some(pipe);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut status: Option<std::process::ExitStatus> = None;
    loop {
        let mut eof = false;
        let mut failed = false;
        if let Some(ref mut pipe) = stdout {
            let mut pfd = libc::pollfd {
                fd: pipe.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pfd, 1, 20) };
            if ready > 0 {
                loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) => {
                            eof = true;
                            break;
                        }
                        Ok(n) => {
                            if buf.len() + n > MAX_SECRET {
                                failed = true;
                                break;
                            }
                            buf.extend_from_slice(&chunk[..n]);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            failed = true;
                            break;
                        }
                    }
                }
            } else if ready < 0
                && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
            {
                failed = true;
            }
        }
        if failed {
            drop(stdout);
            kill_reap(&mut child);
            return KeychainExec::Failed;
        }
        if eof {
            stdout = None;
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(st)) => status = Some(st),
                Ok(None) => {}
                Err(_) => {
                    drop(stdout);
                    kill_reap(&mut child);
                    return KeychainExec::Failed;
                }
            }
        }
        if stdout.is_none() && status.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            drop(stdout);
            kill_reap(&mut child);
            return KeychainExec::Failed;
        }
        if stdout.is_none() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    match status.and_then(|s| s.code()) {
        Some(0) => KeychainExec::Ok(buf),
        Some(ITEM_NOT_FOUND) => KeychainExec::NotFound,
        _ => KeychainExec::Failed,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeychainItemTarget {
    pub account: String,
    pub keychain: String,
}

fn parse_quoted_security_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('"')?.strip_suffix('"')?;
    if inner.is_empty() || inner.contains('"') || inner.contains('\\') {
        return None;
    }
    Some(inner.to_string())
}

pub fn parse_keychain_path(stdout: &str) -> Option<String> {
    let mut path = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("keychain:") {
            let parsed = parse_quoted_security_value(rest)?;
            if path.replace(parsed).is_some() {
                return None;
            }
        }
    }
    path
}

pub fn parse_keychain_item_target(stdout: &str) -> Option<KeychainItemTarget> {
    let mut account = None;
    let mut keychain = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("keychain:") {
            let parsed = parse_quoted_security_value(rest)?;
            if keychain.replace(parsed).is_some() {
                return None;
            }
        } else if let Some(rest) = trimmed.strip_prefix("\"acct\"<blob>=") {
            let parsed = parse_quoted_security_value(rest)?;
            if account.replace(parsed).is_some() {
                return None;
            }
        }
    }
    Some(KeychainItemTarget {
        account: account?,
        keychain: keychain?,
    })
}

pub fn resolve_claude_keychain_account(
    env: impl Fn(&str) -> Option<String>,
    passwd: impl FnOnce() -> Option<String>,
) -> String {
    env("USER")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| env("LOGNAME").filter(|s| !s.trim().is_empty()))
        .or_else(passwd)
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(unix)]
fn passwd_username() -> Option<String> {
    let mut buffer = vec![0_u8; 4096];
    loop {
        let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        let status = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                entry.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut result,
            )
        };
        if status == libc::ERANGE && buffer.len() < 1024 * 1024 {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        if status != 0 || result.is_null() {
            return None;
        }
        return unsafe {
            let entry = entry.assume_init();
            if entry.pw_name.is_null() {
                return None;
            }
            std::ffi::CStr::from_ptr(entry.pw_name)
                .to_str()
                .ok()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
    }
}

#[cfg(unix)]
pub fn current_claude_keychain_account() -> String {
    resolve_claude_keychain_account(|key| std::env::var(key).ok(), passwd_username)
}

#[cfg(any(target_os = "macos", all(unix, test)))]
fn read_claude_keychain_with(
    security: &Path,
    service: &str,
    who: &str,
    budget: std::time::Duration,
) -> KeychainRead {
    let deadline = std::time::Instant::now() + budget;
    for attempt in 0..2 {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return KeychainRead::Unverified;
        }
        let target = match run_security_bin(
            security,
            &["find-generic-password", "-a", who, "-s", service],
            remaining,
        ) {
            KeychainExec::Ok(stdout) => {
                let text = String::from_utf8_lossy(&stdout);
                match parse_keychain_path(&text) {
                    Some(keychain) => KeychainItemTarget {
                        account: who.to_owned(),
                        keychain,
                    },
                    None => return KeychainRead::Unverified,
                }
            }
            KeychainExec::NotFound => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return KeychainRead::Unverified;
                }
                match run_security_bin(security, &["find-generic-password", "-s", service], remaining)
                {
                    KeychainExec::Ok(stdout) => {
                        let text = String::from_utf8_lossy(&stdout);
                        match parse_keychain_item_target(&text) {
                            Some(target) => target,
                            None => return KeychainRead::Unverified,
                        }
                    }
                    KeychainExec::NotFound => return KeychainRead::Absent,
                    KeychainExec::Failed => return KeychainRead::Unverified,
                }
            }
            KeychainExec::Failed => return KeychainRead::Unverified,
        };
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return KeychainRead::Unverified;
        }
        match run_security_bin(
            security,
            &[
                "find-generic-password",
                "-a",
                target.account.as_str(),
                "-s",
                service,
                "-w",
                target.keychain.as_str(),
            ],
            remaining,
        ) {
            KeychainExec::Ok(bytes) => return KeychainRead::Present(bytes),
            KeychainExec::NotFound if attempt == 0 => continue,
            KeychainExec::NotFound | KeychainExec::Failed => return KeychainRead::Unverified,
        }
    }
    KeychainRead::Unverified
}

#[cfg(target_os = "macos")]
fn read_claude_keychain(
    config_dir: Option<&Path>,
    budget: std::time::Duration,
) -> KeychainRead {
    if std::env::var("ZERON_DEVICE_PLATFORM").as_deref() == Ok("cloud") {
        return KeychainRead::Absent;
    }
    let service = claude_keychain_service(config_dir);
    let who = current_claude_keychain_account();
    read_claude_keychain_with(Path::new("/usr/bin/security"), &service, &who, budget)
}

#[cfg(not(target_os = "macos"))]
fn read_claude_keychain(
    _config_dir: Option<&Path>,
    _budget: std::time::Duration,
) -> KeychainRead {
    KeychainRead::Absent
}

fn decode_hex(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.is_empty() || raw.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn parse_claude_credentials_json(bytes: &[u8]) -> Option<serde_json::Value> {
    let trimmed = bytes.trim_ascii();
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(trimmed) {
        return Some(val);
    }
    let decoded = decode_hex(trimmed)?;
    serde_json::from_slice::<serde_json::Value>(decoded.trim_ascii()).ok()
}

fn non_empty_str<'a>(
    obj: &'a serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(|v| v.as_str()).filter(|s| !s.is_empty()))
}

fn jwt_identity(token: &str) -> Option<(Option<String>, Option<String>, Option<String>)> {
    use base64::Engine;
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() || payload.is_empty() {
        return None;
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload))
        .ok()?;
    let doc: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let obj = doc.as_object()?;
    let account = non_empty_str(obj, &["accountUuid", "account_uuid", "sub"]).map(str::to_owned);
    let org = non_empty_str(
        obj,
        &["organizationUuid", "organization_uuid", "org_uuid", "orgUuid"],
    )
    .map(str::to_owned);
    let email = non_empty_str(obj, &["emailAddress", "email"]).map(str::to_owned);
    if account.is_none() && email.is_none() {
        return None;
    }
    Some((account, org, email))
}

fn hash_canonical_json(hash: &mut Sha256, value: &serde_json::Value) {
    match value {
        serde_json::Value::Null => hash.update([0]),
        serde_json::Value::Bool(b) => {
            hash.update([1, u8::from(*b)]);
        }
        serde_json::Value::Number(n) => {
            hash.update([2]);
            field(hash, n.to_string().as_bytes());
        }
        serde_json::Value::String(s) => {
            hash.update([3]);
            field(hash, s.as_bytes());
        }
        serde_json::Value::Array(items) => {
            hash.update([4]);
            hash.update((items.len() as u64).to_le_bytes());
            for item in items {
                hash_canonical_json(hash, item);
            }
        }
        serde_json::Value::Object(map) => {
            hash.update([5]);
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            hash.update((keys.len() as u64).to_le_bytes());
            for key in keys {
                field(hash, key.as_bytes());
                hash_canonical_json(hash, &map[key]);
            }
        }
    }
}

fn hash_claude_sibling_keys(
    hash: &mut Sha256,
    map: &serde_json::Map<String, serde_json::Value>,
) {
    let mut keys: Vec<&String> = map
        .keys()
        .filter(|k| k.as_str() != "claudeAiOauth" && k.as_str() != "mcpOAuth")
        .collect();
    keys.sort();
    hash.update((keys.len() as u64).to_le_bytes());
    for key in keys {
        field(hash, key.as_bytes());
        hash_canonical_json(hash, &map[key]);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClaudeAuthHash {
    Cacheable { has_oauth_sample: bool },
    UncacheableSample,
    Uncheckable,
}

enum ClaudeConfigOrg {
    Known(Option<String>),
    Unreadable,
}

fn read_claude_config_org(config_file: &Path) -> ClaudeConfigOrg {
    match crate::bounded_file::read(config_file, MAX_HASHED_FILE) {
        Ok(bytes) => {
            let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return ClaudeConfigOrg::Unreadable;
            };
            let org = doc
                .get("oauthAccount")
                .and_then(|v| v.as_object())
                .and_then(|oa| {
                    non_empty_str(
                        oa,
                        &["organizationUuid", "organization_uuid", "org_uuid", "orgUuid"],
                    )
                })
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            ClaudeConfigOrg::Known(org)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ClaudeConfigOrg::Known(None),
        Err(_) => ClaudeConfigOrg::Unreadable,
    }
}

fn hash_claude_auth(
    hash: &mut Sha256,
    sample_hash: Option<&mut Sha256>,
    claude_root: &Path,
    claude_config_file: &Path,
    keychain: KeychainRead,
) -> Result<ClaudeAuthHash, HarnessError> {
    field(hash, b"claude-active-auth");
    let cfg_org = match read_claude_config_org(claude_config_file) {
        ClaudeConfigOrg::Known(org) => org,
        ClaudeConfigOrg::Unreadable => return Ok(ClaudeAuthHash::Uncheckable),
    };
    let (store_tag, raw_bytes) = match keychain {
        KeychainRead::Present(bytes) => (b"keychain".as_slice(), Some(bytes)),
        KeychainRead::Unverified => return Ok(ClaudeAuthHash::Uncheckable),
        KeychainRead::Absent => {
            let creds_path = claude_root.join(".credentials.json");
            match crate::bounded_file::read(&creds_path, MAX_HASHED_FILE) {
                Ok(bytes) => (b"file".as_slice(), Some(bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (b"absent".as_slice(), None),
                Err(_) => return Ok(ClaudeAuthHash::Uncheckable),
            }
        }
    };
    let Some(bytes) = raw_bytes else {
        hash.update([0]);
        return Ok(ClaudeAuthHash::Cacheable {
            has_oauth_sample: false,
        });
    };
    let Some(doc) = parse_claude_credentials_json(&bytes) else {
        return Ok(ClaudeAuthHash::Uncheckable);
    };
    let Some(map) = doc.as_object() else {
        return Ok(ClaudeAuthHash::Uncheckable);
    };
    match map.get("claudeAiOauth") {
        None | Some(serde_json::Value::Null) => {
            hash.update([1]);
            field(hash, store_tag);
            hash_claude_sibling_keys(hash, map);
            Ok(ClaudeAuthHash::Cacheable {
                has_oauth_sample: false,
            })
        }
        Some(serde_json::Value::Object(oauth)) => {
            if let Some(sample) = sample_hash {
                field(sample, b"claude-active-auth");
                sample.update([3]);
                field(sample, store_tag);
                field(sample, cfg_org.as_deref().unwrap_or_default().as_bytes());
                field(sample, &bytes);
            }
            let embedded_account =
                non_empty_str(oauth, &["accountUuid", "account_uuid"]).map(str::to_owned);
            let embedded_org = non_empty_str(
                oauth,
                &["organizationUuid", "organization_uuid", "org_uuid", "orgUuid"],
            )
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
            let embedded_email =
                non_empty_str(oauth, &["emailAddress", "email"]).map(str::to_owned);
            let identity = if embedded_account.is_some() || embedded_email.is_some() {
                Some((embedded_account, embedded_org, embedded_email))
            } else if let Some((jwt_account, jwt_org, jwt_email)) =
                non_empty_str(oauth, &["accessToken"]).and_then(jwt_identity)
            {
                Some((jwt_account, jwt_org.or(embedded_org), jwt_email))
            } else {
                lookup_verified_claude_binding(oauth)
                    .map(|b| (Some(b.account), b.org.or(embedded_org), None))
            };
            let Some((account, org, email)) = identity else {
                hash.update([3]);
                field(hash, store_tag);
                field(hash, cfg_org.as_deref().unwrap_or_default().as_bytes());
                field(hash, &bytes);
                return Ok(ClaudeAuthHash::UncacheableSample);
            };
            if let (Some(cred_org), Some(active_org)) = (org.as_deref(), cfg_org.as_deref())
                && cred_org != active_org
            {
                return Ok(ClaudeAuthHash::Uncheckable);
            }
            hash.update([2]);
            field(hash, store_tag);
            field(hash, account.as_deref().unwrap_or_default().as_bytes());
            field(hash, org.as_deref().unwrap_or_default().as_bytes());
            field(hash, cfg_org.as_deref().unwrap_or_default().as_bytes());
            field(hash, email.as_deref().unwrap_or_default().as_bytes());
            field(
                hash,
                non_empty_str(oauth, &["subscriptionType", "subscription_type"])
                    .unwrap_or_default()
                    .as_bytes(),
            );
            field(
                hash,
                non_empty_str(oauth, &["rateLimitTier", "rate_limit_tier"])
                    .unwrap_or_default()
                    .as_bytes(),
            );
            let mut scopes: Vec<&str> = oauth
                .get("scopes")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .collect();
            scopes.sort();
            scopes.dedup();
            hash.update((scopes.len() as u64).to_le_bytes());
            for scope in scopes {
                field(hash, scope.as_bytes());
            }
            hash_claude_sibling_keys(hash, map);
            Ok(ClaudeAuthHash::Cacheable {
                has_oauth_sample: true,
            })
        }
        Some(_) => Ok(ClaudeAuthHash::Uncheckable),
    }
}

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

    fn hermes_file_hash(home: &Path) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash_hermes_files(&mut hash, home).unwrap();
        hash.finalize().into()
    }

    #[test]
    fn hermes_auth_ignores_json_formatting() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("auth.json");
        std::fs::write(&file, r#"{"active_provider":"a","providers":{"a":1,"b":2}}"#).unwrap();
        let before = hermes_file_hash(dir.path());
        let reordered = r#"{ "providers": { "b": 2, "a": 1 },
            "active_provider": "a" }"#;
        std::fs::write(&file, reordered).unwrap();
        assert_eq!(hermes_file_hash(dir.path()), before);
    }

    #[test]
    fn hermes_auth_ignores_credential_pick_bookkeeping() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("auth.json");
        let mut auth = json!({
            "credential_pool": {"a": [{"id": "first"}, {"id": "second"}], "b": [{"id": "third"}]}
        });
        std::fs::write(&file, auth.to_string()).unwrap();
        let before = hermes_file_hash(dir.path());
        for count in [1, 2] {
            auth["updated_at"] = json!(format!("2026-01-01T00:00:0{count}Z"));
            for (provider, index) in [("a", 0), ("a", 1), ("b", 0)] {
                let row = &mut auth["credential_pool"][provider][index];
                row["request_count"] = json!(count);
                row["updated_at"] = json!(count);
            }
            std::fs::write(&file, auth.to_string()).unwrap();
            assert_eq!(
                hermes_file_hash(dir.path()), before,
                "credential pick {count}"
            );
        }
    }

    #[test]
    fn hermes_auth_tracks_credentials_and_configuration() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("auth.json");
        let missing = hermes_file_hash(dir.path());
        let auth = json!({
            "active_provider": "a",
            "providers": {"a": {"tokens": {"refresh_token": "one", "account_id": "first"}}},
            "credential_pool": {"a": [{
                "id": "first", "access_token": "one", "base_url": "a", "priority": 0,
                "expires_at": 100, "metadata": {"updated_at": "provider-owned"}
            }]}
        });
        std::fs::write(&file, auth.to_string()).unwrap();
        let before = hermes_file_hash(dir.path());
        assert_ne!(before, missing);
        for (pointer, replacement) in [
            ("/active_provider", json!("b")),
            ("/providers/a/tokens/refresh_token", json!("two")),
            ("/providers/a/tokens/account_id", json!("second")),
            ("/providers", json!({})),
            ("/credential_pool/a/0/access_token", json!("two")),
            ("/credential_pool/a/0/base_url", json!("b")),
            ("/credential_pool/a/0/priority", json!(1)),
            ("/credential_pool/a/0/expires_at", json!(200)),
            ("/credential_pool/a/0/metadata/updated_at", json!("changed")),
            ("/credential_pool/a", json!([])),
            (
                "/credential_pool/a",
                json!([auth["credential_pool"]["a"][0], {"id": "second"}]),
            ),
        ] {
            let mut changed = auth.clone();
            *changed.pointer_mut(pointer).unwrap() = replacement;
            std::fs::write(&file, changed.to_string()).unwrap();
            assert_ne!(hermes_file_hash(dir.path()), before, "{pointer}");
        }
        std::fs::remove_file(&file).unwrap();
        assert_eq!(hermes_file_hash(dir.path()), missing);
        for name in [".env", "config.yaml"] {
            let path = dir.path().join(name);
            std::fs::write(&path, "one").unwrap();
            let first = hermes_file_hash(dir.path());
            std::fs::write(&path, "two").unwrap();
            assert_ne!(hermes_file_hash(dir.path()), first, "{name}");
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn hermes_malformed_auth_hashes_raw_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("auth.json");
        std::fs::write(&file, b"{").unwrap();
        let first = hermes_file_hash(dir.path());
        std::fs::write(&file, b"{ ").unwrap();
        assert_ne!(hermes_file_hash(dir.path()), first);
        std::fs::write(&file, b"{").unwrap();
        assert_eq!(hermes_file_hash(dir.path()), first);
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

        std::fs::write(
            dir.path().join("acp_token.json"),
            r#"{"token":"ya29.legacy-only"}"#,
        )
        .unwrap();
        let legacy_access = key();
        assert_ne!(legacy_access, signed_out);
        std::fs::write(
            dir.path().join("antigravity-oauth-token"),
            r#"{"token":{"access_token":"expired"}}"#,
        )
        .unwrap();
        assert_eq!(
            key(),
            legacy_access,
            "expired sentinel in unified token must not shadow legacy token field"
        );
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

    #[test]
    fn claude_auth_handles_token_rotation_unverified_bypass_and_keychain_switches() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join(".claude.json");
        let hash_with_sample =
            |keychain: KeychainRead| -> Option<(String, Option<String>, bool)> {
                let mut hash = Sha256::new();
                let mut sample = Sha256::new();
                match hash_claude_auth(
                    &mut hash,
                    Some(&mut sample),
                    dir.path(),
                    &config_path,
                    keychain,
                )
                .unwrap()
                {
                    ClaudeAuthHash::Cacheable { has_oauth_sample } => Some((
                        format!("{:x}", hash.finalize()),
                        has_oauth_sample.then(|| format!("{:x}", sample.finalize())),
                        true,
                    )),
                    ClaudeAuthHash::UncacheableSample => Some((
                        format!("{:x}", hash.finalize()),
                        Some(format!("{:x}", sample.finalize())),
                        false,
                    )),
                    ClaudeAuthHash::Uncheckable => None,
                }
            };
        let hash_for = |keychain: KeychainRead| -> Option<(String, bool)> {
            hash_with_sample(keychain).map(|(h, _, cacheable)| (h, cacheable))
        };

        let (logged_out, logged_out_cacheable) =
            hash_for(KeychainRead::Absent).expect("logged out is cacheable");
        assert!(logged_out_cacheable);

        let creds_path = dir.path().join(".credentials.json");
        std::fs::write(
            &creds_path,
            r#"{"claudeAiOauth":{"accessToken":"mc-opaque-unverified-at-a","refreshToken":"mc-opaque-unverified-rt-a","expiresAt":1000,"scopes":["user:inference"],"subscriptionType":"max"}}"#,
        )
        .unwrap();
        let (unverified_a, cacheable_a) =
            hash_for(KeychainRead::Absent).expect("unverified opaque login produces sample fingerprint");
        assert!(!cacheable_a, "opaque credentials without verified identity must not be cacheable");
        std::fs::write(
            &creds_path,
            r#"{"claudeAiOauth":{"accessToken":"mc-opaque-unverified-at-b","refreshToken":"mc-opaque-unverified-rt-b","expiresAt":1000,"scopes":["user:inference"],"subscriptionType":"max"}}"#,
        )
        .unwrap();
        let (unverified_b, cacheable_b) =
            hash_for(KeychainRead::Absent).expect("second unverified opaque login produces sample fingerprint");
        assert!(!cacheable_b);
        assert_ne!(
            unverified_a, unverified_b,
            "switching between two unverified opaque logins must change the request-local fingerprint"
        );

        let verified_opaque = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-verified-opaque-at-1",
                "refreshToken": "mc-verified-opaque-rt-1",
                "expiresAt": 1000,
                "scopes": ["user:inference", "user:profile"],
                "subscriptionType": "max"
            }
        });
        std::fs::write(&creds_path, verified_opaque.to_string()).unwrap();
        let (opaque_unverified_h, opaque_unverified_sample, opaque_unverified_cacheable) =
            hash_with_sample(KeychainRead::Absent).expect("unverified opaque sample hashes");
        assert!(!opaque_unverified_cacheable);
        assert_eq!(
            opaque_unverified_sample.as_deref(),
            Some(opaque_unverified_h.as_str())
        );
        remember_verified_claude_binding(&verified_opaque, "acct-opaque-1", Some("org-1"));
        let (opaque_h1, opaque_verified_sample, opaque_cacheable) =
            hash_with_sample(KeychainRead::Absent).expect("verified opaque binding hashes");
        assert!(opaque_cacheable);
        assert_ne!(opaque_h1, logged_out);
        assert_ne!(opaque_h1, opaque_unverified_h);
        assert_eq!(
            opaque_verified_sample, opaque_unverified_sample,
            "registering a verified binding for the same opaque credentials must preserve the sample fingerprint"
        );

        use base64::Engine;
        let org_only_jwt = format!(
            "{}.{}.sig",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"alg":"none"}"#),
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(r#"{"organizationUuid":"shared-org-1"}"#),
        );
        let org_only_a = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": org_only_jwt,
                "refreshToken": "mc-org-only-rt-a",
                "expiresAt": 1000,
                "scopes": ["user:inference"],
                "subscriptionType": "max",
                "organizationUuid": "shared-org-1"
            }
        });
        let org_only_b = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": org_only_jwt,
                "refreshToken": "mc-org-only-rt-b",
                "expiresAt": 1000,
                "scopes": ["user:inference"],
                "subscriptionType": "max",
                "organizationUuid": "shared-org-1"
            }
        });
        std::fs::write(&creds_path, org_only_a.to_string()).unwrap();
        let (org_a_hash, org_a_cacheable) =
            hash_for(KeychainRead::Absent).expect("org-only A hashes uncacheably");
        assert!(
            !org_a_cacheable,
            "organizationUuid alone without an account-specific identifier must not be cacheable"
        );
        std::fs::write(&creds_path, org_only_b.to_string()).unwrap();
        let (org_b_hash, org_b_cacheable) =
            hash_for(KeychainRead::Absent).expect("org-only B hashes uncacheably");
        assert!(!org_b_cacheable);
        assert_ne!(
            org_a_hash, org_b_hash,
            "two accounts in the same organization without account-specific identifiers must not share a cache key"
        );
        remember_verified_claude_binding(&org_only_b, "acct-in-shared-org-b", None);
        let (org_b_bound_hash, org_b_bound_cacheable) =
            hash_for(KeychainRead::Absent).expect("org-only with verified binding hashes");
        assert!(
            org_b_bound_cacheable,
            "org-only credential must fall through to verified token binding to become cacheable"
        );
        assert_ne!(org_b_bound_hash, org_b_hash);

        let rotated_access_only = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-verified-opaque-at-2",
                "refreshToken": "mc-verified-opaque-rt-1",
                "expiresAt": 9999,
                "scopes": ["user:profile", "user:inference"],
                "subscriptionType": "max"
            }
        });
        std::fs::write(&creds_path, rotated_access_only.to_string()).unwrap();
        let (rotated_h, rotated_sample, rotated_cacheable) =
            hash_with_sample(KeychainRead::Absent).expect("rotated verified token hashes");
        assert!(rotated_cacheable);
        assert_eq!(
            rotated_h, opaque_h1,
            "access token rotation with verified refresh token must preserve hash"
        );
        assert_ne!(
            rotated_sample, opaque_verified_sample,
            "token rotation must change the raw credential sample fingerprint"
        );

        let zeron_authored_1 = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-zeron-at-1",
                "refreshToken": "mc-zeron-rt-1",
                "expiresAt": 1000,
                "scopes": ["user:inference", "user:profile"],
                "subscriptionType": "max",
                "accountUuid": "acct-opaque-1",
                "organizationUuid": "org-1"
            }
        });
        std::fs::write(&creds_path, zeron_authored_1.to_string()).unwrap();
        let (zeron_h1, zeron_cacheable) =
            hash_for(KeychainRead::Absent).expect("embedded identity hashes");
        assert!(zeron_cacheable);
        assert_eq!(
            zeron_h1, opaque_h1,
            "embedded identity and verified binding must agree on the same account hash"
        );
        let zeron_authored_rotated = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-zeron-at-2",
                "refreshToken": "mc-zeron-rt-2",
                "expiresAt": 5000,
                "scopes": ["user:inference", "user:profile"],
                "subscriptionType": "max",
                "accountUuid": "acct-opaque-1",
                "organizationUuid": "org-1"
            }
        });
        std::fs::write(&creds_path, zeron_authored_rotated.to_string()).unwrap();
        assert_eq!(
            hash_for(KeychainRead::Absent),
            Some((zeron_h1.clone(), true)),
            "rotating both tokens with embedded identity must keep the same hash"
        );

        let zeron_pro_plan = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-zeron-at-2",
                "refreshToken": "mc-zeron-rt-2",
                "expiresAt": 5000,
                "scopes": ["user:inference", "user:profile"],
                "subscriptionType": "pro",
                "accountUuid": "acct-opaque-1",
                "organizationUuid": "org-1"
            }
        });
        std::fs::write(&creds_path, zeron_pro_plan.to_string()).unwrap();
        assert_ne!(
            hash_for(KeychainRead::Absent),
            Some((zeron_h1.clone(), true)),
            "plan change must invalidate catalog hash"
        );

        let account_only_creds = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-same-acct-at-1",
                "refreshToken": "mc-same-acct-rt-1",
                "expiresAt": 5000,
                "scopes": ["user:inference"],
                "subscriptionType": "max",
                "accountUuid": "same-account-uuid"
            }
        });
        std::fs::write(&creds_path, account_only_creds.to_string()).unwrap();
        std::fs::write(
            &config_path,
            r#"{"oauthAccount":{"accountUuid":"same-account-uuid","organizationUuid":" org-alpha "}}"#,
        )
        .unwrap();
        let (org_alpha_h, org_alpha_cacheable) =
            hash_for(KeychainRead::Absent).expect("account-only creds with org-alpha hashes");
        assert!(org_alpha_cacheable);
        std::fs::write(
            &config_path,
            r#"{"oauthAccount":{"accountUuid":"same-account-uuid","organizationUuid":"org-beta"}}"#,
        )
        .unwrap();
        let (org_beta_h, org_beta_cacheable) =
            hash_for(KeychainRead::Absent).expect("account-only creds with org-beta hashes");
        assert!(org_beta_cacheable);
        assert_ne!(
            org_alpha_h, org_beta_h,
            "switching oauthAccount organization under the same accountUuid must invalidate the catalog key"
        );
        std::fs::write(&creds_path, zeron_authored_1.to_string()).unwrap();
        assert_eq!(
            hash_for(KeychainRead::Absent),
            None,
            "mismatch between credential organizationUuid and config organizationUuid must be uncheckable"
        );
        std::fs::write(
            &creds_path,
            r#"{"claudeAiOauth":{"accessToken":"mc-opaque-cfg-only-at","refreshToken":"mc-opaque-cfg-only-rt","expiresAt":1000}}"#,
        )
        .unwrap();
        assert!(
            !hash_for(KeychainRead::Absent).unwrap().1,
            "config organizationUuid alone must never make an opaque credential cacheable"
        );
        std::fs::remove_file(&config_path).unwrap();

        let kc_acct_a = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-kc-a-at-1",
                "refreshToken": "mc-kc-a-rt-1",
                "expiresAt": 1000,
                "scopes": ["user:inference"],
                "subscriptionType": "max",
                "accountUuid": "kc-user-a"
            }
        })
        .to_string()
        .into_bytes();
        let kc_acct_a_rotated = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-kc-a-at-2",
                "refreshToken": "mc-kc-a-rt-2",
                "expiresAt": 9000,
                "scopes": ["user:inference"],
                "subscriptionType": "max",
                "accountUuid": "kc-user-a"
            }
        })
        .to_string()
        .into_bytes();
        let kc_acct_b = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-kc-b-at-1",
                "refreshToken": "mc-kc-b-rt-1",
                "expiresAt": 1000,
                "scopes": ["user:inference"],
                "subscriptionType": "max",
                "accountUuid": "kc-user-b"
            }
        })
        .to_string()
        .into_bytes();
        let kc_acct_b_unverified = serde_json::json!({
            "claudeAiOauth": {
                "accessToken": "mc-kc-b-opaque-unverified",
                "refreshToken": "mc-kc-b-opaque-rt",
                "expiresAt": 1000,
                "scopes": ["user:inference"],
                "subscriptionType": "max"
            }
        })
        .to_string()
        .into_bytes();

        let (kc_h_a, kc_a_cacheable) =
            hash_for(KeychainRead::Present(kc_acct_a)).expect("Keychain A hashes");
        assert!(kc_a_cacheable);
        assert_eq!(
            hash_for(KeychainRead::Present(kc_acct_a_rotated)),
            Some((kc_h_a.clone(), true)),
            "Keychain token rotation preserves hash even with shadowed credentials file"
        );
        let (kc_h_b, kc_b_cacheable) =
            hash_for(KeychainRead::Present(kc_acct_b)).expect("Keychain B hashes");
        assert!(kc_b_cacheable);
        assert_ne!(
            kc_h_a, kc_h_b,
            "Keychain-only account switch must change hash even when files are untouched"
        );
        let (_, kc_unverified_cacheable) =
            hash_for(KeychainRead::Present(kc_acct_b_unverified)).expect("unverified Keychain yields sample");
        assert!(
            !kc_unverified_cacheable,
            "unverified Keychain login must disable persistent caching"
        );
        assert!(
            hash_for(KeychainRead::Unverified).is_none(),
            "unreadable or locked Keychain must return Uncheckable instead of falling back to shadowed file"
        );
        assert_eq!(claude_keychain_service(None), "Claude Code-credentials");
        assert!(
            claude_keychain_service(Some(Path::new("/tmp/custom-claude")))
                .starts_with("Claude Code-credentials-")
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_security_bin_handles_ok_not_found_and_timeout() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-security");
        std::fs::write(
            &script,
            "#!/bin/sh\n\
             case \"$1\" in\n\
               ok) printf '{\"claudeAiOauth\":{}}' ; exit 0 ;;\n\
               missing) exit 44 ;;\n\
               hang) sleep 10 ;;\n\
               *) exit 1 ;;\n\
             esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            run_security_bin(&script, &["ok"], std::time::Duration::from_secs(2)),
            KeychainExec::Ok(br#"{"claudeAiOauth":{}}"#.to_vec())
        );
        assert_eq!(
            run_security_bin(&script, &["missing"], std::time::Duration::from_secs(2)),
            KeychainExec::NotFound
        );
        let started = std::time::Instant::now();
        assert_eq!(
            run_security_bin(&script, &["hang"], std::time::Duration::from_millis(200)),
            KeychainExec::Failed
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn keychain_selector_matches_account_manager_and_rejects_ambiguous_items() {
        use std::os::unix::fs::PermissionsExt;

        assert_eq!(
            resolve_claude_keychain_account(|_| None, || Some("alice".into())),
            "alice"
        );
        assert_eq!(
            resolve_claude_keychain_account(
                |k| (k == "LOGNAME").then(|| "bob".into()),
                || Some("alice".into())
            ),
            "bob"
        );
        assert_eq!(resolve_claude_keychain_account(|_| None, || None), "unknown");

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-security-selector");
        std::fs::write(
            &script,
            "#!/bin/sh\n\
             if [ \"$1\" = \"find-generic-password\" ] && [ \"$2\" = \"-a\" ] && [ \"$3\" = \"alice\" ] && [ \"$4\" = \"-s\" ] && [ \"$5\" = \"svc-both\" ] && [ -z \"$6\" ]; then\n\
               printf 'keychain: \"/Users/alice/Library/Keychains/login.keychain-db\"\\n'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"find-generic-password\" ] && [ \"$2\" = \"-a\" ] && [ \"$3\" = \"alice\" ] && [ \"$4\" = \"-s\" ] && [ \"$5\" = \"svc-both\" ] && [ \"$6\" = \"-w\" ] && [ \"$7\" = \"/Users/alice/Library/Keychains/login.keychain-db\" ]; then\n\
               printf '{\"user\":\"alice\"}'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"find-generic-password\" ] && [ \"$2\" = \"-s\" ] && [ \"$3\" = \"svc-both\" ]; then\n\
               printf '{\"user\":\"legacy\"}'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"find-generic-password\" ] && [ \"$2\" = \"-a\" ] && [ \"$3\" = \"alice\" ] && [ \"$4\" = \"-s\" ] && [ \"$5\" = \"svc-legacy\" ] && [ -z \"$6\" ]; then\n\
               exit 44\n\
             fi\n\
             if [ \"$1\" = \"find-generic-password\" ] && [ \"$2\" = \"-s\" ] && [ \"$3\" = \"svc-legacy\" ] && [ -z \"$4\" ]; then\n\
               printf 'keychain: \"/Users/alice/Library/Keychains/login.keychain-db\"\\n    \"acct\"<blob>=\"legacy-user\"\\n'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"find-generic-password\" ] && [ \"$2\" = \"-a\" ] && [ \"$3\" = \"legacy-user\" ] && [ \"$4\" = \"-s\" ] && [ \"$5\" = \"svc-legacy\" ] && [ \"$6\" = \"-w\" ] && [ \"$7\" = \"/Users/alice/Library/Keychains/login.keychain-db\" ]; then\n\
               printf '{\"user\":\"legacy-scoped\"}'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"find-generic-password\" ] && [ \"$2\" = \"-a\" ] && [ \"$3\" = \"alice\" ] && [ \"$4\" = \"-s\" ] && [ \"$5\" = \"svc-ambig\" ] && [ -z \"$6\" ]; then\n\
               printf 'keychain: \"/k1\"\\nkeychain: \"/k2\"\\n'\n\
               exit 0\n\
             fi\n\
             exit 44\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            read_claude_keychain_with(&script, "svc-both", "alice", std::time::Duration::from_secs(2)),
            KeychainRead::Present(br#"{"user":"alice"}"#.to_vec()),
            "must select the current-user item scoped to its keychain rather than a legacy service-only item"
        );
        assert_eq!(
            read_claude_keychain_with(&script, "svc-legacy", "alice", std::time::Duration::from_secs(2)),
            KeychainRead::Present(br#"{"user":"legacy-scoped"}"#.to_vec()),
            "when current-user item is absent, must read the service-only item scoped to its exact account and keychain"
        );
        assert_eq!(
            read_claude_keychain_with(&script, "svc-ambig", "alice", std::time::Duration::from_secs(2)),
            KeychainRead::Unverified,
            "ambiguous Keychain metadata must bypass account-scoped caching"
        );
        assert_eq!(
            read_claude_keychain_with(&script, "svc-none", "alice", std::time::Duration::from_secs(2)),
            KeychainRead::Absent
        );
    }
}
