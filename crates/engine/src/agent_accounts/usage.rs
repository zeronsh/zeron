use super::stores::{
    DEVIN_SERVERS, GROK_ISSUERS, NOUS_PORTALS, Upstream, copilot_api_base, devin_api_key,
    trusted_base, upstream_of,
};
use super::*;

pub(super) const GROK_USAGE_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
pub(super) const NOUS_PORTAL: &str = "https://portal.nousresearch.com";
const DEVIN_STATUS_RPC: &str = "exa.seat_management_pb.SeatManagementService/GetUserStatus";
const DEVIN_DEFAULT_API_SERVER: &str = "https://server.codeium.com";
const DEVIN_CLI_VERSION: &str = "3000.11.3";
pub(super) const ANTIGRAVITY_API: &str = "https://daily-cloudcode-pa.googleapis.com";
const ANTIGRAVITY_PROD_API: &str = "https://cloudcode-pa.googleapis.com";
const ANTIGRAVITY_USER_AGENT: &str = "antigravity/acp/zeron";
fn antigravity_client() -> serde_json::Value {
    serde_json::json!({ "ideType": "ANTIGRAVITY", "pluginType": "GEMINI" })
}

fn antigravity_tier_base(configured_api: &str) -> &str {
    let trimmed = configured_api.trim_end_matches('/');
    if trimmed == ANTIGRAVITY_API {
        ANTIGRAVITY_PROD_API
    } else {
        trimmed
    }
}

fn antigravity_quota_base<'a>(configured_api: &'a str, assist: &serde_json::Value) -> &'a str {
    let trimmed = configured_api.trim_end_matches('/');
    if trimmed != ANTIGRAVITY_API && trimmed != ANTIGRAVITY_PROD_API {
        return trimmed;
    }
    let uses_gcp_tos = assist
        .get("paidTier")
        .and_then(|t| t.get("usesGcpTos"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if uses_gcp_tos {
        ANTIGRAVITY_PROD_API
    } else {
        ANTIGRAVITY_API
    }
}

fn antigravity_project(assist: &serde_json::Value) -> Option<String> {
    let project = assist.get("cloudaicompanionProject")?;
    project
        .as_str()
        .or_else(|| project.get("id")?.as_str())
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
}

fn with_tiers(quota: &mut serde_json::Value, assist: &serde_json::Value) {
    if let Some(quota) = quota.as_object_mut() {
        for tier in ["paidTier", "currentTier"] {
            if let Some(value) = assist.get(tier) {
                quota.insert(tier.into(), value.clone());
            }
        }
    }
}

impl AgentAccounts {
    pub(super) async fn grok_usage(
        &self,
        slot: &Slot,
        is_active: bool,
    ) -> Result<UsageSnapshot, ProbeError> {
        let missing = ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        };
        let access_token = str_field(&slot.credentials, "key").ok_or(missing)?;
        match self.grok_usage_request(&access_token).await {
            Err(ProbeError::Unauthorized { status })
                if !is_active && self.inner.endpoints.allow_slot_refresh =>
            {
                match self.refresh_grok_slot(slot).await? {
                    Some(fresh) => self.grok_usage_request(&fresh).await,
                    None => Err(ProbeError::Unauthorized { status }),
                }
            }
            result => result,
        }
    }

    async fn grok_usage_request(&self, access_token: &str) -> Result<UsageSnapshot, ProbeError> {
        let body = probe_json(
            "grok",
            "usage",
            self.inner
                .http
                .get(&self.inner.endpoints.grok_usage)
                .bearer_auth(access_token)
                .header("X-XAI-Token-Auth", "xai-grok-cli"),
        )
        .await?;
        grok_usage_snapshot(&body).ok_or_else(|| schema_error("grok", &body))
    }

    async fn refresh_grok_slot(&self, slot: &Slot) -> Result<Option<String>, ProbeError> {
        if !lock(&self.inner.inflight_refreshes).insert(slot.id.clone()) {
            return Ok(None);
        }
        let _release = InflightGuard {
            set: &self.inner.inflight_refreshes,
            keys: vec![slot.id.clone()],
        };
        let missing = ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        };
        let entry = &slot.credentials;
        let refresh_token = str_field(entry, "refresh_token").ok_or(missing.clone())?;
        let client_id = str_field(entry, "oidc_client_id").ok_or(missing)?;
        let issuer = trusted_base(
            &str_field(entry, "oidc_issuer").unwrap_or_else(|| "https://auth.x.ai".to_string()),
            GROK_ISSUERS,
            self.inner.endpoints.allow_loopback_http,
        )
        .ok_or(ProbeError::UntrustedEndpoint)?;
        let body = probe_json(
            "grok",
            "refresh",
            self.inner
                .http
                .post(format!(
                    "{}/oauth2/token",
                    issuer.as_str().trim_end_matches('/')
                ))
                .form(&[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh_token.as_str()),
                    ("client_id", client_id.as_str()),
                ]),
        )
        .await
        .map_err(|error| match error {
            ProbeError::Http { status: 400, .. } => ProbeError::Unauthorized { status: 400 },
            other => other,
        })?;
        let access_token =
            str_field(&body, "access_token").ok_or_else(|| schema_error("grok", &body))?;
        let expires_in = body
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600);
        let mut credentials = slot.credentials.clone();
        if let Some(entry) = credentials.as_object_mut() {
            entry.insert("key".into(), serde_json::json!(access_token));
            if let Some(rotated) = str_field(&body, "refresh_token") {
                entry.insert("refresh_token".into(), serde_json::json!(rotated));
            }
            entry.insert(
                "expires_at".into(),
                serde_json::json!(
                    (Utc::now() + chrono::TimeDelta::seconds(expires_in)).to_rfc3339()
                ),
            );
        }
        let mut refreshed = slot.clone();
        refreshed.credentials = credentials;
        refreshed.saved_at = now_ms();
        if let Err(err) = self.write_slot(&refreshed) {
            tracing::warn!(slot = %slot.id, error = %err, "refreshed grok slot write failed");
        }
        Ok(Some(access_token))
    }

    pub(super) async fn devin_usage(&self, slot: &Slot) -> Result<UsageSnapshot, ProbeError> {
        let api_key = devin_api_key(&slot.credentials).ok_or(ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        })?;
        let server = trusted_base(
            &str_field(&slot.credentials, "api_server_url")
                .unwrap_or_else(|| DEVIN_DEFAULT_API_SERVER.to_string()),
            DEVIN_SERVERS,
            self.inner.endpoints.allow_loopback_http,
        )
        .ok_or(ProbeError::UntrustedEndpoint)?;
        let server = server.as_str();
        let body = probe_json(
            "devin",
            "usage",
            self.inner
                .http
                .post(format!(
                    "{}/{DEVIN_STATUS_RPC}",
                    server.trim_end_matches('/')
                ))
                .header("Connect-Protocol-Version", "1")
                .json(&serde_json::json!({
                    "metadata": {
                        "apiKey": api_key,
                        "ideName": "devin-cli",
                        "ideVersion": DEVIN_CLI_VERSION,
                        "extensionName": "devin-cli",
                        "extensionVersion": DEVIN_CLI_VERSION,
                        "locale": "en_US",
                        "os": std::env::consts::OS,
                        "sessionId": "zeron-accounts",
                        "requestId": "1",
                    }
                })),
        )
        .await?;
        let (snapshot, identity) =
            devin_usage_snapshot(&body).ok_or_else(|| schema_error("devin", &body))?;
        let mut updated = slot.clone();
        if let Some(email) = identity.email {
            updated.profile.email = email;
        }
        if identity.name.is_some() {
            updated.profile.display_name = identity.name;
        }
        if snapshot.plan_label.is_some() {
            updated.profile.plan = snapshot.plan_label.clone();
        }
        if updated.profile.email != slot.profile.email
            || updated.profile.display_name != slot.profile.display_name
            || updated.profile.plan != slot.profile.plan
        {
            updated.saved_at = now_ms();
            if let Err(err) = self.write_slot(&updated) {
                tracing::warn!(slot = %slot.id, error = %err, "devin identity write-back failed");
            }
        }
        Ok(snapshot)
    }

    pub(super) async fn antigravity_usage(&self, slot: &Slot) -> Result<UsageSnapshot, ProbeError> {
        let missing = ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        };
        let token = &slot.credentials;
        if let (Some(refresh_token), Some(client_id)) = (
            str_field(token, "refresh_token"),
            str_field(token, "client_id"),
        ) {
            let fresh_enough = antigravity_token_expiry(token)
                .is_some_and(|exp| exp > Utc::now() + chrono::TimeDelta::minutes(2));
            if fresh_enough
                && let Some(existing) = str_field(token, "token")
                    .or_else(|| str_field(token, "access_token"))
                    .filter(|s| s != "expired")
            {
                match self.antigravity_usage_with_token(token, &existing).await {
                    Ok(snapshot) => return Ok(snapshot),
                    Err(ProbeError::Unauthorized { .. }) => {}
                    Err(other) => return Err(other),
                }
            }
            if !lock(&self.inner.inflight_refreshes).insert(slot.id.clone()) {
                return Err(ProbeError::Network { timeout: false });
            }
            let _release = InflightGuard {
                set: &self.inner.inflight_refreshes,
                keys: vec![slot.id.clone()],
            };
            let client_secret = str_field(token, "client_secret").unwrap_or_default();
            let refreshed = probe_json(
                "antigravity",
                "refresh",
                self.inner.http.post(&self.inner.endpoints.google_token).form(&[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh_token.as_str()),
                    ("client_id", client_id.as_str()),
                    ("client_secret", client_secret.as_str()),
                ]),
            )
            .await
            .map_err(|error| match error {
                ProbeError::Http { status: 400, .. } => ProbeError::Unauthorized { status: 400 },
                other => other,
            })?;
            let access_token = str_field(&refreshed, "access_token")
                .ok_or_else(|| schema_error("antigravity", &refreshed))?;
            let expires_in = refreshed
                .get("expires_in")
                .and_then(|v| v.as_i64())
                .unwrap_or(3600);
            let mut updated_creds = token.clone();
            if let Some(obj) = updated_creds.as_object_mut() {
                obj.insert("token".into(), serde_json::json!(access_token));
                obj.insert(
                    "expiry".into(),
                    serde_json::json!(
                        (Utc::now() + chrono::TimeDelta::seconds(expires_in))
                            .format("%Y-%m-%dT%H:%M:%S")
                            .to_string()
                    ),
                );
                if let Some(rotated) = str_field(&refreshed, "refresh_token") {
                    obj.insert("refresh_token".into(), serde_json::json!(rotated));
                }
            }
            let mut updated = slot.clone();
            updated.source_fingerprint = slot
                .source_fingerprint
                .clone()
                .or_else(|| Some(antigravity_credential_fingerprint(&slot.credentials)));
            updated.credentials = updated_creds.clone();
            updated.saved_at = now_ms();
            if let Err(err) = self.write_slot(&updated) {
                tracing::warn!(slot = %slot.id, error = %err, "refreshed Antigravity legacy slot write failed");
            }
            return self
                .antigravity_usage_with_token(&updated_creds, &access_token)
                .await;
        }

        if !is_unified_antigravity_token(token) {
            return Err(missing);
        }

        let mut source = token.clone();
        if let Some(home) = self.inner.config.antigravity_home.as_deref()
            && let Some(disk) = read_json(&zeron_harness::acp::antigravity_oauth_token_file(home))
            && antigravity_refresh_token(&disk) == antigravity_refresh_token(token)
        {
            let disk_exp = antigravity_token_expiry(&disk);
            let slot_exp = antigravity_token_expiry(token);
            if disk_exp > slot_exp || antigravity_access_token(&source).is_none() {
                source = disk;
            }
        }
        let usable = |doc: &serde_json::Value| {
            antigravity_access_token(doc).is_some()
                && antigravity_token_expiry(doc)
                    .is_some_and(|exp| exp > Utc::now() + chrono::TimeDelta::minutes(2))
        };
        if self.inner.config.antigravity_keychain
            && !usable(&source)
            && let Some(kc) = read_antigravity_keychain_token().await
            && is_unified_antigravity_token(&kc)
            && antigravity_refresh_token(&kc) == antigravity_refresh_token(token)
        {
            let kc_exp = antigravity_token_expiry(&kc);
            let src_exp = antigravity_token_expiry(&source);
            if kc_exp > src_exp || antigravity_access_token(&source).is_none() {
                source = kc;
            }
        }

        if usable(&source)
            && let Some(access_token) = antigravity_access_token(&source)
        {
            match self.antigravity_usage_with_token(&source, &access_token).await {
                Ok(snapshot) => return Ok(snapshot),
                Err(ProbeError::Unauthorized { status: 401 }) => {
                    // Fall through to refresh once via the unified CLI.
                }
                Err(other) => return Err(other),
            }
        }

        if !lock(&self.inner.inflight_refreshes).insert(slot.id.clone()) {
            return Err(ProbeError::Network { timeout: false });
        }
        let _release = InflightGuard {
            set: &self.inner.inflight_refreshes,
            keys: vec![slot.id.clone()],
        };
        let Some(acp) = self
            .acp_harness(HarnessId::Antigravity)
            .filter(|h| h.uses_unified_antigravity_cli())
        else {
            return Err(ProbeError::Unauthorized { status: 401 });
        };
        let refreshed_doc = acp
            .refresh_antigravity_oauth_token(&source)
            .await
            .map_err(|err| {
                tracing::warn!(slot = %slot.id, error = %err, "Antigravity CLI token refresh failed");
                match zeron_harness::CatalogFailure::classify(&err) {
                    zeron_harness::CatalogFailureCode::AuthRequired => {
                        ProbeError::Unauthorized { status: 401 }
                    }
                    zeron_harness::CatalogFailureCode::Timeout => {
                        ProbeError::Network { timeout: true }
                    }
                    _ => ProbeError::Network { timeout: false },
                }
            })?;
        let access_token = antigravity_access_token(&refreshed_doc)
            .ok_or_else(|| schema_error("antigravity", &refreshed_doc))?;
        let mut updated = slot.clone();
        updated.source_fingerprint = slot
            .source_fingerprint
            .clone()
            .or_else(|| Some(antigravity_credential_fingerprint(&slot.credentials)));
        updated.credentials = refreshed_doc.clone();
        updated.saved_at = now_ms();
        if let Err(err) = self.write_slot(&updated) {
            tracing::warn!(slot = %slot.id, error = %err, "refreshed Antigravity slot write failed");
        }
        self.antigravity_usage_with_token(&refreshed_doc, &access_token)
            .await
    }

    async fn antigravity_usage_with_token(
        &self,
        token: &serde_json::Value,
        access_token: &str,
    ) -> Result<UsageSnapshot, ProbeError> {
        let tier_api = antigravity_tier_base(&self.inner.endpoints.antigravity_api);
        let assist = probe_json(
            "antigravity",
            "tier",
            self.inner
                .http
                .post(format!("{tier_api}/v1internal:loadCodeAssist"))
                .bearer_auth(access_token)
                .header(reqwest::header::USER_AGENT, ANTIGRAVITY_USER_AGENT)
                .json(&serde_json::json!({ "metadata": antigravity_client() })),
        )
        .await?;
        let project = str_field(token, "project_id")
            .or_else(|| antigravity_project(&assist))
            .ok_or_else(|| schema_error("antigravity", &assist))?;
        let quota_api = antigravity_quota_base(&self.inner.endpoints.antigravity_api, &assist);
        let mut quota = probe_json(
            "antigravity",
            "usage",
            self.inner
                .http
                .post(format!("{quota_api}/v1internal:retrieveUserQuotaSummary"))
                .bearer_auth(access_token)
                .header(reqwest::header::USER_AGENT, ANTIGRAVITY_USER_AGENT)
                .json(&serde_json::json!({ "project": project })),
        )
        .await?;
        with_tiers(&mut quota, &assist);
        antigravity_usage_snapshot(&quota).ok_or_else(|| schema_error("antigravity", &quota))
    }

    pub(super) async fn keyed_usage(
        &self,
        harness: HarnessId,
        slot: &Slot,
    ) -> Result<UsageSnapshot, ProbeError> {
        let missing = ProbeError::NoCredentials {
            why: NoCredentials::Missing,
        };
        let key = slot.store_key.as_deref().ok_or(missing.clone())?;
        let creds = &slot.credentials;
        if harness == HarnessId::Hermes {
            if str_field(creds, "auth_type").as_deref() == Some("api_key") {
                return Err(ProbeError::NoCredentials {
                    why: NoCredentials::ApiKey,
                });
            }
            let access = str_field(creds, "access_token").ok_or(missing)?;
            return match key {
                "openai-codex" => {
                    let account = jwt_claims(&access)
                        .and_then(|c| {
                            c.get("https://api.openai.com/auth")
                                .and_then(|a| str_field(a, "chatgpt_account_id"))
                        })
                        .unwrap_or_default();
                    self.openai_usage("hermes", &access, &account).await
                }
                "nous" => {
                    let portal = match str_field(creds, "portal_base_url") {
                        Some(raw) => trusted_base(
                            &raw,
                            NOUS_PORTALS,
                            self.inner.endpoints.allow_loopback_http,
                        )
                        .ok_or(ProbeError::UntrustedEndpoint)?
                        .as_str()
                        .to_string(),
                        None => self.inner.endpoints.nous_portal.clone(),
                    };
                    self.nous_usage(&portal, &access).await
                }
                _ => Err(ProbeError::NoCredentials {
                    why: NoCredentials::Unsupported,
                }),
            };
        }
        if api_keys::key_entry_secret(harness, creds).is_some() {
            return Err(ProbeError::NoCredentials {
                why: NoCredentials::ApiKey,
            });
        }
        match upstream_of(harness, key) {
            Some(Upstream::OpenAi) => {
                let access = str_field(creds, "access").ok_or(missing)?;
                let account = str_field(creds, "accountId").unwrap_or_default();
                self.openai_usage(stores::cli_name(harness), &access, &account)
                    .await
            }
            Some(Upstream::Anthropic) => {
                let access = str_field(creds, "access").ok_or(missing)?;
                self.claude_usage_request(&access).await
            }
            Some(Upstream::Copilot) => {
                let token = str_field(creds, "refresh").ok_or(missing)?;
                let api = copilot_api_base(
                    creds,
                    &self.inner.endpoints.github_api,
                    self.inner.endpoints.allow_loopback_http,
                )
                .ok_or(ProbeError::UntrustedEndpoint)?;
                self.copilot_usage(&api, &token).await
            }
            None => Err(ProbeError::NoCredentials {
                why: NoCredentials::Unsupported,
            }),
        }
    }

    async fn openai_usage(
        &self,
        provider: &'static str,
        access_token: &str,
        account_id: &str,
    ) -> Result<UsageSnapshot, ProbeError> {
        let body = probe_json(
            provider,
            "usage",
            self.inner
                .http
                .get(&self.inner.endpoints.codex_usage)
                .bearer_auth(access_token)
                .header("chatgpt-account-id", account_id),
        )
        .await?;
        codex_usage_snapshot(&body).ok_or_else(|| schema_error(provider, &body))
    }

    async fn copilot_usage(&self, api: &str, token: &str) -> Result<UsageSnapshot, ProbeError> {
        let body = probe_json(
            "copilot",
            "usage",
            self.inner
                .http
                .get(format!(
                    "{}/copilot_internal/user",
                    api.trim_end_matches('/')
                ))
                .header("Authorization", format!("token {token}"))
                .header("Accept", "application/json")
                .header("User-Agent", "zeron"),
        )
        .await?;
        copilot_usage_snapshot(&body).ok_or_else(|| schema_error("copilot", &body))
    }

    async fn nous_usage(
        &self,
        portal: &str,
        access_token: &str,
    ) -> Result<UsageSnapshot, ProbeError> {
        let body = probe_json(
            "nous",
            "usage",
            self.inner
                .http
                .get(format!(
                    "{}/api/oauth/account",
                    portal.trim_end_matches('/')
                ))
                .bearer_auth(access_token)
                .header("Accept", "application/json"),
        )
        .await?;
        nous_usage_snapshot(&body).ok_or_else(|| schema_error("nous", &body))
    }
}

pub(super) fn grok_usage_snapshot(body: &serde_json::Value) -> Option<UsageSnapshot> {
    let config = body.get("config")?;
    let period = config.get("currentPeriod");
    let used_percent = config
        .get("productUsage")
        .and_then(|u| u.as_array())
        .and_then(|products| {
            products.iter().find_map(|p| {
                (p.get("product").and_then(|v| v.as_str()) == Some("GrokBuild"))
                    .then(|| p.get("usagePercent").and_then(|v| v.as_f64()).unwrap_or(0.0))
            })
        })
        .or_else(|| config.get("creditUsagePercent").and_then(|v| v.as_f64()))
        .or_else(|| (period.is_some() || config.get("billingPeriodEnd").is_some()).then_some(0.0))?;
    let label = match period.and_then(|p| p.get("type")).and_then(|v| v.as_str()) {
        Some("USAGE_PERIOD_TYPE_DAILY") => "Day",
        Some("USAGE_PERIOD_TYPE_WEEKLY") => "Week",
        Some("USAGE_PERIOD_TYPE_MONTHLY") => "Month",
        _ => "Period",
    };
    Some(UsageSnapshot {
        windows: vec![AgentUsageWindow {
            label: label.to_string(),
            used_fraction: (used_percent / 100.0) as f32,
            resets_at: parse_when(
                period
                    .and_then(|p| p.get("end"))
                    .or_else(|| config.get("billingPeriodEnd")),
            ),
        }],
        plan_label: None,
        codex_reset_credits: None,
    })
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct DevinIdentity {
    pub(super) email: Option<String>,
    pub(super) name: Option<String>,
}

pub(super) fn devin_usage_snapshot(
    body: &serde_json::Value,
) -> Option<(UsageSnapshot, DevinIdentity)> {
    let status = body.get("userStatus")?;
    let identity = DevinIdentity {
        email: str_field(status, "email"),
        name: str_field(status, "name").or_else(|| str_field(status, "displayName")),
    };
    let plan = status.get("planStatus");
    let mut windows = Vec::new();
    if let Some(plan) = plan {
        for (percent_key, reset_key, label) in [
            ("dailyQuotaRemainingPercent", "dailyQuotaResetAtUnix", "Day"),
            (
                "weeklyQuotaRemainingPercent",
                "weeklyQuotaResetAtUnix",
                "Week",
            ),
        ] {
            if let Some(remaining) = plan.get(percent_key).and_then(json_f64) {
                windows.push(AgentUsageWindow {
                    label: label.to_string(),
                    used_fraction: ((100.0 - remaining) / 100.0).clamp(0.0, 1.0) as f32,
                    resets_at: json_secs(plan.get(reset_key)),
                });
            }
        }
    }
    let info = plan.and_then(|p| p.get("planInfo"));
    let plan_label = devin_plan_label(
        info.and_then(|i| str_field(i, "teamsTier")).as_deref(),
        info.and_then(|i| str_field(i, "planName")).as_deref(),
    );
    (identity.email.is_some() || !windows.is_empty()).then_some((
        UsageSnapshot {
            windows,
            plan_label,
            codex_reset_credits: None,
        },
        identity,
    ))
}

pub(super) fn devin_plan_label(tier: Option<&str>, plan_name: Option<&str>) -> Option<String> {
    if let Some(rest) = tier.and_then(|t| t.strip_prefix("TEAMS_TIER_"))
        && !matches!(rest, "" | "UNSPECIFIED")
    {
        let words: Vec<String> = rest
            .split('_')
            .filter(|w| !w.is_empty())
            .map(|w| {
                let mut chars = w.chars();
                match chars.next() {
                    Some(first) => format!("{}{}", first, chars.as_str().to_lowercase()),
                    None => String::new(),
                }
            })
            .collect();
        let label = words.join(" ");
        return Some(if label.starts_with("Devin") {
            label
        } else {
            format!("Devin {label}")
        });
    }
    plan_name.map(|name| {
        if name.starts_with("Devin") {
            name.to_string()
        } else {
            format!("Devin {name}")
        }
    })
}

pub(super) fn copilot_usage_snapshot(body: &serde_json::Value) -> Option<UsageSnapshot> {
    let resets_at = parse_when(body.get("quota_reset_date_utc"))
        .or_else(|| day_start(body.get("quota_reset_date")))
        .or_else(|| day_start(body.get("limited_user_reset_date")));
    let mut windows = Vec::new();
    if let Some(snapshots) = body.get("quota_snapshots").and_then(|s| s.as_object()) {
        for (key, label) in [
            ("premium_interactions", "Premium"),
            ("chat", "Chat"),
            ("completions", "Completions"),
        ] {
            let Some(snapshot) = snapshots.get(key) else {
                continue;
            };
            if snapshot.get("unlimited").and_then(|v| v.as_bool()) == Some(true) {
                continue;
            }
            let used = match snapshot.get("percent_remaining").and_then(json_f64) {
                Some(remaining) => (100.0 - remaining) / 100.0,
                None => {
                    let entitlement = snapshot.get("entitlement").and_then(json_f64)?;
                    let remaining = snapshot.get("remaining").and_then(json_f64)?;
                    if entitlement <= 0.0 {
                        continue;
                    }
                    1.0 - remaining / entitlement
                }
            };
            windows.push(AgentUsageWindow {
                label: label.to_string(),
                used_fraction: used.clamp(0.0, 1.0) as f32,
                resets_at,
            });
        }
    } else if let (Some(monthly), Some(left)) = (
        body.get("monthly_quotas").and_then(|m| m.as_object()),
        body.get("limited_user_quotas").and_then(|m| m.as_object()),
    ) {
        for (key, label) in [("chat", "Chat"), ("completions", "Completions")] {
            if let (Some(total), Some(remaining)) = (
                monthly.get(key).and_then(json_f64),
                left.get(key).and_then(json_f64),
            ) && total > 0.0
            {
                windows.push(AgentUsageWindow {
                    label: label.to_string(),
                    used_fraction: (1.0 - remaining / total).clamp(0.0, 1.0) as f32,
                    resets_at,
                });
            }
        }
    }
    let plan_label = str_field(body, "copilot_plan").map(|plan| {
        let name = match plan.as_str() {
            "individual" => "Pro".to_string(),
            "individual_pro" => "Pro+".to_string(),
            other => other
                .split('_')
                .map(|w| {
                    let mut c = w.chars();
                    c.next()
                        .map(|f| format!("{}{}", f.to_uppercase(), c.as_str()))
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" "),
        };
        format!("Copilot {name}")
    });
    (!windows.is_empty() || plan_label.is_some()).then_some(UsageSnapshot {
        windows,
        plan_label,
        codex_reset_credits: None,
    })
}

pub(super) fn nous_usage_snapshot(body: &serde_json::Value) -> Option<UsageSnapshot> {
    let subscription = body.get("subscription").filter(|s| s.is_object());
    let plan_label = subscription.and_then(|s| str_field(s, "plan")).map(|plan| {
        let mut chars = plan.chars();
        let plan = chars
            .next()
            .map(|f| format!("{}{}", f.to_uppercase(), chars.as_str()))
            .unwrap_or_default();
        format!("Nous {plan}")
    });
    let mut windows = Vec::new();
    if let Some(sub) = subscription
        && let Some(monthly) = sub.get("monthly_credits").and_then(json_f64)
        && let Some(remaining) = sub.get("credits_remaining").and_then(json_f64)
        && monthly > 0.0
    {
        windows.push(AgentUsageWindow {
            label: "Month".to_string(),
            used_fraction: (1.0 - remaining / monthly).clamp(0.0, 1.0) as f32,
            resets_at: parse_when(sub.get("current_period_end")),
        });
    }
    (body.get("user").is_some() || subscription.is_some()).then_some(UsageSnapshot {
        windows,
        plan_label,
        codex_reset_credits: None,
    })
}

fn json_f64(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn json_secs(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    DateTime::<Utc>::from_timestamp(json_f64(value?)? as i64, 0)
}

fn day_start(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    let day = chrono::NaiveDate::parse_from_str(value?.as_str()?, "%Y-%m-%d").ok()?;
    Some(day.and_hms_opt(0, 0, 0)?.and_utc())
}

#[cfg(test)]
mod antigravity_tests {
    use super::*;

    #[test]
    fn antigravity_endpoints_follow_uses_gcp_tos_and_keep_custom_overrides() {
        assert_eq!(antigravity_tier_base(ANTIGRAVITY_API), ANTIGRAVITY_PROD_API);
        assert_eq!(
            antigravity_tier_base("http://127.0.0.1:8080/"),
            "http://127.0.0.1:8080"
        );

        let gcp_tos = serde_json::json!({ "paidTier": { "usesGcpTos": true } });
        let consumer = serde_json::json!({ "paidTier": { "usesGcpTos": false } });
        let empty = serde_json::json!({});

        assert_eq!(antigravity_quota_base(ANTIGRAVITY_API, &gcp_tos), ANTIGRAVITY_PROD_API);
        assert_eq!(antigravity_quota_base(ANTIGRAVITY_API, &consumer), ANTIGRAVITY_API);
        assert_eq!(antigravity_quota_base(ANTIGRAVITY_API, &empty), ANTIGRAVITY_API);
        assert_eq!(
            antigravity_quota_base("http://127.0.0.1:8080/", &gcp_tos),
            "http://127.0.0.1:8080"
        );
    }

    #[test]
    fn antigravity_file_login_keys_by_lowercase_email_when_known() {
        let token = serde_json::json!({
            "token": {
                "access_token": "ya29.a",
                "refresh_token": "1//rt-a",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let rotated = serde_json::json!({
            "token": {
                "access_token": "ya29.b",
                "refresh_token": "1//rt-b",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        });
        let a = antigravity_file_login(&token, Some("Ada@Example.COM".into())).unwrap();
        let b = antigravity_file_login(&rotated, Some("ada@example.com".into())).unwrap();
        assert_eq!(a.account_key, "google:ada@example.com");
        assert_eq!(a.account_key, b.account_key);
        assert!(a.identity_known);

        let unknown = antigravity_file_login(&token, None).unwrap();
        assert!(unknown.account_key.starts_with("google:"));
        assert_ne!(unknown.account_key, a.account_key);
        assert!(!unknown.identity_known);
    }
}
