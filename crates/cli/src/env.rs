use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const DEFAULT_EDGE_URL: &str = "https://edge.zeron.sh";

pub const DEFAULT_WORKOS_CLIENT_ID: &str = "client_01KWD0EAKZKD50YCQJNYSRE4BY";

pub fn edge_url_from_env() -> String {
    std::env::var("ZERON_EDGE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_EDGE_URL.into())
}

pub fn workos_client_id_from_env(edge_token: &Option<String>) -> Option<String> {
    match std::env::var("ZERON_WORKOS_CLIENT_ID") {
        Ok(v) if v.trim().is_empty() => None,
        Ok(v) => Some(v),
        Err(_) if edge_token.is_some() => None,
        Err(_) => Some(DEFAULT_WORKOS_CLIENT_ID.into()),
    }
}

pub fn ipc_port_from_env() -> u16 {
    ipc_port_from(std::env::var("ZERON_IPC_PORT").ok().as_deref())
}

pub fn ipc_port_from(value: Option<&str>) -> u16 {
    value.and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_IPC_PORT)
}

pub const DEFAULT_IPC_PORT: u16 = 27654;

const ENV_FILE_KEYS: &[&str] = &[
    "ZERON_EDGE_URL",
    "ZERON_WORKOS_CLIENT_ID",
    "ZERON_CALLBACK_PORT",
    "ZERON_DATA_DIR",
    "ZERON_IPC_PORT",
];

pub fn env_file() -> Option<PathBuf> {
    env_file_in(|key| std::env::var_os(key))
}

fn env_file_in(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |key| var(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        set("APPDATA")?.join("Zeron")
    } else {
        set("XDG_CONFIG_HOME")
            .or_else(|| set("HOME").map(|home| home.join(".config")))?
            .join("zeron")
    };
    Some(dir.join("env"))
}

pub fn env_file_defaults() -> Vec<(&'static str, String)> {
    let Some(text) = env_file().and_then(|path| std::fs::read_to_string(path).ok()) else {
        return Vec::new();
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    parse_env_file(&text, home.as_deref())
        .into_iter()
        .filter(|(key, _)| std::env::var_os(key).is_none())
        .collect()
}

fn parse_env_file(text: &str, home: Option<&Path>) -> Vec<(&'static str, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with('#') {
                return None;
            }
            let (key, value) = line
                .strip_prefix("export ")
                .unwrap_or(line)
                .split_once('=')?;
            let key = *ENV_FILE_KEYS.iter().find(|k| **k == key.trim())?;
            let value = value.trim();
            let value = ['"', '\'']
                .into_iter()
                .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
                .unwrap_or(value);
            let value = match (value.strip_prefix("~/"), home) {
                (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
                _ => value.to_owned(),
            };
            (!value.is_empty()).then_some((key, value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn the_env_file_is_in_the_user_s_config_folder() {
        if cfg!(windows) {
            assert_eq!(
                env_file_in(vars(&[("APPDATA", r"C:\Users\someone\AppData\Roaming")])),
                Some(PathBuf::from(r"C:\Users\someone\AppData\Roaming\Zeron\env"))
            );
        } else {
            assert_eq!(
                env_file_in(vars(&[("HOME", "/Users/someone")])),
                Some(PathBuf::from("/Users/someone/.config/zeron/env"))
            );
            assert_eq!(
                env_file_in(vars(&[
                    ("HOME", "/Users/someone"),
                    ("XDG_CONFIG_HOME", "/tmp/config")
                ])),
                Some(PathBuf::from("/tmp/config/zeron/env"))
            );
        }
        assert_eq!(env_file_in(vars(&[])), None);
    }

    #[test]
    fn the_env_file_sets_only_the_edge_sign_in_and_engine() {
        let home = Path::new("/Users/someone");
        let text = "# a self-hosted edge\n\
                    export ZERON_EDGE_URL=\"https://zeron.example.com\"\n\
                    ZERON_WORKOS_CLIENT_ID = client_self_hosted\n\
                    ZERON_DATA_DIR=~/.zeron-self-hosted\n\
                    ZERON_IPC_PORT='27655'\n\
                    ZERON_CALLBACK_PORT=\n\
                    # ZERON_CALLBACK_PORT=27642\n\
                    PATH=/tmp/elsewhere\n\
                    ZERON_HARNESS=mock\n\
                    not an assignment\n";
        assert_eq!(
            parse_env_file(text, Some(home)),
            vec![
                ("ZERON_EDGE_URL", "https://zeron.example.com".to_string()),
                ("ZERON_WORKOS_CLIENT_ID", "client_self_hosted".to_string()),
                (
                    "ZERON_DATA_DIR",
                    home.join(".zeron-self-hosted")
                        .to_string_lossy()
                        .into_owned()
                ),
                ("ZERON_IPC_PORT", "27655".to_string()),
            ]
        );
    }
}
