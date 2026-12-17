use crate::HarnessId;

pub const PROVIDERS: [(HarnessId, &str, &str); 11] = [
    (HarnessId::ClaudeCode, "Claude Code", "claude"),
    (HarnessId::Codex, "Codex", "codex"),
    (HarnessId::Cursor, "Cursor", "cursor-agent"),
    (HarnessId::Antigravity, "Antigravity", "Antigravity"),
    (HarnessId::Grok, "Grok", "grok login"),
    (HarnessId::Devin, "Devin", "devin auth login"),
    (HarnessId::Opencode, "OpenCode", "opencode auth login"),
    (HarnessId::Pi, "Pi", "pi"),
    (HarnessId::Omp, "Oh My Pi", "omp login"),
    (HarnessId::Hermes, "Hermes", "hermes auth add"),
    (HarnessId::Muse, "Muse Code", "muse login"),
];

pub fn signs_in(harness: HarnessId) -> bool {
    PROVIDERS
        .iter()
        .any(|(provider, _, _)| *provider == harness)
}

pub fn provider_name(harness: HarnessId) -> &'static str {
    if harness == HarnessId::Fx {
        return "fx";
    }
    PROVIDERS
        .iter()
        .find(|(provider, _, _)| *provider == harness)
        .map_or("this provider", |(_, name, _)| name)
}

pub fn reports_usage(harness: HarnessId) -> bool {
    harness != HarnessId::Fx
}

pub fn keeps_one_login(_harness: HarnessId) -> bool {
    false
}

pub fn switches_accounts(harness: HarnessId) -> bool {
    !matches!(harness, HarnessId::Hermes | HarnessId::Omp | HarnessId::Fx)
}

pub fn provider_note(harness: HarnessId) -> Option<&'static str> {
    match harness {
        HarnessId::Hermes => Some(
            "Hermes manages its own credential pool and rotates through it. Accounts added \
             here go through `hermes auth add`; remove one with `hermes auth remove`.",
        ),
        HarnessId::Omp => Some(
            "Oh My Pi manages its own credential pool. Zeron shows it but doesn't switch or \
             remove accounts; manage them with /login in Oh My Pi.",
        ),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginOption {
    pub provider: Option<&'static str>,
    pub label: &'static str,
}

pub fn login_options(harness: HarnessId) -> Vec<LoginOption> {
    let option = |provider, label| LoginOption {
        provider: Some(provider),
        label,
    };
    match harness {
        HarnessId::Opencode => vec![
            option("openai", "ChatGPT"),
            option("github-copilot", "GitHub Copilot"),
        ],
        HarnessId::Pi => vec![
            option("openai-codex", "ChatGPT"),
            option("anthropic", "Claude"),
            option("github-copilot", "GitHub Copilot"),
        ],
        HarnessId::Hermes => vec![
            option("openai-codex", "ChatGPT"),
            option("nous", "Nous Portal"),
            option("xai-oauth", "xAI"),
        ],
        // shortcut: Zeron can't start an Oh My Pi sign-in yet (zeronsh/zeron#1874), so none is offered.
        HarnessId::Omp => Vec::new(),
        _ => vec![LoginOption {
            provider: None,
            label: provider_name(harness),
        }],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiKeyOption {
    pub provider: &'static str,
    pub label: &'static str,
}

pub fn api_key_options(harness: HarnessId) -> Vec<ApiKeyOption> {
    let key = |provider, label| ApiKeyOption { provider, label };
    match harness {
        HarnessId::ClaudeCode => vec![key("anthropic", "Anthropic")],
        HarnessId::Pi | HarnessId::Opencode => vec![
            key("anthropic", "Anthropic"),
            key("openai", "OpenAI"),
            key("openrouter", "OpenRouter"),
            key("google", "Google Gemini"),
            key("xai", "xAI"),
            key("deepseek", "DeepSeek"),
        ],
        HarnessId::Hermes => vec![
            key("anthropic", "Anthropic"),
            key("openai-api", "OpenAI"),
            key("openrouter", "OpenRouter"),
            key("gemini", "Google Gemini"),
            key("xai", "xAI"),
            key("deepseek", "DeepSeek"),
        ],
        _ => Vec::new(),
    }
}

pub fn api_key_option(harness: HarnessId, provider: &str) -> Option<ApiKeyOption> {
    api_key_options(harness)
        .into_iter()
        .find(|option| option.provider == provider)
}

pub fn add_key_label(option: ApiKeyOption, in_group: bool) -> String {
    if in_group {
        "Add API key".to_string()
    } else {
        format!("Add {} API key", option.label)
    }
}

pub fn groups_by_provider(harness: HarnessId) -> bool {
    matches!(
        harness,
        HarnessId::Opencode | HarnessId::Pi | HarnessId::Omp | HarnessId::Hermes
    )
}

pub fn login_option(harness: HarnessId, provider: &str) -> Option<LoginOption> {
    login_options(harness)
        .into_iter()
        .find(|option| option.provider == Some(provider))
}

pub fn account_group_label(harness: HarnessId, provider: &str) -> String {
    let known = match provider {
        "openai-codex" => "ChatGPT",
        "openai" | "openai-api" => "OpenAI",
        "anthropic" => "Anthropic",
        "github-copilot" | "copilot" => "GitHub Copilot",
        "nous" => "Nous Portal",
        "xai" | "xai-oauth" => "xAI",
        "openrouter" => "OpenRouter",
        "google" | "gemini" => "Google Gemini",
        "google-gemini-cli" => "Gemini",
        "groq" => "Groq",
        "deepseek" => "DeepSeek",
        "mistral" => "Mistral",
        "kimi-coding" => "Kimi",
        "qwen-oauth" => "Qwen",
        "minimax-oauth" => "MiniMax",
        "meta" => "Meta",
        "vercel" | "vercel-ai-gateway" => "Vercel AI Gateway",
        "zai" => "Z.ai",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    if let Some(option) = login_option(harness, provider) {
        return option.label.to_string();
    }
    provider
        .split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn account_group_hint(harness: HarnessId, provider: &str) -> Option<String> {
    if login_option(harness, provider).is_some() || api_key_option(harness, provider).is_some() {
        return None;
    }
    let label = account_group_label(harness, provider);
    match harness {
        HarnessId::Pi => Some(format!("To add another {label} account, run /login in Pi.")),
        HarnessId::Opencode => Some(format!(
            "To add another {label} account, run `opencode auth login`."
        )),
        HarnessId::Hermes => Some(format!(
            "To add another {label} account, run `hermes auth add {provider}`."
        )),
        _ => None,
    }
}

pub fn add_account_label(harness: HarnessId, empty: bool) -> String {
    if empty {
        format!("Connect a {} account", provider_name(harness))
    } else {
        "Add account".to_string()
    }
}

pub fn add_option_label(harness: HarnessId, option: LoginOption, empty: bool) -> String {
    match option.provider {
        None => add_account_label(harness, empty),
        Some(_) if empty => format!("Connect {}", option.label),
        Some(_) => format!("Add {} account", option.label),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudDelivery {
    Env(&'static [&'static str]),
    File,
    Api,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloudCredential {
    pub vault: crate::VaultProvider,
    pub group: &'static str,
    pub delivery: CloudDelivery,
}

const fn cloud(
    vault: crate::VaultProvider,
    group: &'static str,
    delivery: CloudDelivery,
) -> CloudCredential {
    CloudCredential {
        vault,
        group,
        delivery,
    }
}

pub fn cloud_credentials(harness: HarnessId) -> &'static [CloudCredential] {
    use crate::VaultProvider as V;
    use CloudDelivery::{Api, Env, File};
    const ANTHROPIC: &[&str] = &["ANTHROPIC_API_KEY"];
    const OPENAI: &[&str] = &["OPENAI_API_KEY"];
    const OPENROUTER: &[&str] = &["OPENROUTER_API_KEY"];
    const XAI: &[&str] = &["XAI_API_KEY"];
    const DEEPSEEK: &[&str] = &["DEEPSEEK_API_KEY"];
    const GATEWAY: &[&str] = &["AI_GATEWAY_API_KEY"];
    const CLAUDE_CODE: &[CloudCredential] = &[
        cloud(V::Claude, "anthropic", File),
        cloud(V::AnthropicKey, "anthropic", Env(ANTHROPIC)),
    ];
    const CODEX: &[CloudCredential] = &[
        cloud(V::Codex, "openai", File),
        cloud(V::OpenaiKey, "openai", File),
    ];
    const CURSOR: &[CloudCredential] = &[cloud(V::CursorKey, "cursor", Env(&["CURSOR_API_KEY"]))];
    const DEVIN: &[CloudCredential] = &[cloud(V::Devin, "devin", File)];
    const GROK: &[CloudCredential] = &[
        cloud(V::Grok, "xai", File),
        cloud(V::XaiKey, "xai", Env(XAI)),
    ];
    const MUSE: &[CloudCredential] = &[
        cloud(V::Muse, "meta", File),
        cloud(V::MetaKey, "meta", Env(&["META_API_KEY"])),
    ];
    const ANTIGRAVITY: &[CloudCredential] = &[
        cloud(V::Antigravity, "gemini", File),
        cloud(V::GeminiKey, "gemini", File),
    ];
    const FX: &[CloudCredential] = &[
        cloud(V::AiGatewayKey, "vercel", Env(GATEWAY)),
        cloud(V::OpenaiKey, "openai", Env(OPENAI)),
        cloud(V::AnthropicKey, "anthropic", Env(ANTHROPIC)),
    ];
    const PI: &[CloudCredential] = &[
        cloud(V::Codex, "openai-codex", File),
        cloud(V::Claude, "anthropic", File),
        cloud(V::Copilot, "github-copilot", Env(&["COPILOT_GITHUB_TOKEN"])),
        cloud(V::AnthropicKey, "anthropic", Env(ANTHROPIC)),
        cloud(V::OpenaiKey, "openai", Env(OPENAI)),
        cloud(V::OpenrouterKey, "openrouter", Env(OPENROUTER)),
        cloud(V::GeminiKey, "google", Env(&["GEMINI_API_KEY"])),
        cloud(V::XaiKey, "xai", Env(XAI)),
        cloud(V::DeepseekKey, "deepseek", Env(DEEPSEEK)),
        cloud(V::AiGatewayKey, "vercel-ai-gateway", Env(GATEWAY)),
    ];
    const OPENCODE: &[CloudCredential] = &[
        cloud(V::Codex, "openai", Api),
        cloud(V::Copilot, "github-copilot", Api),
        cloud(V::AnthropicKey, "anthropic", Env(ANTHROPIC)),
        cloud(V::OpenaiKey, "openai", Env(OPENAI)),
        cloud(V::OpenrouterKey, "openrouter", Env(OPENROUTER)),
        cloud(
            V::GeminiKey,
            "google",
            Env(&["GOOGLE_GENERATIVE_AI_API_KEY", "GEMINI_API_KEY"]),
        ),
        cloud(V::XaiKey, "xai", Env(XAI)),
        cloud(V::DeepseekKey, "deepseek", Env(DEEPSEEK)),
        cloud(V::AiGatewayKey, "vercel", Env(GATEWAY)),
    ];
    const HERMES: &[CloudCredential] = &[
        cloud(V::Codex, "openai-codex", File),
        cloud(V::Nous, "nous", File),
        cloud(V::XaiOauth, "xai-oauth", File),
        cloud(V::AnthropicKey, "anthropic", Env(ANTHROPIC)),
        cloud(V::OpenaiKey, "openai-api", Env(OPENAI)),
        cloud(V::OpenrouterKey, "openrouter", Env(OPENROUTER)),
        cloud(
            V::GeminiKey,
            "gemini",
            Env(&["GEMINI_API_KEY", "GOOGLE_API_KEY"]),
        ),
        cloud(V::XaiKey, "xai", Env(XAI)),
        cloud(V::DeepseekKey, "deepseek", Env(DEEPSEEK)),
    ];
    match harness {
        HarnessId::ClaudeCode => CLAUDE_CODE,
        HarnessId::Codex => CODEX,
        HarnessId::Cursor => CURSOR,
        HarnessId::Devin => DEVIN,
        HarnessId::Grok => GROK,
        HarnessId::Muse => MUSE,
        HarnessId::Antigravity => ANTIGRAVITY,
        HarnessId::Fx => FX,
        HarnessId::Pi => PI,
        HarnessId::Opencode => OPENCODE,
        HarnessId::Hermes => HERMES,
        _ => &[],
    }
}

pub fn runs_on_cloud(harness: HarnessId) -> bool {
    !cloud_credentials(harness).is_empty()
}

pub fn cloud_login_options(harness: HarnessId) -> Vec<LoginOption> {
    if runs_on_cloud(harness) && signs_in(harness) {
        login_options(harness)
    } else {
        Vec::new()
    }
}

pub fn cloud_login_vault(
    harness: HarnessId,
    provider: Option<&str>,
) -> Option<crate::VaultProvider> {
    use crate::VaultProvider as V;
    let provider = provider.filter(|p| !p.is_empty() && groups_by_provider(harness));
    let option = cloud_login_options(harness)
        .into_iter()
        .find(|o| o.provider == provider)?;
    Some(match (harness, option.provider) {
        (HarnessId::ClaudeCode, _) | (HarnessId::Pi, Some("anthropic")) => V::Claude,
        (HarnessId::Codex, _)
        | (HarnessId::Pi, Some("openai-codex"))
        | (HarnessId::Opencode, Some("openai"))
        | (HarnessId::Hermes, Some("openai-codex")) => V::Codex,
        (HarnessId::Pi | HarnessId::Opencode, Some("github-copilot")) => V::Copilot,
        (HarnessId::Hermes, Some("nous")) => V::Nous,
        (HarnessId::Hermes, Some("xai-oauth")) => V::XaiOauth,
        (HarnessId::Cursor, _) => V::CursorKey,
        (HarnessId::Devin, _) => V::Devin,
        (HarnessId::Grok, _) => V::Grok,
        (HarnessId::Antigravity, _) => V::Antigravity,
        (HarnessId::Muse, _) => V::Muse,
        _ => return None,
    })
}

pub fn cloud_key_providers(harness: HarnessId) -> Vec<crate::VaultProvider> {
    cloud_credentials(harness)
        .iter()
        .map(|c| c.vault)
        .filter(|v| v.is_api_key())
        .collect()
}

pub fn cloud_note(harness: HarnessId) -> Option<&'static str> {
    match harness {
        HarnessId::Fx => Some("On Cloud, fx uses your Vercel AI Gateway, OpenAI or Anthropic key."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_agent_runs_on_cloud_on_credentials_the_vault_holds() {
        use crate::VaultProvider as V;
        for harness in HarnessId::ALL {
            let wire = harness.as_str();
            assert_eq!(
                runs_on_cloud(harness),
                crate::CLOUD_HARNESSES.contains(&wire),
                "{wire}"
            );
        }
        for harness in HarnessId::ALL.into_iter().filter(|h| runs_on_cloud(*h)) {
            if signs_in(harness) {
                assert_eq!(
                    cloud_login_options(harness),
                    login_options(harness),
                    "{harness:?}"
                );
            }
        }
        for harness in HarnessId::ALL {
            for option in cloud_login_options(harness) {
                let vault = cloud_login_vault(harness, option.provider)
                    .unwrap_or_else(|| panic!("{harness:?} {option:?}"));
                assert!(!vault.is_api_key() || vault == V::CursorKey, "{harness:?}");
                assert!(
                    cloud_credentials(harness).iter().any(|c| c.vault == vault),
                    "{harness:?} {vault:?}"
                );
            }
        }
        for harness in [HarnessId::Pi, HarnessId::Opencode, HarnessId::Hermes] {
            for credential in cloud_credentials(harness) {
                if credential.vault.is_api_key() {
                    assert!(
                        api_key_option(harness, credential.group).is_some()
                            || credential.vault == V::AiGatewayKey,
                        "{harness:?} {}",
                        credential.group
                    );
                }
            }
        }
        assert_eq!(
            cloud_login_vault(HarnessId::Pi, Some("anthropic")),
            Some(V::Claude)
        );
        assert_eq!(
            cloud_login_vault(HarnessId::Hermes, Some("nous")),
            Some(V::Nous)
        );
        assert_eq!(
            cloud_login_vault(HarnessId::Opencode, Some("anthropic")),
            None
        );
        assert_eq!(
            cloud_login_vault(HarnessId::Pi, Some("openai-codex")),
            Some(V::Codex)
        );
        assert_eq!(cloud_login_vault(HarnessId::Grok, None), Some(V::Grok));
        assert_eq!(cloud_login_vault(HarnessId::Grok, Some("xai")), Some(V::Grok));
        assert_eq!(cloud_login_vault(HarnessId::ClaudeCode, Some("anthropic")), Some(V::Claude));
        assert_eq!(cloud_key_providers(HarnessId::Grok), vec![V::XaiKey]);
    }

    #[test]
    fn per_provider_agents_group_and_offer_a_sign_in_per_provider() {
        for harness in [HarnessId::Opencode, HarnessId::Pi, HarnessId::Hermes] {
            assert!(groups_by_provider(harness), "{harness:?}");
            assert!(
                login_options(harness).iter().all(|o| o.provider.is_some()),
                "{harness:?} names each provider"
            );
            assert!(!api_key_options(harness).is_empty(), "{harness:?}");
        }
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex, HarnessId::Grok] {
            assert!(!groups_by_provider(harness), "{harness:?}");
            assert_eq!(api_key_options(harness).is_empty(), harness != HarnessId::ClaudeCode);
        }
        let pi: Vec<_> = login_options(HarnessId::Pi)
            .iter()
            .map(|o| (o.provider.unwrap(), o.label))
            .collect();
        assert_eq!(
            pi,
            [
                ("openai-codex", "ChatGPT"),
                ("anthropic", "Claude"),
                ("github-copilot", "GitHub Copilot")
            ]
        );
        let hermes: Vec<_> = login_options(HarnessId::Hermes)
            .iter()
            .map(|o| o.provider.unwrap())
            .collect();
        assert_eq!(hermes, ["openai-codex", "nous", "xai-oauth"]);
        assert!(login_option(HarnessId::Opencode, "anthropic").is_none());
        let copilot = login_option(HarnessId::Pi, "github-copilot").unwrap();
        assert_eq!(
            add_option_label(HarnessId::Pi, copilot, false),
            "Add GitHub Copilot account"
        );
        assert_eq!(
            add_option_label(HarnessId::Pi, copilot, true),
            "Connect GitHub Copilot"
        );
        let openrouter = api_key_option(HarnessId::Hermes, "openrouter").unwrap();
        assert_eq!(add_key_label(openrouter, false), "Add OpenRouter API key");
        assert_eq!(add_key_label(openrouter, true), "Add API key");
        assert!(api_key_option(HarnessId::Hermes, "openai").is_none());
        assert!(api_key_option(HarnessId::Hermes, "openai-api").is_some());
    }

    #[test]
    fn provider_groups_are_named_for_the_provider() {
        assert_eq!(
            account_group_label(HarnessId::Pi, "openai-codex"),
            "ChatGPT"
        );
        assert_eq!(account_group_label(HarnessId::Opencode, "openai"), "OpenAI");
        assert_eq!(account_group_label(HarnessId::Pi, "anthropic"), "Anthropic");
        assert_eq!(
            account_group_label(HarnessId::Hermes, "github-copilot"),
            "GitHub Copilot"
        );
        assert_eq!(account_group_label(HarnessId::Hermes, "xai-oauth"), "xAI");
        assert_eq!(
            account_group_label(HarnessId::Hermes, "gemini"),
            "Google Gemini"
        );
        assert_eq!(
            account_group_label(HarnessId::Hermes, "my-local_llm"),
            "My Local Llm"
        );
    }

    #[test]
    fn a_group_zeron_cant_add_to_says_the_agents_own_way() {
        assert_eq!(
            account_group_hint(HarnessId::Pi, "kimi-coding").as_deref(),
            Some("To add another Kimi account, run /login in Pi.")
        );
        assert_eq!(
            account_group_hint(HarnessId::Hermes, "minimax-oauth").as_deref(),
            Some("To add another MiniMax account, run `hermes auth add minimax-oauth`.")
        );
        assert!(account_group_hint(HarnessId::Pi, "anthropic").is_none());
        assert!(account_group_hint(HarnessId::Hermes, "openrouter").is_none());
        assert!(account_group_hint(HarnessId::Opencode, "github-copilot").is_none());
        assert!(account_group_hint(HarnessId::ClaudeCode, "anthropic").is_none());
    }

    #[test]
    fn omp_shows_its_own_pool_read_only_without_a_sign_in() {
        assert!(signs_in(HarnessId::Omp));
        assert_eq!(provider_name(HarnessId::Omp), "Oh My Pi");
        assert!(!switches_accounts(HarnessId::Omp));
        assert!(groups_by_provider(HarnessId::Omp));
        assert!(provider_note(HarnessId::Omp).is_some());
        assert!(login_options(HarnessId::Omp).is_empty());
        assert!(api_key_options(HarnessId::Omp).is_empty());
        assert_eq!(account_group_label(HarnessId::Omp, "zai"), "Z.ai");
        assert_eq!(
            account_group_label(HarnessId::Omp, "openai-codex"),
            "ChatGPT"
        );
    }
}
