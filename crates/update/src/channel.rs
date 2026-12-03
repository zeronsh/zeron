use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "update-channel.json";

pub const BETA_MINIMUM_MACOS: &str = "13.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            _ => None,
        }
    }

    pub fn of_version(version: &str) -> Self {
        match version.trim().split_once('-') {
            Some((_, pre)) if pre.to_ascii_lowercase().starts_with("beta") => Self::Beta,
            _ => Self::Stable,
        }
    }

    pub fn base(self, stable: &str) -> String {
        let stable = stable.trim_end_matches('/');
        match self {
            Self::Stable => stable.to_owned(),
            Self::Beta => format!("{stable}/beta"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelRecord {
    #[serde(default)]
    pub channel: Channel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub released: bool,
}

pub fn read(data_dir: &Path) -> ChannelRecord {
    std::fs::read(data_dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn write(data_dir: &Path, record: &ChannelRecord) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(FILE);
    let temp = data_dir.join(format!(".{FILE}.{}", std::process::id()));
    let json = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    std::fs::write(&temp, json)?;
    std::fs::rename(&temp, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

pub fn select(data_dir: &Path, channel: Channel) -> std::io::Result<()> {
    let mut record = read(data_dir);
    record.channel = channel;
    record.chosen = true;
    record.released = false;
    write(data_dir, &record)
}

pub fn claim_for_beta_build(data_dir: &Path, build: &str) -> std::io::Result<bool> {
    let record = recorded(data_dir);
    if let Some(record) = &record {
        if record.channel == Channel::Beta && record.claimed_by.is_none() && !record.chosen {
            write(data_dir, &ChannelRecord { chosen: true, ..record.clone() })?;
            return Ok(false);
        }
        if record.claimed_by.as_deref() == Some(build) || (record.chosen && record.channel == Channel::Beta) {
            return Ok(false);
        }
    }
    write(
        data_dir,
        &ChannelRecord {
            channel: Channel::Beta,
            claimed_by: Some(build.to_owned()),
            ..ChannelRecord::default()
        },
    )?;
    Ok(true)
}

pub fn release_claim_for_stable_build(data_dir: &Path) -> std::io::Result<bool> {
    match recorded(data_dir) {
        Some(record) if is_claim_only(&record) => {
            write(data_dir, &ChannelRecord { released: true, ..ChannelRecord::default() })?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_data_dir(dir: &Path) {
    let _ = DATA_DIR.set(dir.to_path_buf());
}

pub fn data_dir() -> Option<&'static Path> {
    DATA_DIR.get().map(PathBuf::as_path)
}

pub fn selected() -> Channel {
    let install = crate::detect_install();
    if !install.follows_channels() {
        return Channel::Stable;
    }
    let app_version = match &install {
        crate::InstallKind::MacApp { bundle } => crate::bundle_app_version(bundle),
        _ => Some(crate::app_version().to_owned()),
    };
    choice_for(data_dir().and_then(recorded), app_version.as_deref())
}

pub fn stable_on_record() -> bool {
    data_dir().is_some_and(stable_on_record_in)
}

fn stable_on_record_in(dir: &Path) -> bool {
    recorded(dir).is_some_and(|record| record.channel == Channel::Stable && !record.released)
}

fn recorded(dir: &Path) -> Option<ChannelRecord> {
    serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
}

fn choice_for(record: Option<ChannelRecord>, app_version: Option<&str>) -> Channel {
    let stable_build = app_version.map(Channel::of_version) == Some(Channel::Stable);
    match record {
        Some(record) if is_claim_only(&record) && stable_build => Channel::Stable,
        Some(record) => record.channel,
        None => app_version.map(Channel::of_version).unwrap_or_default(),
    }
}

fn is_claim_only(record: &ChannelRecord) -> bool {
    record.channel == Channel::Beta && record.claimed_by.is_some() && !record.chosen
}

pub fn macos_version() -> Option<&'static str> {
    static VERSION: OnceLock<Option<String>> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            if std::env::consts::OS != "macos" {
                return None;
            }
            let out = std::process::Command::new("/usr/bin/sw_vers")
                .arg("-productVersion")
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()?;
            let version = String::from_utf8(out.stdout).ok()?.trim().to_owned();
            (out.status.success() && !version.is_empty()).then_some(version)
        })
        .as_deref()
}

pub fn macos_at_least(system: &str, minimum: &str) -> bool {
    let parts = |v: &str| -> Option<Vec<u64>> { v.trim().split('.').map(|p| p.parse().ok()).collect() };
    match (parts(system), parts(minimum)) {
        (Some(mut have), Some(mut need)) => {
            let len = have.len().max(need.len());
            have.resize(len, 0);
            need.resize(len, 0);
            have >= need
        }
        _ => false,
    }
}

pub fn beta_unavailable() -> Option<String> {
    let install = crate::detect_install();
    if !install.follows_channels() {
        return Some("Beta updates are for the Zeron app on a Mac.".into());
    }
    if !matches!(install, crate::InstallKind::MacApp { .. }) {
        return None;
    }
    match macos_version() {
        Some(version) if macos_at_least(version, BETA_MINIMUM_MACOS) => None,
        Some(version) => Some(format!(
            "Zeron beta needs macOS {BETA_MINIMUM_MACOS} or later. This Mac has macOS {version}."
        )),
        None => Some(format!("Zeron beta needs macOS {BETA_MINIMUM_MACOS} or later.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_s_channel_follows_its_version() {
        assert_eq!(Channel::of_version("0.2.136-beta.1"), Channel::Beta);
        assert_eq!(Channel::of_version("0.2.136"), Channel::Stable);
        assert_eq!(Channel::of_version("0.2.136-rc.1"), Channel::Stable);
    }

    #[test]
    fn beta_reads_its_own_folder() {
        assert_eq!(Channel::Stable.base("https://edge.zeron.sh/releases/"), "https://edge.zeron.sh/releases");
        assert_eq!(Channel::Beta.base("https://edge.zeron.sh/releases"), "https://edge.zeron.sh/releases/beta");
    }

    #[test]
    fn a_choice_stands_and_without_one_an_app_stays_on_its_own_channel() {
        let chose = |channel| Some(ChannelRecord { channel, chosen: true, ..ChannelRecord::default() });
        assert_eq!(choice_for(chose(Channel::Stable), Some("0.2.136-beta.1")), Channel::Stable);
        assert_eq!(choice_for(chose(Channel::Beta), Some("0.2.136")), Channel::Beta);
        assert_eq!(choice_for(None, Some("0.2.136-beta.1")), Channel::Beta);
        assert_eq!(choice_for(None, Some("0.2.136")), Channel::Stable);
        assert_eq!(choice_for(None, None), Channel::Stable);
        let claimed = || Some(ChannelRecord { channel: Channel::Beta, claimed_by: Some("0.2.139-beta.6".into()), ..ChannelRecord::default() });
        assert_eq!(choice_for(claimed(), Some("0.2.139-beta.6")), Channel::Beta);
        assert_eq!(choice_for(claimed(), Some("0.2.139")), Channel::Stable);
        let chosen = Some(ChannelRecord { channel: Channel::Beta, claimed_by: Some("0.2.139-beta.6".into()), chosen: true, ..ChannelRecord::default() });
        assert_eq!(choice_for(chosen, Some("0.2.139")), Channel::Beta);
    }

    #[test]
    fn the_record_defaults_to_stable_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()), ChannelRecord::default());
        std::fs::write(dir.path().join(FILE), b"not json").unwrap();
        assert_eq!(read(dir.path()).channel, Channel::Stable);
        select(dir.path(), Channel::Beta).unwrap();
        assert_eq!(read(dir.path()).channel, Channel::Beta);
    }

    #[test]
    fn a_beta_build_claims_once_and_respects_a_later_choice() {
        let dir = tempfile::tempdir().unwrap();
        assert!(claim_for_beta_build(dir.path(), "0.2.136-beta.1").unwrap());
        assert_eq!(read(dir.path()).channel, Channel::Beta);
        select(dir.path(), Channel::Stable).unwrap();
        assert!(!claim_for_beta_build(dir.path(), "0.2.136-beta.1").unwrap());
        assert_eq!(read(dir.path()).channel, Channel::Stable);
        assert!(claim_for_beta_build(dir.path(), "0.2.136-beta.2").unwrap());
        assert_eq!(read(dir.path()).channel, Channel::Beta);
    }

    #[test]
    fn a_stable_build_ends_a_claim_but_not_a_choice() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!release_claim_for_stable_build(dir.path()).unwrap());
        claim_for_beta_build(dir.path(), "0.2.139-beta.6").unwrap();
        assert!(release_claim_for_stable_build(dir.path()).unwrap());
        assert_eq!(read(dir.path()).channel, Channel::Stable);
        assert!(!stable_on_record_in(dir.path()), "a released claim isn't a choice of Stable");
        assert!(!release_claim_for_stable_build(dir.path()).unwrap());
        std::fs::write(dir.path().join(FILE), br#"{"channel":"beta"}"#).unwrap();
        assert!(!release_claim_for_stable_build(dir.path()).unwrap());
        assert!(!claim_for_beta_build(dir.path(), "0.2.139-beta.7").unwrap());
        assert!(read(dir.path()).chosen);
        assert!(!release_claim_for_stable_build(dir.path()).unwrap());
        assert_eq!(read(dir.path()).channel, Channel::Beta);
        claim_for_beta_build(dir.path(), "0.2.139-beta.6").unwrap();
        select(dir.path(), Channel::Stable).unwrap();
        select(dir.path(), Channel::Beta).unwrap();
        assert!(!claim_for_beta_build(dir.path(), "0.2.140-beta.1").unwrap());
        assert!(!release_claim_for_stable_build(dir.path()).unwrap());
        assert_eq!(read(dir.path()).channel, Channel::Beta);
        claim_for_beta_build(dir.path(), "0.2.140-beta.2").unwrap();
        select(dir.path(), Channel::Stable).unwrap();
        assert!(!release_claim_for_stable_build(dir.path()).unwrap());
        assert_eq!(read(dir.path()).channel, Channel::Stable);
    }

    #[test]
    fn only_a_record_saying_stable_is_a_choice_of_it() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!stable_on_record_in(dir.path()), "no record");
        claim_for_beta_build(dir.path(), "0.2.139-beta.6").unwrap();
        assert!(!stable_on_record_in(dir.path()), "a claim");
        select(dir.path(), Channel::Stable).unwrap();
        assert!(stable_on_record_in(dir.path()), "turned off in a beta build");
        std::fs::write(dir.path().join(FILE), br#"{"channel":"stable"}"#).unwrap();
        assert!(stable_on_record_in(dir.path()), "the old app's choice");
    }

    #[test]
    fn macos_versions_compare_numerically() {
        assert!(macos_at_least("14.0", "14.0"));
        assert!(macos_at_least("26.1", "14.0"));
        assert!(macos_at_least("14", "14.0"));
        assert!(!macos_at_least("13.6.1", "14.0"));
        assert!(!macos_at_least("garbage", "14.0"));
    }
}
