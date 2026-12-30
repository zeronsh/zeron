use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessInfo {
    pub id: String,
    #[serde(alias = "name")]
    pub label: String,
    #[serde(default)]
    pub supports_steering: Option<bool>,
    #[serde(default)]
    pub steering_mode: Option<String>,
    #[serde(default)]
    pub reasoning_levels: Vec<String>,
    #[serde(default = "default_true")]
    pub installed: bool,
    #[serde(default)]
    pub enabled: Option<bool>,
}

fn default_true() -> bool {
    true
}

impl HarnessInfo {
    fn fallback(id: &str, label: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            supports_steering: None,
            steering_mode: None,
            reasoning_levels: Vec::new(),
            installed: true,
            enabled: None,
        }
    }

    pub fn mid_turn_steering(&self) -> Option<bool> {
        Some(self.supports_steering? && self.steering_mode.as_deref()? == "step-boundary")
    }

    pub fn offered(&self) -> bool {
        self.installed && self.enabled != Some(false)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOptionChoice {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub choices: Vec<ModelOptionChoice>,
    pub default_choice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub reasoning_levels: Vec<String>,
    #[serde(default)]
    pub options: Vec<ModelOption>,
}

fn model(
    id: &str,
    label: &str,
    description: &str,
    ladder: &[&str],
    options: Vec<ModelOption>,
) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        label: label.into(),
        description: Some(description.into()),
        reasoning_levels: ladder.iter().map(|s| (*s).to_owned()).collect(),
        options,
    }
}

fn option(id: &str, label: &str, choices: &[(&str, &str)], default: &str) -> ModelOption {
    ModelOption {
        id: id.into(),
        label: label.into(),
        choices: choices
            .iter()
            .map(|(id, label)| ModelOptionChoice {
                id: (*id).into(),
                label: (*label).into(),
            })
            .collect(),
        default_choice: default.into(),
    }
}

fn toggle(id: &str, label: &str) -> ModelOption {
    option(id, label, &[("off", "Off"), ("on", "On")], "off")
}

fn context_window(default: &str) -> ModelOption {
    option(
        "contextWindow",
        "Context Window",
        &[("200k", "200K"), ("1m", "1M")],
        default,
    )
}

const FULL_LADDER: &[&str] = &[
    "low",
    "medium",
    "high",
    "xhigh",
    "max",
    "ultracode",
    "ultrathink",
];
const CLAUDE_XHIGH: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultrathink"];
const CODEX_PERSISTENT: &[&str] = &[
    "low",
    "medium",
    "high",
    "xhigh",
    "max",
    "ultra",
    "persistent",
];
const CODEX_ULTRA: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultra"];
const CODEX_MAX: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const CODEX_XHIGH: &[&str] = &["low", "medium", "high", "xhigh"];

pub fn harnesses_without_asking(device_id: &str) -> Option<Vec<HarnessInfo>> {
    zeron_proto::is_cloud_device(device_id, "").then(fallback_harnesses)
}

pub fn fallback_harnesses() -> Vec<HarnessInfo> {
    vec![
        HarnessInfo::fallback("claude-code", "Claude Code"),
        HarnessInfo::fallback("codex", "Codex"),
    ]
}

pub fn harness_label(id: &str) -> String {
    match id {
        "claude-code" => "Claude Code",
        "codex" => "Codex",
        "devin" => "Devin",
        "grok" => "Grok",
        "hermes" => "Hermes",
        "pi" => "Pi",
        "omp" => "Oh My Pi",
        "cursor" => "Cursor",
        "opencode" => "OpenCode",
        "antigravity" => "Antigravity",
        "muse" => "Muse Code",
        "mock" => "Mock",
        other => return other.to_owned(),
    }
    .to_owned()
}

pub fn fallback_models(harness: &str) -> Vec<ModelInfo> {
    let service_tier = || {
        vec![option(
            "serviceTier",
            "Service Tier",
            &[("default", "Standard"), ("fast", "Fast")],
            "default",
        )]
    };
    match harness {
        "grok" => vec![model(
            "grok-4.5",
            "Grok 4.5",
            "xAI's coding model — 500k context",
            &["low", "medium", "high"],
            vec![],
        )],
        "devin" => vec![
            model(
                "swe-1-7-medium",
                "SWE-1.7 Medium",
                "Devin's default coding model",
                &[],
                vec![],
            ),
            model(
                "claude-fable-5-1-high",
                "Claude Fable 5.1 High",
                "Anthropic's frontier model through Devin",
                &[],
                vec![],
            ),
            model(
                "adaptive",
                "Adaptive",
                "Devin picks the model per request",
                &[],
                vec![],
            ),
        ],
        "hermes" => vec![
            model(
                "hermes-4-405b",
                "Hermes 4 405B",
                "Nous Research's hybrid-reasoning flagship",
                &[],
                vec![],
            ),
            model(
                "hermes-4-70b",
                "Hermes 4 70B",
                "Faster Hermes 4 — same post-training, 70B",
                &[],
                vec![],
            ),
        ],
        "muse" => vec![model(
            "muse-spark-1.2",
            "Muse Spark 1.2",
            "Muse Code's default coding model",
            &[],
            vec![],
        )],
        "pi" => vec![model(
            "default",
            "pi default",
            "Runs the model configured in pi (`pi` settings)",
            &["minimal", "low", "medium", "high", "xhigh", "max"],
            vec![],
        )],
        "omp" => vec![model(
            "default",
            "Oh My Pi default",
            "Runs the model configured in Oh My Pi (`omp` settings)",
            &["minimal", "low", "medium", "high", "xhigh", "max"],
            vec![],
        )],
        "opencode" => vec![
            model(
                "opencode/big-pickle",
                "Big Pickle",
                "OpenCode Zen's flagship coding model",
                &[],
                vec![],
            ),
            model(
                "opencode/mimo-v2.5-free",
                "MiMo V2.5 Free",
                "Free tier on OpenCode Zen",
                &[],
                vec![],
            ),
            model(
                "opencode/hy3-free",
                "Hy3 Free",
                "Free tier on OpenCode Zen",
                &["low", "medium", "high"],
                vec![],
            ),
        ],
        "antigravity" => vec![
            model(
                "gemini-3.7-flash",
                "Gemini 3.7 Flash",
                "Google's fast Gemini model through Antigravity",
                &["low", "medium", "high"],
                vec![],
            ),
            model(
                "gemini-3.1-pro",
                "Gemini 3.1 Pro",
                "Google's most capable Gemini model through Antigravity",
                &["low", "high"],
                vec![],
            ),
        ],
        "codex" => vec![
            model(
                "gpt-6.1-sol",
                "GPT-6.1-Sol",
                "Latest workhorse model for coding and everyday work.",
                CODEX_ULTRA,
                service_tier(),
            ),
            model(
                "gpt-6.3-astra",
                "GPT-6.3-Astra",
                "Our most capable model for complex coding and professional work.",
                CODEX_PERSISTENT,
                service_tier(),
            ),
            model(
                "gpt-6-astra",
                "GPT-6-Astra",
                "Frontier intelligence for the most demanding work.",
                CODEX_ULTRA,
                service_tier(),
            ),
            model(
                "gpt-6-sol",
                "GPT-6-Sol",
                "Previous generation workhorse model.",
                CODEX_ULTRA,
                service_tier(),
            ),
            model(
                "gpt-6-luna",
                "GPT-6-Luna",
                "Fast and affordable model for easier tasks.",
                CODEX_MAX,
                service_tier(),
            ),
            model(
                "gpt-5.6-sol",
                "GPT-5.6-Sol",
                "Older generation workhorse model.",
                CODEX_ULTRA,
                service_tier(),
            ),
            model(
                "gpt-5.6-terra",
                "GPT-5.6-Terra",
                "Older balanced model for straightforward work.",
                CODEX_ULTRA,
                service_tier(),
            ),
            model(
                "gpt-5.6-luna",
                "GPT-5.6-Luna",
                "Older fast and efficient model.",
                CODEX_MAX,
                service_tier(),
            ),
            model(
                "gpt-daybreak-blue-latest",
                "Daybreak Blue",
                "Latest frontier agentic coding model for broad defensive cybersecurity work.",
                CODEX_ULTRA,
                vec![],
            ),
        ],
        _ => vec![
            model(
                "claude-opus-5-6",
                "Opus 5.6",
                "Best for everyday, complex tasks",
                FULL_LADDER,
                vec![context_window("200k")],
            ),
            model(
                "claude-fable-5-1",
                "Fable 5.1",
                "Most intelligent model for building agents",
                FULL_LADDER,
                vec![context_window("200k")],
            ),
            model(
                "claude-sonnet-5-6",
                "Sonnet 5.6",
                "Most efficient for simpler tasks",
                FULL_LADDER,
                vec![],
            ),
            model(
                "claude-haiku-5-5",
                "Haiku 5.5",
                "Fastest for quick answers",
                FULL_LADDER,
                vec![],
            ),
            model(
                "claude-fable-5",
                "Fable 5",
                "Previous generation Fable",
                FULL_LADDER,
                vec![context_window("200k")],
            ),
            model(
                "claude-opus-5-5",
                "Opus 5.5",
                "Previous generation Opus",
                FULL_LADDER,
                vec![context_window("200k"), toggle("fastMode", "Fast Mode")],
            ),
            model(
                "claude-sonnet-5-5",
                "Sonnet 5.5",
                "Previous generation Sonnet",
                FULL_LADDER,
                vec![],
            ),
            model(
                "claude-opus-5",
                "Opus 5",
                "Older generation Opus",
                FULL_LADDER,
                vec![],
            ),
            model(
                "claude-opus-4-8",
                "Opus 4.8",
                "Older generation Opus",
                FULL_LADDER,
                vec![toggle("fastMode", "Fast Mode")],
            ),
            model(
                "claude-sonnet-5",
                "Sonnet 5",
                "Older generation Sonnet",
                CLAUDE_XHIGH,
                vec![context_window("200k")],
            ),
            model(
                "claude-haiku-4-5",
                "Haiku 4.5",
                "Previous generation Haiku",
                &[],
                vec![toggle("thinking", "Thinking")],
            ),
        ],
    }
}

pub fn default_reasoning(model: &ModelInfo) -> Option<String> {
    let levels = &model.reasoning_levels;
    if levels.is_empty() {
        return None;
    }
    for preferred in ["high", "medium"] {
        if levels.iter().any(|l| l == preferred) {
            return Some(preferred.into());
        }
    }
    levels.first().cloned()
}

pub fn reasoning_label(level: &str) -> String {
    match level {
        "minimal" => "Minimal".into(),
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "X-High".into(),
        "max" => "Max".into(),
        "ultra" => "Ultra".into(),
        "persistent" => "Persistent".into(),
        "ultracode" => "Ultracode".into(),
        "ultrathink" => "Ultrathink".into(),
        other => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        }
    }
}

fn stripped_1m(id: &str) -> Option<&str> {
    id.strip_suffix("[1m]").or_else(|| id.strip_suffix("-1m"))
}

fn norm(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn curated_catalog(harness: &str) -> Vec<ModelInfo> {
    if harness == "claude-code" || harness == "mock" {
        fallback_models(harness)
    } else {
        Vec::new()
    }
}

fn curated_label(id: &str, catalog: &[ModelInfo]) -> Option<String> {
    let id_norm = norm(id);
    if let Some(exact) = catalog.iter().find(|m| norm(&m.id) == id_norm) {
        return Some(exact.label.clone());
    }
    if id_norm.is_empty() || !id_norm.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    catalog
        .iter()
        .find(|m| norm(&m.id).contains(&id_norm))
        .map(|m| m.label.clone())
}

pub fn normalize_models(harness: &str, models: Vec<ModelInfo>) -> Vec<ModelInfo> {
    let catalog = curated_catalog(harness);
    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    let has_real = ids.iter().any(|id| !id.eq_ignore_ascii_case("default"));
    models
        .into_iter()
        .filter_map(|mut row| {
            if has_real && row.id.eq_ignore_ascii_case("default") {
                return None;
            }
            if let Some(base) = stripped_1m(&row.id).map(str::to_owned) {
                if ids.contains(&base) {
                    return None;
                }
                row.id = base;
                if let Some(start) = row.label.rfind('(')
                    && row.label.ends_with(')')
                    && start > 0
                {
                    row.label = row.label[..start].trim().to_owned();
                }
                if !row.options.iter().any(|o| o.id == "contextWindow") {
                    row.options.push(context_window("1m"));
                }
            }
            if let Some(label) = curated_label(&row.id, &catalog) {
                row.label = label;
            }
            Some(row)
        })
        .collect()
}

static LEARNED_LABELS: std::sync::LazyLock<
    std::sync::RwLock<std::collections::HashMap<(String, String), String>>,
> = std::sync::LazyLock::new(Default::default);

pub(crate) fn learn_labels(harness: &str, models: &[ModelInfo]) {
    let Ok(mut map) = LEARNED_LABELS.write() else {
        return;
    };
    for m in models {
        if !m.label.trim().is_empty() && m.label != m.id {
            map.insert((harness.to_owned(), m.id.clone()), m.label.clone());
        }
    }
}

fn learned_label(harness: &str, model_id: &str) -> Option<String> {
    let map = LEARNED_LABELS.read().ok()?;
    map.get(&(harness.to_owned(), model_id.to_owned()))
        .or_else(|| {
            stripped_1m(model_id).and_then(|base| map.get(&(harness.to_owned(), base.to_owned())))
        })
        .cloned()
}

pub fn model_label(harness: &str, model_id: &str) -> String {
    let catalog = fallback_models(harness);
    if let Some(found) = catalog
        .iter()
        .find(|m| m.id == model_id)
        .or_else(|| stripped_1m(model_id).and_then(|base| catalog.iter().find(|m| m.id == base)))
    {
        return found.label.clone();
    }
    learned_label(harness, model_id)
        .or_else(|| curated_label(model_id, &curated_catalog(harness)))
        .unwrap_or_else(|| model_id.to_owned())
}

#[derive(Debug, Clone)]
pub(crate) struct DiskCatalog {
    dir: std::path::PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct DeviceCatalog {
    #[serde(default)]
    harnesses: Option<Vec<HarnessInfo>>,
    #[serde(default)]
    models: std::collections::BTreeMap<String, Vec<ModelInfo>>,
}

fn file_safe(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

impl DiskCatalog {
    pub(crate) fn new(data_dir: &std::path::Path) -> Self {
        Self {
            dir: data_dir.join("catalogs"),
        }
    }

    fn path(&self, device_id: &str) -> std::path::PathBuf {
        self.dir.join(format!("{}.json", file_safe(device_id)))
    }

    fn load(&self, device_id: &str) -> DeviceCatalog {
        std::fs::read(self.path(device_id))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn store(&self, device_id: &str, catalog: &DeviceCatalog) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let path = self.path(device_id);
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(catalog).unwrap_or_default())?;
            std::fs::rename(tmp, path)
        };
        if let Err(err) = write() {
            tracing::debug!(error = %err, "catalog cache write failed");
        }
    }

    pub(crate) fn harnesses(&self, device_id: &str) -> Option<Vec<HarnessInfo>> {
        self.load(device_id).harnesses
    }

    pub(crate) fn put_harnesses(&self, device_id: &str, list: &[HarnessInfo]) {
        let mut catalog = self.load(device_id);
        catalog.harnesses = Some(list.to_vec());
        self.store(device_id, &catalog);
    }

    pub(crate) fn models(&self, device_id: &str, harness: &str) -> Option<Vec<ModelInfo>> {
        self.load(device_id).models.remove(harness)
    }

    pub(crate) fn warm_labels(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            let Ok(catalog) = serde_json::from_slice::<DeviceCatalog>(&bytes) else {
                continue;
            };
            for (harness, models) in &catalog.models {
                learn_labels(harness, models);
            }
        }
    }

    pub(crate) fn put_models(&self, device_id: &str, harness: &str, list: &[ModelInfo]) {
        learn_labels(harness, list);
        let mut catalog = self.load(device_id);
        catalog.models.insert(harness.to_owned(), list.to_vec());
        self.store(device_id, &catalog);
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_cloud_device_s_agents_are_known_without_asking_it() {
        let ids = |d: &str| super::harnesses_without_asking(d).map(|l| l.into_iter().map(|h| h.id).collect::<Vec<_>>());
        assert_eq!(ids("cloud-s-chat-1"), Some(vec!["claude-code".to_string(), "codex".to_string()]));
        assert_eq!(ids("mac-123"), None);
    }

    use super::*;

    #[test]
    fn labels_resolve_curated_and_unknown_models() {
        assert_eq!(model_label("claude-code", "claude-opus-5"), "Opus 5");
        assert_eq!(model_label("claude-code", "claude-opus-5[1m]"), "Opus 5");
        assert_eq!(model_label("codex", "gpt-5.6-terra"), "GPT-5.6-Terra");
        assert_eq!(model_label("codex", "some-new-model"), "some-new-model");
        assert_eq!(harness_label("opencode"), "OpenCode");
    }

    #[test]
    fn live_catalog_labels_replace_raw_ids() {
        assert_eq!(
            model_label("cursor-test", "sonnet-9-thinking"),
            "sonnet-9-thinking"
        );
        learn_labels(
            "cursor-test",
            &[model(
                "sonnet-9-thinking",
                "Sonnet 9 Thinking",
                "x",
                &[],
                vec![],
            )],
        );
        assert_eq!(
            model_label("cursor-test", "sonnet-9-thinking"),
            "Sonnet 9 Thinking"
        );
    }

    #[test]
    fn normalize_folds_1m_variants() {
        let live = vec![
            model("claude-opus-5[1m]", "Opus 5 (1M)", "x", &[], vec![]),
            model("default", "Default", "x", &[], vec![]),
        ];
        let out = normalize_models("claude-code", live);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "claude-opus-5");
        assert_eq!(out[0].label, "Opus 5");
        assert!(out[0].options.iter().any(|o| o.id == "contextWindow"));
    }

    #[test]
    fn opus_and_sonnet_5_6_carry_their_versions_on_the_phone() {
        let live = vec![
            model("claude-opus-5-6", "Opus", "x", &[], vec![]),
            model("claude-sonnet-5-6", "Sonnet", "x", &[], vec![]),
            model("opus", "Opus", "x", &[], vec![]),
        ];
        let out = normalize_models("claude-code", live);
        let labels: Vec<&str> = out.iter().map(|m| &*m.label).collect();
        assert_eq!(labels, ["Opus 5.6", "Sonnet 5.6", "Opus 5.6"]);
        assert_eq!(fallback_models("claude-code")[0].id, "claude-opus-5-6");
    }

    #[test]
    fn disk_catalog_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCatalog::new(dir.path());
        assert!(cache.harnesses("dev/mac").is_none());
        cache.put_harnesses("dev/mac", &fallback_harnesses());
        cache.put_models("dev/mac", "codex", &fallback_models("codex"));
        assert_eq!(cache.harnesses("dev/mac").unwrap().len(), 2);
        assert_eq!(
            cache.models("dev/mac", "codex").unwrap()[0].id,
            "gpt-6.1-sol"
        );
        assert!(cache.models("dev/mac", "grok").is_none());
    }

    #[test]
    fn codex_fallback_knows_astra_and_its_persistent_level() {
        assert_eq!(model_label("codex", "gpt-6.3-astra"), "GPT-6.3-Astra");
        let astra = fallback_models("codex")
            .into_iter()
            .find(|m| m.id == "gpt-6.3-astra")
            .unwrap();
        assert!(astra.reasoning_levels.iter().any(|l| l == "persistent"));
        assert_eq!(reasoning_label("persistent"), "Persistent");
    }
}
