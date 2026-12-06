use std::path::{Path, PathBuf};

use zeron_proto::HarnessId;

const MISE_WRAPPER_MAX_BYTES: u64 = 16 * 1024;

pub(super) fn npm_package(harness: HarnessId, installed: Option<&str>) -> Option<&'static str> {
    match harness {
        HarnessId::ClaudeCode => Some("@anthropic-ai/claude-code"),
        HarnessId::Codex => Some("@openai/codex"),
        HarnessId::Pi => Some("@earendil-works/pi-coding-agent"),
        HarnessId::Opencode => Some(super::opencode_release_package(installed.unwrap_or(""))),
        _ => None,
    }
}

pub(super) fn installed_npm_package(
    harness: HarnessId,
    installed: Option<&str>,
    launcher: &Path,
) -> Option<&'static str> {
    if harness != HarnessId::Droid {
        return npm_package(harness, installed);
    }
    let resolved = real_target(launcher);
    let path = slash(&resolved).to_ascii_lowercase();
    let mut packages = ["droid", "@factory/cli"].into_iter().filter(|package| {
        path.contains(&format!("/node_modules/{package}/"))
            || volta_home(launcher, &resolved, package).is_some()
    });
    let package = packages.next()?;
    packages.next().is_none().then_some(package)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PackageOwner {
    Npm {
        prefix: PathBuf,
    },
    Pnpm,
    Bun,
    Yarn,
    Volta {
        volta_home: PathBuf,
    },
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Manual {
    Mise,
    Project,
}

impl Manual {
    pub(super) fn instruction(&self) -> &'static str {
        match self {
            Manual::Mise => {
                "Installed with mise: update it with `mise upgrade` (or change the version mise pins)"
            }
            Manual::Project => {
                "Installed inside a project's node_modules: update it with that project's package \
                 manager"
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PackageUpdate {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub owner: String,
    pub env: Vec<(String, String)>,
}

fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn real(path: &Path) -> PathBuf {
    plain(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

pub(super) fn real_target(resolved: &Path) -> PathBuf {
    match zeron_harness::process::npm_shim_target(resolved) {
        Some(target) if target.exists() => real(&target),
        _ => real(resolved),
    }
}

fn plain(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

pub(super) fn mise_managed(resolved: &Path) -> bool {
    let real = real(resolved);
    let paths = [slash(resolved), slash(&real)].map(|p| p.to_ascii_lowercase());
    if paths.iter().any(|p| {
        (p.contains("/mise/installs/") && !p.contains("/mise/installs/node/"))
            || p.contains("/mise/shims/")
    }) {
        return true;
    }
    if real
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.trim_end_matches(".exe") == "mise")
    {
        return true;
    }
    is_mise_wrapper(&real)
}

fn is_mise_wrapper(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > MISE_WRAPPER_MAX_BYTES {
        return false;
    }
    let Ok(script) = std::fs::read_to_string(path) else {
        return false;
    };
    script.starts_with("#!")
        && script
            .split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|pair| {
                pair[0].rsplit('/').next() == Some("mise") && matches!(pair[1], "x" | "exec")
            })
}

pub(super) fn package_owner(resolved: &Path, package: &str) -> Option<PackageOwner> {
    let real = real_target(resolved);
    let paths = [slash(resolved), slash(&real)];
    let lower: Vec<String> = paths.iter().map(|p| p.to_ascii_lowercase()).collect();
    let any = |needle: &str| lower.iter().any(|p| p.contains(needle));
    let package = package.to_ascii_lowercase();

    if any("/.bun/bin/") || any("/.bun/install/global/node_modules/") {
        return Some(PackageOwner::Bun);
    }
    if [
        "/.local/share/pnpm/",
        "/library/pnpm/",
        "/local/share/pnpm/",
        "/appdata/local/pnpm/",
        "/pnpm/global/",
    ]
    .iter()
    .any(|needle| any(needle))
    {
        return Some(PackageOwner::Pnpm);
    }
    if any("/yarn/global/node_modules/") || any("/yarn/data/global/node_modules/") {
        return Some(PackageOwner::Yarn);
    }
    if let Some(volta_home) = volta_home(resolved, &real, &package) {
        return Some(PackageOwner::Volta { volta_home });
    }
    if let Some(prefix) = npm_prefix(&slash(&real), &package) {
        return Some(PackageOwner::Npm { prefix });
    }
    if any("/node_modules/") {
        return Some(PackageOwner::Project);
    }
    None
}

fn volta_home(resolved: &Path, real: &Path, package: &str) -> Option<PathBuf> {
    let shim = real.file_name()?.to_str()?.trim_end_matches(".exe");
    if shim != "volta-shim" {
        return None;
    }
    let home = resolved.parent()?.parent()?.to_path_buf();
    let mut image = home.join("tools").join("image").join("packages");
    for part in package.split('/') {
        image.push(part);
    }
    image.is_dir().then_some(home)
}

fn npm_prefix(real: &str, package: &str) -> Option<PathBuf> {
    let lower = real.to_ascii_lowercase();
    let segment = if cfg!(windows) {
        format!("/node_modules/{package}/")
    } else {
        format!("/lib/node_modules/{package}/")
    };
    let at = lower.rfind(&segment)?;
    let before = &lower[..at];
    if before.contains("/node_modules/") {
        return None;
    }
    if before.contains("/mise/installs/") && !before.contains("/mise/installs/node/") {
        return None;
    }
    Some(PathBuf::from(if at == 0 { "/" } else { &real[..at] }))
}

pub(super) fn package_update(
    owner: &PackageOwner,
    resolved: &Path,
    package: &str,
    tag: &str,
    pnpm_version: Option<&str>,
) -> Result<PackageUpdate, String> {
    let spec = format!("{package}@{tag}");
    let found = |name: &str, near: &[PathBuf]| {
        find_program(name, near).ok_or_else(|| format!("`{name}` was not found to update with"))
    };
    let launcher_dir = resolved
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .collect::<Vec<_>>();
    Ok(match owner {
        PackageOwner::Npm { prefix } => {
            let near = if cfg!(windows) {
                vec![prefix.clone()]
            } else {
                vec![prefix.join("bin")]
            };
            PackageUpdate {
                program: found("npm", &near)?,
                args: vec![
                    "install".into(),
                    "-g".into(),
                    "--prefix".into(),
                    prefix.to_string_lossy().into_owned(),
                    format!("--allow-scripts={package}"),
                    "--include=optional".into(),
                    "--no-audit".into(),
                    "--no-fund".into(),
                    spec,
                ],
                owner: format!("npm:{}", slash(prefix).to_ascii_lowercase()),
                env: vec![
                    ("npm_config_yes".into(), "true".into()),
                    ("npm_config_update_notifier".into(), "false".into()),
                ],
            }
        }
        PackageOwner::Pnpm => {
            let mut args = vec!["add".to_string(), "-g".to_string()];
            if pnpm_version.is_some_and(|version| version_at_least(version, &[10, 4])) {
                args.push(format!("--allow-build={package}"));
            }
            args.push(spec);
            let home = real(resolved)
                .parent()
                .map(Path::to_path_buf)
                .or_else(|| launcher_dir.first().cloned());
            let mut env = vec![
                ("npm_config_confirm_modules_purge".into(), "false".into()),
            ];
            if let Some(home) = &home {
                env.push(("PNPM_HOME".into(), home.to_string_lossy().into_owned()));
                env.push(("PATH".into(), home.to_string_lossy().into_owned()));
            }
            let mut near = launcher_dir.clone();
            near.extend(home);
            PackageUpdate {
                program: found("pnpm", &near)?,
                args,
                owner: "pnpm-global".into(),
                env,
            }
        }
        PackageOwner::Bun => {
            let bun_install = launcher_dir
                .first()
                .filter(|dir| dir.file_name().is_some_and(|name| name == "bin"))
                .and_then(|dir| dir.parent())
                .map(Path::to_path_buf);
            PackageUpdate {
                program: found("bun", &launcher_dir)?,
                args: vec!["add".into(), "-g".into(), spec],
                owner: "bun-global".into(),
                env: bun_install
                    .map(|dir| ("BUN_INSTALL".to_string(), dir.to_string_lossy().into_owned()))
                    .into_iter()
                    .collect(),
            }
        }
        PackageOwner::Yarn => PackageUpdate {
            program: found("yarn", &[])?,
            args: vec!["global".into(), "add".into(), "--non-interactive".into(), spec],
            owner: "yarn-global".into(),
            env: Vec::new(),
        },
        PackageOwner::Volta { volta_home } => PackageUpdate {
            program: found("volta", &[volta_home.join("bin")])?,
            args: vec!["install".into(), spec],
            owner: format!("volta:{}", slash(volta_home).to_ascii_lowercase()),
            env: vec![("VOLTA_HOME".into(), volta_home.to_string_lossy().into_owned())],
        },
        PackageOwner::Project => return Err(Manual::Project.instruction().into()),
    })
}

fn version_at_least(version: &str, minimum: &[u64]) -> bool {
    let numbers: Vec<u64> = version
        .trim()
        .trim_start_matches('v')
        .split(['.', '-', '+'])
        .map_while(|part| part.parse().ok())
        .collect();
    numbers.as_slice() >= minimum
}

fn find_program(name: &str, near: &[PathBuf]) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        ["cmd", "exe", "ps1"]
            .iter()
            .map(|ext| format!("{name}.{ext}"))
            .chain(std::iter::once(name.to_string()))
            .collect()
    } else {
        vec![name.to_string()]
    };
    let mut dirs: Vec<PathBuf> = near.to_vec();
    for path in [
        std::env::var_os("PATH"),
        zeron_harness::shell_env::login_shell_path().map(|p| p.to_os_string()),
    ]
    .into_iter()
    .flatten()
    {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: &str = "@anthropic-ai/claude-code";

    #[cfg(unix)]
    #[test]
    fn package_managers_are_told_apart_by_where_the_cli_lives() {
        let owner = |path: &str| package_owner(Path::new(path), CLAUDE);
        assert_eq!(
            owner("/opt/homebrew/lib/node_modules/@anthropic-ai/claude-code/cli.js"),
            Some(PackageOwner::Npm {
                prefix: "/opt/homebrew".into()
            })
        );
        assert_eq!(
            owner(
                "/opt/homebrew/Cellar/node/24.1.0/lib/node_modules/@anthropic-ai/claude-code/cli.js"
            ),
            Some(PackageOwner::Npm {
                prefix: "/opt/homebrew/Cellar/node/24.1.0".into()
            })
        );
        assert_eq!(
            owner(
                "/home/u/.local/share/mise/installs/node/22.4.0/lib/node_modules/@anthropic-ai/claude-code/cli.js"
            ),
            Some(PackageOwner::Npm {
                prefix: "/home/u/.local/share/mise/installs/node/22.4.0".into()
            })
        );
        assert_eq!(owner("/home/u/.bun/bin/claude"), Some(PackageOwner::Bun));
        assert_eq!(
            owner("/home/u/.local/share/pnpm/claude"),
            Some(PackageOwner::Pnpm)
        );
        assert_eq!(
            owner("/Users/u/Library/pnpm/claude"),
            Some(PackageOwner::Pnpm)
        );
        assert_eq!(
            owner("/home/u/.config/yarn/global/node_modules/@anthropic-ai/claude-code/cli.js"),
            Some(PackageOwner::Yarn)
        );
        assert_eq!(
            owner(
                "/opt/homebrew/lib/node_modules/some-tool/node_modules/@anthropic-ai/claude-code/cli.js"
            ),
            Some(PackageOwner::Project)
        );
        assert_eq!(
            owner("/work/app/node_modules/.bin/claude"),
            Some(PackageOwner::Project)
        );
        assert_eq!(owner("/home/u/.local/bin/claude"), None);
        assert_eq!(owner("/usr/local/bin/zeron-test-no-such-cli"), None);
    }

    #[cfg(unix)]
    #[test]
    fn mise_is_recognised_by_path_binary_and_wrapper() {
        assert!(mise_managed(Path::new(
            "/home/u/.local/share/mise/installs/npm-anthropic-ai-claude-code/2.1.0/bin/claude"
        )));
        assert!(mise_managed(Path::new(
            "/home/u/.local/share/mise/shims/claude"
        )));
        assert!(!mise_managed(Path::new(
            "/home/u/.local/share/mise/installs/node/22.4.0/lib/node_modules/@anthropic-ai/claude-code/cli.js"
        )));
        assert!(!mise_managed(Path::new("/home/u/.local/bin/claude")));

        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("claude");
        std::fs::write(
            &wrapper,
            "#!/bin/sh\nexec /usr/local/bin/mise x -- claude \"$@\"\n",
        )
        .unwrap();
        assert!(mise_managed(&wrapper));
        let plain = dir.path().join("codex");
        std::fs::write(
            &plain,
            "#!/bin/sh\nexec node /opt/codex/bin/codex.js \"$@\"\n",
        )
        .unwrap();
        assert!(!mise_managed(&plain));
        let keg = dir.path().join("Cellar/mise/2025.1.0/bin");
        std::fs::create_dir_all(&keg).unwrap();
        std::fs::write(keg.join("mise"), vec![0u8; 64 * 1024]).unwrap();
        let shim = dir.path().join("claude-shim");
        std::os::unix::fs::symlink(keg.join("mise"), &shim).unwrap();
        assert!(mise_managed(&shim));
    }

    #[cfg(unix)]
    #[test]
    fn volta_is_proven_by_the_packages_image() {
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("volta-shim"), "").unwrap();
        std::os::unix::fs::symlink(bin.join("volta-shim"), bin.join("claude")).unwrap();
        assert_eq!(package_owner(&bin.join("claude"), CLAUDE), None);
        std::fs::create_dir_all(
            home.path()
                .join("tools/image/packages/@anthropic-ai/claude-code"),
        )
        .unwrap();
        assert_eq!(
            package_owner(&bin.join("claude"), CLAUDE),
            Some(PackageOwner::Volta {
                volta_home: home.path().to_path_buf()
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn updates_run_the_owners_own_tool_into_its_own_place() {
        use std::os::unix::fs::PermissionsExt;
        let prefix = tempfile::tempdir().unwrap();
        let npm = prefix.path().join("bin/npm");
        std::fs::create_dir_all(npm.parent().unwrap()).unwrap();
        std::fs::write(&npm, "").unwrap();
        std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
        let owner = PackageOwner::Npm {
            prefix: prefix.path().to_path_buf(),
        };
        let update =
            package_update(&owner, Path::new("/x/claude"), CLAUDE, "stable", None).unwrap();
        assert_eq!(update.program, npm);
        assert_eq!(
            update.args,
            [
                "install",
                "-g",
                "--prefix",
                prefix.path().to_str().unwrap(),
                "--allow-scripts=@anthropic-ai/claude-code",
                "--include=optional",
                "--no-audit",
                "--no-fund",
                "@anthropic-ai/claude-code@stable",
            ]
        );
        assert!(update.owner.starts_with("npm:"));

        let bun_home = tempfile::tempdir().unwrap();
        let bun = bun_home.path().join("bun");
        std::fs::write(&bun, "").unwrap();
        let update = package_update(
            &PackageOwner::Bun,
            &bun_home.path().join("claude"),
            CLAUDE,
            "latest",
            None,
        )
        .unwrap();
        assert_eq!(update.program, bun);
        assert_eq!(
            update.args,
            ["add", "-g", "@anthropic-ai/claude-code@latest"]
        );

        let pnpm_home = tempfile::tempdir().unwrap();
        std::fs::write(pnpm_home.path().join("pnpm"), "").unwrap();
        let launcher = pnpm_home.path().join("claude");
        let args = |version| {
            package_update(&PackageOwner::Pnpm, &launcher, CLAUDE, "latest", version)
                .unwrap()
                .args
        };
        assert_eq!(
            args(Some("10.4.1")),
            [
                "add",
                "-g",
                "--allow-build=@anthropic-ai/claude-code",
                "@anthropic-ai/claude-code@latest"
            ]
        );
        assert_eq!(
            args(Some("9.15.0")),
            ["add", "-g", "@anthropic-ai/claude-code@latest"]
        );

        assert!(package_update(&PackageOwner::Project, &launcher, CLAUDE, "latest", None).is_err());
    }
}
