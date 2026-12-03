//! zeron-update — release checking and self-update, shared by the engine (the
//! background checker + `ApplyUpdate`), the CLI (`zeron update`), and the UI
//! (its own report-only checker, the "Check for Updates…" menu item, the
//! sidebar update strip, and the desktop install paths).
//!
//! Release layout (see `.github/workflows/release.yml` and `edge/src/install.sh`):
//! artifacts live in the `comet-native-releases` R2 bucket, served pre-auth at
//! `{edge}/releases/*`. `manifest.json` carries the latest version plus a
//! sha256 per artifact; `latest.txt` (version only) remains as the fallback for
//! releases published before the manifest existed.
//!
//! Install kinds and their update paths:
//! - **Managed** (`~/.zeron/app/<ver>` + `current` symlink — the curl|sh
//!   installer and the Linux tarball's `install.sh`): download the headless
//!   tarball into a new versioned dir, then restart into a trial of it that
//!   moves the symlink only once it has proved it's ready ([`transaction`]).
//! - **MacApp** (running out of an app bundle): download the app tarball, swap the
//!   bundle directory, relaunch, driven by the UI; or, asked from another device,
//!   the engine's own trial of it ([`transaction`]).
//! - **WindowsPortable** (the Windows installer or portable zip — both carry
//!   `zeron-update.json`): swap the executable in place, the same two ways.
//! - **Unmanaged** (source builds, hand-copied binaries): report only — the
//!   UI's advisory strip links to [`RELEASES_PAGE`].
//!
//! Desktop installs download as soon as a release is seen and install either
//! on "Restart to update" or when the app next quits, so an app nobody
//! restarts deliberately still lands on the new version at its next launch.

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

/// The version compiled into this binary: the workspace's, or a beta's
/// (`ZERON_ENGINE_VERSION=0.2.137-beta.3` at build time). Betas of one release
/// share a workspace version, and a running engine only knows a bundle replaced
/// it by this being older than the bundle's.
pub const fn current_version() -> &'static str {
    match option_env!("ZERON_ENGINE_VERSION") {
        Some(version) => version,
        None => env!("CARGO_PKG_VERSION"),
    }
}

static APP_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Set by the zgx app, the Zeron app on every platform: its updater follows
/// the channel on record ([`InstallKind::follows_channels`]). Not by an
/// engine, whose process runs this crate too.
static APP_FOLLOWS_CHANNELS: AtomicBool = AtomicBool::new(false);

/// This process is the zgx app (see [`APP_FOLLOWS_CHANNELS`]). Called first
/// thing in its `main`.
pub fn set_app_follows_channels() {
    APP_FOLLOWS_CHANNELS.store(true, Ordering::SeqCst);
}

/// The app's own version when it isn't this crate's: a beta interface built
/// apart from the workspace (`0.2.136-beta.1`). Set once, before the desktop
/// checker starts.
pub fn set_app_version(version: &str) {
    let _ = APP_VERSION.set(version.trim().to_owned());
}

/// The version the desktop app compares releases with: [`set_app_version`]'s,
/// or [`current_version`].
pub fn app_version() -> &'static str {
    APP_VERSION.get().map(String::as_str).unwrap_or(current_version())
}

/// Successful checks repeat this often. The feed is a sub-kilobyte,
/// edge-cached document, so hourly polling is free and bounds how long a
/// long-running app can sit on a stale release.
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Failed checks (offline boot, captive portal, transient edge error) back off
/// through these delays, then stay at the last one.
const CHECK_RETRY: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
];
/// Check deadlines are wall-clock times: a monotonic sleep stops counting
/// while the machine sleeps, so a laptop closed overnight used to push its
/// next check out by the whole night. The loop re-reads the clock this often.
const SCHEDULE_TICK: Duration = Duration::from_secs(60);
/// The engine's first check waits out engine boot (room joins, doc re-sync).
const ENGINE_INITIAL_DELAY: Duration = Duration::from_secs(20);
/// The desktop checker only needs the window on screen first.
const DESKTOP_INITIAL_DELAY: Duration = Duration::from_secs(2);
/// While an auto-apply is deferred behind active sessions, re-probe idleness
/// this often.
const IDLE_RECHECK: Duration = Duration::from_secs(5 * 60);
/// A staged binary must answer `--version` within this window.
const STAGED_VERSION_TIMEOUT: Duration = Duration::from_secs(30);
/// Release metadata is tiny. Bound both its buffered size and total transfer
/// time so a compromised or misconfigured public feed cannot hold a checker
/// forever or make every local install buffer an unbounded response.
const RELEASE_METADATA_MAX_BYTES: usize = 1024 * 1024;
const RELEASE_METADATA_TIMEOUT: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------
// Release metadata
// ---------------------------------------------------------------------------

/// `{edge}/releases/manifest.json` — written by the release workflow.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    /// Artifact file name → metadata. Empty for pre-manifest releases resolved
    /// via `latest.txt` — downloads then skip checksum verification (with a log).
    #[serde(default)]
    pub files: BTreeMap<String, FileMeta>,
    /// The engine inside the release's app, when it isn't `version`'s own (a
    /// beta app carries the stable engine).
    #[serde(default, rename = "engineVersion", skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    /// The oldest macOS the release's app runs on, when it's newer than the
    /// stable app's (beta: [`channel::BETA_MINIMUM_MACOS`]).
    #[serde(default, rename = "minimumMacOS", skip_serializing_if = "Option::is_none")]
    pub minimum_macos: Option<String>,
    /// The channel this manifest was fetched from: where its files are.
    #[serde(skip)]
    pub channel: Channel,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileMeta {
    #[serde(default)]
    pub sha256: Option<String>,
}

/// Artifact-name platform pair matching the packaging scripts. Unsupported
/// updater targets retain their real OS name rather than impersonating Linux.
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

/// `zeron-<ver>-<os>-<arch>.tar.gz` — the headless/CLI tarball (Linux CI builds).
pub fn headless_artifact(version: &str) -> String {
    let (os, arch) = platform_key();
    format!("zeron-{version}-{os}-{arch}.tar.gz")
}

/// The directory under a managed install's root that holds `version`.
///
/// A beta's isn't named as a version: its engine is a shipped stable one, which
/// reads `current`'s directory name, would take a beta's version for a newer
/// engine and restart into itself each time it's idle. A name that doesn't
/// parse tells it nothing was installed ([`installed_version`]).
pub fn managed_dir(version: &str) -> String {
    match Channel::of_version(version) {
        Channel::Beta => format!("beta-{version}"),
        Channel::Stable => version.to_owned(),
    }
}

/// `zeron-<ver>-macos-<arch>-app.tar.gz` — the macOS app update payload.
pub fn mac_app_artifact(version: &str) -> String {
    let (_, arch) = platform_key();
    format!("zeron-{version}-macos-{arch}-app.tar.gz")
}

/// A release version: dotted numbers and, for a prerelease, its semver
/// identifiers (`0.2.136-beta.2` → `[0, 2, 136]`, `["beta", "2"]`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    core: Vec<u64>,
    pre: Vec<PreId>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PreId {
    // Numeric identifiers sort below alphanumeric ones (semver 11.4.3).
    Num(u64),
    Text(String),
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        self.core.cmp(&other.core).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                // A release outranks its prereleases.
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                // Identifier by identifier; a shorter prefix is lower.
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

/// Dotted numbers with an optional leading `v` and an optional `-prerelease`
/// (`0.2.136-beta.1`). Build metadata (`+…`) and anything else is rejected.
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

/// Strictly-newer compare (`0.1.10` > `0.1.9` > `0.1`), semver's for
/// prereleases: `0.2.135` < `0.2.136-beta.1` < `0.2.136-beta.2` < `0.2.136`.
/// Unparseable versions never count as newer — a garbage `latest.txt` must not
/// trigger an update loop.
pub fn version_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// What a release means for the build that's running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// Nothing to install.
    Current,
    /// A newer release on the build's own channel (or a newer beta for a
    /// stable build that chose beta).
    Newer,
    /// The chosen channel's release replaces this build of the other
    /// channel even though it isn't newer: leaving beta for stable.
    Switch,
    /// Not installable here, and why (in words for the person).
    Held(String),
}

impl Offer {
    pub fn installs(&self) -> bool {
        matches!(self, Self::Newer | Self::Switch)
    }
}

/// What `manifest` (the `selected` channel's) offers a build of `running`
/// whose bundle carries the engine `running_engine`, on macOS `macos`.
///
/// - Its channel's release installs when newer.
/// - Choosing beta on a stable build installs a beta only when it's newer:
///   a stable that moved past the last beta waits for the next one.
/// - Choosing stable on a beta build installs stable even when older, unless
///   stable's engine is older than the one the beta brought (it would run on
///   data a newer engine wrote): then it waits until stable catches up.
/// - A release needing a newer macOS than this one is held.
///
/// Leaving beta for an older stable takes a person's choice of Stable on
/// record ([`channel::stable_on_record`]): a beta build that only reads
/// stable because it doesn't follow channels (one run from where it was
/// unpacked, an engine) is never offered an older release.
pub fn offer(
    manifest: &Manifest,
    running: &str,
    selected: Channel,
    running_engine: Option<&str>,
    macos: Option<&str>,
) -> Offer {
    offer_given(manifest, running, selected, running_engine, macos, channel::stable_on_record())
}

/// [`offer`], told whether Stable is the choice on record.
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

/// Fetch the newest release metadata: `manifest.json`, falling back to
/// `latest.txt` (version only, no checksums) for pre-manifest releases.
pub async fn fetch_latest(edge_url: &str) -> anyhow::Result<Manifest> {
    fetch_latest_on(edge_url, channel::selected()).await
}

/// [`fetch_latest`] from `channel`'s feed.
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
            // Intermediaries must revalidate: the edge already bounds its own
            // cache to a minute, and a proxy holding an old manifest for
            // longer is exactly the "prompt appears late" failure.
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
        // Inactivity timeout, not a total download cap: slow progressing
        // updates remain viable on constrained links.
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
    // A test install's local feed, in a debug build only: release builds can't be
    // pointed anywhere but HTTPS.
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

/// The project's GitHub releases page — the advisory update strip opens this
/// for unmanaged installs (source builds, hand-copied binaries), where no
/// updater flow exists to drive.
pub const RELEASES_PAGE: &str = "https://github.com/zeronsh/zeron/releases";

/// The newest release's page — the download destination offered when this
/// installation cannot replace itself.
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

// ---------------------------------------------------------------------------
// Install-kind detection
// ---------------------------------------------------------------------------

/// How this binary was installed — decides the update path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    /// `~/.zeron/app/<ver>/zeron` behind the `current` symlink
    /// (curl|sh installer, the Linux tarball's `install.sh`, or a previous
    /// `zeron update`).
    Managed { app_root: PathBuf },
    /// Running out of a macOS `.app` bundle.
    MacApp { bundle: PathBuf },
    /// Windows installer or portable package with an explicit update-feed
    /// configuration.
    #[cfg(windows)]
    WindowsPortable { directory: PathBuf },
    /// Source build or hand-copied binary — updates are report-only.
    Unmanaged,
}

/// Why an installation that normally updates itself cannot right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateBlocker {
    /// macOS App Translocation ran the app from a randomized read-only path
    /// (launched from Downloads or a disk image without being moved first).
    Translocated,
    /// Running straight from the mounted disk image.
    DiskImage,
    /// The directory holding the installation is not writable by this user.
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
    /// Whether the desktop app downloads and installs updates itself.
    pub fn supports_desktop_update(&self) -> bool {
        match self {
            Self::MacApp { .. } => true,
            // The desktop path relaunches a GUI binary; on Linux that binary
            // is the managed install itself.
            Self::Managed { .. } => cfg!(target_os = "linux"),
            #[cfg(windows)]
            Self::WindowsPortable { .. } => true,
            Self::Unmanaged => false,
        }
    }

    /// Whether this install's updater follows `update-channel.json`: a macOS
    /// app always; on Windows and the Linux desktop the zgx app
    /// ([`set_app_follows_channels`]) and any beta build, so that a beta
    /// download stays on the beta channel through the stable releases it
    /// carries, and a tester can still leave beta. The old app's stable
    /// builds there, and engines that aren't betas, stay on stable.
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

    /// Why this installation cannot replace itself, when it can't. Checked
    /// before downloading so the UI can explain the fix instead of failing
    /// after a wasted download with a raw rename error.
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

    /// Install a staged update. With `relaunch`, the new version starts once
    /// this process exits ("Restart to update"); without it the update takes
    /// effect at the next launch ("install on quit"). Either way the caller
    /// must quit after this succeeds.
    pub fn apply_desktop(&self, staged: &Path, relaunch: bool) -> anyhow::Result<()> {
        // The engine is trying a new version out (asked from another device), and
        // going back from that needs the installed app to stay as it was.
        if channel::data_dir()
            .and_then(transaction::read)
            .is_some_and(|update| update.in_progress())
        {
            bail!("An update is already in progress on this device.");
        }
        match self {
            Self::MacApp { bundle } => {
                apply_mac_app(staged, bundle)?;
                // The swap copied the staged bundle; the cache is spent.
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

/// Probe by creating (and removing) a file: permission bits alone miss
/// read-only mounts, ACLs, and sandboxed locations.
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
        // A leftover probe from a crashed run still proves writability.
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// How this copy of Zeron is installed, as `UpdateStatus` reports it. A client
/// shows what the device can do from this and `can_apply_remotely`, rather
/// than guessing from its platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallMethod {
    /// Installed by the Linux installer and kept running by the service manager.
    LinuxService,
    /// Installed on Linux and run by the desktop app.
    LinuxApp,
    /// Installed by the Linux installer, but started by hand: nothing would
    /// start it again after an update.
    StartedByHand,
    /// The macOS app.
    MacApp,
    /// The Windows installer or portable package.
    WindowsApp,
    /// Built from source or copied by hand.
    Unmanaged,
    /// A newer engine's method this client doesn't know.
    #[serde(other)]
    Unknown,
}

/// What a device can do about its own updates, for `UpdateStatus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateAbility {
    pub install: InstallMethod,
    /// `ApplyUpdate` works from another device.
    pub can_apply_remotely: bool,
    /// Why it doesn't, in words for the person.
    pub cannot_apply_reason: Option<String>,
    /// What to run on the device instead, when there's a command for it.
    pub manual_command: Option<String>,
}

/// The one command that installs Zeron on Linux.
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

    /// `supervised`: something starts this engine again once it stops (see
    /// [`running_as_installed_service`]). `systemd`: that something is the
    /// service manager rather than the desktop app. `blocker`: why the
    /// installation can't replace itself right now.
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
            // The app's background engine can carry out an update itself. One
            // run any other way has nothing to bring it back.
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

    /// This process's: how it's installed, and whether it can update from afar.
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

/// Set on a new version on trial: the installation it's running in place of
/// (macOS: the app bundle; Windows: the folder).
pub const INSTALLED_AT_ENV: &str = "ZERON_INSTALLED_AT";

/// Name of the per-release package inventory written by desktop packaging
/// scripts (`scripts/package-windows.ps1`, `scripts/package-linux.sh`,
/// `scripts/package-zgx-macos.sh`) into the package resource root.
pub const PACKAGE_MANIFEST_FILE: &str = "package-manifest.json";

/// Required entry scripts of a packaged `ui/` folder: main/onboarding,
/// first-run intro, and consent windows.
pub const REQUIRED_UI_FILES: &[&str] = &[
    "app.luau",
    "intro.luau",
    "consent.luau",
    "template_consent.luau",
];

/// Required built-in plugins shipped with a packaged desktop release when
/// validating a pre-manifest package (e.g. 0.3.24) that lacks
/// [`PACKAGE_MANIFEST_FILE`].
pub const REQUIRED_BUILTIN_PLUGINS: &[&str] = &[
    "git",
    "github",
    "parallax-scenes",
];

/// Per-release inventory written into a packaged desktop resource root so
/// startup/repair checks and engine built-in discovery verify the exact
/// shipped component files, their SHA-256 digests, and the exact expected
/// engine version.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct PackageManifest {
    pub engine_version: String,
    /// Optional SHA-256 hex digest of `engine/zeron.exe` on Windows packages;
    /// verified whenever present in `package-manifest.json`.
    #[serde(default)]
    pub engine_sha256: Option<String>,
    #[serde(default)]
    pub ui: Vec<String>,
    /// Optional map of `{ rel_path -> hex_sha256 }` covering every file in `ui`;
    /// validated and verified whenever present in `package-manifest.json`.
    #[serde(default)]
    pub ui_sha256: Option<std::collections::BTreeMap<String, String>>,
    /// Exact map of shipped built-in plugin folder IDs to their staged
    /// relative file paths (forward-slash separated).
    #[serde(default)]
    pub builtins: std::collections::BTreeMap<String, Vec<String>>,
    /// Exact map of shipped built-in plugin folder IDs to `{ rel_path -> hex_sha256 }`
    /// digests covering `zeron-plugin.json` and every staged file. Required in
    /// every `package-manifest.json`.
    pub builtins_sha256: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

/// Whether `package-manifest.json` is strictly required for a package check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestPolicy {
    /// Require `package-manifest.json` with exact UI/built-in inventories and
    /// `builtins_sha256` digests. Used for the running binary's own release
    /// and all manifest-bearing releases.
    Required,
    /// Allow pre-manifest legacy packages when `package-manifest.json` is
    /// absent (`NotFound`), while still enforcing full manifest + digest checks
    /// whenever `package-manifest.json` exists. Used only when inspecting an
    /// older pre-manifest release (e.g. leaving beta for an older stable).
    AllowLegacy,
}

/// Typed outcome of packaged resource verification so callers can distinguish
/// confirmed tampering/corruption from transient OS read errors (e.g. Windows
/// sharing violations or temporary permission/handle pressure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageVerifyError {
    Integrity(String),
    Transient(String),
}

impl std::fmt::Display for PackageVerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Integrity(msg) | Self::Transient(msg) => f.write_str(msg),
        }
    }
}

/// Whether an I/O error represents an indeterminate/transient condition (e.g.
/// AV sharing lock, temporary permission error, fd limit) rather than a
/// confirmed missing/corrupt/symlinked file.
pub fn is_transient_io_error(err: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    if matches!(
        err.kind(),
        ErrorKind::PermissionDenied
            | ErrorKind::WouldBlock
            | ErrorKind::Interrupted
            | ErrorKind::TimedOut
    ) {
        return true;
    }
    #[cfg(unix)]
    if let Some(code) = err.raw_os_error() {
        return matches!(
            code,
            libc::EACCES
                | libc::EAGAIN
                | libc::EBUSY
                | libc::EINTR
                | libc::EIO
                | libc::EMFILE
                | libc::ENFILE
                | libc::ENOMEM
        );
    }
    #[cfg(windows)]
    if let Some(code) = err.raw_os_error() {
        // ERROR_TOO_MANY_OPEN_FILES (4), ERROR_ACCESS_DENIED (5),
        // ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33),
        // ERROR_NOT_ENOUGH_MEMORY (8).
        return matches!(code, 4 | 5 | 8 | 32 | 33);
    }
    false
}

fn classify_io_err(path: &Path, err: std::io::Error) -> PackageVerifyError {
    let msg = format!("{}: {err}", path.display());
    if is_transient_io_error(&err) {
        PackageVerifyError::Transient(msg)
    } else {
        PackageVerifyError::Integrity(msg)
    }
}

fn check_real_dir_typed(path: &Path) -> Result<(), PackageVerifyError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| classify_io_err(path, e))?;
    if meta.is_dir() && !is_reparse_point(&meta) {
        Ok(())
    } else {
        Err(PackageVerifyError::Integrity(format!(
            "{} is not a real directory",
            path.display()
        )))
    }
}

fn check_real_file_typed(path: &Path) -> Result<(), PackageVerifyError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| classify_io_err(path, e))?;
    if meta.is_file() && !is_reparse_point(&meta) {
        Ok(())
    } else {
        Err(PackageVerifyError::Integrity(format!(
            "{} is not a real file",
            path.display()
        )))
    }
}

/// Strip Windows' extended-length verbatim prefix strictly from short
/// drive-letter paths (`\\?\C:\...`) so scripts, logs, and path comparisons
/// see normal Windows paths while preserving `\\?\UNC\...`,
/// `\\?\Volume{...}\...`, device paths, and long paths near/over `MAX_PATH`.
pub fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    const MAX_SHORT_DRIVE_PATH: usize = 240;
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes.len() < MAX_SHORT_DRIVE_PATH
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return PathBuf::from(rest);
        }
    }
    path
}

fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Whether `path` is a real directory (never a symlink or Windows junction).
pub fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_reparse_point(&m))
}

/// Whether `path` is a real file (never a symlink or Windows reparse point).
pub fn is_real_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !is_reparse_point(&m))
}

fn safe_relative_package_path(rel: &str) -> bool {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.ends_with('/')
        || rel.contains('\\')
        || rel.contains('\0')
        || Path::new(rel).is_absolute()
    {
        return false;
    }
    rel.split('/').all(|part| {
        !part.is_empty() && part != "." && part != ".." && !part.contains(':')
    })
}

fn safe_package_component(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains(':')
        && !name.contains('\0')
}

/// Built-in plugin relative paths must also exclude any dot-named file or
/// directory component, matching `crates/engine/src/plugins/{files,snapshot}.rs`.
fn safe_relative_builtin_path(rel: &str) -> bool {
    safe_relative_package_path(rel) && rel.split('/').all(|part| !part.starts_with('.'))
}

/// Verify `base/rel` exists as a real file and every intermediate directory
/// between `base` and the file is a real directory (never a symlink/junction),
/// memoizing verified directories in `verified_dirs`.
fn real_file_within_typed(
    base: &Path,
    rel: &str,
    verified_dirs: &mut std::collections::HashSet<PathBuf>,
) -> Result<(), PackageVerifyError> {
    if !safe_relative_package_path(rel) {
        return Err(PackageVerifyError::Integrity(format!(
            "unsafe package relative path: {rel:?}"
        )));
    }
    let mut cur = base.to_path_buf();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        cur.push(part);
        if parts.peek().is_some() {
            if !verified_dirs.contains(&cur) {
                check_real_dir_typed(&cur)?;
                verified_dirs.insert(cur.clone());
            }
        } else {
            return check_real_file_typed(&cur);
        }
    }
    Err(PackageVerifyError::Integrity(format!(
        "empty package relative path: {rel:?}"
    )))
}

fn is_hex_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn sha256_real_file_hex_checked(path: &Path) -> Result<String, PackageVerifyError> {
    use sha2::Digest as _;
    use std::io::Read as _;
    check_real_file_typed(path)?;
    let mut file = std::fs::File::open(path).map_err(|e| classify_io_err(path, e))?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| classify_io_err(path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[cfg(test)]
fn sha256_real_file_hex(path: &Path) -> Option<String> {
    sha256_real_file_hex_checked(path).ok()
}

/// Read and validate [`PACKAGE_MANIFEST_FILE`] from `resource_root` if present,
/// distinguishing transient I/O errors from confirmed integrity/format failures.
pub fn read_package_manifest_checked(
    resource_root: &Path,
) -> Result<Option<PackageManifest>, PackageVerifyError> {
    let path = resource_root.join(PACKAGE_MANIFEST_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(classify_io_err(&path, e)),
        Ok(meta) if !meta.is_file() || is_reparse_point(&meta) => {
            return Err(PackageVerifyError::Integrity(format!(
                "{} is not a real file",
                path.display()
            )));
        }
        Ok(_) => {}
    }
    let bytes = std::fs::read(&path).map_err(|e| classify_io_err(&path, e))?;
    let manifest: PackageManifest = serde_json::from_slice(&bytes)
        .map_err(|e| PackageVerifyError::Integrity(format!("invalid package manifest: {e}")))?;
    parse_version(manifest.engine_version.trim()).ok_or_else(|| {
        PackageVerifyError::Integrity("package manifest has invalid engine_version".into())
    })?;
    if let Some(ref engine_sha) = manifest.engine_sha256
        && !is_hex_sha256(engine_sha)
    {
        return Err(PackageVerifyError::Integrity(
            "package manifest has invalid engine_sha256".into(),
        ));
    }
    if manifest.ui.is_empty() || !manifest.ui.iter().all(|rel| safe_relative_package_path(rel)) {
        return Err(PackageVerifyError::Integrity(
            "package manifest has invalid ui list".into(),
        ));
    }
    if let Some(ref ui_digests) = manifest.ui_sha256 {
        let mut unique_ui = std::collections::HashSet::with_capacity(manifest.ui.len());
        if !manifest.ui.iter().all(|rel| unique_ui.insert(rel.as_str()))
            || ui_digests.len() != unique_ui.len()
            || !manifest
                .ui
                .iter()
                .all(|rel| ui_digests.get(rel).is_some_and(|hex| is_hex_sha256(hex)))
        {
            return Err(PackageVerifyError::Integrity(
                "package manifest has invalid or incomplete ui_sha256".into(),
            ));
        }
    }
    if manifest.builtins.is_empty()
        || !manifest.builtins.iter().all(|(id, files)| {
            safe_package_component(id)
                && !files.is_empty()
                && files.iter().all(|rel| safe_relative_builtin_path(rel))
        })
    {
        return Err(PackageVerifyError::Integrity(
            "package manifest has invalid builtins list".into(),
        ));
    }
    // Every `package-manifest.json` must provide exact SHA-256 digests covering
    // every listed built-in plugin file (never accepting an empty map).
    if manifest.builtins_sha256.len() != manifest.builtins.len() {
        return Err(PackageVerifyError::Integrity(
            "package manifest builtins_sha256 plugins do not match builtins".into(),
        ));
    }
    for (id, files) in &manifest.builtins {
        let Some(digests) = manifest.builtins_sha256.get(id) else {
            return Err(PackageVerifyError::Integrity(format!(
                "package manifest missing builtins_sha256 for {id}"
            )));
        };
        if digests.len() != files.len()
            || !files
                .iter()
                .all(|rel| digests.get(rel).is_some_and(|hex| is_hex_sha256(hex)))
        {
            return Err(PackageVerifyError::Integrity(format!(
                "package manifest has invalid or incomplete builtins_sha256 for {id}"
            )));
        }
    }
    Ok(Some(manifest))
}

/// Read [`PACKAGE_MANIFEST_FILE`] from `resource_root` if present.
///
/// Returns `Ok(None)` when absent, and `Err(())` when present as a non-regular
/// file/reparse point, unreadable, or malformed JSON/version/digests.
pub fn read_package_manifest(resource_root: &Path) -> Result<Option<PackageManifest>, ()> {
    read_package_manifest_checked(resource_root).map_err(|_| ())
}

/// Best-effort extraction of valid built-in plugin folder IDs from
/// [`PACKAGE_MANIFEST_FILE`], used strictly to reserve built-in IDs during an
/// integrity failure when strict manifest parsing fails (e.g. incomplete
/// `builtins_sha256` or invalid `engine_version`/`ui`). Never used to load or
/// authorize built-in plugins.
pub fn read_package_manifest_builtin_ids_best_effort(resource_root: &Path) -> Vec<String> {
    const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
    let path = resource_root.join(PACKAGE_MANIFEST_FILE);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return Vec::new();
    };
    if !meta.is_file() || is_reparse_point(&meta) || meta.len() > MAX_MANIFEST_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    let mut ids = std::collections::BTreeSet::new();
    for field in ["builtins", "builtins_sha256"] {
        if let Some(map) = value.get(field).and_then(|v| v.as_object()) {
            for key in map.keys() {
                if safe_package_component(key) {
                    ids.insert(key.clone());
                }
            }
        }
    }
    ids.into_iter().collect()
}

fn bundled_ui_complete_typed(ui: &Path) -> Result<(), PackageVerifyError> {
    check_real_dir_typed(ui)?;
    for file in REQUIRED_UI_FILES {
        let path = ui.join(file);
        let meta = std::fs::symlink_metadata(&path).map_err(|e| classify_io_err(&path, e))?;
        if !meta.is_file() || is_reparse_point(&meta) || meta.len() == 0 {
            return Err(PackageVerifyError::Integrity(format!(
                "{} is empty or not a real file",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Whether `ui` is a real directory containing every required packaged entry
/// script (`app.luau`, `intro.luau`, `consent.luau`, `template_consent.luau`).
pub fn bundled_ui_complete(ui: &Path) -> bool {
    bundled_ui_complete_typed(ui).is_ok()
}

/// Recursively collect every real regular file under `dir` (forward-slash
/// relative paths) without following any symlink or Windows reparse point.
fn collect_real_files(
    dir: &Path,
    prefix: &str,
    depth: usize,
    out: &mut std::collections::BTreeSet<String>,
) -> Result<(), PackageVerifyError> {
    const MAX_PACKAGE_FILES: usize = 20_000;
    const MAX_PACKAGE_DEPTH: usize = 32;
    if depth > MAX_PACKAGE_DEPTH {
        return Err(PackageVerifyError::Integrity(
            "package directory depth exceeds limit".into(),
        ));
    }
    let entries = std::fs::read_dir(dir).map_err(|e| classify_io_err(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| classify_io_err(dir, e))?;
        let Ok(name) = entry.file_name().into_string() else {
            return Err(PackageVerifyError::Integrity(
                "package contains non-UTF-8 file name".into(),
            ));
        };
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
            return Err(PackageVerifyError::Integrity(
                "package contains invalid file name".into(),
            ));
        }
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| classify_io_err(&path, e))?;
        if meta.file_type().is_symlink() || is_reparse_point(&meta) {
            return Err(PackageVerifyError::Integrity(format!(
                "package contains symlink or reparse point: {}",
                path.display()
            )));
        }
        if meta.is_dir() {
            collect_real_files(&path, &rel, depth + 1, out)?;
        } else if meta.is_file() {
            if !out.insert(rel) || out.len() > MAX_PACKAGE_FILES {
                return Err(PackageVerifyError::Integrity(
                    "package exceeds file inventory limit".into(),
                ));
            }
        } else {
            return Err(PackageVerifyError::Integrity(format!(
                "package contains non-regular file: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Verify `root` is a real directory whose recursive real-file set matches
/// `expected` **bidirectionally** (every listed file exists, no unlisted file
/// or symlink/reparse point exists, and every digest matches when provided).
fn exact_file_inventory(
    root: &Path,
    expected: &[String],
    expected_digests: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<(), PackageVerifyError> {
    check_real_dir_typed(root)?;
    if expected.is_empty() {
        return Err(PackageVerifyError::Integrity(
            "expected package inventory is empty".into(),
        ));
    }
    let mut want = std::collections::BTreeSet::new();
    for rel in expected {
        if !safe_relative_package_path(rel) || !want.insert(rel.as_str()) {
            return Err(PackageVerifyError::Integrity(format!(
                "invalid or duplicate manifest entry: {rel:?}"
            )));
        }
    }
    let mut actual = std::collections::BTreeSet::new();
    collect_real_files(root, "", 0, &mut actual)?;
    if actual.len() != want.len() || !actual.iter().all(|rel| want.contains(rel.as_str())) {
        return Err(PackageVerifyError::Integrity(format!(
            "directory inventory mismatch under {}",
            root.display()
        )));
    }
    if let Some(digests) = expected_digests {
        for rel in &actual {
            let Some(expected_hex) = digests.get(rel) else {
                return Err(PackageVerifyError::Integrity(format!(
                    "missing expected digest for {rel}"
                )));
            };
            let mut file_path = root.to_path_buf();
            for part in rel.split('/') {
                file_path.push(part);
            }
            let actual_hex = sha256_real_file_hex_checked(&file_path)?;
            if actual_hex != *expected_hex {
                return Err(PackageVerifyError::Integrity(format!(
                    "SHA-256 digest mismatch for {}",
                    file_path.display()
                )));
            }
        }
    }
    Ok(())
}

/// Verify that `dir` is a real directory whose recursive regular files are ALL
/// readable real files (no symlinks/reparse points or transient read errors),
/// returning their `{ rel_path -> hex_sha256 }` map.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn verify_dir_files_readable_checked(
    dir: &Path,
) -> Result<std::collections::BTreeMap<String, String>, PackageVerifyError> {
    check_real_dir_typed(dir)?;
    let mut files = std::collections::BTreeSet::new();
    collect_real_files(dir, "", 0, &mut files)?;
    let mut digests = std::collections::BTreeMap::new();
    for rel in files {
        let mut path = dir.to_path_buf();
        for part in rel.split('/') {
            path.push(part);
        }
        let sha = sha256_real_file_hex_checked(&path)?;
        digests.insert(rel, sha);
    }
    Ok(digests)
}

/// Whether `existing_dir` is a real directory whose recursive real-file set
/// and SHA-256 contents exactly match the already-verified `incoming_digests`.
///
/// - Any [`PackageVerifyError::Transient`] error inspecting or reading
///   `existing_dir` returns `Err(Transient(...))` so callers never mistake a
///   temporary sharing lock or permission error for corruption.
/// - [`PackageVerifyError::Integrity`] on `existing_dir`, or any inventory or
///   digest difference, returns `Ok(false)`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn dir_matches_digests_checked(
    existing_dir: &Path,
    incoming_digests: &std::collections::BTreeMap<String, String>,
) -> Result<bool, PackageVerifyError> {
    match check_real_dir_typed(existing_dir) {
        Ok(()) => {}
        Err(err @ PackageVerifyError::Transient(_)) => return Err(err),
        Err(PackageVerifyError::Integrity(_)) => return Ok(false),
    }
    let mut existing_files = std::collections::BTreeSet::new();
    match collect_real_files(existing_dir, "", 0, &mut existing_files) {
        Ok(()) => {}
        Err(err @ PackageVerifyError::Transient(_)) => return Err(err),
        Err(PackageVerifyError::Integrity(_)) => return Ok(false),
    }
    if existing_files.len() != incoming_digests.len()
        || !existing_files.iter().all(|rel| incoming_digests.contains_key(rel))
    {
        return Ok(false);
    }

    for (rel, incoming_sha) in incoming_digests {
        let mut existing_path = existing_dir.to_path_buf();
        for part in rel.split('/') {
            existing_path.push(part);
        }
        let existing_sha = match sha256_real_file_hex_checked(&existing_path) {
            Ok(hex) => hex,
            Err(err @ PackageVerifyError::Transient(_)) => return Err(err),
            Err(PackageVerifyError::Integrity(_)) => return Ok(false),
        };
        if existing_sha != *incoming_sha {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether two real directories contain the exact same recursive set of real
/// regular files with identical SHA-256 contents.
///
/// Always verifies readability and SHA-256 digests of EVERY file in
/// `incoming_dir` FIRST (before checking for inventory/digest differences on
/// `existing_dir`) so an early difference on `existing_dir` can never hide a
/// later unreadable or symlinked file in `incoming_dir`.
#[cfg(test)]
pub(crate) fn dir_files_match_checked(
    existing_dir: &Path,
    incoming_dir: &Path,
) -> Result<bool, PackageVerifyError> {
    let incoming_digests = verify_dir_files_readable_checked(incoming_dir)?;
    dir_matches_digests_checked(existing_dir, &incoming_digests)
}

fn bundled_plugins_complete_exact(
    dir: &Path,
    expected: &std::collections::BTreeMap<String, Vec<String>>,
    expected_digests: Option<&std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>>,
    exact_files: bool,
) -> Result<(), PackageVerifyError> {
    check_real_dir_typed(dir)?;
    if expected.is_empty() {
        return Err(PackageVerifyError::Integrity(
            "expected built-in plugin list is empty".into(),
        ));
    }
    let entries = std::fs::read_dir(dir).map_err(|e| classify_io_err(dir, e))?;
    let mut present = std::collections::HashSet::new();
    let mut verified_dirs = std::collections::HashSet::new();
    for entry in entries {
        let entry = entry.map_err(|e| classify_io_err(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            if exact_files {
                return Err(PackageVerifyError::Integrity(format!(
                    "unexpected hidden entry in plugins-builtin: {name}"
                )));
            }
            continue;
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| classify_io_err(&path, e))?;
        if is_reparse_point(&meta) || meta.file_type().is_symlink() {
            return Err(PackageVerifyError::Integrity(format!(
                "symlink or reparse point in plugins-builtin: {}",
                path.display()
            )));
        }
        if !meta.is_dir() {
            if exact_files {
                return Err(PackageVerifyError::Integrity(format!(
                    "unexpected non-directory in plugins-builtin: {}",
                    path.display()
                )));
            }
            continue;
        }
        // Reject any unlisted plugin folder immediately so extra or stale
        // folders in a package can never pass completeness or gain Author::Zeron.
        let Some(expected_files) = expected.get(&name) else {
            return Err(PackageVerifyError::Integrity(format!(
                "unlisted built-in plugin folder: {name}"
            )));
        };
        let manifest_path = path.join("zeron-plugin.json");
        check_real_file_typed(&manifest_path)?;
        let manifest_bytes =
            std::fs::read(&manifest_path).map_err(|e| classify_io_err(&manifest_path, e))?;
        let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).map_err(|e| {
            PackageVerifyError::Integrity(format!(
                "invalid built-in manifest {}: {e}",
                manifest_path.display()
            ))
        })?;
        let entry_name = manifest
            .get("entry")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("init.luau");
        real_file_within_typed(&path, entry_name, &mut verified_dirs)?;
        let plugin_digests = expected_digests.and_then(|m| m.get(&name));
        if exact_files {
            exact_file_inventory(&path, expected_files, plugin_digests)?;
        }
        present.insert(name);
    }
    if present.len() == expected.len() && expected.keys().all(|id| present.contains(id)) {
        Ok(())
    } else {
        Err(PackageVerifyError::Integrity(
            "built-in plugin folder set does not match expected inventory".into(),
        ))
    }
}

/// Whether `dir` (`plugins-builtin`) is a real directory containing the exact
/// default shipped built-in plugins (`REQUIRED_BUILTIN_PLUGINS`) and no
/// unlisted, half-extracted, or symlinked plugin folder.
pub fn bundled_plugins_complete(dir: &Path) -> bool {
    let expected: std::collections::BTreeMap<String, Vec<String>> = REQUIRED_BUILTIN_PLUGINS
        .iter()
        .map(|id| ((*id).to_owned(), Vec::new()))
        .collect();
    bundled_plugins_complete_exact(dir, &expected, None, false).is_ok()
}

/// Verify a packaged desktop resource root (`Contents/Resources`,
/// `beta/<version>`, or Linux package root) under `policy`, returning the
/// parsed [`PackageManifest`] when present or a typed [`PackageVerifyError`]
/// distinguishing confirmed integrity failures from transient OS read errors.
pub fn verify_packaged_resources(
    resource_root: &Path,
    policy: ManifestPolicy,
) -> Result<Option<PackageManifest>, PackageVerifyError> {
    check_real_dir_typed(resource_root)?;
    let manifest = read_package_manifest_checked(resource_root)?;
    let ui = resource_root.join("ui");
    bundled_ui_complete_typed(&ui)?;
    let plugins = resource_root.join("plugins-builtin");
    match (manifest, policy) {
        (Some(m), _) => {
            exact_file_inventory(&ui, &m.ui, m.ui_sha256.as_ref())?;
            bundled_plugins_complete_exact(&plugins, &m.builtins, Some(&m.builtins_sha256), true)?;
            Ok(Some(m))
        }
        (None, ManifestPolicy::Required) => Err(PackageVerifyError::Integrity(format!(
            "missing required {PACKAGE_MANIFEST_FILE} in {}",
            resource_root.display()
        ))),
        (None, ManifestPolicy::AllowLegacy) => {
            let expected: std::collections::BTreeMap<String, Vec<String>> = REQUIRED_BUILTIN_PLUGINS
                .iter()
                .map(|id| ((*id).to_owned(), Vec::new()))
                .collect();
            bundled_plugins_complete_exact(&plugins, &expected, None, false)?;
            Ok(None)
        }
    }
}

/// Whether a packaged desktop resource root (`Contents/Resources`,
/// `beta/<version>`, or Linux package root) holds a complete `ui/` folder,
/// [`PACKAGE_MANIFEST_FILE`], and exact digest-verified `plugins-builtin/`
/// inventory.
pub fn packaged_resources_complete(resource_root: &Path) -> bool {
    verify_packaged_resources(resource_root, ManifestPolicy::Required).is_ok()
}

/// Verify a packaged Windows `beta\<version>\` folder under `policy`.
///
/// Requires `files`, its immediate parent (`beta`), and `beta`'s parent
/// installation/package root (when not a filesystem root) to be real
/// directories so a junction or symlink at `<install>\beta` cannot redirect
/// startup or repair checks to an external tree.
pub fn verify_windows_version_files(
    files: &Path,
    policy: ManifestPolicy,
) -> Result<Option<PackageManifest>, PackageVerifyError> {
    if let Some(beta_dir) = files.parent()
        && !beta_dir.as_os_str().is_empty()
    {
        check_real_dir_typed(beta_dir)?;
        if let Some(root_dir) = beta_dir.parent()
            && !root_dir.as_os_str().is_empty()
            && root_dir.parent().is_some()
        {
            check_real_dir_typed(root_dir)?;
        }
    }
    let engine_dir = files.join("engine");
    let engine_exe = engine_dir.join("zeron.exe");
    check_real_dir_typed(files)?;
    check_real_dir_typed(&engine_dir)?;
    check_real_file_typed(&engine_exe)?;
    let engine_meta =
        std::fs::symlink_metadata(&engine_exe).map_err(|e| classify_io_err(&engine_exe, e))?;
    if !engine_meta.is_file() || is_reparse_point(&engine_meta) || engine_meta.len() == 0 {
        return Err(PackageVerifyError::Integrity(format!(
            "{} is empty or not a real file",
            engine_exe.display()
        )));
    }
    let manifest = verify_packaged_resources(files, policy)?;
    if let Some(expected_sha) = manifest
        .as_ref()
        .and_then(|m| m.engine_sha256.as_deref())
    {
        let actual_sha = sha256_real_file_hex_checked(&engine_exe)?;
        if actual_sha != expected_sha {
            return Err(PackageVerifyError::Integrity(format!(
                "{} checksum mismatch",
                engine_exe.display()
            )));
        }
    }
    Ok(manifest)
}

/// Whether a packaged Windows `beta\<version>\` folder has every required
/// component for a current manifest-bearing release: a real `engine` directory
/// with non-empty `zeron.exe`, `package-manifest.json`, complete UI files, and
/// the exact digest-verified built-in plugin inventory (plus `engine_sha256`
/// when present in the manifest).
pub fn windows_version_files_complete(files: &Path) -> bool {
    verify_windows_version_files(files, ManifestPolicy::Required).is_ok()
}

/// Whether `release_version` is a strictly older pre-manifest Windows release
/// (`< running_version` AND `<= 0.3.24`) that predates [`PACKAGE_MANIFEST_FILE`]
/// while still requiring its `beta\<version>\` resource folder (e.g. `0.3.24`).
pub fn is_supported_pre_manifest_windows_release(
    release_version: &str,
    running_version: &str,
) -> bool {
    let Some(candidate) = parse_version(release_version) else {
        return false;
    };
    let Some(running) = parse_version(running_version) else {
        return false;
    };
    let Some(cutoff) = parse_version("0.3.24") else {
        return false;
    };
    candidate < running && candidate <= cutoff
}

/// Whether `release_version` is a strictly older pre-zgx Windows stable
/// release (`< 0.3.0`, non-prerelease, AND `< running_version`) that shipped
/// only a single executable with no `beta\<version>\` directory at all.
/// Every stable `0.3.0+` release (such as `0.3.22`) and every zgx beta ships
/// `beta\<version>\` and is never allowed to omit it.
pub fn is_supported_pre_zgx_windows_release(
    release_version: &str,
    running_version: &str,
) -> bool {
    let Some(candidate) = parse_version(release_version) else {
        return false;
    };
    let Some(running) = parse_version(running_version) else {
        return false;
    };
    let Some(zgx_start) = parse_version("0.3.0") else {
        return false;
    };
    candidate.pre.is_empty() && candidate < zgx_start && candidate < running
}

/// Whether an installed/downloaded Windows `beta\<version>\` folder for
/// `release_version` is complete relative to `running_version`. Only strictly
/// older pre-manifest releases (`< running_version` and `<= 0.3.24`) may use
/// [`ManifestPolicy::AllowLegacy`]; the current release and newer releases
/// always require [`PACKAGE_MANIFEST_FILE`].
pub fn windows_version_files_complete_for_release_from(
    files: &Path,
    release_version: &str,
    running_version: &str,
    allow_legacy_if_older: bool,
) -> bool {
    let is_older_pre_manifest = allow_legacy_if_older
        && is_supported_pre_manifest_windows_release(release_version, running_version);
    let policy = if is_older_pre_manifest {
        ManifestPolicy::AllowLegacy
    } else {
        ManifestPolicy::Required
    };
    verify_windows_version_files(files, policy).is_ok()
}

/// Whether an installed/downloaded Windows `beta\<version>\` folder for an
/// arbitrary release `version` is complete relative to this running app's
/// version ([`app_version`]).
pub fn windows_version_files_complete_for_release(
    files: &Path,
    release_version: &str,
    allow_legacy_if_older: bool,
) -> bool {
    windows_version_files_complete_for_release_from(
        files,
        release_version,
        app_version(),
        allow_legacy_if_older,
    )
}

/// Whether an unpacked Windows release ZIP at `unpacked` contains everything
/// required for `release_version` relative to `running_version`.
///
/// Every zgx release (`0.3.0+` and every beta) requires a complete
/// `beta\<release_version>\` folder (with `package-manifest.json` required for
/// current/newer releases and `AllowLegacy` allowed only for pre-manifest
/// `<= 0.3.24` releases strictly older than `running_version`). Only a strictly
/// older pre-zgx stable release (`< 0.3.0`, going back to the old non-zgx
/// single-executable app) may omit the `beta\` folder altogether.
pub fn windows_unpacked_package_complete(
    unpacked: &Path,
    release_version: &str,
    running_version: &str,
) -> bool {
    let beta_dir = unpacked.join("beta");
    let version_dir = beta_dir.join(release_version);
    if is_real_dir(&beta_dir)
        && windows_version_files_complete_for_release_from(
            &version_dir,
            release_version,
            running_version,
            true,
        )
    {
        return true;
    }
    is_supported_pre_zgx_windows_release(release_version, running_version)
        && std::fs::symlink_metadata(&beta_dir).is_err()
}

/// Sidecar file inside a Windows `.zeron-update-*` staging directory recording
/// how `windows::stage` / `windows::stage_package` staged the payload so
/// `apply` can distinguish an intentional single-executable update from a
/// damaged packaged update.
pub const WINDOWS_STAGE_KIND_FILE: &str = "stage-kind";

/// How a Windows update directory was staged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsStageKind {
    /// Packaged ZIP containing `package\beta\<version>\` resources.
    Packaged,
    /// Packaged ZIP for a strictly older pre-zgx legacy release without `beta\`.
    LegacyPackaged,
    /// Single-executable update staged for a non-zgx (`apps/zeron`) install.
    SingleExe,
}

impl WindowsStageKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Packaged => "packaged",
            Self::LegacyPackaged => "legacy-packaged",
            Self::SingleExe => "single-exe",
        }
    }
}

pub fn valid_windows_version(version: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (core, beta) = match version.split_once("-beta.") {
        Some((core, beta)) => (core, Some(beta)),
        None => (version, None),
    };
    core.split('.').all(digits) && beta.is_none_or(digits)
}

/// Validate a staged Windows update's `version` and `stage-kind` sidecars
/// BEFORE moving any files or swapping `zeron.exe`.
///
/// - Requires a readable, syntactically valid `version` sidecar bound to
///   `probed_exe_version` (when supplied from running `staged --version`) so an
///   unreadable or mismatched sidecar can never skip verification or cause
///   cleanup to delete the newly installed version folder.
/// - For `Packaged` updates, verifies the exact incoming
///   `package\beta\<version>\` directory is complete before moving any files.
/// - Preserves the staging decision (`SingleExe` vs `Packaged` vs
///   `LegacyPackaged`), allowing `LegacyPackaged` (omitting `beta\`) ONLY for
///   strictly older pre-zgx stable releases (`< 0.3.0`).
pub fn validate_windows_apply_stage(
    staged: &Path,
    is_zgx_install: bool,
    running_version: &str,
    probed_exe_version: Option<&str>,
) -> anyhow::Result<(String, WindowsStageKind)> {
    let version_raw = std::fs::read_to_string(staged.with_file_name("version"))
        .context("reading the staged update's version")?;
    let version = version_raw.trim();
    anyhow::ensure!(
        valid_windows_version(version),
        "invalid staged Windows release version"
    );
    if let Some(exe_ver) = probed_exe_version {
        anyhow::ensure!(
            exe_ver.trim() == version,
            "staged executable version ({exe_ver}) does not match staged version sidecar ({version})"
        );
    }
    let package_dir = staged.with_file_name("package");
    let package_beta = package_dir.join("beta");
    let has_package_beta = is_real_dir(&package_dir) && is_real_dir(&package_beta);
    let incoming_version_dir = package_beta.join(version);
    let allow_pre_zgx = is_supported_pre_zgx_windows_release(version, running_version);
    let kind_path = staged.with_file_name(WINDOWS_STAGE_KIND_FILE);
    let explicit_kind = match std::fs::read_to_string(&kind_path) {
        Ok(text) => Some(text.trim().to_owned()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(err).context("reading the staged update's kind");
        }
    };
    let kind = match explicit_kind.as_deref() {
        Some("single-exe") => {
            anyhow::ensure!(
                !is_zgx_install && std::fs::symlink_metadata(&package_dir).is_err(),
                "a single-executable update cannot replace a packaged Zeron installation"
            );
            WindowsStageKind::SingleExe
        }
        Some("packaged") => {
            anyhow::ensure!(
                has_package_beta
                    && windows_version_files_complete_for_release_from(
                        &incoming_version_dir,
                        version,
                        running_version,
                        true,
                    ),
                "staged packaged update is missing or incomplete at beta\\{version}"
            );
            WindowsStageKind::Packaged
        }
        Some("legacy-packaged") => {
            anyhow::ensure!(
                allow_pre_zgx && std::fs::symlink_metadata(&package_beta).is_err(),
                "staged legacy package is not valid for Zeron {version}"
            );
            WindowsStageKind::LegacyPackaged
        }
        Some(other) => bail!("unrecognized staged Windows update kind: {other:?}"),
        None => {
            if has_package_beta {
                anyhow::ensure!(
                    windows_version_files_complete_for_release_from(
                        &incoming_version_dir,
                        version,
                        running_version,
                        true,
                    ),
                    "staged packaged update is missing or incomplete at beta\\{version}"
                );
                WindowsStageKind::Packaged
            } else if !is_zgx_install && std::fs::symlink_metadata(&package_dir).is_err() {
                WindowsStageKind::SingleExe
            } else if allow_pre_zgx && std::fs::symlink_metadata(&package_beta).is_err() {
                WindowsStageKind::LegacyPackaged
            } else {
                bail!("staged update is missing its beta\\{version} folder");
            }
        }
    };
    Ok((version.to_owned(), kind))
}

/// Resolve the single Windows installation root for an executable at `exe`
/// (and its optional canonicalized path `canonical_exe`).
///
/// Always selects `canonical_exe.unwrap_or(exe)` once (never falling back to a
/// raw alias path after canonical trial validation fails) so running Zeron via
/// a symlink or alias resolves the real installation consistently for startup
/// repair, UI scripts, and engine helper launch alike:
/// 1. Verified staged update trial inside a managed install (`ZERON_INSTALLED_AT`).
/// 2. Parent directory of the selected executable.
pub fn resolve_windows_install_root(
    exe: &Path,
    canonical_exe: Option<&Path>,
    installed_at_env: Option<&std::ffi::OsStr>,
    expected_version: Option<&str>,
) -> Option<PathBuf> {
    let effective = canonical_exe.unwrap_or(exe);
    if let Some(dir) =
        validated_windows_trial_install_dir(effective, installed_at_env, expected_version)
    {
        return Some(dir);
    }
    effective.parent().map(Path::to_path_buf)
}

/// Validate `ZERON_INSTALLED_AT` for a Windows update trial binary at `exe`.
///
/// Only accepts `installed_at_env` when it is a non-empty absolute path to a
/// managed installation (`zeron-update.json` present), `exe` is running from a
/// `.zeron-update-*` staging directory directly inside that installation, and
/// the staging directory's `version` sidecar holds a valid version (matching
/// `expected_version` when supplied). Prevents an ambient or hostile
/// `ZERON_INSTALLED_AT` from redirecting a normal or standalone executable to
/// an unrelated directory.
pub fn validated_windows_trial_install_dir(
    exe: &Path,
    installed_at_env: Option<&std::ffi::OsStr>,
    expected_version: Option<&str>,
) -> Option<PathBuf> {
    let raw = installed_at_env.filter(|v| !v.is_empty())?;
    let dir = PathBuf::from(raw);
    if !dir.is_absolute() || !is_real_dir(&dir) || !is_real_file(&dir.join("zeron-update.json")) {
        return None;
    }
    let stage_dir = exe.parent()?;
    let stage_name = stage_dir.file_name()?.to_str()?;
    if !stage_name.starts_with(".zeron-update-") || stage_name == ".zeron-update-" {
        return None;
    }
    if !is_real_dir(stage_dir) {
        return None;
    }
    let stage_parent = stage_dir.parent()?;
    if std::fs::canonicalize(stage_parent).ok()? != std::fs::canonicalize(&dir).ok()? {
        return None;
    }
    let version_file = stage_dir.join("version");
    if !is_real_file(&version_file) {
        return None;
    }
    let staged_version = std::fs::read_to_string(&version_file).ok()?;
    let staged_version = staged_version.trim();
    parse_version(staged_version)?;
    if let Some(expected) = expected_version
        && staged_version != expected
    {
        return None;
    }
    Some(dir)
}

/// Where this process was installed from, resolved once: an update moves
/// the running image aside (Windows renames it to `zeron.exe.old`), and a
/// long-running engine must still recognise the installation it belongs to.
pub fn detect_install() -> InstallKind {
    static INSTALL: std::sync::OnceLock<InstallKind> = std::sync::OnceLock::new();
    INSTALL
        .get_or_init(|| {
            let Ok(exe) = std::env::current_exe() else {
                return InstallKind::Unmanaged;
            };
            // A new version on trial runs from beside the installation it's
            // going to become. On Windows, select the canonical executable once
            // and require a version-matched verified staged trial.
            #[cfg(windows)]
            {
                let canonical = std::fs::canonicalize(&exe).ok().map(strip_verbatim_prefix);
                let effective = canonical.as_deref().unwrap_or(&exe);
                let env_val = std::env::var_os(INSTALLED_AT_ENV);
                if let Some(installed) = validated_windows_trial_install_dir(
                    effective,
                    env_val.as_deref(),
                    Some(app_version()),
                ) {
                    return InstallKind::WindowsPortable { directory: installed };
                }
                let home = std::env::var_os("HOME").map(PathBuf::from);
                return detect_install_from(effective, home.as_deref());
            }
            #[cfg(not(windows))]
            if let Some(installed) = std::env::var_os(INSTALLED_AT_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                return InstallKind::MacApp { bundle: installed };
            }
            #[cfg(not(windows))]
            {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                detect_install_from(&exe, home.as_deref())
            }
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
    // Never interpret a coincidental Windows `%HOME%\.zeron\app` layout as
    // the Unix symlink-managed installation.
    if !managed_updates_supported(os) {
        return InstallKind::Unmanaged;
    }
    if let Some(home) = home {
        // `current_exe` resolves the `current` symlink to the versioned dir.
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

/// The version currently installed on disk for `kind`, read without executing
/// anything. A long-running process compares it with its own version to notice
/// that something else (the desktop app, `zeron update`, a re-run installer)
/// has already replaced its binary.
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

/// Checked variant of [`bundle_engine_version`] preserving transient I/O errors
/// (e.g. temporary `EACCES`/`EMFILE`/`EIO`) instead of collapsing them into a
/// missing or mismatched version.
pub fn bundle_engine_version_checked(bundle: &Path) -> Result<Option<String>, PackageVerifyError> {
    let plist_path = bundle.join("Contents/Info.plist");
    check_real_file_typed(&plist_path)?;
    let bytes = std::fs::read(&plist_path).map_err(|e| classify_io_err(&plist_path, e))?;
    let plist = String::from_utf8(bytes).map_err(|e| {
        PackageVerifyError::Integrity(format!("invalid UTF-8 in {}: {e}", plist_path.display()))
    })?;
    Ok(plist_string(&plist, "ZeronEngineVersion")
        .or_else(|| plist_string(&plist, "CFBundleShortVersionString")))
}

/// The engine a macOS app bundle carries: its Info.plist's `ZeronEngineVersion`
/// (packaging writes it; a beta app's engine is stable's, older than the app),
/// else `CFBundleShortVersionString` (bundles from before the key, whose
/// engine was always the app's own version). An engine compares this with
/// its own to restart into a newer one; comparing the app's version would
/// restart a beta's engine forever.
pub fn bundle_engine_version(bundle: &Path) -> Option<String> {
    bundle_engine_version_checked(bundle).ok().flatten()
}

/// The app's own version in a macOS bundle (a beta's isn't its engine's). A
/// beta says it in `ZeronVersion`: its short version has to stay numeric, so
/// that alone would read `0.2.137-beta.3` as the stable `0.2.137`.
pub fn bundle_app_version(bundle: &Path) -> Option<String> {
    let plist = std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
    plist_string(&plist, "ZeronVersion").or_else(|| plist_string(&plist, "CFBundleShortVersionString"))
}

/// A string value from an XML property list (the packaging template;
/// codesign leaves the format alone).
fn plist_string(plist: &str, key: &str) -> Option<String> {
    let after_key = plist.split(&format!("<key>{key}</key>")).nth(1)?;
    let value = after_key.trim_start().strip_prefix("<string>")?;
    let end = value.find("</string>")?;
    Some(value[..end].trim().to_owned()).filter(|v| !v.is_empty())
}

// ---------------------------------------------------------------------------
// Download + verify
// ---------------------------------------------------------------------------

/// Stream `{edge}/releases/<file>` to `dest`, verifying the manifest sha256 when
/// present. Writes through a `.partial` sidecar so an interrupted download never
/// leaves a plausible-looking artifact behind.
pub async fn download_release_file(
    edge_url: &str,
    manifest: &Manifest,
    file: &str,
    dest: &Path,
) -> anyhow::Result<()> {
    // From the feed the manifest came from: a beta's files are beta's.
    download_release_file_from(&manifest.channel.base(&release_base(edge_url)?), manifest, file, dest).await
}

/// [`download_release_file`] from the feed at `base`.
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

/// Run a freshly unpacked binary's `--version` before it can replace anything:
/// proves the payload is complete, executable on this machine, and the release
/// the manifest promised.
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

// ---------------------------------------------------------------------------
// Managed (symlink) installs — the daemon/VPS path and Linux desktop
// ---------------------------------------------------------------------------

/// Download + unpack the headless tarball into `version`'s directory under
/// `app_root` ([`managed_dir`]; idempotent —
/// an already-staged version is reused). Returns the versioned dir.
pub async fn stage_headless(
    edge_url: &str,
    manifest: &Manifest,
    app_root: &Path,
) -> anyhow::Result<PathBuf> {
    stage_headless_on(edge_url, manifest, app_root, on_cloud()).await
}

/// [`stage_headless`]; on a Cloud machine without [`CLOUD_UNUSED_FILES`].
async fn stage_headless_on(
    edge_url: &str,
    manifest: &Manifest,
    app_root: &Path,
    cloud: bool,
) -> anyhow::Result<PathBuf> {
    // Reject unsupported targets before creating a stage or making a request.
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
        // Tarball root is the versioned stage dir (see scripts/package-linux.sh);
        // strip it exactly as install.sh does.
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
            // Lost a race with another stager — the staged copy is equivalent.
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

/// Atomically repoint `app_root/current` at `version`'s directory (symlink to a temp
/// name, then rename over — never a window with no `current`).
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

/// How many versions older than `current` a managed install keeps once an update
/// has settled: one, to go back to by hand, except on a Cloud machine. Its disk
/// is copied back in on every wake, and everything on it is read in alongside
/// the engine that's starting, so each version kept (about 270 MB) slowed every
/// wake by seconds. Going back there is a reinstall, which downloads anyway.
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

/// Release files a Cloud machine never runs: none. (`zeron-engine` was here
/// until 2026-11-15, when `zeron headless` linked the engine. Since 0.3.0 the
/// release's `zeron` is the zgx app, whose `zeron headless` runs the
/// `zeron-engine` beside it: a machine without it never came online.)
pub const CLOUD_UNUSED_FILES: &[&str] = &[];

/// Remove [`CLOUD_UNUSED_FILES`] from the version folder `dir`.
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

/// On a Cloud machine, every installed version's unused files (the ones
/// installed before Cloud stopped unpacking them).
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

/// Remove what a managed install no longer needs from `app_root`: version folders
/// older than the one `current` names, past the newest `older_kept` of them;
/// `abandoned`, a version an update gave up on, unless it's `current`; and
/// downloads (`.stage-*`) whose process is gone. Never `current`, the folder this
/// executable runs from, a newer version (it may be one being staged), or
/// anything not named like a version. Returns the versions removed.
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
        // No working install to measure against: leave everything alone.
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
        // A symlink (`current` among them) is never a version's folder.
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
    // Linux is fine with a running image's file gone; macOS isn't (#1037).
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

/// `.stage-<version>-<pid>`, left by a download whose process is gone (a stop
/// mid-download kills it before it can clean up).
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

/// Runs just before this process asks to be restarted into another version
/// ([`restart_service`]): the engine leaves its stores in the form every
/// version reads (snapshot deltas folded in), so a stop that is cut short,
/// or a later move back to an older version, finds nothing it can't read.
/// The newest call wins.
pub fn set_before_restart(prepare: impl Fn() + Send + Sync + 'static) {
    *BEFORE_RESTART.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some(std::sync::Arc::new(prepare));
}

/// Runs what [`set_before_restart`] set, as [`restart_service`] does first,
/// without restarting anything. For tests.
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

/// This process is the desktop app's background engine, which no service
/// manager supervises: `restart` relaunches it (the replacement waits for
/// this one to let go of the data directory) and stops this one. With it set,
/// [`Updater::restart_when_superseded`] restarts into a newer installed
/// version once nothing is running, exactly as for an installed service.
pub fn set_managed_restart(restart: impl Fn() -> anyhow::Result<()> + Send + Sync + 'static) {
    let _ = MANAGED_RESTART.set(Box::new(restart));
}

type ManagedRestartReady = Box<dyn Fn() -> bool + Send + Sync>;
static MANAGED_RESTART_READY: std::sync::OnceLock<ManagedRestartReady> = std::sync::OnceLock::new();

/// When the background engine may restart into a newer installed version,
/// on top of nothing running (e.g. only while the app that starts it runs).
/// Checked on every pass, so a restart it holds back happens on a later one.
pub fn set_managed_restart_ready(ready: impl Fn() -> bool + Send + Sync + 'static) {
    let _ = MANAGED_RESTART_READY.set(Box::new(ready));
}

fn managed_restart_ready() -> bool {
    MANAGED_RESTART_READY.get().is_none_or(|ready| ready())
}

/// Whether this process is the engine service [`restart_service`] manages:
/// the desktop app's background engine ([`set_managed_restart`]); systemd
/// places a service in the `zeron.service` cgroup; launchd names the job in
/// `XPC_SERVICE_NAME`.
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

/// A Cloud machine's engine: a *system* unit the installer enables
/// (edge/src/cloud/install-script.ts), because enabled system units are what a
/// sandbox provider starts again on resume.
pub const CLOUD_SERVICE_UNIT: &str = "zeron-cloud.service";

/// The systemd unit this engine runs as. `ZERON_SERVICE_UNIT` names another, so
/// a test install beside a real one can never restart the real one. A Cloud
/// machine says so in its environment (`ZERON_DEVICE_PLATFORM=cloud`, written
/// by the installer on every machine, so machines already out there need no
/// reinstall).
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

/// Which service manager holds a unit, and so how to talk to it. Worked out
/// from the unit's name, because an update request names only that, and the
/// watchdog acting on one may run a version later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceScope {
    /// The login user's manager: `zeron daemon` and the curl|sh installer.
    User,
    /// The system manager: a Cloud machine, whose engine is an unprivileged
    /// user with passwordless sudo.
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

/// `systemctl` asking the unit's manager to do something.
pub fn systemctl_action(unit: &str) -> std::process::Command {
    match ServiceScope::of(unit) {
        ServiceScope::User => {
            let mut command = std::process::Command::new("systemctl");
            command.arg("--user");
            command
        }
        ServiceScope::System => {
            let mut command = std::process::Command::new("sudo");
            // Never wait on a password: nobody is there to type one.
            command.args(["-n", "systemctl"]);
            command
        }
    }
}

/// `systemctl` reading the unit's state, which takes no privilege.
pub fn systemctl_query(unit: &str) -> std::process::Command {
    let mut command = std::process::Command::new("systemctl");
    if ServiceScope::of(unit) == ServiceScope::User {
        command.arg("--user");
    }
    command
}

/// Restart the installed engine service (the same units `zeron daemon` and the
/// curl|sh installer manage). Called after a symlink swap so the running daemon
/// picks up the new binary. Only queues the restart: the caller may be the
/// service itself, which must stay responsive to the stop signal that follows.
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

/// Called from inside the unit, `systemctl` is in the cgroup being stopped and can
/// be killed by the very restart it asked for. Killed isn't refused: only an exit
/// status says it didn't work.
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

// ---------------------------------------------------------------------------
// macOS app-bundle installs — the desktop path
// ---------------------------------------------------------------------------

/// Download + unpack the app tarball into `{data_dir}/updates/<ver>/Zeron.app`
/// (idempotent). The bundle is unpacked beside its final name and renamed in
/// only after its binary answers with the expected version, so an interrupted
/// unpack can never be mistaken for a staged update. Returns the staged bundle.
pub async fn stage_mac_app(
    edge_url: &str,
    manifest: &Manifest,
    data_dir: &Path,
) -> anyhow::Result<PathBuf> {
    // Reject unsupported targets before creating a stage or making a request.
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

/// Staged bundles of other versions are dead weight (each is a whole app):
/// drop them whenever a new version stages.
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

/// Whether any process runs an executable from under `dir`. A bundle that's still
/// in use mustn't be deleted: with its image gone, AppleSystemPolicy rejects every
/// process it forks, thousands of times a minute (#1037). Can't tell: yes.
pub fn process_runs_from(dir: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let mut pids = vec![0 as libc::pid_t; 8192];
        let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: the buffer is `bytes` long; the call writes at most that.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if count <= 0 {
            return true;
        }
        let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        pids.iter().take(count as usize).filter(|pid| **pid > 0).any(|&pid| {
            // SAFETY: `path` is PROC_PIDPATHINFO_MAXSIZE bytes, as the call needs.
            let len =
                unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
            len > 0 && Path::new(std::ffi::OsStr::from_bytes(&path[..len as usize])).starts_with(&dir)
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = dir;
        false
    }
}

/// Bundles an update set aside (`.Zeron.app.old-…`) or left half-installed
/// (`.Zeron.app.new-…`), once nothing runs from them.
pub fn prune_retired_mac_bundles(bundle: &Path) {
    let (Some(parent), Some(name)) = (bundle.parent(), bundle.file_name()) else {
        return;
    };
    let name = name.to_string_lossy();
    let (old, new) = (format!(".{name}.old-"), format!(".{name}.new-"));
    // An update waiting to be tried needs its copy.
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

/// Exchange two bundles in one step: `incoming` becomes `bundle` and the old one
/// is left under the retired name. Nothing ever finds `bundle` missing.
pub(crate) fn swap_mac_bundles(incoming: &Path, bundle: &Path) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let c = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes());
        let (from, to) = (c(incoming)?, c(bundle)?);
        // SAFETY: both are NUL-terminated paths.
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } != 0 {
            return Err(std::io::Error::last_os_error()).context("swapping in the new app");
        }
        let parent = bundle.parent().context("app bundle has no parent directory")?;
        let name = bundle.file_name().context("app bundle has no name")?.to_string_lossy();
        let retired = parent.join(format!(".{name}.old-{}", std::process::id()));
        // If this is lost to a crash, it's tidied up under the name it has.
        let _ = std::fs::rename(incoming, &retired);
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (incoming, bundle);
        bail!("macOS app updates are not supported on {}", std::env::consts::OS)
    }
}

/// Swap the installed bundle for the staged one: `ditto` the staged copy next to
/// the target (metadata-preserving, cross-volume safe), then two renames — the
/// old bundle is restored if the second rename fails.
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
    // Not deleted: the background engine, this very app, or an update's trial may
    // still be running from it. Gone once nothing is (#1037).
    prune_retired_mac_bundles(bundle);
    Ok(())
}

/// Detached relauncher: waits for THIS process to exit, then runs `program`
/// (with `argument` unless empty). Launching before exit would race the
/// single-instance engine lock and the IPC port. Paths travel as positional
/// parameters, never spliced into the script. The caller quits after this.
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

// ---------------------------------------------------------------------------
// Background checker
// ---------------------------------------------------------------------------

/// What the checker reports (the engine's `UpdateStatus` stream, the desktop
/// strip). Version facts only — download/apply progress is owned by whoever
/// drives the update (UI or CLI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub current_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    /// Epoch ms of the last successful check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The channel the check followed (`stable` | `beta`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// `latest_version` exists but can't be installed here, and why (an
    /// older macOS; a beta's engine newer than stable's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// Installing `latest_version` leaves this build's channel and may go
    /// back a version (beta → stable).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switch: bool,
    /// How this copy is installed. Absent from older engines and from the
    /// desktop app's own checker: unknown, so don't guess.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<InstallMethod>,
    /// Whether another device can install the update (`ApplyUpdate`). Absent
    /// from older engines: they don't say. An older engine refuses
    /// `ApplyUpdate` itself when it can't, so treat absent as "try, and show
    /// its refusal", never as a promise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_apply_remotely: Option<bool>,
    /// Why it can't, in words for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cannot_apply_reason: Option<String>,
    /// What to run on the device instead, when there's a command for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_command: Option<String>,
    /// The latest update asked of this engine and how it went. Match its `id`
    /// with `ApplyUpdate`'s `updateId`: reconnecting doesn't say whether the
    /// update worked or went back. Absent from older engines, which only have
    /// `currentVersion` to go by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateReport>,
    /// On a macOS app install, the installed app's version, which is what
    /// `latestVersion` is compared with. It isn't `currentVersion` on a beta,
    /// whose engine is stable's. Absent elsewhere and from older engines.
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

/// Whether this engine could update itself before it starts work: it applies
/// updates itself, from a managed install, and something starts it again.
pub fn can_update_at_boot() -> bool {
    auto_update_enabled()
        && matches!(detect_install(), InstallKind::Managed { .. })
        && UpdateAbility::current().can_apply_remotely
}

/// `ZERON_AUTO_UPDATE=1|true|yes` — headless daemons apply updates themselves.
fn auto_update_enabled() -> bool {
    std::env::var("ZERON_AUTO_UPDATE")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

/// `ZERON_AUTO_UPDATE=0|false|no` — the desktop app then only reports: no
/// background download and no install on quit. Unset means on.
pub fn desktop_auto_update_enabled() -> bool {
    std::env::var("ZERON_AUTO_UPDATE")
        .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
        .unwrap_or(true)
}

/// "Nothing would be interrupted by a restart right now" — wired by the engine
/// to its live-run and open-terminal registries. `None` = no gate.
pub type QuiescentCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// Who runs the checker — decides what it may do beyond reporting.
enum Role {
    /// The engine: managed installs with `ZERON_AUTO_UPDATE` apply themselves,
    /// and a service daemon restarts into a binary someone else installed.
    Engine { quiescent: Option<QuiescentCheck> },
    /// The desktop app: report only — downloading and installing are UI
    /// decisions (see `crates/ui/src/app_update.rs`).
    Desktop,
}

/// Background release checker: polls `{edge}/releases` hourly on a wall-clock
/// schedule (so sleep/wake cannot stretch it), backs off on failure, and
/// publishes [`UpdateStatus`] over a watch channel. In the engine, managed
/// installs with `ZERON_AUTO_UPDATE` set stage + apply + service restart on
/// their own — but only in a quiet window: while `quiescent` reports activity,
/// the apply defers and re-probes every [`IDLE_RECHECK`].
#[derive(Clone)]
pub struct Updater {
    edge_url: String,
    role: Arc<Role>,
    /// The version releases are compared with: the engine's own, or the app's
    /// ([`app_version`]).
    version: Arc<str>,
    status_tx: Arc<watch::Sender<UpdateStatus>>,
    /// Wakes the loop; `forced` says whether the wake demands a check or only
    /// a fresh look at the wall clock.
    wake_tx: Arc<watch::Sender<u64>>,
    forced: Arc<AtomicBool>,
    /// Set by `zeron headless`: this process is the installed service and may
    /// restart itself into a newer installed binary.
    service: Arc<AtomicBool>,
    /// The OS's wake events reach the loop ([`Updater::follow_wakes`]): it
    /// sleeps straight to the next check rather than looking at the wall
    /// clock each [`SCHEDULE_TICK`] in case the machine slept meanwhile.
    follows_wakes: Arc<AtomicBool>,
    /// A newer installed binary is heard of as it is installed
    /// ([`Updater::follow_installs`]): a service needn't look each minute.
    follows_installs: Arc<AtomicBool>,
    /// A boot's update is under way ([`Updater::hold_background_updates`]).
    boot_update: Arc<AtomicBool>,
    /// Flips to true exactly once; the check loop selects against it so
    /// cancellation lands at any await point (no tokio-util in this crate).
    shutdown_tx: Arc<watch::Sender<bool>>,
    check_task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl Updater {
    /// Spawn the engine's check loop (must run on a tokio runtime).
    pub fn spawn(edge_url: String, quiescent: Option<QuiescentCheck>) -> Self {
        Self::spawn_role(edge_url, Role::Engine { quiescent })
    }

    /// Spawn the desktop app's report-only check loop (must run on a tokio
    /// runtime).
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
        // Subscribe before spawning so an immediate `check_now` cannot land
        // before the background task first polls and be lost behind the
        // initial delay.
        let wakes = updater.wake_tx.subscribe();
        let for_loop = updater.clone();
        let task = tokio::spawn(async move { for_loop.check_loop(wakes, initial_delay).await });
        *updater.check_task.lock().unwrap() = Some(task);
        updater
    }

    /// Stop the check loop and wait for it to exit — a replaced runtime must
    /// not keep polling `{edge}/releases` (or auto-applying) in the background.
    /// Idempotent, and callable from any clone.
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

    /// Check immediately, for example when authentication recovers after the
    /// process started offline.
    pub fn check_now(&self) {
        self.forced.store(true, Ordering::SeqCst);
        self.wake_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }

    /// Re-read the wall clock now (window activation, system wake): checks
    /// only if one is due, so frequent pokes cost nothing.
    pub fn poke(&self) {
        self.wake_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }

    /// The caller pokes ([`Updater::poke`]) as the installation changes
    /// (file-system events on it), so a service that restarts into a newer
    /// installed binary ([`Updater::restart_when_superseded`]) learns of one
    /// without looking each minute.
    pub fn follow_installs(&self) {
        self.follows_installs.store(true, Ordering::SeqCst);
        self.poke();
    }

    /// Look at the clock as the machine wakes (`wakes`: the system's wake
    /// events), so the loop needn't look each minute: a check that came due
    /// while it slept runs as it wakes, and otherwise the loop sleeps until
    /// the next one. A service that restarts into a newer installed binary
    /// still looks each minute unless its installs are heard of too
    /// ([`Updater::follow_installs`]).
    pub fn follow_wakes(&self, mut wakes: tokio::sync::broadcast::Receiver<()>) {
        self.follows_wakes.store(true, Ordering::SeqCst);
        let updater = self.clone();
        let mut shutdown = self.shutdown_tx.subscribe();
        tokio::spawn(async move {
            loop {
                let woke = tokio::select! {
                    // (Gone with the check loop.)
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

    /// Called by `zeron headless`: when this process is the installed engine
    /// service and something else installs a newer binary, restart into it at
    /// the next quiet moment. A hand-started `zeron headless` is left alone —
    /// restarting the service unit would start a second engine beside it.
    pub fn restart_when_superseded(&self) {
        if !running_as_installed_service() {
            return;
        }
        self.service.store(true, Ordering::SeqCst);
        self.poke();
    }

    /// One user-requested check, awaited: publishes the result like a
    /// scheduled check and returns it.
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
        // Shutdown must cut the loop at ANY await point — including mid
        // `check_once()` / `auto_apply_when_idle()` HTTP — so the whole body
        // races the flag rather than checking it between iterations.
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

    /// Sessions must never die to an update: pre-stage the download now
    /// (harmless while busy), wait for a quiet window (no live runs, no open
    /// terminals), then apply — which re-fetches the manifest (so a long defer
    /// lands on whatever is newest) and reuses the staged dir, keeping the
    /// idle→restart gap to well under a second.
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
            // `apply_inner` fetches and stages again so a long defer lands on
            // the newest release. Re-check quiescence immediately before the
            // symlink swap: work can begin while that network/disk I/O runs.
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
        // A macOS app's bundle carries the engine a switch must not go below, and
        // its own version is what releases are compared with: a beta's engine is
        // stable's, so by the engine's version a newer beta looks like nothing new.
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

    /// One check; returns false on fetch failure (retry sooner).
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

    /// The latest release is one this device already tried and went back from.
    /// Trying again on a timer would cut running chats off every hour for the
    /// same result; a person asking still can.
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

    /// An engine updating before it starts work ([`BootCheck`]) holds the
    /// background path off meanwhile: the two would stage over one another.
    pub fn hold_background_updates(&self, hold: bool) {
        self.boot_update.store(hold, Ordering::SeqCst);
        if !hold {
            self.poke();
        }
    }

    /// Is there anything to update to, before this engine starts work? Bound it
    /// from outside: this waits on the network.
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

    /// Download, verify and unpack `manifest`'s release, within `limit`.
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

    /// Record the update and ask for the restart that starts its trial. `Ok`
    /// means the restart was accepted, and this process is about to stop. A trial
    /// that hangs gives way after `trial_base`, then the old version answers.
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

    /// The restart was accepted and this process carried on regardless: this
    /// version goes on working, and the update's record mustn't start a trial
    /// under whatever it's doing by then.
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

    /// Publish the update's latest state, after something settled it.
    pub fn refresh_update_report(&self) {
        let update = channel::data_dir().and_then(transaction::report);
        let app_version = installed_app_version();
        self.status_tx.send_modify(|status| {
            status.update = update;
            status.current_version = self.version.to_string();
            status.app_version = app_version;
        });
    }

    /// Stage the newest release on THIS device and restart into a trial of it.
    /// The answer goes out first: the restart waits a moment so that it can.
    /// What became of the update is `UpdateStatus`'s `update`, under the id
    /// answered here.
    pub async fn apply(&self) -> anyhow::Result<AppliedUpdate> {
        self.apply_inner(false)
            .await?
            .ok_or_else(|| anyhow::anyhow!("update became busy before apply"))
    }

    /// `require_quiescent` is used by automatic updates. It deliberately checks
    /// after all network and staging I/O and directly before the destructive
    /// swap/restart boundary; `None` tells the caller to wait and try again.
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
        // Already on disk as `current`: there's nothing to try out, only to
        // restart into.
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

/// The installed macOS app's own version.
fn installed_app_version() -> Option<String> {
    match detect_install() {
        InstallKind::MacApp { bundle } => bundle_app_version(&bundle),
        _ => None,
    }
}

/// A release ready to try.
struct PreparedInstall {
    from: String,
    /// `None`: it's already what's installed.
    layout: Option<transaction::Layout>,
}

/// Whatever this kind of install needs done before anything stops. `None`: nothing
/// newer to install. A release that isn't installable here is an error, in words
/// for the person.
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
            // The engine's version isn't the app's (a beta carries stable's).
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
            // A staged copy and the one beside the installed app.
            if let Err(why) = transaction::ensure_room(data_dir, parent, download.saturating_mul(2)) {
                bail!(why);
            }
            let staged = stage_mac_app(edge_url, manifest, data_dir).await?;
            let name = bundle.file_name().context("app bundle has no name")?.to_string_lossy();
            let incoming = parent.join(format!(".{name}.new-{}", transaction::new_id()));
            // Everything that can fail about installing it happens here, with
            // nothing stopped: it's a plain copy, and then one atomic swap.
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

// ---------------------------------------------------------------------------
// Updating before starting work (a Cloud machine's boot)
// ---------------------------------------------------------------------------

/// What a boot found. `Skip` is a release not to try now.
#[derive(Debug, Clone, PartialEq)]
pub enum BootCheck {
    Current,
    Newer(Manifest),
    Skip { version: String, why: BootSkipReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootSkipReason {
    /// This device already ran that release and went back from it.
    WentBack,
    /// This device already tried to install it and couldn't.
    Failed,
    /// An attempt on an earlier boot failed recently: the background path keeps
    /// trying, without making every wake wait.
    TriedRecently,
    /// An update is still being settled.
    InProgress,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum BootVerdict {
    Current,
    Newer,
    Skip(BootSkipReason),
}

/// A release is tried at most once per [`BOOT_RETRY_AFTER`] from a boot, and never
/// again after going back from it: a bad release can't make a machine loop.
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

/// Why a boot on `current` wouldn't try `latest`, if it's newer and it wouldn't.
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

/// How long a boot leaves a release alone after failing to install it.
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

/// A boot couldn't install `version`: the next ones don't wait on it for a while.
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

/// A release on disk, ready to restart into.
#[derive(Debug)]
pub struct PreparedBootUpdate {
    version: String,
    from: String,
    /// `None`: it's already what's installed, and only needs a restart.
    layout: Option<transaction::Layout>,
}

/// [`prepare_install`], cut off at `limit`. It runs apart because unpacking blocks
/// its thread, which a timeout beside it couldn't interrupt. Cut off, it can't
/// finish later, and its partial stage is removed once it has really stopped.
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

/// What `ApplyUpdate` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedUpdate {
    pub version: String,
    /// `UpdateStatus`'s `update.id`, to find out how it went. Absent when the
    /// version was already installed and only needed a restart.
    pub update_id: Option<String>,
}

/// Everything before an update has to stop anything: refuse if there's no room,
/// then download, verify and unpack the release beside the running one.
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

/// What the feed says the release's download weighs, if it says.
async fn artifact_size(edge_url: &str, manifest: &Manifest, file: &str) -> Option<u64> {
    let base = manifest.channel.base(&release_base(edge_url).ok()?);
    let url = format!("{base}/{file}");
    let response = http_client().ok()?.head(&url).send().await.ok()?;
    response.status().is_success().then(|| response.content_length())?
}

/// Wall-clock check deadlines with failure backoff.
#[derive(Debug, Default)]
struct Schedule {
    /// `None` until the first check: due immediately.
    next_due: Option<SystemTime>,
    failures: usize,
}

/// The first check waits out `delay`. Only a forced check cuts it short: a poke
/// asks whether one is due, and `restart_when_superseded` pokes during every
/// installed engine's boot, which is what the delay is there to stay out of.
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
                // A deadline further out than any interval means the clock
                // jumped backwards; don't wait for it to catch up.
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

    /// Monotonic sleep until the next look at the clock: at most `most`
    /// ([`SCHEDULE_TICK`], unless the machine's wakes are heard).
    fn wait(&self, now: SystemTime, most: Duration) -> Duration {
        self.next_due
            .and_then(|due| due.duration_since(now).ok())
            .unwrap_or(Duration::ZERO)
            .clamp(Duration::from_secs(1), most.max(Duration::from_secs(1)))
    }
}

/// Restarts a service daemon into a newer binary that is already installed
/// (the desktop app swapped the bundle, `zeron update` flipped the symlink).
/// Waits for quiescence, and tries at most once per installed version so a
/// broken service manager cannot turn into a restart loop.
#[derive(Debug, Default)]
struct SupersededRestart {
    attempted: Option<String>,
    deferred_logged: bool,
    /// A newer installed version waits for quiet: looked at each minute
    /// until it restarts into it.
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

    /// A test install beside a real one names its own unit, and then the real
    /// one's cgroup isn't its own.
    #[test]
    fn the_service_is_recognised_by_its_own_unit_only() {
        let cgroups = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/zeron.service\n";
        assert!(in_service_cgroup(cgroups, "zeron.service"));
        assert!(!in_service_cgroup(cgroups, "zeron-test.service"));
    }

    /// Cloud runs a system unit of its own; every other install a user one.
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
        // Gone back only because the service was stopped mid-trial: tried again.
        let mut interrupted = transaction_of("2.0.0", "rolledBack");
        interrupted.interrupted = true;
        assert_eq!(verdict(Some(&interrupted), None), BootVerdict::Newer);
        // Going back from one release says nothing about the next.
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
        // An older update that went well doesn't get in the way.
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

    /// What a boot's look for a release costs: `fetch_latest`, client and all. Run by
    /// hand, with `ZERON_BENCH_EDGE` for a real feed (TLS, and the fallback when a
    /// feed has no manifest).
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

    /// Accepts connections and never answers.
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

        // Bytes that aren't what the feed promised.
        let (base, server) = serve_forever(b"truncated".to_vec()).await;
        assert!(install_release_within(&base, &manifest(&good), &app_root, &data, limit).await.is_err());
        server.abort();
        assert!(!app_root.join("9.9.9").exists());

        // Nothing there at all.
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

        // A poke (an installed engine's boot does this) doesn't end the wait.
        tx.send_modify(|epoch| *epoch += 1);
        let delay = Duration::from_millis(150);
        let started = std::time::Instant::now();
        wait_out_initial_delay(&mut rx, &forced, delay).await;
        assert!(started.elapsed() >= delay, "a poke ended it after {:?}", started.elapsed());

        // A forced check does, even one that landed before the wait began.
        forced.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        wait_out_initial_delay(&mut rx, &forced, Duration::from_secs(30)).await;
        assert!(started.elapsed() < Duration::from_secs(5));

        // And one arriving during it.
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

        // A test install's own unit wins, on Cloud too.
        assert_eq!(
            resolve_service_unit(Some("zeron-test.service"), Some("cloud")),
            "zeron-test.service"
        );
        assert_eq!(resolve_service_unit(Some("  "), None), "zeron.service");
    }

    /// Inside the unit, the restart kills the `systemctl` that asked for it.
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

        // No macOS headless release exists, whatever the old layout says.
        let old_mac_service = UpdateAbility::decide(&managed(), "macos", true, true, None);
        assert_eq!(old_mac_service.install, InstallMethod::Unmanaged);
        assert!(!old_mac_service.can_apply_remotely);

        let source = UpdateAbility::decide(&InstallKind::Unmanaged, "linux", false, false, None);
        assert_eq!(source.install, InstallMethod::Unmanaged);
        assert_eq!(source.manual_command.as_deref(), Some(LINUX_INSTALL_COMMAND));
        let mac_source = UpdateAbility::decide(&InstallKind::Unmanaged, "macos", false, false, None);
        assert_eq!(mac_source.manual_command, None);
    }

    /// An older engine's report has none of the fields; a newer engine's
    /// method this build doesn't know is `Unknown`, not a parse failure that
    /// would lose the whole report.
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

        // Reject an advertised oversized body before buffering it.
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

        // Enforce the same cap when Content-Length is absent.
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

        // Progressing bytes stay below the client's inactivity timeout but
        // must still obey the metadata operation's total deadline.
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
        // Garbage never counts as newer.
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
        // A path merely containing `.app` without the bundle layout is not a bundle.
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
        // Swap over an existing symlink.
        apply_headless(&app_root, "0.1.1").unwrap();
        assert_eq!(
            std::fs::read_link(app_root.join("current")).unwrap(),
            app_root.join("0.1.1")
        );
        // Unstaged version refuses.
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

    #[cfg(unix)]
    #[test]
    fn a_settled_install_keeps_current_and_the_one_before() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        versions_installed(&app_root, &["0.2.9", "0.2.10", "0.2.11", "0.2.12", "0.2.13"]);
        // Not versions, so not ours to judge.
        std::fs::create_dir_all(app_root.join("notes")).unwrap();
        std::fs::write(app_root.join("README"), "hi").unwrap();
        apply_headless(&app_root, "0.2.12").unwrap();

        let removed = prune_installed_versions(&app_root, 1, None);

        assert_eq!(removed.len(), 2, "{removed:?}");
        // 0.2.13 is newer than current: an update staged and waiting, kept.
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
        // Again: nothing more to do, and nothing breaks.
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
        // Named as abandoned while it's current (a reinstall since): kept.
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
        // `current` names a folder with no engine in it.
        std::fs::create_dir_all(app_root.join("0.2.12")).unwrap();
        std::os::unix::fs::symlink(app_root.join("0.2.12"), app_root.join("current")).unwrap();
        assert!(prune_installed_versions(&app_root, 0, None).is_empty());
        assert_eq!(folders(&app_root), ["0.2.10", "0.2.11", "0.2.12", "current"]);
    }

    /// `zeron headless` runs the `zeron-engine` beside it: a Cloud machine
    /// keeps it in every version (it once left it out, and never came online).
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
        // A pid that can't be running (above the kernel's pid_max ceiling).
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
        // A machine that slept through the deadline is due the moment it
        // looks at the clock again — no monotonic remainder to wait out.
        assert!(schedule.due(start + Duration::from_secs(9 * 60 * 60)));
        assert_eq!(schedule.wait(start, SCHEDULE_TICK), SCHEDULE_TICK);
        // Hearing the machine's wakes, it sleeps until the check is due.
        assert_eq!(schedule.wait(start, CHECK_INTERVAL), CHECK_INTERVAL);
        // A clock that jumped backwards does not postpone checks.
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
        // Same or older installed versions never restart.
        superseded.poll_installed("0.2.0", "0.2.0", || true, restart);
        superseded.poll_installed("0.1.9", "0.2.0", || true, restart);
        assert_eq!(restarts.get(), 0);
        // Busy: deferred, not attempted.
        superseded.poll_installed("0.2.1", "0.2.0", || false, restart);
        assert_eq!(restarts.get(), 0);
        // Quiet: exactly one attempt per installed version.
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
        // (What a numeric version on both would miss.)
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
        // Packaging names the engine it bundles.
        assert_eq!(plist_string(&plist, "ZeronEngineVersion").as_deref(), Some("0.3.1"));
        assert_eq!(plist_string("<plist></plist>", "CFBundleShortVersionString"), None);
    }

    #[test]
    fn a_bundle_s_engine_version_is_its_key_else_the_app_s() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("Zeron.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        let write = |body: &str| std::fs::write(bundle.join("Contents/Info.plist"), body).unwrap();
        // A beta: the app is 0.2.136-beta.1, its engine stable's 0.2.135. An
        // engine weighing the app's version would restart forever.
        write(
            "<plist><dict><key>CFBundleShortVersionString</key><string>0.2.136</string>\
             <key>ZeronEngineVersion</key><string>0.2.135</string></dict></plist>",
        );
        assert_eq!(bundle_engine_version(&bundle).as_deref(), Some("0.2.135"));
        let mac = InstallKind::MacApp { bundle: bundle.clone() };
        assert_eq!(installed_version(&mac).as_deref(), Some("0.2.135"));
        // A bundle from before the key.
        write("<plist><dict><key>CFBundleShortVersionString</key><string>0.2.134</string></dict></plist>");
        assert_eq!(bundle_engine_version(&bundle).as_deref(), Some("0.2.134"));
    }

    /// What a shipped engine reads from `current`: a beta's directory must not
    /// look like a newer engine, or it restarts into itself whenever it's idle.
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
        // Back on Stable it reads as ever.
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
        // Garbage never counts as newer.
        for bad in ["0.2.136-", "0.2.136-beta..1", "0.2.136+build", "beta", ""] {
            assert!(!version_newer(bad, "0.0.1"), "{bad}");
            assert!(parse_version(bad).is_none(), "{bad}");
        }
        // The numeric compare is unchanged.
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
        // Stable moved past the last beta: wait for the next one.
        assert_eq!(offer(&beta, "0.2.136", Channel::Beta, None, None), Offer::Current);
    }

    #[test]
    fn leaving_beta_installs_stable_even_when_older() {
        let stable = manifest_of("0.2.135", Channel::Stable);
        assert_eq!(offer_given(&stable, "0.2.136-beta.2", Channel::Stable, Some("0.2.135"), None, true), Offer::Switch);
        // A stable that caught up is simply newer.
        let caught_up = manifest_of("0.2.136", Channel::Stable);
        assert_eq!(offer_given(&caught_up, "0.2.136-beta.2", Channel::Stable, Some("0.2.135"), None, true), Offer::Newer);
    }

    /// 0.3.0, the first zgx stable, after 0.2.138 and the 0.2.139 betas: newer
    /// than all of them, by a shipped updater's rules as by these.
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

    /// An unpacked Linux tarball of a beta, run where it lies (unmanaged, so
    /// it reads stable), was offered the older stable. Without Stable chosen
    /// on record, a beta build is offered only what's newer.
    #[test]
    fn a_beta_never_goes_back_to_an_older_stable_unless_stable_was_chosen() {
        let older = manifest_of("0.2.138", Channel::Stable);
        assert_eq!(offer_given(&older, "0.2.139-beta.6", Channel::Stable, None, None, false), Offer::Current);
        assert_eq!(offer_given(&older, "0.2.139-beta.6", Channel::Stable, None, None, true), Offer::Switch);
        // Stable catching up is newer either way.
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
        // A manifest naming its engine is weighed by that.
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
        // A stable manifest has neither.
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
        // An external drive the user can write to updates in place.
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

    /// Serves `body` for every request until aborted.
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

    /// A headless tarball whose `zeron` reports `reported` from `--version`.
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

    /// The release carries `zeron-engine`, which `zeron headless` runs: a
    /// Cloud machine stages it as anywhere else does.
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
        // As scripts/package-zgx-macos.sh writes it.
        std::fs::write(
            contents.join("Info.plist"),
            "<plist><dict><key>CFBundleShortVersionString</key><string>0.2.137</string>\
             <key>ZeronEngineVersion</key><string>0.2.136</string>\
             <key>ZeronVersion</key><string>0.2.137-beta.16</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(bundle_app_version(dir.path()).as_deref(), Some("0.2.137-beta.16"));
        // A stable bundle has no `ZeronVersion`.
        std::fs::write(
            contents.join("Info.plist"),
            "<plist><dict><key>CFBundleShortVersionString</key><string>0.2.136</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(bundle_app_version(dir.path()).as_deref(), Some("0.2.136"));
    }

    #[test]
    fn windows_package_completeness_requires_intro_and_full_builtin_inventory() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir.path().join("beta/0.3.23");
        std::fs::create_dir_all(pkg.join("engine")).unwrap();
        std::fs::create_dir_all(pkg.join("ui")).unwrap();
        std::fs::create_dir_all(pkg.join("plugins-builtin/git")).unwrap();
        std::fs::write(pkg.join("engine/zeron.exe"), "engine").unwrap();
        // Only app.luau present (partial extraction missing intro.luau and consent scripts)
        std::fs::write(pkg.join("ui/app.luau"), "return {}").unwrap();
        std::fs::write(pkg.join("plugins-builtin/git/zeron-plugin.json"), r#"{"id":"git","entry":"init.luau"}"#).unwrap();
        std::fs::write(pkg.join("plugins-builtin/git/init.luau"), "return {}").unwrap();
        assert!(!bundled_ui_complete(&pkg.join("ui")));
        assert!(!windows_version_files_complete(&pkg));

        // Add remaining required UI entry scripts — still INCOMPLETE because
        // `github` and `parallax-scenes` are missing (partial extraction with only `git`).
        for f in REQUIRED_UI_FILES {
            std::fs::write(pkg.join("ui").join(f), "return {}").unwrap();
        }
        assert!(bundled_ui_complete(&pkg.join("ui")));
        assert!(!bundled_plugins_complete(&pkg.join("plugins-builtin")));
        assert!(!windows_version_files_complete(&pkg));

        // Add `github` half-extracted (missing init.luau) and `parallax-scenes` complete.
        std::fs::create_dir_all(pkg.join("plugins-builtin/github")).unwrap();
        std::fs::write(pkg.join("plugins-builtin/github/zeron-plugin.json"), r#"{"id":"github","entry":"init.luau"}"#).unwrap();
        std::fs::create_dir_all(pkg.join("plugins-builtin/parallax-scenes")).unwrap();
        std::fs::write(pkg.join("plugins-builtin/parallax-scenes/zeron-plugin.json"), r#"{"id":"parallax-scenes","entry":"init.luau"}"#).unwrap();
        std::fs::write(pkg.join("plugins-builtin/parallax-scenes/init.luau"), "return {}").unwrap();
        assert!(!bundled_plugins_complete(&pkg.join("plugins-builtin")));
        assert!(!windows_version_files_complete(&pkg));

        // Complete `github`: without `package-manifest.json`, legacy pre-manifest
        // validation passes for an older pre-manifest release, while strict
        // `windows_version_files_complete` rejects it so a damaged current
        // install missing both the manifest and an imported UI module triggers repair.
        std::fs::write(pkg.join("plugins-builtin/github/init.luau"), "return {}").unwrap();
        assert!(bundled_plugins_complete(&pkg.join("plugins-builtin")));
        assert!(verify_windows_version_files(&pkg, ManifestPolicy::AllowLegacy).is_ok());
        assert!(windows_version_files_complete_for_release(&pkg, "0.2.139", true));
        assert!(!windows_version_files_complete(&pkg));
        assert!(!windows_version_files_complete_for_release(&pkg, current_version(), true));
        assert!(!windows_version_files_complete_for_release(&pkg, "0.3.24", true));

        // An unlisted extra plugin folder in `plugins-builtin/` is REJECTED even under AllowLegacy.
        std::fs::create_dir_all(pkg.join("plugins-builtin/unlisted")).unwrap();
        std::fs::write(pkg.join("plugins-builtin/unlisted/zeron-plugin.json"), r#"{"id":"unlisted","entry":"init.luau"}"#).unwrap();
        std::fs::write(pkg.join("plugins-builtin/unlisted/init.luau"), "return {}").unwrap();
        assert!(!bundled_plugins_complete(&pkg.join("plugins-builtin")));
        assert!(verify_windows_version_files(&pkg, ManifestPolicy::AllowLegacy).is_err());
        std::fs::remove_dir_all(pkg.join("plugins-builtin/unlisted")).unwrap();
        assert!(verify_windows_version_files(&pkg, ManifestPolicy::AllowLegacy).is_ok());

        // Per-release `package-manifest.json` enforces ALL listed UI & plugin runtime files
        // AND SHA-256 digests (`builtins_sha256` is required and cannot be empty).
        std::fs::create_dir_all(pkg.join("ui/ds")).unwrap();
        std::fs::write(pkg.join("ui/ds/init.luau"), "return {}").unwrap();
        std::fs::write(pkg.join("plugins-builtin/git/repo.luau"), "return {}").unwrap();
        let sha = |rel: &str| sha256_real_file_hex(&pkg.join("plugins-builtin").join(rel)).unwrap();
        let valid_manifest = serde_json::json!({
            "engine_version": "0.3.24",
            "ui": ["app.luau", "intro.luau", "consent.luau", "template_consent.luau", "ds/init.luau"],
            "builtins": {
                "git": ["zeron-plugin.json", "init.luau", "repo.luau"],
                "github": ["zeron-plugin.json", "init.luau"],
                "parallax-scenes": ["zeron-plugin.json", "init.luau"]
            },
            "builtins_sha256": {
                "git": {
                    "zeron-plugin.json": sha("git/zeron-plugin.json"),
                    "init.luau": sha("git/init.luau"),
                    "repo.luau": sha("git/repo.luau")
                },
                "github": {
                    "zeron-plugin.json": sha("github/zeron-plugin.json"),
                    "init.luau": sha("github/init.luau")
                },
                "parallax-scenes": {
                    "zeron-plugin.json": sha("parallax-scenes/zeron-plugin.json"),
                    "init.luau": sha("parallax-scenes/init.luau")
                }
            }
        });
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), valid_manifest.to_string()).unwrap();
        assert!(windows_version_files_complete(&pkg));

        // Zero-byte `engine/zeron.exe` is REJECTED even when `package-manifest.json`
        // and every UI + built-in plugin file match.
        std::fs::write(pkg.join("engine/zeron.exe"), "").unwrap();
        assert!(!windows_version_files_complete(&pkg));
        std::fs::write(pkg.join("engine/zeron.exe"), "engine").unwrap();
        assert!(windows_version_files_complete(&pkg));

        // Zero-byte required UI entry scripts (`app.luau`, `intro.luau`, etc.)
        // are REJECTED even when `package-manifest.json` omits `ui_sha256` or
        // under `AllowLegacy`.
        std::fs::write(pkg.join("ui/app.luau"), "").unwrap();
        assert!(!bundled_ui_complete(&pkg.join("ui")));
        assert!(!windows_version_files_complete(&pkg));
        assert!(verify_windows_version_files(&pkg, ManifestPolicy::AllowLegacy).is_err());
        std::fs::write(pkg.join("ui/app.luau"), "return {}").unwrap();
        assert!(windows_version_files_complete(&pkg));

        // When `ui_sha256` is present in `package-manifest.json`, modified UI
        // files (including non-entry modules) and incomplete/invalid `ui_sha256`
        // maps are rejected while matching files pass.
        let mut with_ui_sha = valid_manifest.clone();
        let ui_sha = |rel: &str| sha256_real_file_hex(&pkg.join("ui").join(rel)).unwrap();
        with_ui_sha["ui_sha256"] = serde_json::json!({
            "app.luau": ui_sha("app.luau"),
            "intro.luau": ui_sha("intro.luau"),
            "consent.luau": ui_sha("consent.luau"),
            "template_consent.luau": ui_sha("template_consent.luau"),
            "ds/init.luau": ui_sha("ds/init.luau"),
        });
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), with_ui_sha.to_string()).unwrap();
        assert!(windows_version_files_complete(&pkg));
        std::fs::write(pkg.join("ui/ds/init.luau"), "return { corrupted = true }").unwrap();
        assert!(!windows_version_files_complete(&pkg));
        std::fs::write(pkg.join("ui/ds/init.luau"), "return {}").unwrap();
        assert!(windows_version_files_complete(&pkg));
        let mut bad_ui_sha = with_ui_sha.clone();
        bad_ui_sha["ui_sha256"] = serde_json::json!({});
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), bad_ui_sha.to_string()).unwrap();
        assert!(read_package_manifest(&pkg).is_err());
        assert!(!windows_version_files_complete(&pkg));
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), valid_manifest.to_string()).unwrap();
        assert!(windows_version_files_complete(&pkg));

        // When `engine_sha256` is present in `package-manifest.json`, a mismatched
        // `engine/zeron.exe` is rejected while the matching binary passes.
        let mut with_engine_sha = valid_manifest.clone();
        with_engine_sha["engine_sha256"] =
            serde_json::json!(sha256_real_file_hex(&pkg.join("engine/zeron.exe")).unwrap());
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), with_engine_sha.to_string()).unwrap();
        assert!(windows_version_files_complete(&pkg));
        std::fs::write(pkg.join("engine/zeron.exe"), "corrupt-engine").unwrap();
        assert!(!windows_version_files_complete(&pkg));
        std::fs::write(pkg.join("engine/zeron.exe"), "engine").unwrap();
        assert!(windows_version_files_complete(&pkg));
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), valid_manifest.to_string()).unwrap();

        // Explicitly empty `builtins_sha256: {}` is REJECTED (never disables digest checks).
        let mut empty_digests = valid_manifest.clone();
        empty_digests["builtins_sha256"] = serde_json::json!({});
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), empty_digests.to_string()).unwrap();
        assert!(read_package_manifest(&pkg).is_err());
        assert!(!windows_version_files_complete(&pkg));
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), valid_manifest.to_string()).unwrap();
        assert!(windows_version_files_complete(&pkg));

        // Missing boot-critical UI module fails completeness.
        std::fs::remove_file(pkg.join("ui/ds/init.luau")).unwrap();
        assert!(!windows_version_files_complete(&pkg));
        std::fs::write(pkg.join("ui/ds/init.luau"), "return {}").unwrap();

        // Missing boot-critical plugin module fails completeness.
        std::fs::remove_file(pkg.join("plugins-builtin/git/repo.luau")).unwrap();
        assert!(!windows_version_files_complete(&pkg));
        std::fs::write(pkg.join("plugins-builtin/git/repo.luau"), "return {}").unwrap();
        assert!(windows_version_files_complete(&pkg));

        // Extra unlisted built-in plugin fails manifest completeness.
        std::fs::create_dir_all(pkg.join("plugins-builtin/rogue")).unwrap();
        std::fs::write(pkg.join("plugins-builtin/rogue/zeron-plugin.json"), r#"{"id":"rogue","entry":"init.luau"}"#).unwrap();
        std::fs::write(pkg.join("plugins-builtin/rogue/init.luau"), "return {}").unwrap();
        assert!(!windows_version_files_complete(&pkg));
        std::fs::remove_dir_all(pkg.join("plugins-builtin/rogue")).unwrap();
        assert!(windows_version_files_complete(&pkg));

        // Extra unlisted file in `ui/` or inside a listed built-in fails bidirectional completeness.
        std::fs::write(pkg.join("ui/unlisted.luau"), "return {}").unwrap();
        assert!(!packaged_resources_complete(&pkg));
        assert!(!windows_version_files_complete(&pkg));
        std::fs::remove_file(pkg.join("ui/unlisted.luau")).unwrap();
        assert!(packaged_resources_complete(&pkg));

        std::fs::write(pkg.join("plugins-builtin/git/unlisted.luau"), "return {}").unwrap();
        assert!(!packaged_resources_complete(&pkg));
        assert!(!windows_version_files_complete(&pkg));
        std::fs::remove_file(pkg.join("plugins-builtin/git/unlisted.luau")).unwrap();
        assert!(packaged_resources_complete(&pkg));

        // Corrupted package-manifest.json fails closed.
        std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), "{not json").unwrap();
        assert!(!windows_version_files_complete(&pkg));

        // Symlinked intermediate `engine` directory is rejected even with a valid manifest.
        #[cfg(unix)]
        {
            std::fs::write(pkg.join(PACKAGE_MANIFEST_FILE), valid_manifest.to_string()).unwrap();
            assert!(windows_version_files_complete(&pkg));
            let real_engine = dir.path().join("real-engine");
            std::fs::create_dir_all(&real_engine).unwrap();
            std::fs::write(real_engine.join("zeron.exe"), "").unwrap();
            std::fs::remove_dir_all(pkg.join("engine")).unwrap();
            std::os::unix::fs::symlink(&real_engine, pkg.join("engine")).unwrap();
            assert!(!windows_version_files_complete(&pkg));

            // Restore a real `engine` dir, then replace `<install>/beta` itself
            // with a symlink pointing to an external directory holding the
            // complete version tree: startup/repair verification must reject it!
            std::fs::remove_file(pkg.join("engine")).unwrap();
            std::fs::create_dir_all(pkg.join("engine")).unwrap();
            std::fs::write(pkg.join("engine/zeron.exe"), "engine").unwrap();
            assert!(windows_version_files_complete(&pkg));
            let external_beta = dir.path().join("external-beta");
            std::fs::rename(dir.path().join("beta"), &external_beta).unwrap();
            std::os::unix::fs::symlink(&external_beta, dir.path().join("beta")).unwrap();
            assert!(
                !windows_version_files_complete(&pkg),
                "symlinked <install>/beta must be rejected even when target holds complete version files"
            );
            assert!(
                verify_windows_version_files(&pkg, ManifestPolicy::AllowLegacy).is_err(),
                "symlinked <install>/beta must also be rejected under AllowLegacy"
            );
        }
    }

    #[test]
    fn resolve_windows_install_root_prefers_canonical_exe_and_validated_trial() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("install");
        let alias = root.path().join("alias");
        let stage = install.join(".zeron-update-1");
        let decoy = root.path().join("decoy");
        let decoy_stage = decoy.join(".zeron-update-decoy");
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::create_dir_all(&alias).unwrap();
        std::fs::create_dir_all(&decoy_stage).unwrap();
        std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
        std::fs::write(stage.join("version"), "0.3.24\n").unwrap();
        std::fs::write(decoy.join("zeron-update.json"), "{}").unwrap();
        std::fs::write(decoy_stage.join("version"), "0.3.24\n").unwrap();

        let install_exe = install.join("zeron.exe");
        let alias_exe = alias.join("zeron.exe");
        let staged_exe = stage.join("zeron.exe");
        let decoy_staged_alias = decoy_stage.join("zeron.exe");
        std::fs::write(&install_exe, "").unwrap();
        std::fs::write(&alias_exe, "").unwrap();
        std::fs::write(&staged_exe, "").unwrap();
        std::fs::write(&decoy_staged_alias, "").unwrap();

        // Alias invocation resolves to canonical install root, never alias dir.
        assert_eq!(
            resolve_windows_install_root(&alias_exe, Some(&install_exe), None, Some("0.3.24")),
            Some(install.clone())
        );
        // Raw staging alias inside a valid-looking decoy staging dir CANNOT override
        // a canonical executable in the real installation.
        assert_eq!(
            resolve_windows_install_root(
                &decoy_staged_alias,
                Some(&install_exe),
                Some(decoy.as_os_str()),
                Some("0.3.24")
            ),
            Some(install.clone())
        );
        // Verified staged trial resolves to its managed install root.
        assert_eq!(
            resolve_windows_install_root(
                &alias_exe,
                Some(&staged_exe),
                Some(install.as_os_str()),
                Some("0.3.24")
            ),
            Some(install.clone())
        );
    }

    #[test]
    fn validated_windows_trial_install_dir_rejects_untrusted_env_values() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("install");
        let evil = root.path().join("evil");
        let stage = install.join(".zeron-update-abc");
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::create_dir_all(&evil).unwrap();
        std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
        std::fs::write(evil.join("zeron-update.json"), "{}").unwrap();
        std::fs::write(stage.join("version"), "0.3.24\n").unwrap();

        let staged_exe = stage.join("zeron.exe");
        let installed_exe = install.join("zeron.exe");
        std::fs::write(&staged_exe, "").unwrap();
        std::fs::write(&installed_exe, "").unwrap();

        // Valid staged trial matching target version is accepted.
        assert_eq!(
            validated_windows_trial_install_dir(&staged_exe, Some(install.as_os_str()), Some("0.3.24")),
            Some(install.clone())
        );
        // Wrong version is rejected.
        assert_eq!(
            validated_windows_trial_install_dir(&staged_exe, Some(install.as_os_str()), Some("0.3.23")),
            None
        );
        // Empty or relative env values are rejected.
        assert_eq!(
            validated_windows_trial_install_dir(&staged_exe, Some(std::ffi::OsStr::new("")), Some("0.3.24")),
            None
        );
        assert_eq!(
            validated_windows_trial_install_dir(&staged_exe, Some(std::ffi::OsStr::new("relative/dir")), Some("0.3.24")),
            None
        );
        // Pointing ZERON_INSTALLED_AT at a different directory than the stage's parent is rejected.
        assert_eq!(
            validated_windows_trial_install_dir(&staged_exe, Some(evil.as_os_str()), Some("0.3.24")),
            None
        );
        // A normal installed exe cannot be redirected by ZERON_INSTALLED_AT.
        assert_eq!(
            validated_windows_trial_install_dir(&installed_exe, Some(evil.as_os_str()), Some("0.3.24")),
            None
        );

        // Beta staged trials carry `app_version()` (e.g. `0.3.23-beta.4`) in
        // `.zeron-update-*/version`, which differs from workspace `current_version()`.
        std::fs::write(stage.join("version"), "0.3.23-beta.4\n").unwrap();
        assert_eq!(
            validated_windows_trial_install_dir(
                &staged_exe,
                Some(install.as_os_str()),
                Some("0.3.23-beta.4")
            ),
            Some(install.clone())
        );
        assert_eq!(
            validated_windows_trial_install_dir(
                &staged_exe,
                Some(install.as_os_str()),
                Some("0.3.23")
            ),
            None
        );
    }

    #[test]
    fn packaged_resources_complete_verifies_builtins_sha256_digests() {
        let root = tempfile::tempdir().unwrap();
        let ui = root.path().join("ui");
        std::fs::create_dir_all(&ui).unwrap();
        for f in REQUIRED_UI_FILES {
            std::fs::write(ui.join(f), "return {}").unwrap();
        }
        let mut builtins = serde_json::Map::new();
        let mut builtins_sha256 = serde_json::Map::new();
        for id in REQUIRED_BUILTIN_PLUGINS {
            let dir = root.path().join("plugins-builtin").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let manifest_path = dir.join("zeron-plugin.json");
            let init_path = dir.join("init.luau");
            std::fs::write(&manifest_path, format!(r#"{{"id":"{id}","entry":"init.luau"}}"#)).unwrap();
            std::fs::write(&init_path, "return {}").unwrap();
            builtins.insert((*id).to_owned(), serde_json::json!(["init.luau", "zeron-plugin.json"]));
            builtins_sha256.insert(
                (*id).to_owned(),
                serde_json::json!({
                    "init.luau": sha256_real_file_hex(&init_path).unwrap(),
                    "zeron-plugin.json": sha256_real_file_hex(&manifest_path).unwrap(),
                }),
            );
        }
        let manifest_file = root.path().join(PACKAGE_MANIFEST_FILE);
        let valid_manifest = serde_json::json!({
            "engine_version": "0.3.24",
            "ui": REQUIRED_UI_FILES,
            "builtins": builtins,
            "builtins_sha256": builtins_sha256,
        });
        std::fs::write(&manifest_file, valid_manifest.to_string()).unwrap();
        assert!(packaged_resources_complete(root.path()));

        // In-place edit of a built-in script fails digest verification immediately.
        let git_init = root.path().join("plugins-builtin/git/init.luau");
        std::fs::write(&git_init, "return 'tampered'").unwrap();
        assert!(!packaged_resources_complete(root.path()));
        std::fs::write(&git_init, "return {}").unwrap();
        assert!(packaged_resources_complete(root.path()));

        // Malformed hex digest in builtins_sha256 is rejected by read_package_manifest.
        let mut bad_hex = valid_manifest.clone();
        bad_hex["builtins_sha256"]["git"]["init.luau"] = serde_json::json!("not-hex");
        std::fs::write(&manifest_file, bad_hex.to_string()).unwrap();
        assert!(read_package_manifest(root.path()).is_err());
        assert!(!packaged_resources_complete(root.path()));

        // Mismatched file key-set between builtins and builtins_sha256 is rejected.
        let mut missing_key = valid_manifest.clone();
        missing_key["builtins_sha256"]["git"]
            .as_object_mut()
            .unwrap()
            .remove("init.luau");
        std::fs::write(&manifest_file, missing_key.to_string()).unwrap();
        assert!(read_package_manifest(root.path()).is_err());
        assert!(!packaged_resources_complete(root.path()));

        // Transient permission error on a child file classifies as Transient, not Integrity.
        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::write(&manifest_file, valid_manifest.to_string()).unwrap();
            assert!(packaged_resources_complete(root.path()));
            let orig_mode = std::fs::metadata(&git_init).unwrap().permissions().mode();
            std::fs::set_permissions(&git_init, std::fs::Permissions::from_mode(0o000)).unwrap();
            let err = verify_packaged_resources(root.path(), ManifestPolicy::Required).unwrap_err();
            std::fs::set_permissions(&git_init, std::fs::Permissions::from_mode(orig_mode))
                .unwrap();
            assert!(
                matches!(err, PackageVerifyError::Transient(_)),
                "unreadable child file should classify as Transient, got: {err:?}"
            );
        }
    }

    #[test]
    fn windows_legacy_predicate_and_unpacked_package_completeness() {
        // Pre-manifest eligibility (`<= 0.3.24` AND `< running`):
        // strictly older zgx releases (like 0.3.22 on 0.3.23, 0.3.23 on 0.3.24,
        // or 0.3.24 on 0.3.25) may lack `package-manifest.json`, while current,
        // newer (including stable 0.3.24 vs running 0.3.24-beta.2), and
        // post-0.3.24 releases require it.
        assert!(!is_supported_pre_manifest_windows_release("0.3.23", "0.3.23"));
        assert!(!is_supported_pre_manifest_windows_release("0.3.23", "0.3.23-beta.2"));
        assert!(!is_supported_pre_manifest_windows_release("0.3.24", "0.3.23"));
        assert!(!is_supported_pre_manifest_windows_release("0.3.24", "0.3.24"));
        assert!(!is_supported_pre_manifest_windows_release("0.3.24", "0.3.24-beta.2"));
        assert!(!is_supported_pre_manifest_windows_release("0.3.25", "0.3.26"));
        assert!(is_supported_pre_manifest_windows_release("0.3.22", "0.3.23"));
        assert!(is_supported_pre_manifest_windows_release("0.3.23-beta.1", "0.3.23"));
        assert!(is_supported_pre_manifest_windows_release("0.3.23", "0.3.24"));
        assert!(is_supported_pre_manifest_windows_release("0.3.23", "0.3.24-beta.1"));
        assert!(is_supported_pre_manifest_windows_release("0.3.24", "0.3.25"));
        assert!(is_supported_pre_manifest_windows_release("0.3.24", "0.3.25-beta.1"));
        assert!(is_supported_pre_manifest_windows_release("0.2.139", "0.3.23"));

        // Pre-zgx eligibility (omitting `beta/` completely): ONLY strictly older
        // non-prerelease `< 0.3.0` releases. `0.3.22` shipped `beta/0.3.22`, so it
        // must NEVER qualify to omit `beta/`.
        assert!(!is_supported_pre_zgx_windows_release("0.3.22", "0.3.23"));
        assert!(!is_supported_pre_zgx_windows_release("0.3.0", "0.3.23"));
        assert!(!is_supported_pre_zgx_windows_release("0.2.137-beta.6", "0.3.23"));
        assert!(!is_supported_pre_zgx_windows_release("0.2.139", "0.2.139"));
        assert!(is_supported_pre_zgx_windows_release("0.2.139", "0.3.23"));
        assert!(is_supported_pre_zgx_windows_release("0.2.138", "0.3.23"));

        // An unpacked ZIP with only zeron.exe (no `beta/` folder) is rejected for
        // `0.3.22` (an older zgx release!), `0.3.23`, and `0.3.24`, and accepted
        // ONLY for strictly older pre-zgx stable releases (`< 0.3.0`, e.g. `0.2.139`).
        let unpacked = tempfile::tempdir().unwrap();
        std::fs::write(unpacked.path().join("zeron.exe"), "").unwrap();
        assert!(!windows_unpacked_package_complete(unpacked.path(), "0.3.22", "0.3.23"));
        assert!(!windows_unpacked_package_complete(unpacked.path(), "0.3.23", "0.3.23"));
        assert!(!windows_unpacked_package_complete(unpacked.path(), "0.3.23", "0.3.23-beta.2"));
        assert!(!windows_unpacked_package_complete(unpacked.path(), "0.3.24", "0.3.23"));
        assert!(windows_unpacked_package_complete(unpacked.path(), "0.2.139", "0.3.23"));

        // Pre-manifest legacy beta\<ver>\ without package-manifest.json is rejected
        // when candidate >= running (0.3.23 from 0.3.23-beta.2), accepted when older (0.3.23 from 0.3.24).
        let legacy_ver = unpacked.path().join("beta/0.3.24");
        std::fs::create_dir_all(legacy_ver.join("engine")).unwrap();
        std::fs::write(legacy_ver.join("engine/zeron.exe"), "engine").unwrap();
        std::fs::create_dir_all(legacy_ver.join("ui")).unwrap();
        for f in REQUIRED_UI_FILES {
            std::fs::write(legacy_ver.join("ui").join(f), "return {}").unwrap();
        }
        for id in REQUIRED_BUILTIN_PLUGINS {
            let p = legacy_ver.join("plugins-builtin").join(id);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("zeron-plugin.json"), format!(r#"{{"id":"{id}","entry":"init.luau"}}"#)).unwrap();
            std::fs::write(p.join("init.luau"), "return {}").unwrap();
        }
        assert!(!windows_version_files_complete_for_release_from(
            &legacy_ver,
            "0.3.24",
            "0.3.24-beta.2",
            true,
        ));
        assert!(!windows_unpacked_package_complete(unpacked.path(), "0.3.24", "0.3.24-beta.2"));
        assert!(windows_version_files_complete_for_release_from(
            &legacy_ver,
            "0.3.24",
            "0.3.25",
            true,
        ));
        assert!(windows_unpacked_package_complete(unpacked.path(), "0.3.24", "0.3.25"));
        // Zero-byte `engine/zeron.exe` must be rejected even when UI/built-ins
        // (and manifest, if present) are otherwise complete.
        std::fs::write(legacy_ver.join("engine/zeron.exe"), "").unwrap();
        assert!(
            !windows_version_files_complete_for_release_from(&legacy_ver, "0.3.24", "0.3.25", true),
            "zero-byte engine/zeron.exe must be rejected"
        );
        std::fs::write(legacy_ver.join("engine/zeron.exe"), "engine").unwrap();
    }

    #[test]
    fn best_effort_builtin_ids_extracts_keys_from_partially_invalid_manifest() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(PACKAGE_MANIFEST_FILE),
            serde_json::json!({
                "engine_version": "0.3.23",
                "ui": REQUIRED_UI_FILES,
                "builtins": {
                    "git": ["init.luau"],
                    "extra-release-plugin": ["init.luau"],
                    "../bad": ["init.luau"],
                },
                "builtins_sha256": {},
            })
            .to_string(),
        )
        .unwrap();
        // Strict reader rejects the manifest because builtins_sha256 is incomplete.
        assert!(read_package_manifest_checked(root.path()).is_err());
        // Best-effort ID extractor still recovers valid built-in IDs for reservation.
        assert_eq!(
            read_package_manifest_builtin_ids_best_effort(root.path()),
            vec!["extra-release-plugin".to_string(), "git".to_string()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn bundle_engine_version_checked_preserves_transient_read_error() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        use std::os::unix::fs::PermissionsExt as _;
        let bundle = tempfile::tempdir().unwrap();
        let contents = bundle.path().join("Contents");
        std::fs::create_dir_all(&contents).unwrap();
        let plist = contents.join("Info.plist");
        std::fs::write(
            &plist,
            "<plist><dict><key>ZeronEngineVersion</key><string>0.3.23</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(
            bundle_engine_version_checked(bundle.path()).unwrap().as_deref(),
            Some("0.3.23")
        );
        let orig = std::fs::metadata(&plist).unwrap().permissions().mode();
        std::fs::set_permissions(&plist, std::fs::Permissions::from_mode(0o000)).unwrap();
        let err = bundle_engine_version_checked(bundle.path()).unwrap_err();
        std::fs::set_permissions(&plist, std::fs::Permissions::from_mode(orig)).unwrap();
        assert!(
            matches!(err, PackageVerifyError::Transient(_)),
            "unreadable Info.plist should be Transient, got: {err:?}"
        );
    }

    #[test]
    fn windows_apply_stage_requires_valid_version_and_distinguishes_single_exe_from_packaged() {
        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join(".zeron-update-test");
        std::fs::create_dir_all(&stage).unwrap();
        let staged_exe = stage.join("zeron.exe");
        std::fs::write(&staged_exe, "").unwrap();

        let write_complete_ver = |root: &Path, ver: &str| {
            std::fs::create_dir_all(root.join("engine")).unwrap();
            std::fs::write(root.join("engine/zeron.exe"), "engine").unwrap();
            std::fs::create_dir_all(root.join("ui")).unwrap();
            for f in REQUIRED_UI_FILES {
                std::fs::write(root.join("ui").join(f), "return {}").unwrap();
            }
            let mut builtins = serde_json::Map::new();
            let mut builtins_sha256 = serde_json::Map::new();
            for id in REQUIRED_BUILTIN_PLUGINS {
                let p = root.join("plugins-builtin").join(id);
                std::fs::create_dir_all(&p).unwrap();
                let mp = p.join("zeron-plugin.json");
                let ip = p.join("init.luau");
                std::fs::write(&mp, format!(r#"{{"id":"{id}","entry":"init.luau"}}"#)).unwrap();
                std::fs::write(&ip, "return {}").unwrap();
                builtins.insert((*id).to_owned(), serde_json::json!(["init.luau", "zeron-plugin.json"]));
                builtins_sha256.insert(
                    (*id).to_owned(),
                    serde_json::json!({
                        "init.luau": sha256_real_file_hex(&ip).unwrap(),
                        "zeron-plugin.json": sha256_real_file_hex(&mp).unwrap(),
                    }),
                );
            }
            std::fs::write(
                root.join(PACKAGE_MANIFEST_FILE),
                serde_json::json!({
                    "engine_version": ver,
                    "ui": REQUIRED_UI_FILES,
                    "builtins": builtins,
                    "builtins_sha256": builtins_sha256,
                })
                .to_string(),
            )
            .unwrap();
        };

        // 1. Missing `version` sidecar is rejected before moving anything.
        assert!(validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24")).is_err());
        assert!(validate_windows_apply_stage(&staged_exe, false, "0.3.23", Some("0.3.24")).is_err());

        // 2. Invalid `version` sidecar is rejected.
        std::fs::write(stage.join("version"), "../evil\n").unwrap();
        assert!(validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24")).is_err());

        // 3. Unreadable `version` sidecar is rejected (Unix non-root).
        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt as _;
            let vpath = stage.join("version");
            std::fs::write(&vpath, "0.3.24\n").unwrap();
            let orig = std::fs::metadata(&vpath).unwrap().permissions().mode();
            std::fs::set_permissions(&vpath, std::fs::Permissions::from_mode(0o000)).unwrap();
            let res = validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24"));
            std::fs::set_permissions(&vpath, std::fs::Permissions::from_mode(orig)).unwrap();
            assert!(res.is_err(), "unreadable version sidecar must fail apply validation");
        }

        // 4. Single-executable update to a newer stable release succeeds on a non-zgx install,
        //    and is rejected on a zgx install or when probed exe version disagrees.
        std::fs::write(stage.join("version"), "0.3.24\n").unwrap();
        std::fs::write(stage.join(WINDOWS_STAGE_KIND_FILE), WindowsStageKind::SingleExe.as_str())
            .unwrap();
        assert_eq!(
            validate_windows_apply_stage(&staged_exe, false, "0.3.23", Some("0.3.24")).unwrap(),
            ("0.3.24".to_string(), WindowsStageKind::SingleExe)
        );
        assert!(
            validate_windows_apply_stage(&staged_exe, false, "0.3.23", Some("0.3.23")).is_err(),
            "mismatched probed executable version must fail apply validation"
        );
        assert!(
            validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24")).is_err(),
            "single-exe stage must not replace a packaged zgx install"
        );

        // 5. Packaged stage must contain a COMPLETE `package/beta/<version>` matching the sidecar
        //    AND matching the probed executable version. Changing only the sidecar to `0.3.23` on
        //    a staged `0.3.24` package fails both checks before moving anything.
        std::fs::write(stage.join(WINDOWS_STAGE_KIND_FILE), WindowsStageKind::Packaged.as_str())
            .unwrap();
        assert!(validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24")).is_err());
        write_complete_ver(&stage.join("package/beta/0.3.24"), "0.3.24");
        assert_eq!(
            validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24")).unwrap(),
            ("0.3.24".to_string(), WindowsStageKind::Packaged)
        );
        // Tamper ONLY the `version` sidecar to `0.3.23`: rejected even if probed_exe_version is
        // None (missing `package/beta/0.3.23`) AND when probed_exe_version is `Some("0.3.24")`.
        std::fs::write(stage.join("version"), "0.3.23\n").unwrap();
        assert!(validate_windows_apply_stage(&staged_exe, true, "0.3.23", None).is_err());
        assert!(validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24")).is_err());

        // 6. Legacy-packaged stage omitting `beta/` is REJECTED for zgx release `0.3.22` (and
        //    `0.3.24`), and accepted ONLY for strictly older pre-zgx stable releases (`< 0.3.0`).
        std::fs::remove_dir_all(stage.join("package")).unwrap();
        std::fs::write(
            stage.join(WINDOWS_STAGE_KIND_FILE),
            WindowsStageKind::LegacyPackaged.as_str(),
        )
        .unwrap();
        std::fs::write(stage.join("version"), "0.3.24\n").unwrap();
        assert!(validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.24")).is_err());
        std::fs::write(stage.join("version"), "0.3.22\n").unwrap();
        assert!(
            validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.3.22")).is_err(),
            "0.3.22 shipped beta/0.3.22 and must NEVER be accepted as LegacyPackaged"
        );
        std::fs::write(stage.join("version"), "0.2.139\n").unwrap();
        assert_eq!(
            validate_windows_apply_stage(&staged_exe, true, "0.3.23", Some("0.2.139")).unwrap(),
            ("0.2.139".to_string(), WindowsStageKind::LegacyPackaged)
        );
    }

    #[test]
    fn package_manifest_rejects_dotfiles_in_builtins_while_allowing_ui_dotfiles() {
        let root = tempfile::tempdir().unwrap();
        let ui = root.path().join("ui");
        std::fs::create_dir_all(ui.join("templates/zeron-v2")).unwrap();
        for f in REQUIRED_UI_FILES {
            std::fs::write(ui.join(f), "return {}").unwrap();
        }
        std::fs::write(ui.join(".luaurc"), "{}").unwrap();
        std::fs::write(ui.join("templates/zeron-v2/.base.json"), "{}").unwrap();

        let mut builtins = serde_json::Map::new();
        let mut builtins_sha256 = serde_json::Map::new();
        for id in REQUIRED_BUILTIN_PLUGINS {
            let dir = root.path().join("plugins-builtin").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let mp = dir.join("zeron-plugin.json");
            let ip = dir.join("init.luau");
            std::fs::write(&mp, format!(r#"{{"id":"{id}","entry":"init.luau"}}"#)).unwrap();
            std::fs::write(&ip, "return {}").unwrap();
            builtins.insert((*id).to_owned(), serde_json::json!(["init.luau", "zeron-plugin.json"]));
            builtins_sha256.insert(
                (*id).to_owned(),
                serde_json::json!({
                    "init.luau": sha256_real_file_hex(&ip).unwrap(),
                    "zeron-plugin.json": sha256_real_file_hex(&mp).unwrap(),
                }),
            );
        }
        let mut ui_list: Vec<&str> = REQUIRED_UI_FILES.to_vec();
        ui_list.push(".luaurc");
        ui_list.push("templates/zeron-v2/.base.json");

        let manifest_path = root.path().join(PACKAGE_MANIFEST_FILE);
        std::fs::write(
            &manifest_path,
            serde_json::json!({
                "engine_version": "0.3.23",
                "ui": ui_list,
                "builtins": builtins,
                "builtins_sha256": builtins_sha256,
            })
            .to_string(),
        )
        .unwrap();
        assert!(packaged_resources_complete(root.path()));

        // Adding a nested dotfile (`sub/.editorconfig`) inside a built-in is rejected
        // both when listed in the manifest and when present unlisted on disk.
        let dotfile = root.path().join("plugins-builtin/git/sub/.editorconfig");
        std::fs::create_dir_all(dotfile.parent().unwrap()).unwrap();
        std::fs::write(&dotfile, "root = true\n").unwrap();
        assert!(!packaged_resources_complete(root.path()));

        builtins["git"] = serde_json::json!(["init.luau", "sub/.editorconfig", "zeron-plugin.json"]);
        builtins_sha256["git"]["sub/.editorconfig"] =
            serde_json::json!(sha256_real_file_hex(&dotfile).unwrap());
        std::fs::write(
            &manifest_path,
            serde_json::json!({
                "engine_version": "0.3.23",
                "ui": ui_list,
                "builtins": builtins,
                "builtins_sha256": builtins_sha256,
            })
            .to_string(),
        )
        .unwrap();
        assert!(
            read_package_manifest_checked(root.path()).is_err(),
            "builtins manifest must reject nested dotfile paths to match engine inspection"
        );
        assert!(!packaged_resources_complete(root.path()));
    }

    #[test]
    fn dir_files_match_checked_distinguishes_integrity_from_transient_and_incoming_errors() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("existing");
        let incoming = dir.path().join("incoming");
        std::fs::create_dir_all(existing.join("ui")).unwrap();
        std::fs::create_dir_all(incoming.join("ui")).unwrap();
        std::fs::write(existing.join("ui/app.luau"), "return { v = 1 }").unwrap();
        std::fs::write(incoming.join("ui/app.luau"), "return { v = 1 }").unwrap();

        assert_eq!(dir_files_match_checked(&existing, &incoming), Ok(true));

        // Truncated or altered existing file returns Ok(false), signaling replacement.
        std::fs::write(existing.join("ui/app.luau"), "").unwrap();
        assert_eq!(dir_files_match_checked(&existing, &incoming), Ok(false));
        std::fs::write(existing.join("ui/app.luau"), "return { v = 2 }").unwrap();
        assert_eq!(dir_files_match_checked(&existing, &incoming), Ok(false));
        std::fs::write(existing.join("ui/app.luau"), "return { v = 1 }").unwrap();

        // Missing or extra file in existing returns Ok(false).
        std::fs::write(existing.join("ui/extra.luau"), "return {}").unwrap();
        assert_eq!(dir_files_match_checked(&existing, &incoming), Ok(false));
        std::fs::remove_file(existing.join("ui/extra.luau")).unwrap();
        assert_eq!(dir_files_match_checked(&existing, &incoming), Ok(true));

        // Any incoming integrity failure (e.g. missing directory or symlink) returns Err
        // so callers never delete a healthy destination on a damaged source.
        assert!(matches!(
            dir_files_match_checked(&existing, &dir.path().join("missing-incoming")),
            Err(PackageVerifyError::Integrity(_))
        ));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            // Symlink in existing returns Ok(false), while symlink in incoming returns Err(Integrity).
            let target_file = dir.path().join("outside.luau");
            std::fs::write(&target_file, "return { v = 1 }").unwrap();
            std::fs::remove_file(existing.join("ui/app.luau")).unwrap();
            std::os::unix::fs::symlink(&target_file, existing.join("ui/app.luau")).unwrap();
            assert_eq!(dir_files_match_checked(&existing, &incoming), Ok(false));
            std::fs::remove_file(existing.join("ui/app.luau")).unwrap();
            std::fs::write(existing.join("ui/app.luau"), "return { v = 1 }").unwrap();

            std::fs::remove_file(incoming.join("ui/app.luau")).unwrap();
            std::os::unix::fs::symlink(&target_file, incoming.join("ui/app.luau")).unwrap();
            assert!(matches!(
                dir_files_match_checked(&existing, &incoming),
                Err(PackageVerifyError::Integrity(_))
            ));
            std::fs::remove_file(incoming.join("ui/app.luau")).unwrap();
            std::fs::write(incoming.join("ui/app.luau"), "return { v = 1 }").unwrap();

            // Transient permission error on either existing OR incoming returns Err(Transient)
            // (skipped if running as root where mode 000 is still readable).
            if unsafe { libc::geteuid() } != 0 {
                let existing_app = existing.join("ui/app.luau");
                std::fs::set_permissions(&existing_app, std::fs::Permissions::from_mode(0o000))
                    .unwrap();
                let res = dir_files_match_checked(&existing, &incoming);
                std::fs::set_permissions(&existing_app, std::fs::Permissions::from_mode(0o644))
                    .unwrap();
                assert!(
                    matches!(res, Err(PackageVerifyError::Transient(_))),
                    "transient read error on existing must propagate, got {res:?}"
                );

                let incoming_app = incoming.join("ui/app.luau");
                std::fs::set_permissions(&incoming_app, std::fs::Permissions::from_mode(0o000))
                    .unwrap();
                let res = dir_files_match_checked(&existing, &incoming);
                std::fs::set_permissions(&incoming_app, std::fs::Permissions::from_mode(0o644))
                    .unwrap();
                assert!(
                    matches!(res, Err(PackageVerifyError::Transient(_))),
                    "transient read error on incoming must propagate, got {res:?}"
                );

                // Finding #10: An early digest difference OR inventory mismatch
                // on `existing` MUST NOT short-circuit before reading every
                // remaining file in `incoming` (late unreadable files must
                // still propagate `Err(Transient)`!).
                std::fs::write(existing.join("ui/a_early.luau"), "return { old = 1 }").unwrap();
                std::fs::write(incoming.join("ui/a_early.luau"), "return { new = 2 }").unwrap();
                let late_incoming = incoming.join("ui/z_late.luau");
                std::fs::write(&late_incoming, "return { late = true }").unwrap();
                std::fs::write(existing.join("ui/z_late.luau"), "return { late = true }").unwrap();
                std::fs::set_permissions(&late_incoming, std::fs::Permissions::from_mode(0o000))
                    .unwrap();
                let res_digest_diff = dir_files_match_checked(&existing, &incoming);
                // Also remove `z_late.luau` from `existing` to force an inventory mismatch!
                std::fs::remove_file(existing.join("ui/z_late.luau")).unwrap();
                let res_inv_diff = dir_files_match_checked(&existing, &incoming);
                std::fs::set_permissions(&late_incoming, std::fs::Permissions::from_mode(0o644))
                    .unwrap();
                assert!(
                    matches!(res_digest_diff, Err(PackageVerifyError::Transient(_))),
                    "early digest mismatch must NOT hide later unreadable incoming file: {res_digest_diff:?}"
                );
                assert!(
                    matches!(res_inv_diff, Err(PackageVerifyError::Transient(_))),
                    "inventory mismatch must NOT hide later unreadable incoming file: {res_inv_diff:?}"
                );
            }
        }
    }
}
