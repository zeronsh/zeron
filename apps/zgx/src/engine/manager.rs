use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PRODUCTION_DATA: &[&str] = &[".zeron", ".comet-native"];

const PRODUCTION_PORTS: &[u16] = &[zeron_cli::DEFAULT_IPC_PORT, 27655];

fn production_dirs(var: &impl Fn(&str) -> Option<String>, home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = PRODUCTION_DATA.iter().map(|dir| home.join(dir)).collect();
    if cfg!(windows) {
        let local = var("LOCALAPPDATA").map(PathBuf::from).or_else(|| var("USERPROFILE").map(|p| Path::new(&p).join("AppData").join("Local")));
        dirs.extend(local.map(|local| local.join("Zeron")));
    }
    dirs
}

const STAGING_PORT: u16 = 27871;
const STAGING_DATA: &str = ".zeron-staging";

const BETA: bool = cfg!(feature = "beta");

const SPAWN_SPACING: Duration = Duration::from_secs(10);
pub const SECONDARY_IDLE_EXIT_SECS: u64 = 900;

#[derive(Clone)]
pub struct Config {
    pub port: u16,
    pub data_dir: PathBuf,
    bin: Option<PathBuf>,
    home: Option<PathBuf>,
    spawn: bool,
    edge: String,
    client: String,
    callback_port: u16,
    managed: bool,
}

pub type Refusal = String;

const STARTED: &str = "zgx-started-build";

impl Config {
    pub fn startable(&self) -> Option<&Path> {
        if self.spawn { self.bin.as_deref() } else { None }
    }

    #[cfg(test)]
    pub fn test_config(port: u16, data_dir: &Path) -> Self {
        Self {
            port,
            data_dir: data_dir.to_path_buf(),
            bin: None,
            home: None,
            spawn: false,
            edge: String::new(),
            client: String::new(),
            callback_port: 0,
            managed: false,
        }
    }

    pub fn follows_bundle(&self) -> bool {
        self.managed
    }
}

pub fn build_of(bin: &Path) -> Option<String> {
    let out = std::process::Command::new(bin)
        .arg("--build-id")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let id = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !id.is_empty() && !id.contains(' ')).then_some(id)
}

pub fn started_build(config: &Config) -> Option<String> {
    let id = std::fs::read_to_string(config.data_dir.join(STARTED)).ok()?;
    let id = id.trim();
    (!id.is_empty()).then(|| id.to_owned())
}

impl Config {
    pub fn from_env(edge: &str, client: &str, callback_port: u16) -> Result<Self, Refusal> {
        let var = |key: &str| std::env::var(key).ok().filter(|v: &String| !v.trim().is_empty());
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let exe = std::env::current_exe().ok();
        Self::from_vars(var, &home, exe.as_deref(), edge, client, callback_port)
    }

    fn from_vars(
        var: impl Fn(&str) -> Option<String>,
        home: &Path,
        exe: Option<&Path>,
        edge: &str,
        client: &str,
        callback_port: u16,
    ) -> Result<Self, Refusal> {
        if BETA {
            Self::zeron_app(var, home, exe, edge, client, callback_port)
        } else {
            Self::staging(var, home, edge, client, callback_port)
        }
    }

    fn zeron_app(
        var: impl Fn(&str) -> Option<String>,
        home: &Path,
        exe: Option<&Path>,
        edge: &str,
        client: &str,
        callback_port: u16,
    ) -> Result<Self, Refusal> {
        let production = crate::auth::production();
        if (edge, client, callback_port) != (production.edge.as_str(), production.client.as_str(), production.port) {
            return Err(format!("{edge} isn't production's edge and sign-in"));
        }
        let port = zeron_cli::ipc_port_from(var("ZERON_IPC_PORT").as_deref());
        let data_dir = zeron_cli::paths::resolve_data_dir(|key| match key {
            "HOME" => Some(home.as_os_str().to_owned()),
            key => var(key).map(Into::into),
        });
        if port == STAGING_PORT {
            return Err(format!("port {STAGING_PORT} is the staging engine's"));
        }
        if same_dir(&data_dir, &home.join(STAGING_DATA)) {
            return Err(format!("~/{STAGING_DATA} is the staging engine's"));
        }
        Ok(Self {
            port,
            data_dir,
            bin: exe.and_then(zeron_launch::engine_executable),
            home: None,
            spawn: true,
            edge: edge.into(),
            client: client.into(),
            callback_port,
            managed: true,
        })
    }

    fn staging(
        var: impl Fn(&str) -> Option<String>,
        home: &Path,
        edge: &str,
        client: &str,
        callback_port: u16,
    ) -> Result<Self, Refusal> {
        let port = match var("ZERON_ZGX_ENGINE_PORT") {
            Some(raw) => raw
                .trim()
                .parse()
                .map_err(|_| format!("ZERON_ZGX_ENGINE_PORT `{raw}` isn't a port"))?,
            None => STAGING_PORT,
        };
        let data_dir = var("ZERON_ZGX_ENGINE_DATA")
            .map(|dir| expand(&dir, home))
            .unwrap_or_else(|| home.join(STAGING_DATA));
        if var("ZERON_ZGX_ENGINE_PRODUCTION").as_deref() != Some("1") {
            if PRODUCTION_PORTS.contains(&port) {
                return Err(format!("port {port} is the production engine's (ZERON_ZGX_ENGINE_PRODUCTION=1 to use it anyway)"));
            }
            if let Some(dir) = production_dirs(&var, home).into_iter().find(|dir| same_dir(&data_dir, dir)) {
                return Err(format!("{} is the production engine's (ZERON_ZGX_ENGINE_PRODUCTION=1 to use it anyway)", dir.display()));
            }
        }
        let bin = var("ZERON_ZGX_ENGINE_BIN").map(|p| expand(&p, home)).or_else(|| {
            find_checkout_engine_in(
                &Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
                cfg!(debug_assertions),
                std::env::consts::EXE_SUFFIX,
            )
        });
        Ok(Self {
            port,
            data_dir,
            bin,
            home: var("ZERON_ZGX_ENGINE_HOME").map(|dir| expand(&dir, home)),
            spawn: var("ZERON_ZGX_ENGINE_SPAWN").as_deref() != Some("0"),
            edge: edge.into(),
            client: client.into(),
            callback_port,
            managed: false,
        })
    }

    pub fn describe(&self) -> String {
        format!("port {}, data {}", self.port, self.data_dir.display())
    }
}

fn find_checkout_engine_in(repo_root: &Path, prefer_debug: bool, exe_suffix: &str) -> Option<PathBuf> {
    let filename = format!("zeron-engine{exe_suffix}");
    let profiles = if prefer_debug {
        ["debug", "release"]
    } else {
        ["release", "debug"]
    };
    profiles
        .into_iter()
        .map(|profile| repo_root.join("target").join(profile).join(&filename))
        .find(|built| built.exists())
}

fn expand(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

pub struct Spawner {
    last: Option<Instant>,
    said_missing: bool,
    said_held: bool,
}

impl Spawner {
    pub fn new() -> Self {
        Self { last: None, said_missing: false, said_held: false }
    }

    pub fn held(&self) -> bool {
        self.said_held
    }

    pub fn starting(&self) -> bool {
        self.last.is_some_and(|at| at.elapsed() < SPAWN_SPACING)
    }

    pub fn start_if_due(&mut self, config: &Config) -> bool {
        if !config.spawn || self.last.is_some_and(|at| at.elapsed() < SPAWN_SPACING) {
            return false;
        }
        let Some(bin) = &config.bin else {
            if !self.said_missing {
                self.said_missing = true;
                eprintln!(
                    "zeron-zgx: engine: nothing answers on {} and there's no engine to start: {}",
                    config.describe(),
                    if config.managed {
                        "this app has no Zeron Engine beside it"
                    } else {
                        "build one (`cargo build -p zeron --bin zeron-engine` at the repository's root) \
                         or set ZERON_ZGX_ENGINE_BIN"
                    }
                );
            }
            return false;
        };
        if crate::engine::descriptor::primary_profile_held(&config.data_dir, config.port) {
            if !self.said_held {
                self.said_held = true;
                eprintln!("zeron-zgx: engine: another holds {} and isn't serving; waiting for it", config.data_dir.display());
            }
            return false;
        }
        self.said_held = false;
        self.last = Some(Instant::now());
        let (config, bin) = (config.clone(), bin.clone());
        let started = std::thread::Builder::new().name("engine-start".into()).spawn(move || {
            let started = if config.managed { launch(&config) } else { spawn(&config, &bin) };
            match started {
                Ok(()) => eprintln!("zeron-zgx: engine: started {} ({})", bin.display(), config.describe()),
                Err(error) => eprintln!("zeron-zgx: engine: {} didn't start: {error}", bin.display()),
            }
        });
        if let Err(error) = started {
            eprintln!("zeron-zgx: engine: couldn't start a thread to start it: {error}");
            self.last = None;
            return false;
        }
        true
    }
}

fn launch_detached(
    config: &Config,
    port: u16,
    org_id: Option<&str>,
    idle_exit_secs: Option<u64>,
) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let child = zeron_launch::launch(
        &zeron_launch::LaunchConfig {
            data_dir: config.data_dir.clone(),
            ipc_port: port,
            edge_url: config.edge.clone(),
            workos_client_id: Some(config.client.clone()),
            edge_token: None,
            org_id: org_id.map(str::to_owned),
            idle_exit_secs,
        },
        &exe,
    )?;
    zeron_launch::reap(child);
    Ok(())
}

fn dev_engine_command(
    config: &Config,
    bin: &Path,
    port: u16,
    org_id: Option<&str>,
    idle_exit_secs: Option<u64>,
) -> std::io::Result<std::process::Command> {
    std::fs::create_dir_all(&config.data_dir)?;
    let mut command = std::process::Command::new(bin);
    command
        .env("ZERON_DATA_DIR", &config.data_dir)
        .env("ZERON_IPC_PORT", port.to_string())
        .env("ZERON_EDGE_URL", &config.edge)
        .env("ZERON_WORKOS_CLIENT_ID", &config.client)
        .env("ZERON_CALLBACK_PORT", config.callback_port.to_string())
        .env_remove("ZERON_APP")
        .env_remove("ZERON_ORIGIN")
        .env_remove("ZERON_EDGE_TOKEN")
        .env_remove("ZERON_IPC_TOKEN")
        .env_remove("ZERON_IPC_TOKEN_FILE");
    match org_id {
        Some(org) => command.env("ZERON_ORG_ID", org),
        None => command.env_remove("ZERON_ORG_ID"),
    };
    match idle_exit_secs {
        Some(secs) => command.env("ZERON_IDLE_EXIT_SECS", secs.to_string()),
        None => command.env_remove("ZERON_IDLE_EXIT_SECS"),
    };
    // Unpackaged non-beta checkout builds (both debug and `--release`) opt the
    // spawned development engine into checkout built-in plugin registration so
    // `SetBuiltinPlugins { dev: true }` works across build profiles while
    // packaged beta builds stay strictly verified-only.
    if !BETA && crate::is_dev_builtin_root() {
        command.env("ZERON_DEV_BUILTIN_PLUGINS", "1");
    } else {
        command.env_remove("ZERON_DEV_BUILTIN_PLUGINS");
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(home) = &config.home {
        let (claude, codex) = (home.join(".claude"), home.join(".codex"));
        std::fs::create_dir_all(&claude)?;
        std::fs::create_dir_all(&codex)?;
        command
            .env("HOME", home)
            .env("CLAUDE_CONFIG_DIR", claude)
            .env("CODEX_HOME", codex);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    Ok(command)
}

fn spawn(config: &Config, bin: &Path) -> std::io::Result<()> {
    let started = config.data_dir.join(STARTED);
    let _ = std::fs::remove_file(&started);
    let mut command = dev_engine_command(config, bin, config.port, None, None)?;
    let child = command.spawn()?;
    let bin = bin.to_path_buf();
    std::thread::spawn(move || {
        if let Some(id) = build_of(&bin) {
            let _ = std::fs::write(&started, id);
        }
        let mut child = child;
        let _ = child.wait();
    });
    Ok(())
}

pub fn spawn_org(config: &Config, org_id: &str, idle_exit_secs: u64) -> Result<(), String> {
    let Some(bin) = config.startable() else {
        return Err("offline".into());
    };
    let res = if config.managed {
        launch_detached(config, 0, Some(org_id), Some(idle_exit_secs))
    } else {
        let mut command = dev_engine_command(config, bin, 0, Some(org_id), Some(idle_exit_secs))
            .map_err(|error| error.to_string())?;
        let child = command.spawn().map_err(|error| error.to_string())?;
        zeron_launch::reap(child);
        Ok(())
    };
    match res {
        Ok(()) => {
            eprintln!("zeron-zgx: engine: started detached org daemon ({org_id})");
            Ok(())
        }
        Err(error) => {
            eprintln!("zeron-zgx: engine: failed to start org daemon ({org_id}): {error}");
            Err("failed".into())
        }
    }
}

fn launch(config: &Config) -> std::io::Result<()> {
    launch_detached(config, config.port, None, None)
}

pub fn needs_restart(scope: Option<&str>, signed_in: bool, keep_local: bool) -> bool {
    signed_in
        && match scope {
            Some("local") => !keep_local,
            Some("synced") => keep_local,
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_of(vars: &[(&str, &str)], home: &Path, exe: Option<&Path>, edge: &str) -> Result<Config, Refusal> {
        let vars: Vec<(String, String)> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let prod = crate::auth::production();
        Config::from_vars(
            move |key| vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()),
            home,
            exe,
            edge,
            &prod.client,
            prod.port,
        )
    }

    #[test]
    fn a_signed_in_session_on_a_local_workspace_restarts() {
        assert!(needs_restart(Some("local"), true, false));
        assert!(!needs_restart(Some("local"), false, false));
        assert!(!needs_restart(Some("synced"), true, false));
        assert!(!needs_restart(Some("development"), true, false));
        assert!(!needs_restart(None, true, false));
    }

    #[test]
    fn keeping_chats_local_holds_a_signed_in_engine_local() {
        assert!(!needs_restart(Some("local"), true, true));
        assert!(needs_restart(Some("synced"), true, true));
        assert!(!needs_restart(Some("local"), false, true));
        assert!(!needs_restart(Some("development"), true, true));
        assert!(!needs_restart(None, true, true));
    }

    #[cfg(not(feature = "beta"))]
    #[test]
    fn a_development_build_refuses_the_production_engine() {
        let home = Path::new("/Users/someone");
        let edge = "https://staging.zeron.sh";
        assert!(config_of(&[("ZERON_ZGX_ENGINE_PORT", "27654")], home, None, edge).is_err());
        assert!(config_of(&[("ZERON_ZGX_ENGINE_DATA", "~/.zeron")], home, None, edge).is_err());
        assert!(config_of(&[("ZERON_ZGX_ENGINE_DATA", "~/.comet-native")], home, None, edge).is_err());
        assert!(config_of(&[("ZERON_ZGX_ENGINE_PORT", "27655")], home, None, edge).is_err());
        let production = config_of(&[("ZERON_ZGX_ENGINE_PORT", "27655"), ("ZERON_ZGX_ENGINE_DATA", "~/.zeron"), ("ZERON_ZGX_ENGINE_PRODUCTION", "1")], home, None, edge).unwrap();
        assert_eq!((production.port, production.data_dir.clone()), (27655, home.join(".zeron")));
        if cfg!(windows) {
            let local = [("LOCALAPPDATA", r"C:\Users\someone\AppData\Local"), ("ZERON_ZGX_ENGINE_DATA", r"C:\Users\someone\AppData\Local\Zeron")];
            assert!(config_of(&local, home, None, edge).is_err());
            let profile = [("USERPROFILE", r"C:\Users\someone"), ("ZERON_ZGX_ENGINE_DATA", r"C:\Users\someone\AppData\Local\Zeron")];
            assert!(config_of(&profile, home, None, edge).is_err());
        }
        let staging = config_of(&[], home, None, edge).unwrap();
        assert_eq!((staging.port, staging.data_dir.clone()), (STAGING_PORT, home.join(STAGING_DATA)));
        assert!(!staging.follows_bundle());
    }

    #[cfg(feature = "beta")]
    #[test]
    fn a_beta_build_manages_zeron_app_s_engine() {
        let dir = std::env::temp_dir().join(format!("zgx-beta-engine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let macos = dir.join("Zeron.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("zeron");
        std::fs::write(macos.join("Zeron Engine"), "").unwrap();
        let home = Path::new("/Users/someone");
        let prod = crate::auth::production();
        let beta = config_of(&[], home, Some(&exe), &prod.edge).unwrap();
        assert_eq!((beta.port, beta.data_dir.clone()), (27654, home.join(".zeron")));
        assert_eq!(beta.startable(), Some(macos.join("Zeron Engine").as_path()));
        assert_eq!((beta.edge.as_str(), beta.client.as_str(), beta.callback_port), (prod.edge.as_str(), prod.client.as_str(), 27641));
        assert!(beta.follows_bundle());
        let moved = config_of(&[("ZERON_DATA_DIR", "/tmp/z"), ("ZERON_IPC_PORT", "27700"), ("ZERON_ZGX_ENGINE_PORT", "1")], home, Some(&exe), &prod.edge).unwrap();
        assert_eq!((moved.port, moved.data_dir), (27700, PathBuf::from("/tmp/z")));
        assert!(config_of(&[("ZERON_IPC_PORT", "27871")], home, Some(&exe), &prod.edge).is_err());
        assert!(config_of(&[("ZERON_DATA_DIR", "/Users/someone/.zeron-staging")], home, Some(&exe), &prod.edge).is_err());
        assert!(config_of(&[], home, Some(&exe), "https://staging.zeron.sh").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn no_engine_starts_while_one_holds_the_data_dir() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("engine");
        std::fs::write(&bin, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = Config {
            port: 1,
            data_dir: dir.path().join("data"),
            bin: Some(bin),
            home: None,
            spawn: true,
            edge: String::new(),
            client: String::new(),
            callback_port: 0,
            managed: false,
        };
        std::fs::create_dir_all(&config.data_dir).unwrap();
        let lock = std::fs::File::create(config.data_dir.join("engine.lock")).unwrap();
        lock.try_lock().unwrap();
        let mut spawner = Spawner::new();
        assert!(!spawner.start_if_due(&config), "held: nothing started");
        lock.unlock().unwrap();
        assert!(spawner.start_if_due(&config), "let go: started at once");
    }

    #[test]
    fn a_start_returns_at_once_and_is_coming_up_until_the_next_is_due() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            port: 1,
            data_dir: dir.path().join("data"),
            bin: Some(dir.path().join("no-such-engine")),
            home: None,
            spawn: true,
            edge: String::new(),
            client: String::new(),
            callback_port: 0,
            managed: false,
        };
        let mut spawner = Spawner::new();
        assert!(!spawner.starting());
        let asked = Instant::now();
        assert!(spawner.start_if_due(&config));
        assert!(asked.elapsed() < Duration::from_secs(1), "not waiting for the process");
        assert!(spawner.starting());
        assert!(!spawner.start_if_due(&config), "one start per SPAWN_SPACING");
        let never = Config { spawn: false, ..config };
        assert!(!Spawner::new().start_if_due(&never));
    }

    #[test]
    fn checkout_engine_discovery_uses_platform_exe_suffix_and_profile_preference() {
        let dir = tempfile::tempdir().unwrap();
        let dbg_dir = dir.path().join("target/debug");
        let rel_dir = dir.path().join("target/release");
        std::fs::create_dir_all(&dbg_dir).unwrap();
        std::fs::create_dir_all(&rel_dir).unwrap();

        // Windows `.exe` discovery in both debug and release profiles.
        let win_rel = rel_dir.join("zeron-engine.exe");
        std::fs::write(&win_rel, "").unwrap();
        assert_eq!(find_checkout_engine_in(dir.path(), true, ".exe"), Some(win_rel.clone()));
        assert_eq!(find_checkout_engine_in(dir.path(), false, ".exe"), Some(win_rel.clone()));
        assert_eq!(find_checkout_engine_in(dir.path(), true, ""), None);

        let win_dbg = dbg_dir.join("zeron-engine.exe");
        std::fs::write(&win_dbg, "").unwrap();
        assert_eq!(find_checkout_engine_in(dir.path(), true, ".exe"), Some(win_dbg));
        assert_eq!(find_checkout_engine_in(dir.path(), false, ".exe"), Some(win_rel));

        // Unix extensionless discovery.
        let unix_rel = rel_dir.join("zeron-engine");
        std::fs::write(&unix_rel, "").unwrap();
        assert_eq!(find_checkout_engine_in(dir.path(), false, ""), Some(unix_rel));
    }

    #[test]
    fn home_relative_paths_expand() {
        let home = Path::new("/Users/someone");
        assert_eq!(expand("~/.zeron-staging", home), home.join(".zeron-staging"));
        assert_eq!(expand("/tmp/x", home), PathBuf::from("/tmp/x"));
    }

    #[test]
    fn org_daemon_command_sets_ephemeral_port_org_id_and_idle_exit() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("zeron-engine");
        let config = Config {
            port: 27871,
            data_dir: dir.path().join("data"),
            bin: Some(bin.clone()),
            home: None,
            spawn: true,
            edge: "https://staging.zeron.sh".into(),
            client: "client_1".into(),
            callback_port: 27872,
            managed: false,
        };
        let cmd = dev_engine_command(&config, &bin, 0, Some("org_01B"), Some(SECONDARY_IDLE_EXIT_SECS)).unwrap();
        let envs: std::collections::HashMap<_, _> = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v.and_then(|s| s.to_str()).map(str::to_string))))
            .collect();
        assert_eq!(envs.get("ZERON_IPC_PORT").and_then(|v| v.as_deref()), Some("0"));
        assert_eq!(envs.get("ZERON_ORG_ID").and_then(|v| v.as_deref()), Some("org_01B"));
        assert_eq!(envs.get("ZERON_IDLE_EXIT_SECS").and_then(|v| v.as_deref()), Some("900"));
        assert_eq!(envs.get("ZERON_DATA_DIR").and_then(|v| v.as_deref()), Some(config.data_dir.to_string_lossy().as_ref()));
    }
}
