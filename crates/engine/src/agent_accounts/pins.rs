use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeron_proto::{AgentAccount, AgentAuthKind, HarnessId};

use super::muse::OWN_LOGIN;
use super::{AgentAccounts, MuseRunEnvironment, lock, now_ms, str_field, write_file_atomic};

const LIVE: &str = "live";
const CLAUDE_REFRESH_MARGIN: Duration = Duration::from_secs(10 * 60);
const CLEARED_KEPT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
pub(super) const PINS_FILE: &str = "pins.json";

pub type PinHook = Arc<dyn Fn(HarnessId, String) -> BoxFuture<'static, Option<String>> + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub struct ChatPin {
    pub chat: String,
    pub harness: HarnessId,
    pub account: String,
    pub since: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct PinEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    since: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct PinState {
    #[serde(default)]
    chats: HashMap<String, HashMap<HarnessId, PinEntry>>,
}

impl PinState {
    pub(super) fn load(file: &std::path::Path) -> Self {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn entry(&self, harness: HarnessId, chat: &str) -> Option<&PinEntry> {
        self.chats.get(chat)?.get(&harness)
    }
}

#[derive(Debug)]
pub(crate) struct PinRun {
    pub env: BTreeMap<String, String>,
    pub credential: String,
}

fn fingerprint(prefix: &str, secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{prefix}:{hex}")
}

fn pinnable(harness: HarnessId) -> bool {
    matches!(harness, HarnessId::ClaudeCode | HarnessId::Codex | HarnessId::Muse)
}

impl AgentAccounts {
    fn persist_pins(&self, state: &PinState) {
        let Ok(root) = self.inner.config.private_root() else { return };
        let Ok(bytes) = serde_json::to_vec_pretty(state) else { return };
        if let Err(err) = write_file_atomic(&root.join(PINS_FILE), &bytes, false) {
            tracing::warn!(error = %err, "could not save the chat pins");
        }
    }

    pub fn set_pin_hook(&self, hook: PinHook) {
        *lock(&self.inner.pin_hook) = Some(hook);
    }

    pub fn pin_mechanism(&self, account: &AgentAccount) -> Option<&'static str> {
        // (Nor one whose credential the provider rejected.)
        if account.auth_kind == Some(AgentAuthKind::ApiKey) || account.invalid {
            return None;
        }
        match account.harness {
            HarnessId::ClaudeCode => self
                .read_slot(account.harness, &account.id)
                .is_some_and(|slot| slot.credentials.get("claudeAiOauth").is_some())
                .then_some("env"),
            HarnessId::Codex => self
                .read_slot(account.harness, &account.id)
                .is_some_and(|slot| slot.credentials.get("tokens").is_some())
                .then_some("home"),
            HarnessId::Muse if account.id != OWN_LOGIN => {
                self.read_slot(account.harness, &account.id).is_some().then_some("root")
            }
            _ => None,
        }
    }

    pub fn pinned_account(&self, harness: HarnessId, chat: &str) -> Option<String> {
        lock(&self.inner.pins).entry(harness, chat).and_then(|e| e.account.clone())
    }

    pub fn pins(&self) -> Vec<ChatPin> {
        let mut pins: Vec<ChatPin> = lock(&self.inner.pins)
            .chats
            .iter()
            .flat_map(|(chat, by_harness)| {
                by_harness.iter().filter_map(move |(harness, entry)| {
                    Some(ChatPin {
                        chat: chat.clone(),
                        harness: *harness,
                        account: entry.account.clone()?,
                        since: entry.since,
                    })
                })
            })
            .collect();
        pins.sort_by(|a, b| (a.since, &a.chat).cmp(&(b.since, &b.chat)));
        pins
    }

    pub fn set_pin(&self, harness: HarnessId, chat: &str, account: Option<&str>) {
        let now = now_ms();
        let mut state = lock(&self.inner.pins);
        let by_harness = state.chats.entry(chat.to_owned()).or_default();
        match account {
            Some(account) => {
                by_harness.insert(harness, PinEntry { account: Some(account.to_owned()), since: now });
            }
            None => {
                if by_harness.get(&harness).is_some_and(|e| e.account.is_some()) {
                    by_harness.insert(harness, PinEntry { account: None, since: now });
                }
            }
        }
        state.chats.retain(|_, by| {
            by.retain(|_, e| e.account.is_some() || now - e.since < CLEARED_KEPT_MS);
            !by.is_empty()
        });
        let snapshot = state.clone();
        drop(state);
        self.persist_pins(&snapshot);
    }

    async fn pin_for_run(&self, harness: HarnessId, chat: &str) -> Option<String> {
        let existing = lock(&self.inner.pins).entry(harness, chat).cloned();
        if let Some(entry) = existing {
            return entry.account;
        }
        let hook = lock(&self.inner.pin_hook).clone()?;
        hook(harness, chat.to_owned()).await
    }

    pub(crate) async fn pin_run(&self, harness: HarnessId, account: &str) -> Result<Option<PinRun>, String> {
        match harness {
            HarnessId::ClaudeCode => {
                let Some(slot) = self.read_slot(harness, account) else { return Ok(None) };
                if self.claude_key().is_none() && !self.claude_slot_is_not_live(&slot).await {
                    return Ok(None);
                }
                let oauth = slot.credentials.get("claudeAiOauth").cloned().unwrap_or_default();
                let who = slot.profile.email.clone();
                let signed_out = || format!("{who} needs signing in again (Settings → Accounts), or pin this chat to another account");
                let mut token = str_field(&oauth, "accessToken").ok_or_else(signed_out)?;
                let expires = oauth.get("expiresAt").and_then(|v| v.as_i64()).unwrap_or(0);
                if expires - now_ms() < CLAUDE_REFRESH_MARGIN.as_millis() as i64 {
                    match self.refresh_claude_slot(&slot).await {
                        Ok(Some(fresh)) => token = fresh,
                        Ok(None) => {}
                        Err(_) => return Err(signed_out()),
                    }
                }
                Ok(Some(PinRun {
                    credential: fingerprint("claude", &token),
                    env: BTreeMap::from([("CLAUDE_CODE_OAUTH_TOKEN".to_owned(), token)]),
                }))
            }
            HarnessId::Codex => self.codex_pin_run(account).await,
            HarnessId::Muse => {
                if self.read_slot(harness, account).is_none() {
                    return Ok(None);
                }
                let env = self.muse_env(account).map_err(|e| e.to_string())?;
                Ok(Some(PinRun { env, credential: account.to_owned() }))
            }
            _ => Ok(None),
        }
    }
}

pub struct PinRunEnvironment(pub AgentAccounts);

#[async_trait::async_trait]
impl crate::registry::RunEnvironment for PinRunEnvironment {
    async fn prepare(
        &self,
        harness: HarnessId,
        chat_id: Option<&str>,
        request: &mut zeron_proto::RunRequest,
    ) -> Result<(), String> {
        if pinnable(harness)
            && let Some(chat) = chat_id
            && let Some(account) = self.0.pin_for_run(harness, chat).await
            && let Some(run) = self.0.pin_run(harness, &account).await?
        {
            for (key, value) in run.env {
                request.env.entry(key).or_insert(value);
            }
            return Ok(());
        }
        if harness == HarnessId::ClaudeCode && !request.env.contains_key("ANTHROPIC_API_KEY") && !request.env.contains_key("CLAUDE_CODE_OAUTH_TOKEN")
            && let Some(slot) = self.0.claude_key()
            && let Some(key) = str_field(&slot.credentials, "key")
        {
            request.env.insert("ANTHROPIC_API_KEY".into(), key);
            request.env.insert("ANTHROPIC_BASE_URL".into(), str_field(&slot.credentials, "baseUrl").unwrap_or_else(|| "https://api.anthropic.com".into()));
        }
        MuseRunEnvironment(self.0.clone()).prepare(harness, chat_id, request).await
    }

    async fn credential(&self, harness: HarnessId, chat_id: Option<&str>) -> Option<String> {
        let pinned = chat_id
            .filter(|_| pinnable(harness))
            .and_then(|chat| lock(&self.0.inner.pins).entry(harness, chat).cloned());
        if let Some(entry) = pinned {
            let run = match entry.account {
                Some(account) => self.0.pin_run(harness, &account).await.ok().flatten(),
                None => None,
            };
            if let Some(run) = run {
                return Some(run.credential);
            }
            if harness != HarnessId::Muse {
                return Some(self.0.claude_key().map_or_else(|| LIVE.to_owned(), |slot| slot.id));
            }
        }
        if harness == HarnessId::ClaudeCode && let Some(slot) = self.0.claude_key() {
            return Some(slot.id);
        }
        MuseRunEnvironment(self.0.clone()).credential(harness, chat_id).await
    }

    async fn record_usage(
        &self,
        harness: HarnessId,
        credential: &str,
        windows: Vec<zeron_proto::AgentUsageWindow>,
        plan_label: Option<String>,
    ) {
        MuseRunEnvironment(self.0.clone())
            .record_usage(harness, credential, windows, plan_label)
            .await;
    }
}

#[cfg(test)]
mod tests;
