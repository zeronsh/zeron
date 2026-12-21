use std::ffi::{OsStr, OsString};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::HarnessError;
use crate::process::Stdio;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NpmPin {
    pub name: &'static str,
    pub version: &'static str,
}

impl NpmPin {
    pub(crate) fn parse(pin: &'static str) -> Self {
        match pin.rfind('@') {
            Some(at) if at > 0 => Self {
                name: &pin[..at],
                version: &pin[at + 1..],
            },
            _ => Self {
                name: pin,
                version: "latest",
            },
        }
    }

    fn spec(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    fn dir_name(&self) -> String {
        self.name.trim_start_matches('@').replace('/', "__")
    }
}

pub(crate) const OK_MARKER: &str = ".zeron-install-ok";
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);

pub(crate) fn adapters_root() -> Option<PathBuf> {
    adapters_root_with(
        &|key| std::env::var_os(key),
        crate::executable::Platform::current(),
    )
}

fn adapters_root_with(
    env: &impl Fn(&str) -> Option<OsString>,
    platform: crate::executable::Platform,
) -> Option<PathBuf> {
    let value = |key| {
        env(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = value("ZERON_ADAPTERS_DIR") {
        return Some(dir);
    }
    if let Some(dir) = value("ZERON_DATA_DIR") {
        return Some(dir.join("adapters"));
    }
    if platform == crate::executable::Platform::Windows {
        value("LOCALAPPDATA")
            .map(|dir| dir.join("Zeron").join("adapters"))
            .or_else(|| {
                value("USERPROFILE").map(|home| {
                    home.join("AppData")
                        .join("Local")
                        .join("Zeron")
                        .join("adapters")
                })
            })
    } else {
        value("HOME").map(|home| home.join(".zeron").join("adapters"))
    }
}

fn install_dir_in(root: &Path, pin: &NpmPin) -> PathBuf {
    root.join(pin.dir_name()).join(pin.version)
}

fn install_dir(pin: &NpmPin) -> Option<PathBuf> {
    adapters_root().map(|root| install_dir_in(&root, pin))
}

pub(crate) fn bin_entry(dir: &Path, pin: &NpmPin, bin_name: &str) -> Option<PathBuf> {
    let pkg_dir = dir.join("node_modules").join(pin.name);
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(pkg_dir.join("package.json")).ok()?).ok()?;
    let rel = match manifest.get("bin")? {
        serde_json::Value::String(entry) => entry.clone(),
        serde_json::Value::Object(map) => map
            .get(bin_name)
            .or_else(|| map.values().next())
            .and_then(|v| v.as_str())
            .map(str::to_owned)?,
        _ => return None,
    };
    let entry = pkg_dir.join(rel);
    entry.is_file().then_some(entry)
}

pub(crate) fn installed_entry(pin: &NpmPin, bin_name: &str) -> Option<PathBuf> {
    let root = adapters_root()?;
    installed_entry_in(&root, pin, bin_name)
}

fn installed_entry_in(root: &Path, pin: &NpmPin, bin_name: &str) -> Option<PathBuf> {
    let dir = install_dir_in(root, pin);
    if !dir.join(OK_MARKER).is_file() {
        return None;
    }
    bin_entry(&dir, pin, bin_name)
}

fn npm_cli_for_node(node: &Path) -> Option<PathBuf> {
    let cli = node
        .parent()?
        .join("node_modules")
        .join("npm")
        .join("bin")
        .join("npm-cli.js");
    cli.is_file().then_some(cli)
}

fn find_npm_with(
    env: &impl Fn(&str) -> Option<OsString>,
    login_shell_path: Option<OsString>,
    platform: crate::executable::Platform,
) -> Option<PathBuf> {
    if platform == crate::executable::Platform::Windows {
        let node = crate::executable::find_on_paths_matching_with(
            "node",
            Vec::new(),
            env,
            login_shell_path,
            platform,
            |node| npm_cli_for_node(node).is_some(),
        )?;
        npm_cli_for_node(&node)
    } else {
        crate::executable::find_on_paths_with("npm", Vec::new(), env, login_shell_path, platform)
    }
}

pub(crate) fn find_npm() -> Option<PathBuf> {
    if let Some(dir) = crate::preferred_node_dir() {
        let npm = dir.join(if cfg!(windows) { "npm.cmd" } else { "npm" });
        if npm.is_file() {
            return Some(npm);
        }
    }
    find_npm_with(
        &|key| std::env::var_os(key),
        crate::shell_env::user_path(),
        crate::executable::Platform::current(),
    )
}

fn node_sibling_for_npm(npm: &Path, platform: crate::executable::Platform) -> Option<PathBuf> {
    if platform == crate::executable::Platform::Windows {
        npm.parent()?
            .parent()?
            .parent()?
            .parent()
            .map(|root| root.join("node.exe"))
            .filter(|node| node.is_file())
    } else {
        npm.parent()
            .map(|dir| dir.join("node"))
            .filter(|node| node.is_file())
    }
}

fn is_native_executable(entry: &Path) -> Result<bool, HarnessError> {
    const MAX_PE_HEADER_OFFSET: u64 = 1024 * 1024;
    let mut file = std::fs::File::open(entry)?;
    let mut head = [0_u8; 4];
    let count = file.read(&mut head)?;
    let head = &head[..count];
    if head.starts_with(b"\x7fELF")
        || [
            [0xfe, 0xed, 0xfa, 0xce],
            [0xce, 0xfa, 0xed, 0xfe],
            [0xfe, 0xed, 0xfa, 0xcf],
            [0xcf, 0xfa, 0xed, 0xfe],
            [0xca, 0xfe, 0xba, 0xbe],
            [0xbe, 0xba, 0xfe, 0xca],
        ]
        .iter()
        .any(|magic| head.starts_with(magic))
    {
        return Ok(true);
    }
    if !head.starts_with(b"MZ") {
        return Ok(false);
    }

    file.seek(SeekFrom::Start(0x3c))?;
    let mut offset = [0_u8; 4];
    if file.read(&mut offset)? != offset.len() {
        return Ok(false);
    }
    let offset = u32::from_le_bytes(offset) as u64;
    let length = file.metadata()?.len();
    if offset > MAX_PE_HEADER_OFFSET || offset.saturating_add(4) > length {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut signature = [0_u8; 4];
    Ok(file.read(&mut signature)? == signature.len() && signature == *b"PE\0\0")
}

pub(crate) fn launch_for_entry(entry: &Path) -> Result<(PathBuf, Vec<String>), HarnessError> {
    launch_for_entry_with_node(entry, None)
}

fn launch_for_entry_with_node(
    entry: &Path,
    supplied_node: Option<PathBuf>,
) -> Result<(PathBuf, Vec<String>), HarnessError> {
    if entry
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        })
    {
        return Err(HarnessError::Install(format!(
            "managed adapter entry {} is a Windows batch wrapper; install a package exposing a JavaScript entry or native .exe instead",
            entry.display()
        )));
    }
    if is_native_executable(entry)? {
        return Ok((entry.to_path_buf(), Vec::new()));
    }

    let platform = crate::executable::Platform::current();
    let sibling = find_npm().and_then(|npm| node_sibling_for_npm(&npm, platform));
    let preferred = crate::preferred_node_dir()
        .map(|dir| dir.join(if platform == crate::executable::Platform::Windows { "node.exe" } else { "node" }))
        .filter(|node| node.is_file());
    let first = supplied_node
        .clone()
        .or(preferred)
        .or(sibling.clone())
        .or_else(|| crate::executable::find_on_paths("node", Vec::new()));
    let node = match entry.parent().and_then(required_node) {
        None => first,
        Some(minimum) => {
            let mut candidates: Vec<PathBuf> = supplied_node.into_iter().chain(sibling).chain(first).collect();
            let name = if platform == crate::executable::Platform::Windows { "node.exe" } else { "node" };
            candidates.extend(
                crate::executable::node_manager_bins()
                    .into_iter()
                    .map(|dir| dir.join(name))
                    .filter(|node| node.is_file()),
            );
            let mut seen = std::collections::HashSet::new();
            candidates.retain(|node| seen.insert(node.clone()));
            let found: Vec<(PathBuf, Option<NodeVersion>)> =
                candidates.iter().map(|node| (node.clone(), node_version(node))).collect();
            match found.iter().find(|(_, version)| version.is_some_and(|v| v >= minimum)) {
                Some((node, _)) => Some(node.clone()),
                None if found.is_empty() => None,
                None => {
                    let had: Vec<String> = found
                        .iter()
                        .filter_map(|(_, v)| v.map(|(a, b, c)| format!("v{a}.{b}.{c}")))
                        .collect();
                    return Err(HarnessError::NotInstalled(format!(
                        "Node {}.{}.{} or newer (required by {}; found {})",
                        minimum.0,
                        minimum.1,
                        minimum.2,
                        entry.display(),
                        if had.is_empty() { "none that runs".into() } else { had.join(", ") }
                    )));
                }
            }
        }
    };
    let node = node.ok_or_else(|| {
        HarnessError::NotInstalled(
            "node (required to run the agent's npm-distributed ACP adapter; \
             searched PATH, the login shell's PATH, and fnm/nvm/volta/pnpm/bun \
             install dirs)"
                .into(),
        )
    })?;
    Ok((node, vec![entry.display().to_string()]))
}

type NodeVersion = (u64, u64, u64);

fn engines_minimum(range: &str) -> Option<NodeVersion> {
    range
        .split("||")
        .map(|alternative| {
            let alternative = alternative.trim();
            if alternative.starts_with('<') {
                return None;
            }
            let rest = alternative.trim_start_matches(|c: char| matches!(c, '>' | '=' | '^' | '~'));
            let first = rest.split_whitespace().next()?;
            let number = first.trim_start_matches('v');
            if number.is_empty() {
                return None;
            }
            let mut parts = number.split('.').map(|p| p.parse::<u64>().ok());
            let major = parts.next()??;
            let minor = parts.next().flatten().unwrap_or(0);
            let patch = parts.next().flatten().unwrap_or(0);
            Some((major, minor, patch))
        })
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .min()
}

fn required_node(dir: &Path) -> Option<NodeVersion> {
    let read = |path: &Path| -> Option<serde_json::Value> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    };
    let manifest = read(&dir.join("package.json"))?;
    let dependencies = manifest.get("dependencies")?.as_object()?;
    dependencies
        .keys()
        .filter_map(|name| {
            let package = read(&dir.join("node_modules").join(name).join("package.json"))?;
            engines_minimum(package.get("engines")?.get("node")?.as_str()?)
        })
        .max()
}

pub(crate) fn node_version(node: &Path) -> Option<NodeVersion> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, Option<NodeVersion>>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(known) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(node) {
        return *known;
    }
    let mut cmd = std::process::Command::new(node);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let version = cmd
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| engines_minimum(String::from_utf8_lossy(&out.stdout).trim()));
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(node.to_path_buf(), version);
    version
}

fn describe_npm_exit(status: Option<std::process::ExitStatus>) -> String {
    let base = crate::describe_exit(status);
    let hint = match status.and_then(|s| s.code()) {
        Some(254) => Some("ENOENT — a file or directory npm needed is missing"),
        Some(243) => Some("EACCES — permission denied, often a root-owned or unwritable npm dir"),
        Some(226) => Some("EROFS — read-only filesystem"),
        _ => None,
    };
    match hint {
        Some(hint) => format!("{base}, {hint}"),
        None => base,
    }
}

pub(crate) fn install_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

const RENAME_RETRIES: u32 = 20;
const RENAME_RETRY_DELAY: Duration = Duration::from_millis(100);

pub(crate) async fn rename_into_place(from: &Path, to: &Path) -> std::io::Result<()> {
    rename_retrying(from, to, crate::executable::Platform::current()).await
}

async fn rename_retrying(
    from: &Path,
    to: &Path,
    platform: crate::executable::Platform,
) -> std::io::Result<()> {
    let mut retries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error)
                if platform == crate::executable::Platform::Windows
                    && retries < RENAME_RETRIES
                    && windows_handle_busy(&error)
                    && !to.exists() =>
            {
                retries += 1;
                tokio::time::sleep(RENAME_RETRY_DELAY).await;
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn windows_handle_busy(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

pub(crate) async fn ensure_installed(
    pin: NpmPin,
    bin_name: &str,
    display_name: &str,
) -> Result<PathBuf, HarnessError> {
    if let Some(entry) = installed_entry(&pin, bin_name) {
        return Ok(entry);
    }
    let _guard = install_lock().lock().await;
    if let Some(entry) = installed_entry(&pin, bin_name) {
        return Ok(entry);
    }

    let Some(npm) = find_npm() else {
        return Err(HarnessError::NotInstalled(format!(
            "npm (required to install the {display_name} ACP adapter {}; searched \
             PATH, the login shell's PATH, and fnm/nvm/volta/pnpm/bun install dirs)",
            pin.spec()
        )));
    };
    let root = adapters_root().ok_or_else(|| {
        HarnessError::Install("cannot locate a platform data directory for managed adapters".into())
    })?;
    let final_dir = install_dir_in(&root, &pin);
    let tmp_dir = root.join(format!(
        ".tmp-{}-{}-{}",
        pin.dir_name(),
        pin.version,
        std::process::id()
    ));
    let cache_dir = root.join(".npm-cache");
    let install = install_into(&npm, &pin, &tmp_dir, &cache_dir, display_name, false).await;
    if let Err(e) = install {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(e);
    }
    if bin_entry(&tmp_dir, &pin, bin_name).is_none() {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(HarnessError::Install(format!(
            "npm install {} completed but the package has no runnable bin entry",
            pin.spec()
        )));
    }
    std::fs::write(tmp_dir.join(OK_MARKER), pin.version)?;
    if let Some(parent) = final_dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if rename_into_place(&tmp_dir, &final_dir).await.is_err() {
        if installed_entry(&pin, bin_name).is_none() {
            let _ = std::fs::remove_dir_all(&final_dir);
            rename_into_place(&tmp_dir, &final_dir).await?;
        } else {
            let _ = std::fs::remove_dir_all(&tmp_dir);
        }
    }
    installed_entry(&pin, bin_name).ok_or_else(|| {
        HarnessError::Install(format!(
            "install of {} finished but its bin entry did not resolve",
            pin.spec()
        ))
    })
}

pub(crate) fn installed_shim(pin: &NpmPin, shim_name: &str, contents: &str) -> Option<PathBuf> {
    let dir = install_dir(pin)?;
    if !dir.join(OK_MARKER).exists() {
        return None;
    }
    materialize_shim(&dir, shim_name, contents).ok()
}

fn materialize_shim(dir: &Path, name: &str, contents: &str) -> std::io::Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(contents.as_bytes()));
    let name = Path::new(name);
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let extension = name.extension().unwrap_or_default().to_string_lossy();
    let shim = dir.join(format!("{stem}-{digest}.{extension}"));
    if std::fs::read(&shim).ok().as_deref() == Some(contents.as_bytes()) {
        return Ok(shim);
    }
    let temporary = dir.join(format!(".shim-{}", uuid::Uuid::new_v4()));
    std::fs::write(&temporary, contents)?;
    if let Err(error) = std::fs::rename(&temporary, &shim) {
        let _ = std::fs::remove_file(&temporary);
        if std::fs::read(&shim).ok().as_deref() != Some(contents.as_bytes()) {
            return Err(error);
        }
    }
    Ok(shim)
}

pub(crate) async fn ensure_installed_shim(
    pin: NpmPin,
    display_name: &str,
    shim_name: &str,
    contents: &str,
) -> Result<PathBuf, HarnessError> {
    if let Some(shim) = installed_shim(&pin, shim_name, contents) {
        return Ok(shim);
    }
    let _guard = install_lock().lock().await;
    if let Some(shim) = installed_shim(&pin, shim_name, contents) {
        return Ok(shim);
    }

    let Some(npm) = find_npm() else {
        return Err(HarnessError::NotInstalled(format!(
            "npm (required to install the {display_name} SDK {}; searched \
             PATH, the login shell's PATH, and fnm/nvm/volta/pnpm/bun install dirs)",
            pin.spec()
        )));
    };
    let root = adapters_root().ok_or_else(|| {
        HarnessError::Install("cannot locate a platform data directory for managed adapters".into())
    })?;
    let final_dir = install_dir_in(&root, &pin);
    let tmp_dir = root.join(format!(
        ".tmp-{}-{}-{}",
        pin.dir_name(),
        pin.version,
        std::process::id()
    ));
    let cache_dir = root.join(".npm-cache");
    let install = install_into(&npm, &pin, &tmp_dir, &cache_dir, display_name, false).await;
    if let Err(e) = install {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(e);
    }
    materialize_shim(&tmp_dir, shim_name, contents)?;
    std::fs::write(tmp_dir.join(OK_MARKER), pin.version)?;
    if let Some(parent) = final_dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if rename_into_place(&tmp_dir, &final_dir).await.is_err() {
        if !final_dir.join(OK_MARKER).exists() {
            let _ = std::fs::remove_dir_all(&final_dir);
            rename_into_place(&tmp_dir, &final_dir).await?;
        } else {
            let _ = std::fs::remove_dir_all(&tmp_dir);
        }
    }
    installed_shim(&pin, shim_name, contents).ok_or_else(|| {
        HarnessError::Install(format!(
            "install of {} finished but its shim did not resolve",
            pin.spec()
        ))
    })
}

fn npm_install_plan(
    npm: &Path,
    pin: &NpmPin,
    cache_dir: &Path,
    platform: crate::executable::Platform,
    ignore_scripts: bool,
) -> Result<(PathBuf, Vec<OsString>), HarnessError> {
    let (program, mut args) = if platform == crate::executable::Platform::Windows {
        let node = node_sibling_for_npm(npm, platform).ok_or_else(|| {
            HarnessError::NotInstalled(format!(
                "node.exe beside the discovered npm CLI {}",
                npm.display()
            ))
        })?;
        (node, vec![npm.as_os_str().to_owned()])
    } else {
        (npm.to_path_buf(), Vec::new())
    };
    args.extend(
        [
            "install",
            "--no-audit",
            "--no-fund",
            "--no-progress",
            "--loglevel=error",
            "--include=optional",
            "--cache",
        ]
        .into_iter()
        .map(OsString::from),
    );
    args.push(cache_dir.as_os_str().to_owned());
    if ignore_scripts {
        args.push(OsString::from("--ignore-scripts"));
    }
    args.push(OsString::from(pin.spec()));
    Ok((program, args))
}

pub(crate) async fn install_into(
    npm: &Path,
    pin: &NpmPin,
    tmp_dir: &Path,
    cache_dir: &Path,
    display_name: &str,
    ignore_scripts: bool,
) -> Result<(), HarnessError> {
    let _ = std::fs::remove_dir_all(tmp_dir);
    std::fs::create_dir_all(tmp_dir)?;
    std::fs::create_dir_all(cache_dir)?;
    std::fs::write(tmp_dir.join("package.json"), "{\"private\":true}\n")?;
    tracing::info!(
        target: "zeron_harness::adapter_install",
        package = %pin.spec(),
        dir = %tmp_dir.display(),
        "installing ACP adapter"
    );
    let (program, args) =
        npm_install_plan(npm, pin, cache_dir, crate::executable::Platform::current(), ignore_scripts)?;
    let mut cmd = crate::process::Command::new(&program);
    cmd.args(args)
        .current_dir(tmp_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::compose_child_path(&mut cmd, &program);
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let drain = async {
        use tokio::io::AsyncReadExt;
        let mut out = String::new();
        let mut err = String::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_string(&mut out).await;
        }
        if let Some(mut s) = stderr {
            let _ = s.read_to_string(&mut err).await;
        }
        (out, err)
    };
    let ((out, err), status) =
        match tokio::time::timeout(INSTALL_TIMEOUT, async { tokio::join!(drain, child.wait()) })
            .await
        {
            Ok((streams, status)) => (streams, status),
            Err(_) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(HarnessError::Install(format!(
                    "npm install of the {display_name} adapter ({}) timed out after {} minutes — \
                 check your network and npm registry configuration",
                    pin.spec(),
                    INSTALL_TIMEOUT.as_secs() / 60
                )));
            }
        };
    let status = status?;
    if status.success() {
        return Ok(());
    }
    let mut output = err.trim().to_owned();
    if output.is_empty() {
        output = out.trim().to_owned();
    }
    let tail: String = if output.len() > 1200 {
        format!("…{}", &output[output.len() - 1200..])
    } else {
        output
    };
    let exit = describe_npm_exit(Some(status));
    Err(HarnessError::Install(if tail.is_empty() {
        format!(
            "npm install of the {display_name} adapter ({}) failed silently ({exit}); \
             npm's own cache or config is likely broken — try `npm cache verify` \
             or reinstalling node/npm",
            pin.spec()
        )
    } else {
        format!(
            "npm install of the {display_name} adapter ({}) failed ({exit}): {tail}",
            pin.spec()
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_ranges_read_as_their_lowest_node() {
        assert_eq!(engines_minimum(">=22.13"), Some((22, 13, 0)));
        assert_eq!(engines_minimum(">= 22.13.1"), Some((22, 13, 1)));
        assert_eq!(engines_minimum(">=22.13.1"), Some((22, 13, 1)));
        assert_eq!(engines_minimum("^20.19.0 || >=22.12.0"), Some((20, 19, 0)));
        assert_eq!(engines_minimum("22.x"), Some((22, 0, 0)));
        assert_eq!(engines_minimum("v20.20.2"), Some((20, 20, 2)));
        assert_eq!(engines_minimum("<18"), None);
        assert_eq!(engines_minimum("*"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_package_needing_a_newer_node_runs_on_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("pkg__sdk").join("1.0.0");
        std::fs::create_dir_all(install.join("node_modules/@pkg/sdk")).unwrap();
        std::fs::write(install.join("package.json"), r#"{"dependencies":{"@pkg/sdk":"1.0.0"}}"#).unwrap();
        std::fs::write(
            install.join("node_modules/@pkg/sdk/package.json"),
            r#"{"name":"@pkg/sdk","engines":{"node":">=22.13"}}"#,
        )
        .unwrap();
        let entry = install.join("shim.mjs");
        std::fs::write(&entry, "// js").unwrap();
        assert_eq!(required_node(&install), Some((22, 13, 0)));
        let fake = |name: &str, version: &str| {
            let node = dir.path().join(name);
            std::fs::write(&node, format!("#!/bin/sh\necho {version}\n")).unwrap();
            std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
            node
        };
        let old = fake("node20", "v20.20.2");
        match launch_for_entry_with_node(&entry, Some(old.clone())) {
            Err(HarnessError::NotInstalled(message)) => {
                assert!(message.contains("Node 22.13.0 or newer"), "{message}");
                assert!(message.contains("v20.20.2"), "{message}");
            }
            Ok((node, _)) => assert_ne!(node, old),
            Err(other) => panic!("{other:?}"),
        }
        let new = fake("node22", "v22.23.2");
        assert_eq!(launch_for_entry_with_node(&entry, Some(new.clone())).unwrap().0, new);
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join("package.json"), r#"{"dependencies":{}}"#).unwrap();
        std::fs::write(plain.join("shim.mjs"), "// js").unwrap();
        assert_eq!(launch_for_entry_with_node(&plain.join("shim.mjs"), Some(old.clone())).unwrap().0, old);
    }

    use std::collections::HashMap;

    #[test]
    fn windows_sharing_errors_are_the_retryable_ones() {
        for code in [5, 32, 33] {
            assert!(windows_handle_busy(&std::io::Error::from_raw_os_error(
                code
            )));
        }
        for code in [2, 3, 183] {
            assert!(!windows_handle_busy(&std::io::Error::from_raw_os_error(
                code
            )));
        }
        assert!(!windows_handle_busy(&std::io::Error::other("busy")));
    }

    #[tokio::test]
    async fn install_rename_moves_into_place_and_fails_fast_when_not_busy() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join(".tmp-x"), dir.path().join("x"));
        std::fs::create_dir(&from).unwrap();
        rename_retrying(&from, &to, crate::executable::Platform::Windows)
            .await
            .unwrap();
        assert!(to.is_dir() && !from.exists());
        let started = std::time::Instant::now();
        assert!(
            rename_retrying(&from, &to, crate::executable::Platform::Windows)
                .await
                .is_err()
        );
        assert!(started.elapsed() < RENAME_RETRY_DELAY);
    }

    fn env(values: &[(&str, OsString)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let values: HashMap<String, OsString> = values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect();
        move |key| values.get(key).cloned()
    }

    #[test]
    fn pin_parses_scoped_and_bare_names() {
        let pin = NpmPin::parse("@agentclientprotocol/codex-acp@1.1.14");
        assert_eq!(pin.name, "@agentclientprotocol/codex-acp");
        assert_eq!(pin.version, "1.1.14");
        assert_eq!(pin.dir_name(), "agentclientprotocol__codex-acp");

        let pin = NpmPin::parse("example-adapter@0.0.33");
        assert_eq!(pin.name, "example-adapter");
        assert_eq!(pin.version, "0.0.33");
        assert_eq!(pin.dir_name(), "example-adapter");
    }

    #[test]
    fn npm_errno_exits_are_decoded() {
        #[cfg(unix)]
        let status = |code: i32| {
            use std::os::unix::process::ExitStatusExt;
            Some(std::process::ExitStatus::from_raw(code << 8))
        };
        #[cfg(windows)]
        let status = |code: i32| {
            use std::os::windows::process::ExitStatusExt;
            Some(std::process::ExitStatus::from_raw(code as u32))
        };
        assert!(describe_npm_exit(status(254)).contains("ENOENT"));
        assert!(describe_npm_exit(status(243)).contains("EACCES"));
        assert!(describe_npm_exit(status(226)).contains("EROFS"));
        assert_eq!(describe_npm_exit(status(1)), "exit code 1");
    }

    #[test]
    fn bin_entry_reads_string_and_map_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let pin = NpmPin::parse("@scope/tool@1.0.0");
        let pkg = dir.path().join("node_modules").join("@scope").join("tool");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("dist.js"), "x").unwrap();

        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"@scope/tool","bin":"dist.js"}"#,
        )
        .unwrap();
        assert_eq!(
            bin_entry(dir.path(), &pin, "tool"),
            Some(pkg.join("dist.js"))
        );

        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"@scope/tool","bin":{"tool":"dist.js","other":"missing.js"}}"#,
        )
        .unwrap();
        assert_eq!(
            bin_entry(dir.path(), &pin, "tool"),
            Some(pkg.join("dist.js"))
        );

        let root = dir.path().join("isolated-adapters");
        let installed = install_dir_in(&root, &pin);
        let installed_pkg = installed.join("node_modules").join("@scope").join("tool");
        std::fs::create_dir_all(&installed_pkg).unwrap();
        std::fs::write(installed_pkg.join("dist.js"), "x").unwrap();
        std::fs::write(
            installed_pkg.join("package.json"),
            r#"{"name":"@scope/tool","bin":"dist.js"}"#,
        )
        .unwrap();
        assert_eq!(installed_entry_in(&root, &pin, "tool"), None);
        std::fs::write(installed.join(OK_MARKER), pin.version).unwrap();
        assert_eq!(
            installed_entry_in(&root, &pin, "tool"),
            Some(installed_pkg.join("dist.js"))
        );
    }

    #[test]
    fn adapters_root_has_injected_windows_precedence_and_fallbacks() {
        let explicit = PathBuf::from(r"D:\Zeron adapters");
        let data = PathBuf::from(r"E:\Zeron data");
        let local = PathBuf::from(r"C:\Users\Ada\AppData\Local");
        let profile = PathBuf::from(r"C:\Users\Ada");
        assert_eq!(
            adapters_root_with(
                &env(&[
                    ("ZERON_ADAPTERS_DIR", explicit.clone().into_os_string()),
                    ("ZERON_DATA_DIR", data.clone().into_os_string()),
                    ("LOCALAPPDATA", local.clone().into_os_string()),
                ]),
                crate::executable::Platform::Windows,
            ),
            Some(explicit)
        );
        assert_eq!(
            adapters_root_with(
                &env(&[("ZERON_DATA_DIR", data.clone().into_os_string())]),
                crate::executable::Platform::Windows,
            ),
            Some(data.join("adapters"))
        );
        assert_eq!(
            adapters_root_with(
                &env(&[("LOCALAPPDATA", local.clone().into_os_string())]),
                crate::executable::Platform::Windows,
            ),
            Some(local.join("Zeron").join("adapters"))
        );
        assert_eq!(
            adapters_root_with(
                &env(&[("USERPROFILE", profile.clone().into_os_string())]),
                crate::executable::Platform::Windows,
            ),
            Some(
                profile
                    .join("AppData")
                    .join("Local")
                    .join("Zeron")
                    .join("adapters")
            )
        );
    }

    #[test]
    fn windows_npm_discovery_falls_back_to_fnm_default_with_complete_node_layout() {
        let temp = tempfile::tempdir().unwrap();
        let roaming = temp.path().join("Roaming with spaces");
        let active = temp.path().join("active");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::write(active.join("node.exe"), b"MZ").unwrap();
        let root = roaming.join("fnm/aliases/default");
        let npm = root.join("node_modules/npm/bin/npm-cli.js");
        std::fs::create_dir_all(npm.parent().unwrap()).unwrap();
        std::fs::write(root.join("node.exe"), b"MZ").unwrap();
        std::fs::write(&npm, b"// fixture").unwrap();
        let lookup = env(&[
            ("APPDATA", roaming.into_os_string()),
            ("FNM_MULTISHELL_PATH", active.into_os_string()),
        ]);
        let platform = crate::executable::Platform::Windows;
        assert_eq!(find_npm_with(&lookup, None, platform), Some(npm.clone()));
        assert_eq!(
            node_sibling_for_npm(&npm, platform),
            Some(root.join("node.exe"))
        );
        std::fs::remove_file(root.join("node.exe")).unwrap();
        assert_eq!(find_npm_with(&lookup, None, platform), None);
    }

    #[test]
    fn windows_npm_discovery_and_install_plan_use_node_without_a_shell() {
        let temp = tempfile::tempdir().unwrap();
        let node_root = temp.path().join("Node's Ω & ^ % !");
        let node = node_root.join("node.exe");
        let npm = node_root
            .join("node_modules")
            .join("npm")
            .join("bin")
            .join("npm-cli.js");
        std::fs::create_dir_all(npm.parent().unwrap()).unwrap();
        std::fs::write(&node, b"MZ").unwrap();
        std::fs::write(&npm, b"console.log('npm')").unwrap();
        std::fs::write(node_root.join("npm.cmd"), b"@echo off").unwrap();
        let path = std::env::join_paths([&node_root]).unwrap();
        let discovered = find_npm_with(
            &env(&[("PATH", path)]),
            None,
            crate::executable::Platform::Windows,
        );
        assert_eq!(discovered, Some(npm.clone()));

        let cache = temp.path().join("cache's Ω & $(echo nope); ^ % !");
        let pin = NpmPin::parse("@scope/tool@1.2.3");
        let (program, args) =
            npm_install_plan(&npm, &pin, &cache, crate::executable::Platform::Windows, false).unwrap();
        assert_eq!(program, node);
        assert_eq!(args.first(), Some(&npm.into_os_string()));
        assert_eq!(args[1], OsString::from("install"));
        assert_eq!(args[8], cache.into_os_string());
        assert_eq!(args[9], OsString::from("@scope/tool@1.2.3"));
        assert_eq!(args.len(), 10);
    }

    #[test]
    fn managed_entry_launch_recognizes_pe_and_preserves_javascript_argument_boundaries() {
        let temp = tempfile::tempdir().unwrap();
        let pe = temp.path().join("adapter.exe");
        let mut bytes = vec![0_u8; 0x84];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&(0x80_u32).to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        std::fs::write(&pe, bytes).unwrap();
        assert_eq!(
            launch_for_entry_with_node(&pe, None).unwrap(),
            (pe, Vec::new())
        );

        let js = temp.path().join("adapter's Ω & $(nope); ^ % !.js");
        let node = temp.path().join("node.exe");
        std::fs::write(&js, b"#!/usr/bin/env node\n").unwrap();
        let launch = launch_for_entry_with_node(&js, Some(node.clone())).unwrap();
        assert_eq!(launch.0, node);
        assert_eq!(launch.1, vec![js.display().to_string()]);
    }

    #[test]
    fn managed_batch_entries_are_rejected_actionably() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["adapter.cmd", "adapter.BAT"] {
            let entry = temp.path().join(name);
            std::fs::write(&entry, b"@echo off").unwrap();
            let error = launch_for_entry_with_node(&entry, None).unwrap_err();
            let message = error.to_string();
            assert!(message.contains("Windows batch wrapper"));
            assert!(message.contains("native .exe"));
        }
    }
}

#[cfg(test)]
mod shim_stress_tests {
    use super::*;
    #[test]
    fn concurrent_builds_publish_immutable_complete_shims() {
        let dir = tempfile::tempdir().unwrap();
        let sources: Vec<String> = (0..8)
            .map(|build| format!("// build {build}\n{}", "x".repeat(256 * 1024)))
            .collect();
        std::thread::scope(|scope| {
            for source in &sources {
                let dir = dir.path();
                scope.spawn(move || {
                    for _ in 0..100 {
                        let shim = materialize_shim(dir, "shim.mjs", source).unwrap();
                        assert_eq!(std::fs::read_to_string(shim).unwrap(), *source);
                        std::fs::write(dir.join("shim.mjs"), "old build").unwrap();
                    }
                });
            }
        });
        println!(
            "stress: 800 publications across 8 concurrent build versions, zero corrupt or replaced shims"
        );
    }
}
