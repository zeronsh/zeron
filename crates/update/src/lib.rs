use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, bail};
use futures::StreamExt as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::watch;

#[cfg(windows)]
pub mod windows;

pub mod channel;
pub mod desktop;
pub mod transaction;
pub use channel::Channel;
pub use transaction::{UpdateReport, UpdateState};

pub const fn current_version() -> &'static str {
    match option_env!("ZERON_ENGINE_VERSION") {
        Some(version) => version,
        None => env!("CARGO_PKG_VERSION"),
    }
}

static APP_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

static APP_FOLLOWS_CHANNELS: AtomicBool = AtomicBool::new(false);

pub fn set_app_follows_channels() {
    APP_FOLLOWS_CHANNELS.store(true, Ordering::SeqCst);
}

pub fn set_app_version(version: &str) {
    let _ = APP_VERSION.set(version.trim().to_owned());
}

pub fn app_version() -> &'static str {
    APP_VERSION.get().map(String::as_str).unwrap_or(current_version())
}

const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const CHECK_RETRY: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
];
const SCHEDULE_TICK: Duration = Duration::from_secs(60);
const ENGINE_INITIAL_DELAY: Duration = Duration::from_secs(20);
const DESKTOP_INITIAL_DELAY: Duration = Duration::from_secs(2);
const IDLE_RECHECK: Duration = Duration::from_secs(5 * 60);
const STAGED_VERSION_TIMEOUT: Duration = Duration::from_secs(30);
const RELEASE_METADATA_MAX_BYTES: usize = 1024 * 1024;
const RELEASE_METADATA_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub files: BTreeMap<String, FileMeta>,
    #[serde(default, rename = "engineVersion", skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    #[serde(default, rename = "minimumMacOS", skip_serializing_if = "Option::is_none")]
    pub minimum_macos: Option<String>,
    #[serde(skip)]
    pub channel: Channel,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileMeta {
    #[serde(default)]
    pub sha256: Option<String>,
}

pub fn platform_key() -> (&'static str, &'static str) {
    let os = std::env::consts::OS;
    let arch = match (os, std::env::consts::ARCH) {
        ("macos", "aarch64") => "arm64",
        (_, arch) => arch,
    };
    (os, arch)
}

fn managed_updates_supported(os: &str) -> bool {
    matches!(os, "linux" | "macos")
}

fn require_managed_update_platform() -> anyhow::Result<()> {
    if !managed_updates_supported(std::env::consts::OS) {
        bail!(
            "managed updates are not supported on {}",
            std::env::consts::OS
        );
    }
    Ok(())
}

fn require_mac_app_update_platform() -> anyhow::Result<()> {
    if std::env::consts::OS != "macos" {
        bail!(
            "macOS app updates are not supported on {}",
            std::env::consts::OS
        );
    }
    Ok(())
}

pub fn headless_artifact(version: &str) -> String {
    let (os, arch) = platform_key();
    format!("zeron-{version}-{os}-{arch}.tar.gz")
}

pub fn managed_dir(version: &str) -> String {
    match Channel::of_version(version) {
        Channel::Beta => format!("beta-{version}"),
        Channel::Stable => version.to_owned(),
    }
}

pub fn mac_app_artifact(version: &str) -> String {
    let (_, arch) = platform_key();
    format!("zeron-{version}-macos-{arch}-app.tar.gz")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    core: Vec<u64>,
    pre: Vec<PreId>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PreId {
    Num(u64),
    Text(String),
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        self.core.cmp(&other.core).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_version(v: &str) -> Option<Version> {
    let v = v.trim().trim_start_matches('v');
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (v, None),
    };
    let core: Vec<u64> = core
        .split('.')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    if core.is_empty() {
        return None;
    }
    let pre = match pre {
        None => Vec::new(),
        Some(pre) => pre
            .split('.')
            .map(|id| {
                if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                    None
                } else if id.chars().all(|c| c.is_ascii_digit()) {
                    id.parse().ok().map(PreId::Num)
                } else {
                    Some(PreId::Text(id.to_ascii_lowercase()))
                }
            })
            .collect::<Option<_>>()?,
    };
    Some(Version { core, pre })
}

pub fn version_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    Current,
    Newer,
    Switch,
    Held(String),
}

impl Offer {
    pub fn installs(&self) -> bool {
        matches!(self, Self::Newer | Self::Switch)
    }
}

pub fn offer(
    manifest: &Manifest,
    running: &str,
    selected: Channel,
    running_engine: Option<&str>,
    macos: Option<&str>,
) -> Offer {
    offer_given(manifest, running, selected, running_engine, macos, channel::stable_on_record())
}

fn offer_given(
    manifest: &Manifest,
    running: &str,
    selected: Channel,
    running_engine: Option<&str>,
    macos: Option<&str>,
    stable_chosen: bool,
) -> Offer {
    let latest = manifest.version.as_str();
    if parse_version(latest).is_none() || latest.trim() == running.trim() {
        return Offer::Current;
    }
    let leaving_beta =
        Channel::of_version(running) == Channel::Beta && selected == Channel::Stable && stable_chosen;
    if !leaving_beta && !version_newer(latest, running) {
        return Offer::Current;
    }
    if let (Some(minimum), Some(system)) = (manifest.minimum_macos.as_deref(), macos)
        && !channel::macos_at_least(system, minimum)
    {
        return Offer::Held(format!(
            "Zeron {latest} needs macOS {minimum} or later. This Mac has macOS {system}."
        ));
    }
    if !leaving_beta {
        return Offer::Newer;
    }
    let target_engine = manifest.engine_version.as_deref().unwrap_or(latest);
    if let Some(engine) = running_engine
        && version_newer(engine, target_engine)
    {
        return Offer::Held(format!(
            "This beta's engine ({engine}) is newer than Zeron {latest}'s. You'll move to Stable once it catches up."
        ));
    }
    if version_newer(latest, running) {
        Offer::Newer
    } else {
        Offer::Switch
    }
}

pub async fn fetch_latest(edge_url: &str) -> anyhow::Result<Manifest> {
    fetch_latest_on(edge_url, channel::selected()).await
}

pub async fn fetch_latest_on(edge_url: &str, channel: Channel) -> anyhow::Result<Manifest> {
    let mut manifest = fetch_latest_from(&channel.base(&release_base(edge_url)?)).await?;
    manifest.channel = channel;
    Ok(manifest)
}

async fn fetch_latest_from(base: &str) -> anyhow::Result<Manifest> {
    let client = http_client()?;
    let manifest_url = format!("{base}/manifest.json");
    match fetch_release_metadata(&client, &manifest_url).await {
        Ok(response) if response.status.is_success() => {
            let manifest: Manifest =
                serde_json::from_slice(&response.body).context("parsing manifest.json")?;
            if manifest.version.trim().is_empty() {
                bail!("manifest.json has an empty version");
            }
            return Ok(manifest);
        }
        Ok(response) => {
            tracing::debug!(status = %response.status, "manifest.json unavailable; trying latest.txt")
        }
        Err(err) => tracing::debug!(error = %err, "manifest.json fetch failed; trying latest.txt"),
    }
    let latest_url = format!("{base}/latest.txt");
    let response = fetch_release_metadata(&client, &latest_url)
        .await
        .context("fetching latest.txt")?;
    anyhow::ensure!(
        response.status.is_success(),
        "fetching latest.txt: HTTP {}",
        response.status
    );
    let version = std::str::from_utf8(&response.body)
        .context("reading latest.txt as UTF-8")?
        .trim()
        .to_string();
    if version.is_empty() {
        bail!("latest.txt is empty");
    }
    Ok(Manifest {
        version,
        ..Manifest::default()
    })
}

#[derive(Debug)]
struct ReleaseMetadataResponse {
    status: reqwest::StatusCode,
    body: Vec<u8>,
}

async fn fetch_release_metadata(
    client: &reqwest::Client,
    url: &str,
) -> anyhow::Result<ReleaseMetadataResponse> {
    fetch_release_metadata_with_limits(
        client,
        url,
        RELEASE_METADATA_TIMEOUT,
        RELEASE_METADATA_MAX_BYTES,
    )
    .await
}

async fn fetch_release_metadata_with_limits(
    client: &reqwest::Client,
    url: &str,
    timeout: Duration,
    max_bytes: usize,
) -> anyhow::Result<ReleaseMetadataResponse> {
    let request = async {
        let response = client
            .get(url)
            .header(reqwest::header::CACHE_CONTROL, "no-cache")
            .send()
            .await
            .with_context(|| format!("fetching {url}"))?;
        let status = response.status();
        if !status.is_success() {
            return Ok(ReleaseMetadataResponse {
                status,
                body: Vec::new(),
            });
        }
        if response
            .content_length()
            .is_some_and(|length| length > max_bytes as u64)
        {
            bail!("release metadata exceeds {max_bytes} bytes");
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("reading release metadata")?;
            anyhow::ensure!(
                body.len().saturating_add(chunk.len()) <= max_bytes,
                "release metadata exceeds {max_bytes} bytes"
            );
            body.extend_from_slice(&chunk);
        }
        Ok(ReleaseMetadataResponse { status, body })
    };
    tokio::time::timeout(timeout, request)
        .await
        .with_context(|| format!("fetching {url} exceeded the metadata deadline"))?
}

fn http_client() -> anyhow::Result<reqwest::Client> {
    http_client_with_timeouts(Duration::from_secs(15), Duration::from_secs(30))
}

fn http_client_with_timeouts(connect: Duration, read: Duration) -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(connect)
        .read_timeout(read)
        .user_agent(concat!("zeron/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("too many update redirects");
            }
            if attempt.previous().iter().any(|url| url.scheme() == "https")
                && attempt.url().scheme() != "https"
            {
                return attempt.error("update redirect would downgrade HTTPS");
            }
            attempt.follow()
        }))
        .build()
        .context("building http client")
}

fn validate_release_override(value: &str) -> anyhow::Result<String> {
    let url = reqwest::Url::parse(value.trim()).context("invalid update feed URL")?;
    let local_test_feed =
        cfg!(debug_assertions) && url.scheme() == "http" && url.host_str() == Some("127.0.0.1");
    anyhow::ensure!(
        local_test_feed || (url.scheme() == "https" && url.host_str().is_some()),
        "update feed must use HTTPS"
    );
    anyhow::ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "update feed must be a base URL without credentials, query, or fragment"
    );
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub const RELEASES_PAGE: &str = "https://github.com/zeronsh/zeron/releases";

pub const LATEST_RELEASE_PAGE: &str = "https://github.com/zeronsh/zeron/releases/latest";

fn release_base(edge_url: &str) -> anyhow::Result<String> {
    if let Ok(url) = std::env::var("ZERON_RELEASES_URL")
        && !url.trim().is_empty()
    {
        return validate_release_override(&url);
    }
    #[cfg(windows)]
    if let Some(url) = windows::release_url()? {
        return Ok(url.trim_end_matches('/').to_owned());
    }
    Ok(format!("{}/releases", edge_url.trim_end_matches('/')))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    Managed { app_root: PathBuf },
    MacApp { bundle: PathBuf },
    #[cfg(windows)]
    WindowsPortable { directory: PathBuf },
    Unmanaged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateBlocker {
    Translocated,
    DiskImage,
    NotWritable(PathBuf),
}

impl std::fmt::Display for UpdateBlocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Translocated | Self::DiskImage => f.write_str(
                "Zeron is running from a temporary, read-only location. Move Zeron to your \
                 Applications folder and reopen it to turn on updates.",
            ),
            Self::NotWritable(dir) => write!(
                f,
                "Zeron doesn't have permission to replace itself in {}.",
                dir.display()
            ),
        }
    }
}

impl InstallKind {
    pub fn supports_desktop_update(&self) -> bool {
        match self {
            Self::MacApp { .. } => true,
            Self::Managed { .. } => cfg!(target_os = "linux"),
            #[cfg(windows)]
            Self::WindowsPortable { .. } => true,
            Self::Unmanaged => false,
        }
    }

    pub fn follows_channels(&self) -> bool {
        match self {
            Self::MacApp { .. } => true,
            Self::Unmanaged => false,
            _ => {
                self.supports_desktop_update()
                    && (APP_FOLLOWS_CHANNELS.load(Ordering::SeqCst)
                        || Channel::of_version(app_version()) == Channel::Beta)
            }
        }
    }

    pub fn desktop_update_blocker(&self) -> Option<UpdateBlocker> {
        match self {
            Self::MacApp { bundle } => mac_bundle_blocker(bundle, dir_writable),
            Self::Managed { app_root } => {
                (!dir_writable(app_root)).then(|| UpdateBlocker::NotWritable(app_root.clone()))
            }
            #[cfg(windows)]
            Self::WindowsPortable { directory } => {
                (!dir_writable(directory)).then(|| UpdateBlocker::NotWritable(directory.clone()))
            }
            Self::Unmanaged => None,
        }
    }

    pub async fn stage_desktop(
        &self,
        edge_url: &str,
        manifest: &Manifest,
        data_dir: &Path,
    ) -> anyhow::Result<PathBuf> {
        match self {
            Self::MacApp { .. } => stage_mac_app(edge_url, manifest, data_dir).await,
            Self::Managed { app_root } if self.supports_desktop_update() => {
                stage_headless(edge_url, manifest, app_root).await
            }
            #[cfg(windows)]
            Self::WindowsPortable { directory } => {
                windows::stage(edge_url, manifest, directory).await
            }
            _ => bail!("this installation does not support desktop updates"),
        }
    }

    pub fn apply_desktop(&self, staged: &Path, relaunch: bool) -> anyhow::Result<()> {
        if channel::data_dir()
            .and_then(transaction::read)
            .is_some_and(|update| update.in_progress())
        {
            bail!("An update is already in progress on this device.");
        }
        match self {
            Self::MacApp { bundle } => {
                apply_mac_app(staged, bundle)?;
                if let Some(version_dir) = staged.parent()
                    && !process_runs_from(version_dir)
                {
                    let _ = std::fs::remove_dir_all(version_dir);
                }
                if relaunch {
                    relaunch_after_exit(Path::new("/usr/bin/open"), bundle);
                }
                Ok(())
            }
            Self::Managed { app_root } if self.supports_desktop_update() => {
                let dir = staged
                    .file_name()
                    .and_then(|name| name.to_str())
                    .context("staged install has no version directory")?;
                apply_headless(app_root, dir.strip_prefix("beta-").unwrap_or(dir))?;
                if relaunch {
                    let binary = app_root.join("current").join("zeron");
                    relaunch_after_exit(&binary, Path::new(""));
                }
                Ok(())
            }
            #[cfg(windows)]
            Self::WindowsPortable { directory } => windows::apply(staged, directory, relaunch),
            _ => bail!("this installation does not support desktop updates"),
        }
    }
}

fn mac_bundle_blocker(bundle: &Path, writable: impl Fn(&Path) -> bool) -> Option<UpdateBlocker> {
    if bundle
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return Some(UpdateBlocker::Translocated);
    }
    let parent = bundle.parent()?;
    if writable(parent) {
        return None;
    }
    if bundle.starts_with("/Volumes") {
        return Some(UpdateBlocker::DiskImage);
    }
    Some(UpdateBlocker::NotWritable(parent.to_path_buf()))
}

fn dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".zeron-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallMethod {
    LinuxService,
    LinuxApp,
    StartedByHand,
    MacApp,
    WindowsApp,
    Unmanaged,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateAbility {
    pub install: InstallMethod,
    pub can_apply_remotely: bool,
    pub cannot_apply_reason: Option<String>,
    pub manual_command: Option<String>,
}

const LINUX_INSTALL_COMMAND: &str = "curl -fsSL https://zeron.sh/install.sh | sh";

impl UpdateAbility {
    fn refused(
        install: InstallMethod,
        reason: impl Into<String>,
        manual_command: Option<&str>,
    ) -> Self {
        Self {
            install,
            can_apply_remotely: false,
            cannot_apply_reason: Some(reason.into()),
            manual_command: manual_command.map(str::to_owned),
        }
    }

    fn decide(
        kind: &InstallKind,
        os: &str,
        supervised: bool,
        systemd: bool,
        blocker: Option<UpdateBlocker>,
    ) -> Self {
        match kind {
            InstallKind::Managed { .. } if os != "linux" => Self::refused(
                InstallMethod::Unmanaged,
                "Zeron on a Mac updates through the Zeron app. Install the app on this Mac.",
                None,
            ),
            InstallKind::Managed { .. } if !supervised => Self::refused(
                InstallMethod::StartedByHand,
                "Zeron was started by hand on this device, so nothing would start it again \
                 after an update. Update it on the device, then start it again.",
                Some("zeron update"),
            ),
            InstallKind::Managed { .. } => {
                let install = if systemd {
                    InstallMethod::LinuxService
                } else {
                    InstallMethod::LinuxApp
                };
                match blocker {
                    Some(blocker) => Self::refused(install, blocker.to_string(), None),
                    None => Self {
                        install,
                        can_apply_remotely: true,
                        cannot_apply_reason: None,
                        manual_command: None,
                    },
                }
            }
            InstallKind::MacApp { .. } => Self::desktop(
                InstallMethod::MacApp,
                "This Zeron wasn't started by the app, so nothing would bring it back after an \
                 update. Update it from the Zeron app on that Mac.",
                supervised,
                blocker,
            ),
            #[cfg(windows)]
            InstallKind::WindowsPortable { .. } => Self::desktop(
                InstallMethod::WindowsApp,
                "This Zeron wasn't started by the app, so nothing would bring it back after an \
                 update. Update it from the Zeron app on that PC.",
                supervised,
                blocker,
            ),
            InstallKind::Unmanaged => Self::refused(
                InstallMethod::Unmanaged,
                "This copy of Zeron wasn't installed by the installer, so it can't replace itself.",
                (os == "linux").then_some(LINUX_INSTALL_COMMAND),
            ),
        }
    }

    fn desktop(
        install: InstallMethod,
        unsupervised: &str,
        supervised: bool,
        blocker: Option<UpdateBlocker>,
    ) -> Self {
        match blocker {
            _ if !supervised => Self::refused(install, unsupervised, None),
            Some(blocker) => Self::refused(install, blocker.to_string(), None),
            None => Self {
                install,
                can_apply_remotely: true,
                cannot_apply_reason: None,
                manual_command: None,
            },
        }
    }

    pub fn current() -> Self {
        let kind = detect_install();
        Self::decide(
            &kind,
            std::env::consts::OS,
            running_as_installed_service(),
            MANAGED_RESTART.get().is_none(),
            kind.desktop_update_blocker(),
        )
    }
}

pub const INSTALLED_AT_ENV: &str = "ZERON_INSTALLED_AT";

pub fn detect_install() -> InstallKind {
    static INSTALL: std::sync::OnceLock<InstallKind> = std::sync::OnceLock::new();
    INSTALL
        .get_or_init(|| {
            if let Some(installed) = std::env::var_os(INSTALLED_AT_ENV).map(PathBuf::from) {
                #[cfg(windows)]
                return InstallKind::WindowsPortable { directory: installed };
                #[cfg(not(windows))]
                return InstallKind::MacApp { bundle: installed };
            }
            let Ok(exe) = std::env::current_exe() else {
                return InstallKind::Unmanaged;
            };
            let home = std::env::var_os("HOME").map(PathBuf::from);
            detect_install_from(&exe, home.as_deref())
        })
        .clone()
}

fn detect_install_from(exe: &Path, home: Option<&Path>) -> InstallKind {
    detect_install_from_for_os(exe, home, std::env::consts::OS)
}

fn detect_install_from_for_os(exe: &Path, home: Option<&Path>, os: &str) -> InstallKind {
    #[cfg(windows)]
    if os == "windows"
        && let Some(directory) = windows::managed_directory(exe)
    {
        return InstallKind::WindowsPortable { directory };
    }
    if !managed_updates_supported(os) {
        return InstallKind::Unmanaged;
    }
    if let Some(home) = home {
        let app_root = home.join(".zeron").join("app");
        if exe.starts_with(&app_root) {
            return InstallKind::Managed { app_root };
        }
    }
    for ancestor in exe.ancestors() {
        if ancestor.extension().is_some_and(|ext| ext == "app")
            && exe.starts_with(ancestor.join("Contents").join("MacOS"))
        {
            return InstallKind::MacApp {
                bundle: ancestor.to_path_buf(),
            };
        }
    }
    InstallKind::Unmanaged
}

pub fn installed_version(kind: &InstallKind) -> Option<String> {
    let version = match kind {
        InstallKind::Managed { app_root } => std::fs::read_link(app_root.join("current"))
            .ok()?
            .file_name()?
            .to_str()?
            .to_owned(),
        InstallKind::MacApp { bundle } => bundle_engine_version(bundle)?,
        #[cfg(windows)]
        InstallKind::WindowsPortable { directory } => windows::installed_version(directory)?,
        _ => return None,
    };
    parse_version(&version).map(|_| version)
}

pub fn bundle_engine_version(bundle: &Path) -> Option<String> {
    let plist = std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
    plist_string(&plist, "ZeronEngineVersion").or_else(|| plist_string(&plist, "CFBundleShortVersionString"))
}

pub fn bundle_app_version(bundle: &Path) -> Option<String> {
    let plist = std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
    plist_string(&plist, "ZeronVersion").or_else(|| plist_string(&plist, "CFBundleShortVersionString"))
}

fn plist_string(plist: &str, key: &str) -> Option<String> {
    let after_key = plist.split(&format!("<key>{key}</key>")).nth(1)?;
    let value = after_key.trim_start().strip_prefix("<string>")?;
    let end = value.find("</string>")?;
    Some(value[..end].trim().to_owned()).filter(|v| !v.is_empty())
}

pub async fn download_release_file(
    edge_url: &str,
    manifest: &Manifest,
    file: &str,
    dest: &Path,
) -> anyhow::Result<()> {
    download_release_file_from(&manifest.channel.base(&release_base(edge_url)?), manifest, file, dest).await
}

pub(crate) async fn download_release_file_from(
    base: &str,
    manifest: &Manifest,
    file: &str,
    dest: &Path,
) -> anyhow::Result<()> {
    let url = format!("{base}/{file}");
    let expected = manifest.files.get(file).and_then(|m| m.sha256.as_deref());
    if expected.is_none() {
        tracing::warn!(
            file,
            "no checksum in release metadata; skipping verification"
        );
    }
    let partial = dest.with_extension("partial");
    let resp = http_client()?
        .get(&url)
        .send()
        .await
        .with_context(|| format!("downloading {url}"))?
        .error_for_status()
        .with_context(|| format!("downloading {url}"))?;
    let mut out = tokio::fs::File::create(&partial)
        .await
        .with_context(|| format!("creating {}", partial.display()))?;
    let mut hasher = Sha256::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("reading download stream")?;
        hasher.update(&chunk);
        out.write_all(&chunk).await.context("writing download")?;
    }
    out.flush().await.context("flushing download")?;
    drop(out);
    if let Some(expected) = expected {
        let actual = format!("{:x}", hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            tokio::fs::remove_file(&partial).await.ok();
            bail!("checksum mismatch for {file}: expected {expected}, got {actual}");
        }
    }
    tokio::fs::rename(&partial, dest)
        .await
        .with_context(|| format!("moving {} into place", dest.display()))?;
    Ok(())
}

fn run(program: &str, args: &[&str]) -> anyhow::Result<()> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("running {program}"))?;
    if !output.status.success() {
        bail!(
            "{program} {} failed ({}): {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

async fn verify_staged_binary(binary: &Path, version: &str) -> anyhow::Result<()> {
    let output = tokio::time::timeout(
        STAGED_VERSION_TIMEOUT,
        tokio::process::Command::new(binary)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("staged binary version check timed out")?
    .with_context(|| format!("running {} --version", binary.display()))?;
    let reported = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    anyhow::ensure!(
        output.status.success() && reported == format!("zeron {version}"),
        "staged binary reported {reported:?} (exit {}), expected \"zeron {version}\"",
        output.status
    );
    Ok(())
}

pub async fn stage_headless(
    edge_url: &str,
    manifest: &Manifest,
    app_root: &Path,
) -> anyhow::Result<PathBuf> {
    stage_headless_on(edge_url, manifest, app_root, on_cloud()).await
}

async fn stage_headless_on(
    edge_url: &str,
    manifest: &Manifest,
    app_root: &Path,
    cloud: bool,
) -> anyhow::Result<PathBuf> {
    require_managed_update_platform()?;
    let version = &manifest.version;
    anyhow::ensure!(
        parse_version(version).is_some(),
        "invalid release version {version:?}"
    );
    let dest = app_root.join(managed_dir(version));
    if dest.join("zeron").exists() {
        return Ok(dest);
    }
    let file = headless_artifact(version);
    let stage = app_root.join(format!(".stage-{version}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).with_context(|| format!("creating {}", stage.display()))?;
    let result = async {
        let tarball = stage.join(&file);
        download_release_file(edge_url, manifest, &file, &tarball).await?;
        let unpacked = stage.join("unpacked");
        std::fs::create_dir_all(&unpacked)?;
        run(
            "tar",
            &[
                "-xzf",
                &tarball.to_string_lossy(),
                "-C",
                &unpacked.to_string_lossy(),
                "--strip-components=1",
            ],
        )?;
        if !unpacked.join("zeron").is_file() {
            bail!("tarball {file} did not contain a zeron binary");
        }
        verify_staged_binary(&unpacked.join("zeron"), version).await?;
        if cloud {
            strip_cloud_unused(&unpacked);
        }
        match std::fs::rename(&unpacked, &dest) {
            Ok(()) => {}
            Err(_) if dest.join("zeron").exists() => {}
            Err(err) => {
                return Err(err).with_context(|| format!("moving {} into place", dest.display()));
            }
        }
        Ok(dest.clone())
    }
    .await;
    let _ = std::fs::remove_dir_all(&stage);
    result
}

pub fn apply_headless(app_root: &Path, version: &str) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        let target = app_root.join(managed_dir(version));
        if !target.join("zeron").exists() {
            bail!("{} is not a staged install", target.display());
        }
        let tmp = app_root.join(format!(".current-{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        std::os::unix::fs::symlink(&target, &tmp).context("creating current symlink")?;
        std::fs::rename(&tmp, app_root.join("current")).context("swapping current symlink")?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (app_root, version);
        require_managed_update_platform()?;
        unreachable!("supported managed-update platforms are Unix")
    }
}

pub fn older_versions_kept() -> usize {
    older_versions_kept_on(std::env::var("ZERON_DEVICE_PLATFORM").ok().as_deref())
}

fn older_versions_kept_on(platform: Option<&str>) -> usize {
    if on_cloud_platform(platform) { 0 } else { 1 }
}

fn on_cloud_platform(platform: Option<&str>) -> bool {
    platform == Some("cloud")
}

fn on_cloud() -> bool {
    on_cloud_platform(std::env::var("ZERON_DEVICE_PLATFORM").ok().as_deref())
}

pub const CLOUD_UNUSED_FILES: &[&str] = &[];

pub fn strip_cloud_unused(dir: &Path) {
    for name in CLOUD_UNUSED_FILES {
        let path = dir.join(name);
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
            && let Err(err) = std::fs::remove_file(&path)
        {
            tracing::warn!(path = %path.display(), error = %err, "couldn't remove an unused release file");
        }
    }
}

pub fn strip_cloud_unused_installed(app_root: &Path) {
    if on_cloud() {
        strip_unused_from_versions(app_root);
    }
}

fn strip_unused_from_versions(app_root: &Path) {
    let Ok(entries) = std::fs::read_dir(app_root) else {
        return;
    };
    for entry in entries.flatten() {
        let named_like_a_version =
            entry.file_name().to_str().is_some_and(|name| parse_version(name).is_some());
        if named_like_a_version && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            strip_cloud_unused(&entry.path());
        }
    }
}

pub fn prune_installed_versions(
    app_root: &Path,
    older_kept: usize,
    abandoned: Option<&str>,
) -> Vec<String> {
    let Some(current) = std::fs::read_link(app_root.join("current"))
        .ok()
        .and_then(|target| Some(target.file_name()?.to_str()?.to_owned()))
        .filter(|name| app_root.join(name).join("zeron").is_file())
    else {
        return Vec::new();
    };
    let Some(current_version) = parse_version(&current) else {
        return Vec::new();
    };
    let running = std::env::current_exe()
        .ok()
        .map(|exe| std::fs::canonicalize(&exe).unwrap_or(exe))
        .and_then(|exe| Some(exe.parent()?.file_name()?.to_str()?.to_owned()));
    let Ok(entries) = std::fs::read_dir(app_root) else {
        return Vec::new();
    };
    let mut older = Vec::new();
    let mut doomed = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Some(rest) = name.strip_prefix(".stage-") {
            if stage_is_abandoned(rest) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
            continue;
        }
        if name == current || running.as_deref() == Some(name.as_str()) {
            continue;
        }
        let Some(version) = parse_version(&name) else {
            continue;
        };
        if abandoned == Some(name.as_str()) {
            doomed.push(name);
        } else if version < current_version {
            older.push((version, name));
        }
    }
    older.sort_by(|a, b| b.0.cmp(&a.0));
    doomed.extend(older.into_iter().skip(older_kept).map(|(_, name)| name));
    doomed.retain(|name| {
        let dir = app_root.join(name);
        !process_runs_from(&dir) && std::fs::remove_dir_all(dir).is_ok()
    });
    if !doomed.is_empty() {
        let _ = std::fs::File::open(app_root).and_then(|dir| dir.sync_all());
        tracing::info!(removed = ?doomed, %current, "removed engine versions no longer needed");
    }
    doomed
}

fn stage_is_abandoned(rest: &str) -> bool {
    let Some(pid) = rest.rsplit_once('-').and_then(|(_, pid)| pid.parse::<u32>().ok()) else {
        return false;
    };
    if pid == std::process::id() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        !Path::new("/proc").join(pid.to_string()).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

type BeforeRestart = std::sync::Arc<dyn Fn() + Send + Sync>;
static BEFORE_RESTART: std::sync::Mutex<Option<BeforeRestart>> = std::sync::Mutex::new(None);

pub fn set_before_restart(prepare: impl Fn() + Send + Sync + 'static) {
    *BEFORE_RESTART.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some(std::sync::Arc::new(prepare));
}

#[doc(hidden)]
pub fn run_before_restart() {
    before_restart();
}

fn before_restart() {
    let prepare = BEFORE_RESTART
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(prepare) = prepare {
        prepare();
    }
}

type ManagedRestart = Box<dyn Fn() -> anyhow::Result<()> + Send + Sync>;

static MANAGED_RESTART: std::sync::OnceLock<ManagedRestart> = std::sync::OnceLock::new();

pub fn set_managed_restart(restart: impl Fn() -> anyhow::Result<()> + Send + Sync + 'static) {
    let _ = MANAGED_RESTART.set(Box::new(restart));
}

type ManagedRestartReady = Box<dyn Fn() -> bool + Send + Sync>;
static MANAGED_RESTART_READY: std::sync::OnceLock<ManagedRestartReady> = std::sync::OnceLock::new();

pub fn set_managed_restart_ready(ready: impl Fn() -> bool + Send + Sync + 'static) {
    let _ = MANAGED_RESTART_READY.set(Box::new(ready));
}

fn managed_restart_ready() -> bool {
    MANAGED_RESTART_READY.get().is_none_or(|ready| ready())
}

pub fn running_as_installed_service() -> bool {
    if MANAGED_RESTART.get().is_some() {
        return true;
    }
    if cfg!(target_os = "macos") {
        std::env::var("XPC_SERVICE_NAME").is_ok_and(|label| label == "sh.zeron.app")
    } else if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/self/cgroup")
            .is_ok_and(|cgroups| in_zeron_service_cgroup(&cgroups))
    } else {
        false
    }
}

fn in_zeron_service_cgroup(cgroups: &str) -> bool {
    in_service_cgroup(cgroups, &service_unit())
}

fn in_service_cgroup(cgroups: &str, unit: &str) -> bool {
    cgroups
        .lines()
        .filter_map(|line| line.rsplit(':').next())
        .any(|path| path.split('/').any(|part| part == unit))
}

pub const CLOUD_SERVICE_UNIT: &str = "zeron-cloud.service";

pub fn service_unit() -> String {
    resolve_service_unit(
        std::env::var("ZERON_SERVICE_UNIT").ok().as_deref(),
        std::env::var("ZERON_DEVICE_PLATFORM").ok().as_deref(),
    )
}

fn resolve_service_unit(unit: Option<&str>, platform: Option<&str>) -> String {
    match unit.filter(|unit| !unit.trim().is_empty()) {
        Some(unit) => unit.to_owned(),
        None if platform == Some("cloud") => CLOUD_SERVICE_UNIT.to_owned(),
        None => "zeron.service".to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceScope {
    User,
    System,
}

impl ServiceScope {
    pub fn of(unit: &str) -> Self {
        if unit == CLOUD_SERVICE_UNIT {
            Self::System
        } else {
            Self::User
        }
    }
}

pub fn systemctl_action(unit: &str) -> std::process::Command {
    match ServiceScope::of(unit) {
        ServiceScope::User => {
            let mut command = std::process::Command::new("systemctl");
            command.arg("--user");
            command
        }
        ServiceScope::System => {
            let mut command = std::process::Command::new("sudo");
            command.args(["-n", "systemctl"]);
            command
        }
    }
}

pub fn systemctl_query(unit: &str) -> std::process::Command {
    let mut command = std::process::Command::new("systemctl");
    if ServiceScope::of(unit) == ServiceScope::User {
        command.arg("--user");
    }
    command
}

pub fn restart_service() -> anyhow::Result<()> {
    before_restart();
    if let Some(restart) = MANAGED_RESTART.get() {
        return restart();
    }
    require_managed_update_platform()?;
    if cfg!(target_os = "macos") {
        let output = std::process::Command::new("id").arg("-u").output()?;
        let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();
        run(
            "launchctl",
            &["kickstart", "-k", &format!("gui/{uid}/sh.zeron.app")],
        )
    } else {
        ask_systemd_to_restart(&service_unit())
    }
}

fn ask_systemd_to_restart(unit: &str) -> anyhow::Result<()> {
    let output = systemctl_action(unit)
        .args(["--no-block", "restart", unit])
        .output()
        .context("running systemctl")?;
    restart_outcome(output.status.code(), &output.stderr)
}

fn restart_outcome(code: Option<i32>, stderr: &[u8]) -> anyhow::Result<()> {
    match code {
        None | Some(0) => Ok(()),
        Some(code) => bail!(
            "systemctl restart failed ({code}): {}",
            String::from_utf8_lossy(stderr).trim()
        ),
    }
}

pub async fn stage_mac_app(
    edge_url: &str,
    manifest: &Manifest,
    data_dir: &Path,
) -> anyhow::Result<PathBuf> {
    require_mac_app_update_platform()?;
    let version = &manifest.version;
    anyhow::ensure!(
        parse_version(version).is_some(),
        "invalid release version {version:?}"
    );
    let updates = data_dir.join("updates");
    let dir = updates.join(version);
    let staged = dir.join("Zeron.app");
    let staged_binary = staged.join("Contents/MacOS/zeron");
    if staged_binary.exists() && verify_staged_binary(&staged_binary, version).await.is_ok() {
        return Ok(staged);
    }
    prune_stale_stages(&updates, version);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let file = mac_app_artifact(version);
    let tarball = dir.join(&file);
    download_release_file(edge_url, manifest, &file, &tarball).await?;
    let unpack = dir.join(".unpack");
    std::fs::create_dir_all(&unpack)?;
    let unpacked = run(
        "tar",
        &[
            "-xzf",
            &tarball.to_string_lossy(),
            "-C",
            &unpack.to_string_lossy(),
        ],
    )
    .map(|()| unpack.join("Zeron.app"));
    std::fs::remove_file(&tarball).ok();
    let unpacked = unpacked?;
    let unpacked_binary = unpacked.join("Contents/MacOS/zeron");
    if !unpacked_binary.exists() {
        let _ = std::fs::remove_dir_all(&dir);
        bail!("app tarball {file} did not contain Zeron.app");
    }
    if let Err(err) = verify_staged_binary(&unpacked_binary, version).await {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(err);
    }
    std::fs::rename(&unpacked, &staged)
        .with_context(|| format!("moving {} into place", staged.display()))?;
    let _ = std::fs::remove_dir_all(&unpack);
    Ok(staged)
}

fn prune_stale_stages(updates: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(updates) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() != keep && !process_runs_from(&entry.path()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub fn process_runs_from(dir: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let mut pids = vec![0 as libc::pid_t; 8192];
        let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if count <= 0 {
            return true;
        }
        let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        pids.iter().take(count as usize).filter(|pid| **pid > 0).any(|&pid| {
            let len =
                unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
            len > 0 && Path::new(std::ffi::OsStr::from_bytes(&path[..len as usize])).starts_with(&dir)
        })
    }
    #[cfg(target_os = "linux")]
    {
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return true;
        };
        entries
            .flatten()
            .filter(|entry| {
                entry.file_name().to_str().is_some_and(|name| {
                    !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .any(|entry| {
                std::fs::read_link(entry.path().join("exe")).is_ok_and(|exe| {
                    let exe = exe.to_string_lossy();
                    Path::new(exe.strip_suffix(" (deleted)").unwrap_or(&exe)).starts_with(&dir)
                })
            })
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = dir;
        false
    }
}

pub fn prune_retired_mac_bundles(bundle: &Path) {
    let (Some(parent), Some(name)) = (bundle.parent(), bundle.file_name()) else {
        return;
    };
    let name = name.to_string_lossy();
    let (old, new) = (format!(".{name}.old-"), format!(".{name}.new-"));
    let waiting = channel::data_dir()
        .and_then(transaction::read)
        .filter(|update| update.in_progress())
        .and_then(|update| match update.layout {
            transaction::Layout::MacBundle { incoming, .. } => Some(incoming),
            _ => None,
        });
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if (file_name.starts_with(&old) || file_name.starts_with(&new))
            && waiting.as_deref() != Some(entry.path().as_path())
            && !process_runs_from(&entry.path())
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub(crate) fn swap_mac_bundles(incoming: &Path, bundle: &Path) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let c = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes());
        let (from, to) = (c(incoming)?, c(bundle)?);
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } != 0 {
            return Err(std::io::Error::last_os_error()).context("swapping in the new app");
        }
        let parent = bundle.parent().context("app bundle has no parent directory")?;
        let name = bundle.file_name().context("app bundle has no name")?.to_string_lossy();
        let retired = parent.join(format!(".{name}.old-{}", std::process::id()));
        let _ = std::fs::rename(incoming, &retired);
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (incoming, bundle);
        bail!("macOS app updates are not supported on {}", std::env::consts::OS)
    }
}

pub fn apply_mac_app(staged: &Path, bundle: &Path) -> anyhow::Result<()> {
    require_mac_app_update_platform()?;
    let parent = bundle
        .parent()
        .context("app bundle has no parent directory")?;
    let name = bundle
        .file_name()
        .context("app bundle has no name")?
        .to_string_lossy();
    let pid = std::process::id();
    let fresh = parent.join(format!(".{name}.new-{pid}"));
    let old = parent.join(format!(".{name}.old-{pid}"));
    let _ = std::fs::remove_dir_all(&fresh);
    if let Err(err) = run(
        "ditto",
        &[&staged.to_string_lossy(), &fresh.to_string_lossy()],
    ) {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(bundle, &old) {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(err).context("moving the current app aside");
    }
    if let Err(err) = std::fs::rename(&fresh, bundle) {
        let _ = std::fs::rename(&old, bundle);
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(err).context("installing the new app bundle");
    }
    prune_retired_mac_bundles(bundle);
    Ok(())
}

pub fn relaunch_after_exit(program: &Path, argument: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let pid = std::process::id().to_string();
        let script = r#"while /bin/kill -0 "$1" 2>/dev/null; do sleep 0.2; done
if [ -n "$3" ]; then exec "$2" "$3"; else exec "$2"; fi"#;
        let mut command = std::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(script)
            .arg("zeron-relaunch")
            .arg(&pid)
            .arg(program)
            .arg(argument)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        if let Err(err) = command.spawn() {
            tracing::error!(error = %err, "failed to spawn the relauncher");
        }
    }
    #[cfg(not(unix))]
    let _ = (program, argument);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub current_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<InstallMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_apply_remotely: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cannot_apply_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
}

impl UpdateStatus {
    fn initial(version: &str) -> Self {
        Self {
            current_version: version.to_string(),
            latest_version: None,
            update_available: false,
            checked_at: None,
            error: None,
            channel: None,
            held: None,
            switch: false,
            install: None,
            can_apply_remotely: None,
            cannot_apply_reason: None,
            manual_command: None,
            update: None,
            app_version: None,
        }
    }

    fn with_ability(mut self, ability: UpdateAbility) -> Self {
        self.install = Some(ability.install);
        self.can_apply_remotely = Some(ability.can_apply_remotely);
        self.cannot_apply_reason = ability.cannot_apply_reason;
        self.manual_command = ability.manual_command;
        self
    }
}

pub fn can_update_at_boot() -> bool {
    auto_update_enabled()
        && matches!(detect_install(), InstallKind::Managed { .. })
        && UpdateAbility::current().can_apply_remotely
}

fn auto_update_enabled() -> bool {
    std::env::var("ZERON_AUTO_UPDATE")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

pub fn desktop_auto_update_enabled() -> bool {
    std::env::var("ZERON_AUTO_UPDATE")
        .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
        .unwrap_or(true)
}

pub type QuiescentCheck = Arc<dyn Fn() -> bool + Send + Sync>;

enum Role {
    Engine { quiescent: Option<QuiescentCheck> },
    Desktop,
}

#[derive(Clone)]
pub struct Updater {
    edge_url: String,
    role: Arc<Role>,
    version: Arc<str>,
    status_tx: Arc<watch::Sender<UpdateStatus>>,
    wake_tx: Arc<watch::Sender<u64>>,
    forced: Arc<AtomicBool>,
    service: Arc<AtomicBool>,
    follows_wakes: Arc<AtomicBool>,
    follows_installs: Arc<AtomicBool>,
    boot_update: Arc<AtomicBool>,
    shutdown_tx: Arc<watch::Sender<bool>>,
    check_task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl Updater {
    pub fn spawn(edge_url: String, quiescent: Option<QuiescentCheck>) -> Self {
        Self::spawn_role(edge_url, Role::Engine { quiescent })
    }

    pub fn spawn_desktop(edge_url: String) -> Self {
        Self::spawn_role(edge_url, Role::Desktop)
    }

    fn spawn_role(edge_url: String, role: Role) -> Self {
        let initial_delay = match role {
            Role::Engine { .. } => ENGINE_INITIAL_DELAY,
            Role::Desktop => DESKTOP_INITIAL_DELAY,
        };
        let version: Arc<str> = match role {
            Role::Engine { .. } => current_version().into(),
            Role::Desktop => app_version().into(),
        };
        let initial = UpdateStatus::initial(&version);
        let initial = match role {
            Role::Engine { .. } => UpdateStatus {
                update: channel::data_dir().and_then(transaction::report),
                app_version: installed_app_version(),
                ..initial.with_ability(UpdateAbility::current())
            },
            Role::Desktop => initial,
        };
        let (status_tx, _) = watch::channel(initial);
        let (wake_tx, _) = watch::channel(0);
        let (shutdown_tx, _) = watch::channel(false);
        let updater = Self {
            edge_url,
            role: Arc::new(role),
            version,
            status_tx: Arc::new(status_tx),
            wake_tx: Arc::new(wake_tx),
            forced: Arc::new(AtomicBool::new(false)),
            service: Arc::new(AtomicBool::new(false)),
            follows_wakes: Arc::new(AtomicBool::new(false)),
            follows_installs: Arc::new(AtomicBool::new(false)),
            boot_update: Arc::new(AtomicBool::new(false)),
            shutdown_tx: Arc::new(shutdown_tx),
            check_task: Arc::new(std::sync::Mutex::new(None)),
        };
        let wakes = updater.wake_tx.subscribe();
        let for_loop = updater.clone();
        let task = tokio::spawn(async move { for_loop.check_loop(wakes, initial_delay).await });
        *updater.check_task.lock().unwrap() = Some(task);
        updater
    }

    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let task = self
            .check_task
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }

    pub fn watch(&self) -> watch::Receiver<UpdateStatus> {
        self.status_tx.subscribe()
    }

    pub fn check_now(&self) {
        self.forced.store(true, Ordering::SeqCst);
        self.wake_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }

    pub fn poke(&self) {
        self.wake_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }

    pub fn follow_installs(&self) {
        self.follows_installs.store(true, Ordering::SeqCst);
        self.poke();
    }

    pub fn follow_wakes(&self, mut wakes: tokio::sync::broadcast::Receiver<()>) {
        self.follows_wakes.store(true, Ordering::SeqCst);
        let updater = self.clone();
        let mut shutdown = self.shutdown_tx.subscribe();
        tokio::spawn(async move {
            loop {
                let woke = tokio::select! {
                    _ = shutdown.wait_for(|stop| *stop) => return,
                    woke = wakes.recv() => woke,
                };
                match woke {
                    Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        updater.poke();
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        updater.follows_wakes.store(false, Ordering::SeqCst);
                        updater.poke();
                        return;
                    }
                }
            }
        });
        self.poke();
    }

    pub fn restart_when_superseded(&self) {
        if !running_as_installed_service() {
            return;
        }
        self.service.store(true, Ordering::SeqCst);
        self.poke();
    }

    pub async fn check(&self) -> anyhow::Result<UpdateStatus> {
        match fetch_latest(&self.edge_url).await {
            Ok(manifest) => {
                self.publish(manifest);
                Ok(self.status_tx.borrow().clone())
            }
            Err(err) => {
                self.status_tx
                    .send_modify(|s| s.error = Some(format!("{err:#}")));
                Err(err)
            }
        }
    }

    fn quiescent_now(&self) -> bool {
        match &*self.role {
            Role::Engine { quiescent } => quiescent.as_ref().is_none_or(|check| check()),
            Role::Desktop => true,
        }
    }

    async fn check_loop(&self, mut wakes: watch::Receiver<u64>, initial_delay: Duration) {
        let mut shutdown = self.shutdown_tx.subscribe();
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => {}
            _ = async {
                wait_out_initial_delay(&mut wakes, &self.forced, initial_delay).await;
                let mut schedule = Schedule::default();
                let mut superseded = SupersededRestart::default();
                loop {
                    let forced = self.forced.swap(false, Ordering::SeqCst);
                    if forced || schedule.due(SystemTime::now()) {
                        let ok = self.check_once().await;
                        schedule.record(SystemTime::now(), ok);
                        if ok
                            && !self.boot_update.load(Ordering::SeqCst)
                            && self.status_tx.borrow().update_available
                            && matches!(*self.role, Role::Engine { .. })
                            && auto_update_enabled()
                            && let InstallKind::Managed { .. } = detect_install()
                            && UpdateAbility::current().can_apply_remotely
                            && !self.went_back_from_latest()
                        {
                            self.auto_apply_when_idle().await;
                        }
                    }
                    if self.service.load(Ordering::SeqCst) && !self.boot_update.load(Ordering::SeqCst) {
                        superseded.poll(|| self.quiescent_now());
                    }
                    let most = if self.follows_wakes.load(Ordering::SeqCst)
                        && (!self.service.load(Ordering::SeqCst)
                            || (self.follows_installs.load(Ordering::SeqCst)
                                && !superseded.waiting))
                    {
                        CHECK_INTERVAL
                    } else {
                        SCHEDULE_TICK
                    };
                    let wait = schedule.wait(SystemTime::now(), most);
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = wakes.changed() => {}
                    }
                }
            } => {}
        }
    }

    async fn auto_apply_when_idle(&self) {
        if let InstallKind::Managed { app_root } = detect_install() {
            match fetch_latest(&self.edge_url).await {
                Ok(manifest) if version_newer(&manifest.version, current_version()) => {
                    if let Err(err) = stage_headless(&self.edge_url, &manifest, &app_root).await {
                        tracing::warn!(error = %err, "auto-update staging failed");
                        return;
                    }
                }
                Ok(_) => return,
                Err(err) => {
                    tracing::warn!(error = %err, "auto-update staging fetch failed");
                    return;
                }
            }
        }
        let mut deferred = false;
        loop {
            while !self.quiescent_now() {
                if !deferred {
                    deferred = true;
                    tracing::info!("auto-update deferred: sessions or terminals active");
                }
                tokio::time::sleep(IDLE_RECHECK).await;
            }
            match self.apply_inner(true).await {
                Ok(Some(applied)) => {
                    tracing::info!(version = %applied.version, "auto-update accepted; service restarting");
                    return;
                }
                Ok(None) => {
                    if !deferred {
                        deferred = true;
                        tracing::info!(
                            "auto-update deferred: activity began while staging the update"
                        );
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "auto-update failed");
                    return;
                }
            }
        }
    }

    fn publish(&self, manifest: Manifest) {
        let bundle = match detect_install() {
            InstallKind::MacApp { bundle } => Some(bundle),
            _ => None,
        };
        let running_engine = bundle.as_deref().and_then(bundle_engine_version);
        let app_version = bundle.as_deref().and_then(bundle_app_version);
        let running = match &*self.role {
            Role::Engine { .. } => app_version.as_deref().unwrap_or(&self.version),
            Role::Desktop => &self.version,
        };
        let offer = offer(
            &manifest,
            running,
            manifest.channel,
            running_engine.as_deref(),
            channel::macos_version(),
        );
        let status = UpdateStatus {
            current_version: self.version.to_string(),
            update_available: offer.installs(),
            latest_version: Some(manifest.version.clone()),
            checked_at: Some(now_ms()),
            error: None,
            channel: Some(manifest.channel.as_str().to_owned()),
            held: match &offer {
                Offer::Held(why) => Some(why.clone()),
                _ => None,
            },
            switch: offer == Offer::Switch,
            install: None,
            can_apply_remotely: None,
            cannot_apply_reason: None,
            manual_command: None,
            update: None,
            app_version: None,
        };
        let status = match &*self.role {
            Role::Engine { .. } => UpdateStatus {
                update: channel::data_dir().and_then(transaction::report),
                app_version,
                ..status.with_ability(UpdateAbility::current())
            },
            Role::Desktop => status,
        };
        if status.update_available {
            tracing::info!(
                latest = status.latest_version.as_deref().unwrap_or(""),
                current = %status.current_version,
                "update available"
            );
        }
        self.status_tx.send_replace(status);
    }

    async fn check_once(&self) -> bool {
        if let InstallKind::MacApp { bundle } = detect_install() {
            prune_retired_mac_bundles(&bundle);
        }
        match fetch_latest(&self.edge_url).await {
            Ok(manifest) => {
                self.publish(manifest);
                true
            }
            Err(err) => {
                tracing::debug!(error = %err, "update check failed");
                self.status_tx
                    .send_modify(|s| s.error = Some(format!("{err:#}")));
                false
            }
        }
    }

    fn went_back_from_latest(&self) -> bool {
        let latest = self.status_tx.borrow().latest_version.clone();
        channel::data_dir()
            .and_then(transaction::read)
            .is_some_and(|last| {
                last.phase == transaction::Phase::RolledBack
                    && !last.interrupted
                    && latest.as_deref() == Some(last.target.as_str())
            })
    }

    pub fn hold_background_updates(&self, hold: bool) {
        self.boot_update.store(hold, Ordering::SeqCst);
        if !hold {
            self.poke();
        }
    }

    pub async fn check_at_boot(&self) -> anyhow::Result<BootCheck> {
        let manifest = fetch_latest(&self.edge_url).await?;
        let data_dir = channel::data_dir().context("this engine has no data directory")?;
        let last = transaction::read(data_dir);
        let skip = read_boot_skip(data_dir);
        let verdict = boot_verdict(
            &manifest.version,
            current_version(),
            last.as_ref(),
            skip.as_ref(),
            now_ms(),
        );
        Ok(match verdict {
            BootVerdict::Current => BootCheck::Current,
            BootVerdict::Newer => BootCheck::Newer(manifest),
            BootVerdict::Skip(why) => BootCheck::Skip { version: manifest.version, why },
        })
    }

    pub async fn install_at_boot(
        &self,
        manifest: &Manifest,
        limit: Duration,
    ) -> anyhow::Result<PreparedBootUpdate> {
        let InstallKind::Managed { app_root } = detect_install() else {
            bail!("only a managed install updates itself at boot");
        };
        let data_dir = channel::data_dir()
            .context("this engine has no data directory")?
            .to_path_buf();
        install_release_within(&self.edge_url, manifest, &app_root, &data_dir, limit).await?;
        let from = installed_version(&InstallKind::Managed {
            app_root: app_root.clone(),
        })
        .unwrap_or_else(|| current_version().to_owned());
        Ok(PreparedBootUpdate {
            version: manifest.version.clone(),
            layout: (from != manifest.version).then_some(transaction::Layout::Versioned { app_root }),
            from,
        })
    }

    pub async fn restart_at_boot(
        &self,
        prepared: PreparedBootUpdate,
        trial_base: Duration,
    ) -> anyhow::Result<()> {
        let data_dir = channel::data_dir()
            .context("this engine has no data directory")?
            .to_path_buf();
        let requested = match prepared.layout {
            None => None,
            Some(layout) => Some(transaction::request_within(
                &data_dir,
                layout,
                &prepared.from,
                &prepared.version,
                transaction::RestartMode::Service { unit: service_unit() },
                trial_base,
            )?),
        };
        self.refresh_update_report();
        let restart = tokio::task::spawn_blocking(restart_service)
            .await
            .context("asking for the restart")?;
        if let Err(err) = restart {
            if let Some(requested) = &requested {
                transaction::fail_request(
                    &data_dir,
                    &requested.id,
                    "Zeron couldn't restart to install the update, so nothing changed.".into(),
                );
                self.refresh_update_report();
            }
            return Err(err);
        }
        Ok(())
    }

    pub fn boot_restart_never_came(&self) {
        let Some(data_dir) = channel::data_dir() else {
            return;
        };
        if let Some(requested) = transaction::read(data_dir).filter(|t| t.phase == transaction::Phase::Requested) {
            transaction::fail_request(
                data_dir,
                &requested.id,
                "The restart to install the update never happened, so nothing changed.".into(),
            );
            self.refresh_update_report();
        }
    }

    pub fn refresh_update_report(&self) {
        let update = channel::data_dir().and_then(transaction::report);
        let app_version = installed_app_version();
        self.status_tx.send_modify(|status| {
            status.update = update;
            status.current_version = self.version.to_string();
            status.app_version = app_version;
        });
    }

    pub async fn apply(&self) -> anyhow::Result<AppliedUpdate> {
        self.apply_inner(false)
            .await?
            .ok_or_else(|| anyhow::anyhow!("update became busy before apply"))
    }

    async fn apply_inner(&self, require_quiescent: bool) -> anyhow::Result<Option<AppliedUpdate>> {
        let ability = UpdateAbility::current();
        if !ability.can_apply_remotely {
            bail!("{}", ability.cannot_apply_reason.unwrap_or_default());
        }
        let data_dir = channel::data_dir()
            .context("this engine has no data directory")?
            .to_path_buf();
        if transaction::read(&data_dir).is_some_and(|last| last.in_progress()) {
            bail!("An update is already in progress on this device.");
        }
        let manifest = fetch_latest(&self.edge_url).await?;
        let Some(prepared) =
            prepare_this_install(&self.edge_url, &manifest, &data_dir).await?
        else {
            bail!("already up to date ({})", current_version());
        };
        if require_quiescent && !self.quiescent_now() {
            return Ok(None);
        }
        let update_id = match prepared.layout {
            None => None,
            Some(layout) => {
                let requested = transaction::request(
                    &data_dir,
                    layout,
                    &prepared.from,
                    &manifest.version,
                    if MANAGED_RESTART.get().is_some() {
                        transaction::RestartMode::Relaunch
                    } else {
                        transaction::RestartMode::Service { unit: service_unit() }
                    },
                )?;
                self.refresh_update_report();
                Some(requested.id)
            }
        };
        let updater = self.clone();
        let restarting = update_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(800)).await;
            if let Err(err) = restart_service() {
                tracing::warn!(error = %err, "service restart failed — restart the engine to finish the update");
                if let (Some(id), Some(data_dir)) = (&restarting, channel::data_dir()) {
                    transaction::fail_request(
                        data_dir,
                        id,
                        "Zeron couldn't restart to install the update, so nothing changed.".into(),
                    );
                    updater.refresh_update_report();
                }
            }
        });
        Ok(Some(AppliedUpdate {
            version: manifest.version,
            update_id,
        }))
    }
}

fn installed_app_version() -> Option<String> {
    match detect_install() {
        InstallKind::MacApp { bundle } => bundle_app_version(&bundle),
        _ => None,
    }
}

struct PreparedInstall {
    from: String,
    layout: Option<transaction::Layout>,
}

async fn prepare_this_install(
    edge_url: &str,
    manifest: &Manifest,
    data_dir: &Path,
) -> anyhow::Result<Option<PreparedInstall>> {
    match detect_install() {
        InstallKind::Managed { app_root } => {
            if !version_newer(&manifest.version, current_version()) {
                return Ok(None);
            }
            prepare_install(edge_url, manifest, &app_root, data_dir).await?;
            let from = installed_version(&InstallKind::Managed {
                app_root: app_root.clone(),
            })
            .unwrap_or_else(|| current_version().to_owned());
            Ok(Some(PreparedInstall {
                layout: (from != manifest.version)
                    .then_some(transaction::Layout::Versioned { app_root }),
                from,
            }))
        }
        InstallKind::MacApp { bundle } => {
            let from = bundle_app_version(&bundle).context("reading the installed app's version")?;
            match offer(
                manifest,
                &from,
                manifest.channel,
                bundle_engine_version(&bundle).as_deref(),
                channel::macos_version(),
            ) {
                Offer::Newer | Offer::Switch => {}
                Offer::Held(why) => bail!(why),
                Offer::Current => return Ok(None),
            }
            let parent = bundle.parent().context("app bundle has no parent directory")?;
            let download = artifact_size(edge_url, manifest, &mac_app_artifact(&manifest.version))
                .await
                .unwrap_or(transaction::UNKNOWN_ARTIFACT_BYTES);
            if let Err(why) = transaction::ensure_room(data_dir, parent, download.saturating_mul(2)) {
                bail!(why);
            }
            let staged = stage_mac_app(edge_url, manifest, data_dir).await?;
            let name = bundle.file_name().context("app bundle has no name")?.to_string_lossy();
            let incoming = parent.join(format!(".{name}.new-{}", transaction::new_id()));
            if let Err(err) = run("ditto", &[&staged.to_string_lossy(), &incoming.to_string_lossy()]) {
                let _ = std::fs::remove_dir_all(&incoming);
                return Err(err).context("copying the new app into place");
            }
            if let Some(version_dir) = staged.parent()
                && !process_runs_from(version_dir)
            {
                let _ = std::fs::remove_dir_all(version_dir);
            }
            Ok(Some(PreparedInstall {
                from,
                layout: Some(transaction::Layout::MacBundle { bundle, incoming }),
            }))
        }
        #[cfg(windows)]
        InstallKind::WindowsPortable { directory } => {
            let from = windows::installed_version(&directory)
                .unwrap_or_else(|| current_version().to_owned());
            if !version_newer(&manifest.version, &from) {
                return Ok(None);
            }
            let download = artifact_size(edge_url, manifest, &windows::artifact(&manifest.version))
                .await
                .unwrap_or(transaction::UNKNOWN_ARTIFACT_BYTES);
            if let Err(why) = transaction::ensure_room(data_dir, &directory, download) {
                bail!(why);
            }
            let incoming = windows::stage(edge_url, manifest, &directory).await?;
            Ok(Some(PreparedInstall {
                from,
                layout: Some(transaction::Layout::WindowsFolder { directory, incoming }),
            }))
        }
        InstallKind::Unmanaged => bail!("this install doesn't update itself"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BootCheck {
    Current,
    Newer(Manifest),
    Skip { version: String, why: BootSkipReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootSkipReason {
    WentBack,
    Failed,
    TriedRecently,
    InProgress,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum BootVerdict {
    Current,
    Newer,
    Skip(BootSkipReason),
}

fn boot_verdict(
    latest: &str,
    current: &str,
    last: Option<&transaction::Transaction>,
    skip: Option<&BootSkip>,
    now: i64,
) -> BootVerdict {
    if !version_newer(latest, current) {
        return BootVerdict::Current;
    }
    if let Some(last) = last {
        if last.in_progress() {
            return BootVerdict::Skip(BootSkipReason::InProgress);
        }
        if last.target == latest {
            match last.phase {
                transaction::Phase::RolledBack if !last.interrupted => {
                    return BootVerdict::Skip(BootSkipReason::WentBack);
                }
                transaction::Phase::Failed => return BootVerdict::Skip(BootSkipReason::Failed),
                _ => {}
            }
        }
    }
    if skip.is_some_and(|skip| skip.version == latest && now < skip.until) {
        return BootVerdict::Skip(BootSkipReason::TriedRecently);
    }
    BootVerdict::Newer
}

pub fn boot_skip_reason(data_dir: &Path, latest: &str, current: &str) -> Option<BootSkipReason> {
    let verdict = boot_verdict(
        latest,
        current,
        transaction::read(data_dir).as_ref(),
        read_boot_skip(data_dir).as_ref(),
        now_ms(),
    );
    match verdict {
        BootVerdict::Skip(why) => Some(why),
        BootVerdict::Current | BootVerdict::Newer => None,
    }
}

const BOOT_RETRY_AFTER: Duration = Duration::from_secs(6 * 60 * 60);
const BOOT_SKIP_FILE: &str = "update-boot-skip.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct BootSkip {
    version: String,
    until: i64,
}

fn read_boot_skip(data_dir: &Path) -> Option<BootSkip> {
    serde_json::from_slice(&std::fs::read(data_dir.join(BOOT_SKIP_FILE)).ok()?).ok()
}

pub fn note_boot_update_failed(version: &str) {
    let Some(data_dir) = channel::data_dir() else {
        return;
    };
    write_boot_skip(data_dir, version, now_ms());
}

fn write_boot_skip(data_dir: &Path, version: &str, now: i64) {
    let skip = BootSkip {
        version: version.to_owned(),
        until: now.saturating_add(BOOT_RETRY_AFTER.as_millis() as i64),
    };
    let written = serde_json::to_vec(&skip)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| Ok(std::fs::write(data_dir.join(BOOT_SKIP_FILE), bytes)?));
    if let Err(err) = written {
        tracing::warn!(error = %format!("{err:#}"), "couldn't record the failed boot update");
    }
}

#[derive(Debug)]
pub struct PreparedBootUpdate {
    version: String,
    from: String,
    layout: Option<transaction::Layout>,
}

async fn install_release_within(
    edge_url: &str,
    manifest: &Manifest,
    app_root: &Path,
    data_dir: &Path,
    limit: Duration,
) -> anyhow::Result<()> {
    let task = {
        let (edge_url, manifest) = (edge_url.to_owned(), manifest.clone());
        let (app_root, data_dir) = (app_root.to_path_buf(), data_dir.to_path_buf());
        tokio::spawn(async move { prepare_install(&edge_url, &manifest, &app_root, &data_dir).await })
    };
    let abort = task.abort_handle();
    let mut task = task;
    match tokio::time::timeout(limit, &mut task).await {
        Ok(joined) => joined.context("installing the release")?,
        Err(_) => {
            abort.abort();
            let stage = app_root.join(format!(".stage-{}-{}", manifest.version, std::process::id()));
            tokio::spawn(async move {
                let _ = task.await;
                let _ = std::fs::remove_dir_all(&stage);
            });
            bail!("installing the release took longer than {}s", limit.as_secs())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedUpdate {
    pub version: String,
    pub update_id: Option<String>,
}

pub async fn prepare_install(
    edge_url: &str,
    manifest: &Manifest,
    app_root: &Path,
    data_dir: &Path,
) -> anyhow::Result<()> {
    let download = if app_root.join(&manifest.version).join("zeron").exists() {
        0
    } else {
        artifact_size(edge_url, manifest, &headless_artifact(&manifest.version))
            .await
            .unwrap_or(transaction::UNKNOWN_ARTIFACT_BYTES)
    };
    if let Err(why) = transaction::ensure_room(data_dir, app_root, download) {
        bail!(why);
    }
    stage_headless(edge_url, manifest, app_root).await?;
    Ok(())
}

async fn artifact_size(edge_url: &str, manifest: &Manifest, file: &str) -> Option<u64> {
    let base = manifest.channel.base(&release_base(edge_url).ok()?);
    let url = format!("{base}/{file}");
    let response = http_client().ok()?.head(&url).send().await.ok()?;
    response.status().is_success().then(|| response.content_length())?
}

#[derive(Debug, Default)]
struct Schedule {
    next_due: Option<SystemTime>,
    failures: usize,
}

async fn wait_out_initial_delay(
    wakes: &mut watch::Receiver<u64>,
    forced: &AtomicBool,
    delay: Duration,
) {
    let forced_check = async {
        while !forced.load(Ordering::SeqCst) {
            if wakes.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        _ = tokio::time::sleep(delay) => {}
        _ = forced_check => {}
    }
}

impl Schedule {
    fn due(&self, now: SystemTime) -> bool {
        match self.next_due {
            None => true,
            Some(due) => match due.duration_since(now) {
                Err(_) => true,
                Ok(remaining) => remaining.is_zero() || remaining > CHECK_INTERVAL,
            },
        }
    }

    fn record(&mut self, now: SystemTime, ok: bool) {
        let delay = if ok {
            self.failures = 0;
            CHECK_INTERVAL
        } else {
            let delay = CHECK_RETRY[self.failures.min(CHECK_RETRY.len() - 1)];
            self.failures = self.failures.saturating_add(1);
            delay
        };
        self.next_due = Some(now + delay);
    }

    fn wait(&self, now: SystemTime, most: Duration) -> Duration {
        self.next_due
            .and_then(|due| due.duration_since(now).ok())
            .unwrap_or(Duration::ZERO)
            .clamp(Duration::from_secs(1), most.max(Duration::from_secs(1)))
    }
}

#[derive(Debug, Default)]
struct SupersededRestart {
    attempted: Option<String>,
    deferred_logged: bool,
    waiting: bool,
}

impl SupersededRestart {
    fn poll(&mut self, quiescent: impl Fn() -> bool) {
        let Some(installed) = installed_version(&detect_install()) else {
            return;
        };
        self.poll_installed(
            &installed,
            current_version(),
            || quiescent() && managed_restart_ready(),
            restart_service,
        );
    }

    fn poll_installed(
        &mut self,
        installed: &str,
        running: &str,
        quiescent: impl Fn() -> bool,
        restart: impl FnOnce() -> anyhow::Result<()>,
    ) {
        if !version_newer(installed, running) || self.attempted.as_deref() == Some(installed) {
            self.waiting = false;
            return;
        }
        self.waiting = !quiescent();
        if self.waiting {
            if !self.deferred_logged {
                self.deferred_logged = true;
                tracing::info!(
                    installed,
                    running,
                    "newer version installed; restart deferred: sessions or terminals active, or waiting for the app"
                );
            }
            return;
        }
        self.attempted = Some(installed.to_owned());
        tracing::info!(
            installed,
            running,
            "newer version installed; restarting service"
        );
        if let Err(err) = restart() {
            tracing::warn!(error = %err, "service restart failed — restart the engine to finish the update");
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn managed() -> InstallKind {
        InstallKind::Managed {
            app_root: PathBuf::from("/home/me/.zeron/app"),
        }
    }

    #[test]
    fn the_service_is_recognised_by_its_own_unit_only() {
        let cgroups = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/zeron.service\n";
        assert!(in_service_cgroup(cgroups, "zeron.service"));
        assert!(!in_service_cgroup(cgroups, "zeron-test.service"));
    }

    fn transaction_of(target: &str, phase: &str) -> transaction::Transaction {
        serde_json::from_value(serde_json::json!({
            "id": "abc", "from": "1.0.0", "target": target,
            "layout": {"versioned": {"app_root": "/nowhere"}},
            "phase": phase,
            "restart": "relaunch",
            "requestedAt": 1, "deadlineSecs": 60,
        }))
        .unwrap()
    }

    #[test]
    fn a_boot_tries_a_release_once_and_never_one_it_went_back_from() {
        let verdict = |last: Option<&transaction::Transaction>, skip: Option<&BootSkip>| {
            boot_verdict("2.0.0", "1.0.0", last, skip, 1_000)
        };
        assert_eq!(boot_verdict("1.0.0", "1.0.0", None, None, 0), BootVerdict::Current);
        assert_eq!(boot_verdict("0.9.0", "1.0.0", None, None, 0), BootVerdict::Current);
        assert_eq!(verdict(None, None), BootVerdict::Newer);

        let back = transaction_of("2.0.0", "rolledBack");
        assert_eq!(verdict(Some(&back), None), BootVerdict::Skip(BootSkipReason::WentBack));
        let mut interrupted = transaction_of("2.0.0", "rolledBack");
        interrupted.interrupted = true;
        assert_eq!(verdict(Some(&interrupted), None), BootVerdict::Newer);
        assert_eq!(
            boot_verdict("2.0.1", "1.0.0", Some(&back), None, 0),
            BootVerdict::Newer
        );
        assert_eq!(
            verdict(Some(&transaction_of("2.0.0", "failed")), None),
            BootVerdict::Skip(BootSkipReason::Failed)
        );
        for phase in ["requested", "trial", "restoring"] {
            assert_eq!(
                verdict(Some(&transaction_of("3.0.0", phase)), None),
                BootVerdict::Skip(BootSkipReason::InProgress),
                "{phase}"
            );
        }
        assert_eq!(verdict(Some(&transaction_of("1.0.0", "updated")), None), BootVerdict::Newer);

        let recent = BootSkip { version: "2.0.0".into(), until: 2_000 };
        assert_eq!(verdict(None, Some(&recent)), BootVerdict::Skip(BootSkipReason::TriedRecently));
        let expired = BootSkip { version: "2.0.0".into(), until: 1_000 };
        assert_eq!(verdict(None, Some(&expired)), BootVerdict::Newer);
        let other = BootSkip { version: "1.5.0".into(), until: 2_000 };
        assert_eq!(verdict(None, Some(&other)), BootVerdict::Newer);
    }

    #[test]
    fn a_failed_boot_update_is_left_alone_for_a_while() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_boot_skip(dir.path()), None);
        write_boot_skip(dir.path(), "2.0.0", 5);
        let skip = read_boot_skip(dir.path()).unwrap();
        assert_eq!(skip.version, "2.0.0");
        assert_eq!(skip.until, 5 + BOOT_RETRY_AFTER.as_millis() as i64);
    }

    #[tokio::test]
    #[ignore = "benchmark"]
    async fn bench_boot_check() {
        let (base, server) = serve_forever(br#"{"version":"0.0.1","files":{}}"#.to_vec()).await;
        let mut targets = vec![base];
        if let Ok(edge) = std::env::var("ZERON_BENCH_EDGE") {
            targets.push(edge);
        }
        for target in targets {
            for run in 0..5 {
                let started = std::time::Instant::now();
                let found = fetch_latest(&target).await.map(|manifest| manifest.version);
                println!("{target} run {run}: {:?} {found:?}", started.elapsed());
            }
        }
        server.abort();
    }

    async fn serve_nothing() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });
        (base, server)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_download_that_hangs_is_cut_off_and_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let (app_root, data) = (tmp.path().join("app"), tmp.path().join("data"));
        std::fs::create_dir_all(&app_root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let (base, server) = serve_nothing().await;
        let manifest = Manifest { version: "9.9.9".into(), ..Manifest::default() };
        let started = std::time::Instant::now();
        let error = install_release_within(&base, &manifest, &app_root, &data, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("took longer"), "{error:#}");
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        for _ in 0..200 {
            if std::fs::read_dir(&app_root).unwrap().count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(std::fs::read_dir(&app_root).unwrap().count(), 0);
        server.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_download_comes_back_as_an_error_and_a_good_one_is_staged() {
        let tmp = tempfile::tempdir().unwrap();
        let (app_root, data) = (tmp.path().join("app"), tmp.path().join("data"));
        std::fs::create_dir_all(&app_root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let manifest = |bytes: &[u8]| Manifest {
            version: "9.9.9".into(),
            files: [(
                headless_artifact("9.9.9"),
                FileMeta { sha256: Some(format!("{:x}", Sha256::digest(bytes))) },
            )]
            .into(),
            ..Manifest::default()
        };
        let limit = Duration::from_secs(30);
        let good = fake_headless_tarball(&tmp.path().join("good"), "9.9.9");

        let (base, server) = serve_forever(b"truncated".to_vec()).await;
        assert!(install_release_within(&base, &manifest(&good), &app_root, &data, limit).await.is_err());
        server.abort();
        assert!(!app_root.join("9.9.9").exists());

        assert!(install_release_within("http://127.0.0.1:1", &manifest(&good), &app_root, &data, limit).await.is_err());

        let (base, server) = serve_forever(good.clone()).await;
        install_release_within(&base, &manifest(&good), &app_root, &data, limit).await.unwrap();
        server.abort();
        assert!(app_root.join("9.9.9").join("zeron").is_file());
    }

    #[tokio::test]
    async fn only_a_forced_check_cuts_the_first_checks_delay_short() {
        let (tx, mut rx) = watch::channel(0u64);
        let forced = AtomicBool::new(false);

        tx.send_modify(|epoch| *epoch += 1);
        let delay = Duration::from_millis(150);
        let started = std::time::Instant::now();
        wait_out_initial_delay(&mut rx, &forced, delay).await;
        assert!(started.elapsed() >= delay, "a poke ended it after {:?}", started.elapsed());

        forced.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        wait_out_initial_delay(&mut rx, &forced, Duration::from_secs(30)).await;
        assert!(started.elapsed() < Duration::from_secs(5));

        forced.store(false, Ordering::SeqCst);
        let forcing = std::sync::Arc::new(AtomicBool::new(false));
        let waiter = forcing.clone();
        let task = tokio::spawn(async move {
            let mut rx = rx;
            wait_out_initial_delay(&mut rx, &waiter, Duration::from_secs(30)).await;
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        forcing.store(true, Ordering::SeqCst);
        tx.send_modify(|epoch| *epoch += 1);
        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
    }

    #[test]
    fn a_cloud_machine_restarts_its_own_system_unit() {
        let cloud = resolve_service_unit(None, Some("cloud"));
        assert_eq!(cloud, CLOUD_SERVICE_UNIT);
        assert_eq!(ServiceScope::of(&cloud), ServiceScope::System);
        assert!(in_service_cgroup(
            "0::/system.slice/zeron-cloud.service\n",
            &cloud
        ));

        let action = systemctl_action(&cloud);
        assert_eq!(action.get_program(), "sudo");
        assert_eq!(
            action.get_args().collect::<Vec<_>>(),
            ["-n", "systemctl"],
            "never --user: that's where it logged \"service restart failed\""
        );
        let query = systemctl_query(&cloud);
        assert_eq!(query.get_program(), "systemctl");
        assert_eq!(query.get_args().count(), 0);

        let laptop = resolve_service_unit(None, None);
        assert_eq!(laptop, "zeron.service");
        assert_eq!(ServiceScope::of(&laptop), ServiceScope::User);
        let action = systemctl_action(&laptop);
        assert_eq!(action.get_program(), "systemctl");
        assert_eq!(action.get_args().collect::<Vec<_>>(), ["--user"]);

        assert_eq!(
            resolve_service_unit(Some("zeron-test.service"), Some("cloud")),
            "zeron-test.service"
        );
        assert_eq!(resolve_service_unit(Some("  "), None), "zeron.service");
    }

    #[test]
    fn a_restart_that_kills_its_own_systemctl_still_counts() {
        assert!(restart_outcome(None, b"").is_ok());
        assert!(restart_outcome(Some(0), b"").is_ok());
        let refused = restart_outcome(Some(1), b"Unit not found.").unwrap_err();
        assert!(refused.to_string().contains("Unit not found."), "{refused}");
    }

    #[test]
    fn a_linux_service_can_update_from_afar() {
        let ability = UpdateAbility::decide(&managed(), "linux", true, true, None);
        assert_eq!(ability.install, InstallMethod::LinuxService);
        assert!(ability.can_apply_remotely);
        assert_eq!(ability.cannot_apply_reason, None);
        assert_eq!(ability.manual_command, None);
        let app = UpdateAbility::decide(&managed(), "linux", true, false, None);
        assert_eq!(app.install, InstallMethod::LinuxApp);
        assert!(app.can_apply_remotely);
    }

    #[test]
    fn what_cant_update_from_afar_says_why_and_what_to_run() {
        let by_hand = UpdateAbility::decide(&managed(), "linux", false, false, None);
        assert_eq!(by_hand.install, InstallMethod::StartedByHand);
        assert!(!by_hand.can_apply_remotely);
        assert_eq!(by_hand.manual_command.as_deref(), Some("zeron update"));

        let read_only = UpdateAbility::decide(
            &managed(),
            "linux",
            true,
            true,
            Some(UpdateBlocker::NotWritable(PathBuf::from("/opt/zeron"))),
        );
        assert_eq!(read_only.install, InstallMethod::LinuxService);
        assert!(!read_only.can_apply_remotely);
        assert!(read_only.cannot_apply_reason.unwrap().contains("/opt/zeron"));

        let bundle = InstallKind::MacApp {
            bundle: PathBuf::from("/Applications/Zeron.app"),
        };
        let mac = UpdateAbility::decide(&bundle, "macos", true, false, None);
        assert_eq!(mac.install, InstallMethod::MacApp);
        assert!(mac.can_apply_remotely, "the app's background engine can");
        let mac_by_hand = UpdateAbility::decide(&bundle, "macos", false, false, None);
        assert!(!mac_by_hand.can_apply_remotely);
        assert!(mac_by_hand.cannot_apply_reason.unwrap().contains("Mac"));
        let mac_translocated = UpdateAbility::decide(
            &bundle,
            "macos",
            true,
            false,
            Some(UpdateBlocker::Translocated),
        );
        assert!(!mac_translocated.can_apply_remotely);
        assert!(mac_translocated.cannot_apply_reason.unwrap().contains("Applications"));

        let old_mac_service = UpdateAbility::decide(&managed(), "macos", true, true, None);
        assert_eq!(old_mac_service.install, InstallMethod::Unmanaged);
        assert!(!old_mac_service.can_apply_remotely);

        let source = UpdateAbility::decide(&InstallKind::Unmanaged, "linux", false, false, None);
        assert_eq!(source.install, InstallMethod::Unmanaged);
        assert_eq!(source.manual_command.as_deref(), Some(LINUX_INSTALL_COMMAND));
        let mac_source = UpdateAbility::decide(&InstallKind::Unmanaged, "macos", false, false, None);
        assert_eq!(mac_source.manual_command, None);
    }

    #[test]
    fn older_and_newer_engines_reports_still_read() {
        let older: UpdateStatus = serde_json::from_value(serde_json::json!({
            "currentVersion": "0.2.100",
            "latestVersion": "0.2.136",
            "updateAvailable": true,
        }))
        .unwrap();
        assert_eq!(older.install, None);
        assert_eq!(older.can_apply_remotely, None);
        assert_eq!(older.cannot_apply_reason, None);
        assert_eq!(older.manual_command, None);

        let newer: UpdateStatus = serde_json::from_value(serde_json::json!({
            "currentVersion": "0.2.200",
            "install": "somethingNew",
            "canApplyRemotely": false,
        }))
        .unwrap();
        assert_eq!(newer.install, Some(InstallMethod::Unknown));
        assert_eq!(newer.can_apply_remotely, Some(false));
    }

    #[test]
    fn the_report_names_its_fields_for_clients() {
        let status = UpdateStatus::initial("1.0.0").with_ability(UpdateAbility::decide(
            &managed(),
            "linux",
            false,
            false,
            None,
        ));
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value["install"], "startedByHand");
        assert_eq!(value["canApplyRemotely"], false);
        assert_eq!(value["manualCommand"], "zeron update");
        assert!(value["cannotApplyReason"].is_string());
    }

    #[tokio::test]
    async fn stalled_update_headers_and_body_time_out_but_progressing_body_survives() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for stall_body in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                socket.read(&mut request).await.unwrap();
                if stall_body {
                    socket
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nx")
                        .await
                        .unwrap();
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            });
            let client =
                http_client_with_timeouts(Duration::from_millis(200), Duration::from_millis(100))
                    .unwrap();
            let request = async {
                client
                    .get(format!("http://{address}"))
                    .send()
                    .await?
                    .bytes()
                    .await
            };
            let error = tokio::time::timeout(Duration::from_secs(1), request)
                .await
                .expect("bounded read")
                .unwrap_err();
            assert!(error.is_timeout());
            server.abort();
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n")
                .await
                .unwrap();
            for _ in 0..10 {
                socket.write_all(b"x").await.unwrap();
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        });
        let client =
            http_client_with_timeouts(Duration::from_secs(1), Duration::from_millis(200)).unwrap();
        assert_eq!(
            client
                .get(format!("http://{address}"))
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap()
                .len(),
            10
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn release_metadata_has_size_and_total_time_limits() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n01234567890")
                .await
                .unwrap();
        });
        let client =
            http_client_with_timeouts(Duration::from_secs(1), Duration::from_secs(1)).unwrap();
        let error = fetch_release_metadata_with_limits(
            &client,
            &format!("http://{address}"),
            Duration::from_secs(1),
            10,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("exceeds 10 bytes"));
        server.await.unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n01234567890")
                .await
                .unwrap();
        });
        let error = fetch_release_metadata_with_limits(
            &client,
            &format!("http://{address}"),
            Duration::from_secs(1),
            10,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("exceeds 10 bytes"));
        server.await.unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n")
                .await
                .unwrap();
            for _ in 0..10 {
                if socket.write_all(b"x").await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        });
        let error = fetch_release_metadata_with_limits(
            &client,
            &format!("http://{address}"),
            Duration::from_millis(80),
            100,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("metadata deadline"));
        server.abort();
    }

    #[tokio::test]
    async fn stalled_update_tls_handshake_has_a_connect_deadline() {
        use std::time::Duration;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(2)).await;
        });
        let client =
            http_client_with_timeouts(Duration::from_millis(100), Duration::from_secs(30)).unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            client.get(format!("https://{address}")).send(),
        )
        .await
        .expect("bounded TLS handshake")
        .unwrap_err();
        assert!(error.is_timeout());
        server.abort();
    }

    #[test]
    fn update_feed_override_requires_an_https_base_url() {
        assert_eq!(
            validate_release_override(" https://example.com/releases/ ").unwrap(),
            "https://example.com/releases"
        );
        for url in [
            "http://example.com/releases",
            "file:///tmp/update",
            "https://user:password@example.com",
            "https://example.com?feed=x",
            "https://example.com/#fragment",
        ] {
            assert!(validate_release_override(url).is_err(), "accepted {url}");
        }
    }

    #[test]
    fn version_compare() {
        assert!(version_newer("0.1.1", "0.1.0"));
        assert!(version_newer("0.2.0", "0.1.9"));
        assert!(version_newer("0.1.10", "0.1.9"));
        assert!(version_newer("v0.1.1", "0.1.0"));
        assert!(version_newer("0.1.0.1", "0.1.0"));
        assert!(!version_newer("0.1.0", "0.1.0"));
        assert!(!version_newer("0.1.0", "0.1.1"));
        assert!(!version_newer("", "0.1.0"));
        assert!(!version_newer("nightly", "0.1.0"));
    }

    #[test]
    fn install_kind_detection() {
        assert_eq!(
            detect_install_from_for_os(
                Path::new("/home/u/.zeron/app/0.1.1/zeron"),
                Some(Path::new("/home/u")),
                "linux",
            ),
            InstallKind::Managed {
                app_root: PathBuf::from("/home/u/.zeron/app")
            }
        );
        assert_eq!(
            detect_install_from_for_os(
                Path::new("/Applications/Zeron.app/Contents/MacOS/zeron"),
                Some(Path::new("/Users/u")),
                "macos",
            ),
            InstallKind::MacApp {
                bundle: PathBuf::from("/Applications/Zeron.app")
            }
        );
        assert_eq!(
            detect_install_from_for_os(Path::new("/tmp/foo.app/zeron"), None, "macos"),
            InstallKind::Unmanaged
        );
        assert_eq!(
            detect_install_from_for_os(
                Path::new("/src/target/release/zeron"),
                Some(Path::new("/home/u")),
                "linux",
            ),
            InstallKind::Unmanaged
        );
    }

    #[test]
    fn artifact_names_match_packaging() {
        let (os, arch) = platform_key();
        assert!(headless_artifact("0.2.0").starts_with("zeron-0.2.0-"));
        assert_eq!(
            headless_artifact("0.2.0"),
            format!("zeron-0.2.0-{os}-{arch}.tar.gz")
        );
        assert!(mac_app_artifact("0.2.0").ends_with("-app.tar.gz"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_is_not_misclassified_as_linux() {
        assert_eq!(platform_key().0, "windows");
    }

    #[cfg(windows)]
    #[test]
    fn windows_install_is_always_unmanaged() {
        assert_eq!(
            detect_install_from(
                Path::new(r"C:\Users\u\.zeron\app\0.2.0\zeron.exe"),
                Some(Path::new(r"C:\Users\u")),
            ),
            InstallKind::Unmanaged
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_rejects_platform_specific_updates_before_side_effects() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = Manifest {
            version: "9.9.9".into(),
            ..Manifest::default()
        };
        let app_root = tmp.path().join("app");
        let data_dir = tmp.path().join("data");

        let managed_err = stage_headless("http://127.0.0.1:1", &manifest, &app_root)
            .await
            .unwrap_err();
        assert!(managed_err.to_string().contains("not supported on windows"));
        assert!(!app_root.exists(), "managed staging must not touch disk");

        let mac_err = stage_mac_app("http://127.0.0.1:1", &manifest, &data_dir)
            .await
            .unwrap_err();
        assert!(mac_err.to_string().contains("not supported on windows"));
        assert!(!data_dir.exists(), "macOS staging must not touch disk");

        assert!(
            apply_headless(&app_root, &manifest.version)
                .unwrap_err()
                .to_string()
                .contains("not supported on windows")
        );
        assert!(
            apply_mac_app(&data_dir.join("Zeron.app"), &data_dir.join("Installed.app"))
                .unwrap_err()
                .to_string()
                .contains("not supported on windows")
        );
        assert!(
            restart_service()
                .unwrap_err()
                .to_string()
                .contains("not supported on windows")
        );
    }

    #[test]
    fn manifest_parses_with_and_without_files() {
        let full: Manifest = serde_json::from_str(
            r#"{"version":"0.1.1","files":{"zeron-0.1.1-linux-x86_64.tar.gz":{"sha256":"abc"}}}"#,
        )
        .unwrap();
        assert_eq!(full.version, "0.1.1");
        assert_eq!(
            full.files["zeron-0.1.1-linux-x86_64.tar.gz"]
                .sha256
                .as_deref(),
            Some("abc")
        );
        let bare: Manifest = serde_json::from_str(r#"{"version":"0.1.1"}"#).unwrap();
        assert!(bare.files.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn headless_symlink_swap() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        for ver in ["0.1.0", "0.1.1"] {
            std::fs::create_dir_all(app_root.join(ver)).unwrap();
            std::fs::write(app_root.join(ver).join("zeron"), ver).unwrap();
        }
        apply_headless(&app_root, "0.1.0").unwrap();
        assert_eq!(
            std::fs::read_link(app_root.join("current")).unwrap(),
            app_root.join("0.1.0")
        );
        apply_headless(&app_root, "0.1.1").unwrap();
        assert_eq!(
            std::fs::read_link(app_root.join("current")).unwrap(),
            app_root.join("0.1.1")
        );
        assert!(apply_headless(&app_root, "0.2.0").is_err());
    }

    #[cfg(unix)]
    fn versions_installed(app_root: &Path, versions: &[&str]) {
        for ver in versions {
            std::fs::create_dir_all(app_root.join(ver)).unwrap();
            std::fs::write(app_root.join(ver).join("zeron"), ver).unwrap();
        }
    }

    #[cfg(unix)]
    fn folders(app_root: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(app_root)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_version_an_app_still_runs_from_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        versions_installed(&app_root, &["0.2.9", "0.2.10", "0.2.11"]);
        apply_headless(&app_root, "0.2.11").unwrap();
        let running = app_root.join("0.2.9").join("zeron");
        std::fs::copy("/bin/sleep", &running).unwrap();
        let mut app = std::process::Command::new(&running).arg("30").spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !process_runs_from(&app_root.join("0.2.9")) {
            assert!(std::time::Instant::now() < deadline, "the running app wasn't found");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!process_runs_from(&app_root.join("0.2.10")));

        let removed = prune_installed_versions(&app_root, 0, None);

        let _ = app.kill();
        let _ = app.wait();
        assert_eq!(removed, ["0.2.10"]);
        assert!(running.is_file(), "the bundle of a running app was removed");
    }

    #[cfg(unix)]
    #[test]
    fn a_settled_install_keeps_current_and_the_one_before() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        versions_installed(&app_root, &["0.2.9", "0.2.10", "0.2.11", "0.2.12", "0.2.13"]);
        std::fs::create_dir_all(app_root.join("notes")).unwrap();
        std::fs::write(app_root.join("README"), "hi").unwrap();
        apply_headless(&app_root, "0.2.12").unwrap();

        let removed = prune_installed_versions(&app_root, 1, None);

        assert_eq!(removed.len(), 2, "{removed:?}");
        assert_eq!(folders(&app_root), ["0.2.11", "0.2.12", "0.2.13", "README", "current", "notes"]);
        assert_eq!(std::fs::read_link(app_root.join("current")).unwrap(), app_root.join("0.2.12"));
    }

    #[cfg(unix)]
    #[test]
    fn a_cloud_machine_keeps_only_the_version_it_runs() {
        assert_eq!(older_versions_kept_on(Some("cloud")), 0);
        assert_eq!(older_versions_kept_on(Some("linux")), 1);
        assert_eq!(older_versions_kept_on(None), 1);

        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        versions_installed(&app_root, &["0.2.155", "0.2.156", "0.2.157", "0.2.158"]);
        apply_headless(&app_root, "0.2.158").unwrap();

        prune_installed_versions(&app_root, older_versions_kept_on(Some("cloud")), None);

        assert_eq!(folders(&app_root), ["0.2.158", "current"]);
        assert!(prune_installed_versions(&app_root, 0, None).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_version_an_update_gave_up_on_goes_but_current_never_does() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        versions_installed(&app_root, &["0.2.10", "0.2.11"]);
        apply_headless(&app_root, "0.2.10").unwrap();

        assert_eq!(prune_installed_versions(&app_root, 1, Some("0.2.11")), ["0.2.11"]);
        assert_eq!(folders(&app_root), ["0.2.10", "current"]);
        assert!(prune_installed_versions(&app_root, 0, Some("0.2.10")).is_empty());
        assert_eq!(folders(&app_root), ["0.2.10", "current"]);
    }

    #[cfg(unix)]
    #[test]
    fn without_a_working_current_nothing_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        versions_installed(&app_root, &["0.2.10", "0.2.11"]);
        assert!(prune_installed_versions(&app_root, 0, None).is_empty());
        std::fs::create_dir_all(app_root.join("0.2.12")).unwrap();
        std::os::unix::fs::symlink(app_root.join("0.2.12"), app_root.join("current")).unwrap();
        assert!(prune_installed_versions(&app_root, 0, None).is_empty());
        assert_eq!(folders(&app_root), ["0.2.10", "0.2.11", "0.2.12", "current"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_cloud_machine_keeps_the_engine_its_headless_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        versions_installed(&app_root, &["0.2.10", "0.2.11"]);
        for ver in ["0.2.10", "0.2.11"] {
            std::fs::write(app_root.join(ver).join("zeron-engine"), "desktop").unwrap();
        }
        std::fs::create_dir_all(app_root.join("notes")).unwrap();
        std::fs::write(app_root.join("notes").join("zeron-engine"), "not a version").unwrap();
        apply_headless(&app_root, "0.2.11").unwrap();

        strip_unused_from_versions(&app_root);

        for ver in ["0.2.10", "0.2.11"] {
            assert!(app_root.join(ver).join("zeron-engine").exists(), "{ver}");
            assert!(app_root.join(ver).join("zeron").exists(), "{ver}");
        }
        assert!(app_root.join("notes").join("zeron-engine").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_download_whose_process_is_gone_is_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        versions_installed(&app_root, &["0.2.10"]);
        apply_headless(&app_root, "0.2.10").unwrap();
        let gone = app_root.join(".stage-0.2.11-4194305");
        let live = app_root.join(format!(".stage-0.2.11-{}", std::process::id()));
        for stage in [&gone, &live] {
            std::fs::create_dir_all(stage.join("unpacked")).unwrap();
        }
        prune_installed_versions(&app_root, 0, None);
        assert!(!gone.exists());
        assert!(live.exists());
    }
    #[test]
    fn schedule_is_wall_clock_with_failure_backoff() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut schedule = Schedule::default();
        assert!(schedule.due(start), "the first check is due immediately");

        schedule.record(start, true);
        assert!(!schedule.due(start + Duration::from_secs(59 * 60)));
        assert!(schedule.due(start + Duration::from_secs(9 * 60 * 60)));
        assert_eq!(schedule.wait(start, SCHEDULE_TICK), SCHEDULE_TICK);
        assert_eq!(schedule.wait(start, CHECK_INTERVAL), CHECK_INTERVAL);
        assert!(schedule.due(start - Duration::from_secs(24 * 60 * 60)));

        let mut backoff = Vec::new();
        for _ in 0..6 {
            schedule.record(start, false);
            backoff.push(schedule.next_due.unwrap().duration_since(start).unwrap());
        }
        assert_eq!(
            backoff,
            [
                CHECK_RETRY[0],
                CHECK_RETRY[1],
                CHECK_RETRY[2],
                CHECK_RETRY[3],
                CHECK_RETRY[3],
                CHECK_RETRY[3]
            ]
        );
        schedule.record(start, true);
        assert_eq!(schedule.failures, 0);
    }

    #[test]
    fn superseded_service_restarts_once_when_quiet() {
        let restarts = std::cell::Cell::new(0);
        let restart = || {
            restarts.set(restarts.get() + 1);
            Ok(())
        };
        let mut superseded = SupersededRestart::default();
        superseded.poll_installed("0.2.0", "0.2.0", || true, restart);
        superseded.poll_installed("0.1.9", "0.2.0", || true, restart);
        assert_eq!(restarts.get(), 0);
        superseded.poll_installed("0.2.1", "0.2.0", || false, restart);
        assert_eq!(restarts.get(), 0);
        superseded.poll_installed("0.2.1", "0.2.0", || true, restart);
        superseded.poll_installed("0.2.1", "0.2.0", || true, restart);
        assert_eq!(restarts.get(), 1);
        superseded.poll_installed("0.2.2", "0.2.0", || true, restart);
        assert_eq!(restarts.get(), 2);
    }

    #[test]
    fn an_engine_restarts_into_the_next_beta_and_the_stable_it_becomes() {
        let attempts = |installed: &str, running: &str| {
            let restarts = std::cell::Cell::new(0);
            SupersededRestart::default().poll_installed(installed, running, || true, || {
                restarts.set(restarts.get() + 1);
                Ok(())
            });
            restarts.get()
        };
        assert_eq!(attempts("0.2.137-beta.19", "0.2.137-beta.18"), 1);
        assert_eq!(attempts("0.2.137", "0.2.137-beta.19"), 1);
        assert_eq!(attempts("0.2.137-beta.18", "0.2.137-beta.18"), 0);
        assert_eq!(attempts("0.2.137", "0.2.137"), 0);
    }

    #[test]
    fn systemd_service_cgroup_is_recognized() {
        assert!(in_zeron_service_cgroup(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/zeron.service\n"
        ));
        assert!(in_zeron_service_cgroup(
            "12:pids:/user.slice/user@1000.service/zeron.service\n1:name=systemd:/x\n"
        ));
        assert!(!in_zeron_service_cgroup(
            "0::/user.slice/user-1000.slice/session-3.scope\n"
        ));
        assert!(!in_zeron_service_cgroup(
            "0::/user.slice/user@1000.service/app.slice/zeron.service.d\n"
        ));
    }

    #[test]
    fn bundle_version_reads_the_packaged_plist() {
        let template = include_str!("../../../dist/macos/Info.plist");
        let plist = template.replace("__VERSION__", "0.3.1");
        assert_eq!(plist_string(&plist, "CFBundleShortVersionString").as_deref(), Some("0.3.1"));
        assert_eq!(plist_string(&plist, "ZeronEngineVersion").as_deref(), Some("0.3.1"));
        assert_eq!(plist_string("<plist></plist>", "CFBundleShortVersionString"), None);
    }

    #[test]
    fn a_bundle_s_engine_version_is_its_key_else_the_app_s() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("Zeron.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        let write = |body: &str| std::fs::write(bundle.join("Contents/Info.plist"), body).unwrap();
        write(
            "<plist><dict><key>CFBundleShortVersionString</key><string>0.2.136</string>\
             <key>ZeronEngineVersion</key><string>0.2.135</string></dict></plist>",
        );
        assert_eq!(bundle_engine_version(&bundle).as_deref(), Some("0.2.135"));
        let mac = InstallKind::MacApp { bundle: bundle.clone() };
        assert_eq!(installed_version(&mac).as_deref(), Some("0.2.135"));
        write("<plist><dict><key>CFBundleShortVersionString</key><string>0.2.134</string></dict></plist>");
        assert_eq!(bundle_engine_version(&bundle).as_deref(), Some("0.2.134"));
    }

    #[cfg(unix)]
    #[test]
    fn a_beta_s_directory_tells_an_engine_nothing_was_installed() {
        assert_eq!(managed_dir("0.2.137"), "0.2.137");
        assert_eq!(managed_dir("0.2.137-beta.1"), "beta-0.2.137-beta.1");
        assert!(parse_version(&managed_dir("0.2.137-beta.1")).is_none());
        let root = tempfile::tempdir().unwrap();
        for dir in ["beta-0.2.137-beta.1", "0.2.136"] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
            std::fs::write(root.path().join(dir).join("zeron"), "").unwrap();
        }
        let managed = InstallKind::Managed { app_root: root.path().to_path_buf() };
        apply_headless(root.path(), "0.2.137-beta.1").unwrap();
        assert_eq!(installed_version(&managed), None);
        apply_headless(root.path(), "0.2.136").unwrap();
        assert_eq!(installed_version(&managed).as_deref(), Some("0.2.136"));
    }

    #[test]
    fn prereleases_sort_as_semver_says() {
        let ordered = ["0.2.134", "0.2.135", "0.2.136-beta.1", "0.2.136-beta.2", "0.2.136-beta.10", "0.2.136", "0.2.137-beta.1"];
        for pair in ordered.windows(2) {
            assert!(version_newer(pair[1], pair[0]), "{} > {}", pair[1], pair[0]);
            assert!(!version_newer(pair[0], pair[1]), "{} < {}", pair[0], pair[1]);
        }
        assert!(!version_newer("0.2.136-beta.1", "0.2.136-beta.1"));
        assert!(version_newer("v0.2.136-beta.1", "0.2.135"));
        for bad in ["0.2.136-", "0.2.136-beta..1", "0.2.136+build", "beta", ""] {
            assert!(!version_newer(bad, "0.0.1"), "{bad}");
            assert!(parse_version(bad).is_none(), "{bad}");
        }
        assert!(version_newer("0.1.10", "0.1.9") && version_newer("0.1.0", "0.1"));
    }

    fn manifest_of(version: &str, channel: Channel) -> Manifest {
        Manifest {
            version: version.into(),
            channel,
            ..Manifest::default()
        }
    }

    #[test]
    fn a_build_takes_newer_releases_of_its_channel() {
        let stable = manifest_of("0.2.136", Channel::Stable);
        assert_eq!(offer(&stable, "0.2.135", Channel::Stable, None, None), Offer::Newer);
        assert_eq!(offer(&stable, "0.2.136", Channel::Stable, None, None), Offer::Current);
        assert_eq!(offer(&stable, "0.2.137", Channel::Stable, None, None), Offer::Current);
        let beta = manifest_of("0.2.136-beta.2", Channel::Beta);
        assert_eq!(offer(&beta, "0.2.136-beta.1", Channel::Beta, Some("0.2.135"), None), Offer::Newer);
        assert_eq!(offer(&beta, "0.2.136-beta.2", Channel::Beta, Some("0.2.135"), None), Offer::Current);
    }

    #[test]
    fn choosing_beta_on_stable_takes_only_a_newer_beta() {
        let beta = manifest_of("0.2.136-beta.1", Channel::Beta);
        assert_eq!(offer(&beta, "0.2.135", Channel::Beta, None, None), Offer::Newer);
        assert_eq!(offer(&beta, "0.2.136", Channel::Beta, None, None), Offer::Current);
    }

    #[test]
    fn leaving_beta_installs_stable_even_when_older() {
        let stable = manifest_of("0.2.135", Channel::Stable);
        assert_eq!(offer_given(&stable, "0.2.136-beta.2", Channel::Stable, Some("0.2.135"), None, true), Offer::Switch);
        let caught_up = manifest_of("0.2.136", Channel::Stable);
        assert_eq!(offer_given(&caught_up, "0.2.136-beta.2", Channel::Stable, Some("0.2.135"), None, true), Offer::Newer);
    }

    #[test]
    fn a_minor_version_is_newer_than_the_last_and_its_betas() {
        for older in ["0.2.138", "0.2.139-beta.6", "0.2.139-beta.7", "0.2.999"] {
            assert!(version_newer("0.3.0", older), "{older}");
            assert!(!version_newer(older, "0.3.0"), "{older}");
        }
        assert!(version_newer("0.3.1", "0.3.0") && version_newer("0.3.1-beta.1", "0.3.0"));
        let stable = manifest_of("0.3.0", Channel::Stable);
        assert_eq!(offer_given(&stable, "0.2.138", Channel::Stable, Some("0.2.138"), None, false), Offer::Newer);
        let beta_feed = manifest_of("0.3.0", Channel::Beta);
        assert_eq!(offer_given(&beta_feed, "0.2.139-beta.6", Channel::Beta, Some("0.2.139-beta.6"), None, false), Offer::Newer);
        assert_eq!(managed_dir("0.3.0"), "0.3.0");
    }

    #[test]
    fn a_beta_never_goes_back_to_an_older_stable_unless_stable_was_chosen() {
        let older = manifest_of("0.2.138", Channel::Stable);
        assert_eq!(offer_given(&older, "0.2.139-beta.6", Channel::Stable, None, None, false), Offer::Current);
        assert_eq!(offer_given(&older, "0.2.139-beta.6", Channel::Stable, None, None, true), Offer::Switch);
        let caught_up = manifest_of("0.2.139", Channel::Stable);
        assert_eq!(offer_given(&caught_up, "0.2.139-beta.6", Channel::Stable, None, None, false), Offer::Newer);
        #[cfg(target_os = "linux")]
        {
            let unpacked = std::path::Path::new("/home/someone/Downloads/zeron-0.2.139-beta.6-linux-x86_64/zeron");
            let home = std::path::Path::new("/home/someone");
            assert_eq!(detect_install_from(unpacked, Some(home)), InstallKind::Unmanaged);
            assert!(!InstallKind::Unmanaged.follows_channels());
        }
    }

    #[test]
    fn leaving_beta_waits_when_stable_s_engine_is_older_than_the_beta_s() {
        let stable = manifest_of("0.2.135", Channel::Stable);
        let held = offer_given(&stable, "0.2.136-beta.3", Channel::Stable, Some("0.2.136"), None, true);
        assert!(matches!(&held, Offer::Held(why) if why.contains("catches up")), "{held:?}");
        let named = Manifest { engine_version: Some("0.2.136".into()), ..stable };
        assert_eq!(offer_given(&named, "0.2.136-beta.3", Channel::Stable, Some("0.2.136"), None, true), Offer::Switch);
    }

    #[test]
    fn a_release_for_a_newer_macos_is_held() {
        let beta = Manifest {
            minimum_macos: Some("14.0".into()),
            ..manifest_of("0.2.136-beta.1", Channel::Beta)
        };
        let held = offer(&beta, "0.2.135", Channel::Beta, None, Some("13.6"));
        assert!(matches!(&held, Offer::Held(why) if why.contains("macOS 14.0")), "{held:?}");
        assert_eq!(offer(&beta, "0.2.135", Channel::Beta, None, Some("14.1")), Offer::Newer);
        assert!(!held.installs());
    }

    #[test]
    fn a_beta_manifest_reads_its_extra_fields() {
        let manifest: Manifest = serde_json::from_str(
            r#"{"version":"0.2.136-beta.1","engineVersion":"0.2.135","minimumMacOS":"14.0","files":{}}"#,
        )
        .unwrap();
        assert_eq!(manifest.engine_version.as_deref(), Some("0.2.135"));
        assert_eq!(manifest.minimum_macos.as_deref(), Some("14.0"));
        let stable: Manifest = serde_json::from_str(r#"{"version":"0.2.135","files":{}}"#).unwrap();
        assert_eq!((stable.engine_version, stable.minimum_macos), (None, None));
    }

    #[cfg(unix)]
    #[test]
    fn installed_version_follows_the_current_symlink_and_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        std::fs::create_dir_all(app_root.join("0.4.0")).unwrap();
        std::fs::write(app_root.join("0.4.0").join("zeron"), "").unwrap();
        let managed = InstallKind::Managed {
            app_root: app_root.clone(),
        };
        assert_eq!(installed_version(&managed), None, "no current link yet");
        apply_headless(&app_root, "0.4.0").unwrap();
        assert_eq!(installed_version(&managed).as_deref(), Some("0.4.0"));

        let bundle = tmp.path().join("Zeron.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        std::fs::write(
            bundle.join("Contents/Info.plist"),
            include_str!("../../../dist/macos/Info.plist").replace("__VERSION__", "0.4.1"),
        )
        .unwrap();
        assert_eq!(
            installed_version(&InstallKind::MacApp { bundle }).as_deref(),
            Some("0.4.1")
        );
        assert_eq!(installed_version(&InstallKind::Unmanaged), None);
    }

    #[test]
    fn mac_bundles_that_cannot_replace_themselves_are_explained() {
        let writable = |_: &Path| true;
        let read_only = |_: &Path| false;
        assert_eq!(
            mac_bundle_blocker(Path::new("/Applications/Zeron.app"), writable),
            None
        );
        assert_eq!(
            mac_bundle_blocker(
                Path::new("/private/var/folders/x/T/AppTranslocation/ABC/d/Zeron.app"),
                writable
            ),
            Some(UpdateBlocker::Translocated)
        );
        assert_eq!(
            mac_bundle_blocker(Path::new("/Volumes/Zeron/Zeron.app"), read_only),
            Some(UpdateBlocker::DiskImage)
        );
        assert_eq!(
            mac_bundle_blocker(Path::new("/Volumes/Work/Zeron.app"), writable),
            None
        );
        assert_eq!(
            mac_bundle_blocker(Path::new("/Applications/Zeron.app"), read_only),
            Some(UpdateBlocker::NotWritable(PathBuf::from("/Applications")))
        );
    }

    #[test]
    fn writability_probe_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(dir_writable(tmp.path()));
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
        assert!(!dir_writable(&tmp.path().join("missing")));
    }

    async fn serve_forever(body: Vec<u8>) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let body = body.clone();
                tokio::spawn(async move {
                    let mut request = [0; 4096];
                    let _ = socket.read(&mut request).await;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        (base, server)
    }

    #[tokio::test]
    async fn desktop_checker_reports_a_newer_release_on_demand() {
        let (base, server) = serve_forever(br#"{"version":"999.0.0","files":{}}"#.to_vec()).await;
        let updater = Updater::spawn_desktop(base);
        let status = updater.check().await.unwrap();
        assert!(status.update_available);
        assert_eq!(status.latest_version.as_deref(), Some("999.0.0"));
        assert_eq!(status.current_version, current_version());
        assert!(status.checked_at.is_some());
        assert_eq!(*updater.watch().borrow(), status);
        updater.shutdown().await;
        server.abort();
    }

    #[cfg(unix)]
    fn fake_headless_tarball(dir: &Path, reported: &str) -> Vec<u8> {
        use std::os::unix::fs::PermissionsExt as _;
        let root = dir.join("zeron-pkg");
        std::fs::create_dir_all(&root).unwrap();
        let binary = root.join("zeron");
        std::fs::write(&binary, format!("#!/bin/sh\necho \"zeron {reported}\"\n")).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let tarball = dir.join("pkg.tar.gz");
        run(
            "tar",
            &[
                "-czf",
                &tarball.to_string_lossy(),
                "-C",
                &dir.to_string_lossy(),
                "zeron-pkg",
            ],
        )
        .unwrap();
        std::fs::read(tarball).unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn headless_staging_rejects_a_binary_that_is_not_the_promised_release() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        std::fs::create_dir_all(&app_root).unwrap();
        let manifest = |bytes: &[u8]| Manifest {
            version: "9.9.9".into(),
            files: [(
                headless_artifact("9.9.9"),
                FileMeta {
                    sha256: Some(format!("{:x}", Sha256::digest(bytes))),
                },
            )]
            .into(),
            ..Manifest::default()
        };

        let wrong = fake_headless_tarball(&tmp.path().join("wrong"), "1.0.0");
        let (base, server) = serve_forever(wrong.clone()).await;
        let error = stage_headless(&base, &manifest(&wrong), &app_root)
            .await
            .unwrap_err();
        server.abort();
        assert!(
            format!("{error:#}").contains("expected \"zeron 9.9.9\""),
            "unexpected error: {error:#}"
        );
        assert!(!app_root.join("9.9.9").exists());
        assert_eq!(std::fs::read_dir(&app_root).unwrap().count(), 0);

        let right = fake_headless_tarball(&tmp.path().join("right"), "9.9.9");
        let (base, server) = serve_forever(right.clone()).await;
        let staged = stage_headless(&base, &manifest(&right), &app_root)
            .await
            .unwrap();
        server.abort();
        assert_eq!(staged, app_root.join("9.9.9"));
        assert!(staged.join("zeron").is_file());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cloud_machine_stages_a_release_with_its_engine() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        std::fs::create_dir_all(pkg.join("zeron-pkg")).unwrap();
        std::fs::write(pkg.join("zeron-pkg").join("zeron-engine"), "desktop").unwrap();
        let bytes = fake_headless_tarball(&pkg, "9.9.9");
        let manifest = Manifest {
            version: "9.9.9".into(),
            files: [(
                headless_artifact("9.9.9"),
                FileMeta {
                    sha256: Some(format!("{:x}", Sha256::digest(&bytes))),
                },
            )]
            .into(),
            ..Manifest::default()
        };
        for (cloud, kept) in [(true, true), (false, true)] {
            let app_root = tmp.path().join(format!("app-{cloud}"));
            std::fs::create_dir_all(&app_root).unwrap();
            let (base, server) = serve_forever(bytes.clone()).await;
            let staged = stage_headless_on(&base, &manifest, &app_root, cloud).await.unwrap();
            server.abort();
            assert!(staged.join("zeron").is_file(), "cloud {cloud}");
            assert_eq!(staged.join("zeron-engine").exists(), kept, "cloud {cloud}");
        }
    }

    #[test]
    fn a_beta_bundle_says_its_beta_version_not_its_numeric_short_one() {
        let dir = tempfile::tempdir().unwrap();
        let contents = dir.path().join("Contents");
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            "<plist><dict><key>CFBundleShortVersionString</key><string>0.2.137</string>\
             <key>ZeronEngineVersion</key><string>0.2.136</string>\
             <key>ZeronVersion</key><string>0.2.137-beta.16</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(bundle_app_version(dir.path()).as_deref(), Some("0.2.137-beta.16"));
        std::fs::write(
            contents.join("Info.plist"),
            "<plist><dict><key>CFBundleShortVersionString</key><string>0.2.136</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(bundle_app_version(dir.path()).as_deref(), Some("0.2.136"));
    }
}
