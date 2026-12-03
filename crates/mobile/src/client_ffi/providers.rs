use super::{CoreClient, CoreResult, HarnessInfo, on_runtime};

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct UsageWindowInfo {
    pub label: String,
    pub used_fraction: f32,
    pub resets_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DeviceAccountInfo {
    pub id: String,
    pub harness: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub plan_label: Option<String>,
    pub active: bool,
    pub switchable: bool,
    pub api_key: bool,
    pub organization: Option<String>,
    pub provider: Option<String>,
    pub usage: Vec<UsageWindowInfo>,
    pub usage_error: Option<String>,
}

impl From<zeron_proto::AgentAccount> for DeviceAccountInfo {
    fn from(a: zeron_proto::AgentAccount) -> Self {
        Self {
            id: a.id,
            harness: serde_json::to_value(a.harness)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            email: a.email,
            display_name: a.display_name,
            plan_label: a.plan_label,
            active: a.active,
            switchable: a.switchable,
            api_key: a.auth_kind == Some(zeron_proto::AgentAuthKind::ApiKey),
            organization: a.organization,
            provider: a.provider,
            usage: a
                .usage_windows
                .into_iter()
                .map(|w| UsageWindowInfo {
                    label: w.label,
                    used_fraction: w.used_fraction,
                    resets_at_ms: w.resets_at.map(|at| at.timestamp_millis()),
                })
                .collect(),
            usage_error: a.usage_error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DeviceLoginInfo {
    pub login_id: String,
    pub url: String,
    pub paste_code: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DeviceLoginPollInfo {
    pub status: String,
    pub message: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AgentLoginRules {
    pub name: String,
    pub signs_in: bool,
    pub switches: bool,
    pub keeps_one_login: bool,
    pub reports_usage: bool,
    pub note: Option<String>,
    pub options: Vec<LoginOptionInfo>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LoginOptionInfo {
    pub provider: Option<String>,
    pub label: String,
    pub first_title: String,
    pub more_title: String,
}

#[uniffi::export]
pub fn agent_login_rules(harness: String) -> AgentLoginRules {
    use zeron_proto::providers as rules;
    let Ok(id) = serde_json::from_value::<zeron_proto::HarnessId>(serde_json::json!(harness))
    else {
        return AgentLoginRules {
            name: String::new(),
            signs_in: false,
            switches: false,
            keeps_one_login: false,
            reports_usage: false,
            note: None,
            options: Vec::new(),
        };
    };
    let signs_in = rules::signs_in(id);
    AgentLoginRules {
        name: if signs_in {
            rules::provider_name(id).to_owned()
        } else {
            String::new()
        },
        signs_in,
        switches: rules::switches_accounts(id),
        keeps_one_login: rules::keeps_one_login(id),
        reports_usage: rules::reports_usage(id),
        note: rules::provider_note(id).map(str::to_owned),
        options: if signs_in {
            rules::login_options(id)
                .into_iter()
                .map(|option| LoginOptionInfo {
                    provider: option.provider.map(str::to_owned),
                    label: option.label.to_owned(),
                    first_title: rules::add_option_label(id, option, true),
                    more_title: rules::add_option_label(id, option, false),
                })
                .collect()
        } else {
            Vec::new()
        },
    }
}

fn accounts(snapshot: zeron_proto::AgentAccountsSnapshot) -> Vec<DeviceAccountInfo> {
    snapshot.accounts.into_iter().map(Into::into).collect()
}

#[uniffi::export]
impl CoreClient {
    pub async fn set_harness_enabled(
        &self,
        device_id: String,
        harness: String,
        enabled: bool,
    ) -> CoreResult<Vec<HarnessInfo>> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .set_harness_enabled(&device_id, &harness, enabled)
                .await
        })
        .await
        .map(|list| list.into_iter().map(Into::into).collect())
    }

    pub async fn device_agent_accounts(
        &self,
        device_id: String,
    ) -> CoreResult<Vec<DeviceAccountInfo>> {
        let client = self.client.clone();
        on_runtime(async move { client.device_agent_accounts(&device_id).await })
            .await
            .map(accounts)
    }

    pub async fn device_activate_account(
        &self,
        device_id: String,
        harness: String,
        account_id: String,
    ) -> CoreResult<Vec<DeviceAccountInfo>> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .device_activate_account(&device_id, &harness, &account_id)
                .await
        })
        .await
        .map(accounts)
    }

    pub async fn device_login_start(
        &self,
        device_id: String,
        harness: String,
        provider: Option<String>,
        done_url: String,
    ) -> CoreResult<DeviceLoginInfo> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .device_login_start(&device_id, &harness, provider.as_deref(), &done_url)
                .await
        })
        .await
        .map(|start| DeviceLoginInfo {
            login_id: start.login_id,
            url: start.url,
            paste_code: start.mode == zeron_proto::AgentLoginMode::PasteCode,
        })
    }

    pub async fn device_login_poll(
        &self,
        device_id: String,
        login_id: String,
        done_url: String,
    ) -> CoreResult<DeviceLoginPollInfo> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .device_login_poll(&device_id, &login_id, &done_url)
                .await
        })
        .await
        .map(|poll| DeviceLoginPollInfo {
            status: match poll.status {
                zeron_proto::AgentLoginStatus::Pending => "pending",
                zeron_proto::AgentLoginStatus::Done => "done",
                zeron_proto::AgentLoginStatus::Error => "error",
            }
            .into(),
            message: poll.message,
            url: poll.url,
        })
    }

    pub async fn device_login_complete(
        &self,
        device_id: String,
        login_id: String,
        code: String,
    ) -> CoreResult<Vec<DeviceAccountInfo>> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .device_login_complete(&device_id, &login_id, &code)
                .await
        })
        .await
        .map(accounts)
    }

    pub fn device_login_cancel(&self, device_id: String, login_id: String) {
        self.client.device_login_cancel(&device_id, &login_id);
    }

    pub async fn device_forget_account(
        &self,
        device_id: String,
        harness: String,
        account_id: String,
    ) -> CoreResult<Vec<DeviceAccountInfo>> {
        let client = self.client.clone();
        on_runtime(async move {
            client
                .device_forget_account(&device_id, &harness, &account_id)
                .await
        })
        .await
        .map(accounts)
    }
}
