use zeron_proto::providers::api_key_option;

use super::*;

pub(crate) fn claude_base_url(
    claude: bool,
    input: Option<&str>,
) -> Result<Option<String>, EngineError> {
    let Some(value) = input.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let invalid = || {
        EngineError::Other(
            "Use an HTTPS base URL, or HTTP on localhost, without credentials, a query, or a fragment."
                .into(),
        )
    };
    let url = reqwest::Url::parse(value).map_err(|_| invalid())?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !claude
        || !url.has_host()
        || !(url.scheme() == "https" || (local && url.scheme() == "http"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(Some(url.as_str().trim_end_matches('/').to_owned()))
}

struct KeyCheck {
    vendor: &'static str,
    base: &'static str,
    path: &'static str,
    auth: KeyAuth,
}

enum KeyAuth {
    Bearer,
    Anthropic,
    Google,
}

fn key_check(provider: &str) -> Option<KeyCheck> {
    let check = |vendor, base, path, auth| KeyCheck {
        vendor,
        base,
        path,
        auth,
    };
    Some(match provider {
        "openai" | "openai-api" => check(
            "OpenAI",
            "https://api.openai.com",
            "/v1/models",
            KeyAuth::Bearer,
        ),
        "anthropic" => check(
            "Anthropic",
            "https://api.anthropic.com",
            "/v1/models",
            KeyAuth::Anthropic,
        ),
        "openrouter" => check(
            "OpenRouter",
            "https://openrouter.ai",
            "/api/v1/key",
            KeyAuth::Bearer,
        ),
        "google" | "gemini" => check(
            "Google",
            "https://generativelanguage.googleapis.com",
            "/v1beta/models",
            KeyAuth::Google,
        ),
        "xai" => check("xAI", "https://api.x.ai", "/v1/api-key", KeyAuth::Bearer),
        "groq" => check(
            "Groq",
            "https://api.groq.com",
            "/openai/v1/models",
            KeyAuth::Bearer,
        ),
        "deepseek" => check(
            "DeepSeek",
            "https://api.deepseek.com",
            "/models",
            KeyAuth::Bearer,
        ),
        "mistral" => check(
            "Mistral",
            "https://api.mistral.ai",
            "/v1/models",
            KeyAuth::Bearer,
        ),
        _ => return None,
    })
}

pub(super) fn valid_key(key: &str) -> bool {
    (8..=512).contains(&key.len())
        && !key.starts_with(['!', '-'])
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:+/=~".contains(c))
}

pub(super) fn masked(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(4)..].iter().collect();
    format!("···{tail}")
}

pub(super) fn key_rows(
    provider: &str,
    key: Option<&str>,
    name: Option<&str>,
    from_env: bool,
) -> (String, String) {
    let unnamed = match key {
        Some(key) => format!("API key {}", masked(key)),
        None => "API key".to_string(),
    };
    match (name, from_env) {
        (_, true) => (unnamed, format!("{provider} · from environment")),
        (Some(name), false) => (name.to_string(), format!("{provider} · API key")),
        (None, false) => (unnamed, provider.to_string()),
    }
}

pub(super) fn name_key_profile(
    profile: &mut SlotProfile,
    provider: &str,
    key: Option<&str>,
    name: Option<&str>,
) {
    let (title, line) = key_rows(provider, key, name, false);
    profile.email = title;
    profile.plan = Some(line);
    profile.display_name = name.map(str::to_string);
}

pub(crate) const HERMES_KEY_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn key_name(name: &str) -> Result<Option<String>, EngineError> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.chars().count() > 48 || name.chars().any(char::is_control) {
        return Err(EngineError::Other(
            "A name is one short line — 48 characters at most.".into(),
        ));
    }
    if looks_like_a_key(name) {
        return Err(EngineError::Other(
            "That looks like a key — give it a name instead.".into(),
        ));
    }
    Ok(Some(name.to_string()))
}

const KEY_FRAGMENT: usize = 8;

pub(crate) fn name_holds_key(name: &str, key: &str) -> bool {
    let squashed: Vec<char> = name.chars().filter(|c| !c.is_whitespace()).collect();
    !key.is_empty()
        && (squashed.iter().collect::<String>().contains(key)
            || squashed
                .windows(KEY_FRAGMENT)
                .any(|run| key.contains(&run.iter().collect::<String>())))
}

fn looks_like_a_key(text: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "sk-",
        "sk_",
        "xai-",
        "AIza",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
    ];
    text.split_whitespace().any(|word| {
        let lower = word.to_ascii_lowercase();
        PREFIXES
            .iter()
            .any(|p| word.starts_with(p) || lower.starts_with(&p.to_ascii_lowercase()))
            || word
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .any(|run| run.chars().count() >= 16)
    })
}

pub(super) fn key_entry_secret(harness: HarnessId, entry: &serde_json::Value) -> Option<String> {
    let kind = match harness {
        HarnessId::Pi | HarnessId::ClaudeCode => "api_key",
        HarnessId::Opencode => "api",
        _ => return None,
    };
    (entry.get("type").and_then(|t| t.as_str()) == Some(kind))
        .then(|| str_field(entry, "key"))
        .flatten()
}

pub(super) fn key_detected(
    harness: HarnessId,
    store_key: &str,
    entry: &serde_json::Value,
) -> Option<Detected> {
    let key = key_entry_secret(harness, entry)?;
    let provider = zeron_proto::providers::account_group_label(harness, store_key);
    let plain = valid_key(&key).then_some(key.as_str());
    let identity = match str_field(entry, "baseUrl") {
        Some(url) => format!("{url}\0{key}"),
        None => key.clone(),
    };
    let digest = crate::repos::hex(&Sha256::digest(identity.as_bytes()))[..16].to_string();
    let mut profile = SlotProfile {
        email: String::new(),
        display_name: None,
        organization: None,
        plan: None,
        auth_kind: AgentAuthKind::ApiKey,
    };
    name_key_profile(&mut profile, &provider, plain, None);
    let mut detected = Detected::known(format!("{store_key}:key:{digest}"), profile, entry.clone())
        .keyed(store_key);
    detected.identity_known = false;
    Some(detected)
}

fn key_entry(harness: HarnessId, key: &str) -> serde_json::Value {
    match harness {
        HarnessId::Opencode => serde_json::json!({ "type": "api", "key": key }),
        _ => serde_json::json!({ "type": "api_key", "key": key }),
    }
}

struct Zeroized(String);

impl Drop for Zeroized {
    fn drop(&mut self) {
        unsafe { self.0.as_bytes_mut().fill(0) };
    }
}

fn zeroize_on_drop(text: String) -> Zeroized {
    Zeroized(text)
}

fn without(text: &str, key: &str) -> String {
    if key.is_empty() {
        return text.to_string();
    }
    text.replace(key, "[key]")
}

impl AgentAccounts {
    pub async fn add_api_key(
        &self,
        harness: HarnessId,
        provider: &str,
        key: &str,
        name: Option<&str>,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        self.add_key_at(harness, provider, key, name, None).await
    }

    pub async fn add_key_at(
        &self, harness: HarnessId, provider: &str, key: &str, name: Option<&str>, base_url: Option<&str>,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        let added = self
            .add_api_key_unpublished(harness, provider, key, name, base_url)
            .await;
        self.published(added)
    }

    async fn add_api_key_unpublished(
        &self,
        harness: HarnessId,
        provider: &str,
        key: &str,
        name: Option<&str>,
        base_url: Option<&str>,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        let base_url = claude_base_url(harness == HarnessId::ClaudeCode, base_url)?;
        let key = key.trim();
        let Some(option) = api_key_option(harness, provider) else {
            return Err(EngineError::Other(format!(
                "Zeron doesn't add {provider} keys for {}.",
                stores::cli_name(harness)
            )));
        };
        let valid = if base_url.is_some() {
            (8..=512).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
        } else {
            valid_key(key)
        };
        if !valid {
            return Err(EngineError::Other(format!(
                "That doesn't look like a {} API key — paste the whole key, nothing else.",
                option.label
            )));
        }
        let name = key_name(name.unwrap_or_default())?;
        if name.as_deref().is_some_and(|name| name_holds_key(name, key)) {
            return Err(EngineError::Other("That looks like a key — give it a name instead.".into()));
        }
        if harness == HarnessId::Opencode && self.opencode_keeps_its_own_store() {
            return Err(EngineError::Other(
                "This OpenCode keeps its keys in its own database — add it with \
                 `opencode auth login` there."
                    .into(),
            ));
        }
        if base_url.is_none() {
            self.check_api_key(provider, key).await?;
        }
        if harness == HarnessId::ClaudeCode {
            let _ops = self.inner.ops.lock().await;
            let mut entry = key_entry(harness, key);
            if let Some(url) = base_url {
                entry["baseUrl"] = serde_json::Value::String(url);
            }
            let mut detected = key_detected(harness, provider, &entry)
                .ok_or_else(|| EngineError::Other("Could not save this Claude API key.".into()))?;
            name_key_profile(&mut detected.profile, "Anthropic", Some(key), name.as_deref());
            detected.identity_known = name.is_some();
            self.snapshot_detected(harness, &detected)?;
            self.set_claude_key(Some(&slot_id_for(harness, &detected.account_key)))?;
            return self.list_locked(false).await;
        }
        match harness {
            HarnessId::Hermes => {
                self.add_hermes_key(provider, key, name.as_deref()).await?;
                let _ops = self.inner.ops.lock().await;
                self.list_locked(false).await
            }
            HarnessId::Pi | HarnessId::Opencode => {
                let entry = key_entry(harness, key);
                let mut detected = key_detected(harness, provider, &entry)
                    .ok_or_else(|| EngineError::Other("That key couldn't be stored.".into()))?;
                let group = zeron_proto::providers::account_group_label(harness, provider);
                name_key_profile(&mut detected.profile, &group, Some(key), name.as_deref());
                self.save_new_login(harness, &detected).await?;
                let _ops = self.inner.ops.lock().await;
                if let Some(name) = name
                    && let Some(mut slot) =
                        self.read_slot(harness, &slot_id_for(harness, &detected.account_key))
                    && slot.profile.display_name.as_deref() != Some(name.as_str())
                {
                    name_key_profile(&mut slot.profile, &group, Some(key), Some(&name));
                    self.write_slot(&slot)?;
                }
                self.list_locked(false).await
            }
            _ => Err(EngineError::Other("No API keys for this agent.".into())),
        }
    }

    async fn check_api_key(&self, provider: &str, key: &str) -> Result<(), EngineError> {
        let Some(check) = key_check(provider) else {
            return Err(EngineError::Other(
                "Zeron can't check that provider's keys yet.".into(),
            ));
        };
        let base = self
            .inner
            .endpoints
            .api_key_check
            .as_deref()
            .unwrap_or(check.base)
            .trim_end_matches('/');
        let request = self
            .inner
            .http
            .get(format!("{base}{}", check.path))
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(10));
        let request = match check.auth {
            KeyAuth::Bearer => request.bearer_auth(key),
            KeyAuth::Anthropic => request
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01"),
            KeyAuth::Google => request.header("x-goog-api-key", key),
        };
        let vendor = check.vendor;
        let response = request.send().await.map_err(|_| {
            EngineError::Other(format!(
                "Couldn't reach {vendor} to check the key — try again."
            ))
        })?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        Err(EngineError::Other(match status.as_u16() {
            400 | 401 | 403 => format!("{vendor} didn't accept that key — check it and try again."),
            402 => format!("{vendor} accepted the key, but its account has no credit."),
            429 => format!("{vendor} is rate limiting right now — try the key again in a minute."),
            _ => format!("{vendor} couldn't check the key ({status}) — try again."),
        }))
    }

    async fn add_hermes_key(
        &self,
        provider: &str,
        key: &str,
        name: Option<&str>,
    ) -> Result<(), EngineError> {
        let label = name.map(|name| format!("--label={name}"));
        let mut args = vec!["auth", "add", provider, "--type", "api-key"];
        if let Some(label) = &label {
            args.push(label);
        }
        let mut command = self.cli_command(HarnessId::Hermes, &args).await?;
        command.kill_on_drop(true);
        command
            .env("HERMES_HOME", &self.inner.config.hermes_home)
            .stdin(zeron_harness::process::Stdio::piped())
            .stdout(zeron_harness::process::Stdio::piped())
            .stderr(zeron_harness::process::Stdio::piped());
        #[cfg(unix)]
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .map_err(|e| EngineError::Other(format!("Couldn't run hermes: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt as _;
            let line = zeroize_on_drop(format!("{key}\n"));
            let _ = stdin.write_all(line.0.as_bytes()).await;
            let _ = stdin.shutdown().await;
        }
        let output = tokio::time::timeout(HERMES_KEY_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| EngineError::Other("hermes didn't finish adding the key.".into()))?
            .map_err(|e| EngineError::Other(format!("hermes failed: {e}")))?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        let said = without(said.trim(), key);
        let last = said
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty() && !l.contains("GetPassWarning"))
            .unwrap_or("hermes refused the key");
        Err(EngineError::Other(zeron_harness::redact::redact_output(
            &without(last.trim(), key),
        )))
    }

    pub(super) fn opencode_keeps_its_own_store(&self) -> bool {
        let Some(dir) = self.inner.config.opencode_auth_file.parent() else {
            return false;
        };
        let db = dir.join("opencode.db");
        if !db.exists() {
            return false;
        }
        let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return false;
        };
        conn.query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'credential'",
            [],
            |_| Ok(()),
        )
        .is_ok()
    }
}

impl AgentAccounts {
    pub async fn rename_account(
        &self,
        harness: HarnessId,
        account_id: &str,
        name: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        let renamed = self
            .rename_account_unpublished(harness, account_id, name)
            .await;
        self.published(renamed)
    }

    async fn rename_account_unpublished(
        &self,
        harness: HarnessId,
        account_id: &str,
        name: &str,
    ) -> Result<AgentAccountsSnapshot, EngineError> {
        if account_id.len() != 16
            || !account_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(EngineError::Other("Unknown account.".into()));
        }
        if harness == HarnessId::Hermes {
            return Err(EngineError::Other(
                "Hermes names its own keys — rename one with `hermes auth`.".into(),
            ));
        }
        let _ops = self.inner.ops.lock().await;
        let mut slot = self
            .read_slot(harness, account_id)
            .filter(|slot| slot.profile.auth_kind == AgentAuthKind::ApiKey)
            .ok_or_else(|| EngineError::Other("Only an API key takes a name here.".into()))?;
        let key = key_entry_secret(harness, &slot.credentials);
        let provider = zeron_proto::providers::account_group_label(
            harness,
            slot.store_key.as_deref().unwrap_or_default(),
        );
        let name = key_name(name)?;
        let plain = key.as_deref().filter(|k| valid_key(k));
        name_key_profile(&mut slot.profile, &provider, plain, name.as_deref());
        self.write_slot(&slot)?;
        self.list_locked(false).await
    }
}
