use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const TOKEN_FILE_NAME: &str = "ipc-token";
pub const TOKEN_ENV: &str = "ZERON_IPC_TOKEN";
pub const TOKEN_FILE_ENV: &str = "ZERON_IPC_TOKEN_FILE";
pub const AGENT_TOKEN_FILE_NAME: &str = "ipc-token-agent";
pub const CHAT_HEADER: &str = "x-zeron-chat";

pub fn token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TOKEN_FILE_NAME)
}

pub fn agent_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(AGENT_TOKEN_FILE_NAME)
}

#[derive(Clone)]
pub struct IpcTokens {
    pub full: String,
    pub agent: String,
}

impl IpcTokens {
    pub fn generate() -> io::Result<Self> {
        Ok(Self {
            full: generate_token()?,
            agent: generate_token()?,
        })
    }
}

pub fn issue_tokens(data_dir: &Path) -> io::Result<IpcTokens> {
    let agent = generate_token()?;
    write_token(&agent_token_path(data_dir), &agent)?;
    let full = issue_token(data_dir)?;
    Ok(IpcTokens { full, agent })
}

pub fn generate_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| io::Error::other(format!("no OS randomness for the IPC token: {e}")))?;
    Ok(hex(&bytes))
}

pub fn issue_token(data_dir: &Path) -> io::Result<String> {
    let token = generate_token()?;
    write_token(&token_path(data_dir), &token)?;
    Ok(token)
}

pub fn write_token(path: &Path, token: &str) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let suffix = generate_token()?;
    let tmp = dir.join(format!(".{TOKEN_FILE_NAME}.{}.tmp", &suffix[..16]));
    let written = write_exclusive(&tmp, token).and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn write_exclusive(path: &Path, token: &str) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(token.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()
}

pub fn read_token(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(raw) => Ok(Some(raw.trim().to_owned()).filter(|t| !t.is_empty())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub fn client_tokens(data_dir: Option<&Path>) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut push = |token: Option<String>| {
        if let Some(token) = token.map(|t| t.trim().to_owned())
            && !token.is_empty()
            && !tokens.contains(&token)
        {
            tokens.push(token);
        }
    };
    if let Some(file) = std::env::var_os(TOKEN_FILE_ENV).filter(|f| !f.is_empty()) {
        push(read_logged(Path::new(&file)));
        return tokens;
    }
    push(std::env::var(TOKEN_ENV).ok());
    if let Some(dir) = data_dir {
        push(read_logged(&token_path(dir)));
    }
    tokens
}

pub fn agent_client_tokens(data_dir: Option<&Path>) -> Vec<String> {
    let file = std::env::var_os(TOKEN_FILE_ENV)
        .filter(|f| !f.is_empty())
        .map(PathBuf::from)
        .or_else(|| data_dir.map(agent_token_path));
    file.and_then(|file| read_logged(&file))
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty())
        .into_iter()
        .collect()
}

fn read_logged(path: &Path) -> Option<String> {
    read_token(path).unwrap_or_else(|err| {
        tracing::warn!(path = %path.display(), error = %err, "rpc: cannot read the IPC token");
        None
    })
}

pub(crate) fn bearer_scope(tokens: &IpcTokens, header: Option<&[u8]>) -> Option<bool> {
    let full = bearer_matches(&tokens.full, header);
    let agent = bearer_matches(&tokens.agent, header);
    match (full, agent) {
        (true, _) => Some(false),
        (false, true) => Some(true),
        _ => None,
    }
}

pub(crate) fn bearer_matches(expected: &str, header: Option<&[u8]>) -> bool {
    let Some(header) = header else {
        return false;
    };
    let Some(presented) = strip_bearer(header) else {
        return false;
    };
    constant_time_eq(presented, expected.as_bytes())
}

pub(crate) fn strip_bearer(header: &[u8]) -> Option<&[u8]> {
    const SCHEME: &[u8] = b"bearer ";
    if header.len() < SCHEME.len() || !header[..SCHEME.len()].eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    Some(header[SCHEME.len()..].trim_ascii())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_fresh_32_byte_hex() {
        let a = generate_token().unwrap();
        let b = generate_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn issue_replaces_the_file_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let first = issue_token(dir.path()).unwrap();
        assert_eq!(
            read_token(&token_path(dir.path())).unwrap(),
            Some(first.clone())
        );
        let second = issue_token(dir.path()).unwrap();
        assert_ne!(first, second, "every engine start rotates the token");
        assert_eq!(read_token(&token_path(dir.path())).unwrap(), Some(second));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(token_path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "token file must be owner-only");
        }
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec![TOKEN_FILE_NAME.to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn issue_replaces_a_planted_symlink_instead_of_writing_through_it() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "untouched").unwrap();
        std::os::unix::fs::symlink(&victim, token_path(dir.path())).unwrap();
        issue_token(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
        assert!(
            !std::fs::symlink_metadata(token_path(dir.path()))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn missing_or_empty_token_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_token(&token_path(dir.path())).unwrap(), None);
        std::fs::write(token_path(dir.path()), "\n").unwrap();
        assert_eq!(read_token(&token_path(dir.path())).unwrap(), None);
    }

    #[test]
    fn bearer_matching_is_exact() {
        let token = "ab".repeat(32);
        let header = format!("Bearer {token}");
        assert!(bearer_matches(&token, Some(header.as_bytes())));
        assert!(bearer_matches(
            &token,
            Some(format!("bearer  {token} ").as_bytes())
        ));
        assert!(!bearer_matches(&token, None));
        assert!(!bearer_matches(&token, Some(token.as_bytes())));
        assert!(!bearer_matches(&token, Some(b"Bearer ")));
        assert!(!bearer_matches(
            &token,
            Some(format!("Bearer {}", "ab".repeat(31)).as_bytes())
        ));
        assert!(!bearer_matches(
            &token,
            Some(format!("Bearer {}cd", "ab".repeat(31)).as_bytes())
        ));
        assert!(!bearer_matches(
            &token,
            Some(format!("Basic {token}").as_bytes())
        ));
    }
}
