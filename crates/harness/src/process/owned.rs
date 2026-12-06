use std::ops::{Deref, DerefMut};

use crate::process::{Child as ProcessChild, Command};

pub fn configure(command: &mut Command) {
    #[cfg(unix)]
    command.process_group(0);
    for key in INHERITED_SESSION_MARKERS {
        command.env_remove(key);
    }
    for key in inherited_antigravity_markers() {
        command.env_remove(key);
    }
    command.env("CLAUDE_CODE_ENTRYPOINT", "zeron");
}

/// Whether `key=value` is what an Antigravity session leaves in its
/// children's environment, not the user's own setting. Zeron is sometimes
/// relaunched by a command an Antigravity agent ran: inherited, its session
/// ids and its loopback Code Assist proxy (gone once that session ends) send
/// every Antigravity Zeron starts to a dead port, which then lists no models.
/// The user's own `ANTIGRAVITY_ACP_EXECUTABLE` and a Code Assist endpoint off
/// this machine (a gateway) are kept.
pub fn is_inherited_antigravity_marker(key: &str, value: &str) -> bool {
    match key {
        "ANTIGRAVITY_ACP_EXECUTABLE" => false,
        "CLOUD_CODE_URL" | "AGY_ACP_CCPA_BASE_URL" => is_loopback_url(value),
        _ => key.starts_with("ANTIGRAVITY_"),
    }
}

fn is_loopback_url(url: &str) -> bool {
    let rest = url.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// This process's inherited Antigravity session markers
/// ([`is_inherited_antigravity_marker`]).
fn inherited_antigravity_markers() -> Vec<std::ffi::OsString> {
    std::env::vars_os()
        .filter(|(key, value)| {
            is_inherited_antigravity_marker(&key.to_string_lossy(), &value.to_string_lossy())
        })
        .map(|(key, _)| key)
        .collect()
}

/// Drop inherited Antigravity session markers from this process's own
/// environment, so nothing the engine starts or reads later sees them. For an
/// engine's `main`, before it starts any thread.
pub fn scrub_inherited_antigravity_env() {
    for key in inherited_antigravity_markers() {
        // SAFETY: called first thing in `main`, while the process is still
        // single-threaded, so nothing reads the environment concurrently.
        unsafe { std::env::remove_var(&key) };
    }
}

const INHERITED_SESSION_MARKERS: [&str; 11] = [
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_AGENT_SDK_VERSION",
];

pub struct Child {
    inner: ProcessChild,
    #[cfg(unix)]
    group: Option<i32>,
    pid: Option<u32>,
}

impl Child {
    pub fn new(inner: ProcessChild) -> Self {
        Self {
            #[cfg(unix)]
            group: Some(-(inner.id().expect("newly spawned child") as i32)),
            pid: inner.id(),
            inner,
        }
    }

    pub async fn shutdown(&mut self, grace: std::time::Duration) {
        self.shutdown_with(Vec::new(), grace).await;
    }

    pub(crate) async fn shutdown_with(
        &mut self,
        #[cfg_attr(not(unix), allow(unused_mut))] mut earlier: Vec<crate::process::Tracked>,
        grace: std::time::Duration,
    ) {
        #[cfg(unix)]
        let tree = {
            if let (Some(_), Some(pid)) = (self.group, self.inner.id()) {
                for found in crate::process::descendants(pid).await {
                    if !earlier.contains(&found) {
                        earlier.push(found);
                    }
                }
            }
            earlier
        };
        #[cfg(not(unix))]
        let _ = earlier;
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            crate::send_signal(&group, crate::Signal::Term);
            let deadline = tokio::time::Instant::now() + grace;
            loop {
                let _ = self.inner.try_wait();
                if unsafe { libc::kill(group, 0) } != 0 {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    crate::send_signal(&group, crate::Signal::Kill);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        crate::shutdown_child(&mut self.inner, grace).await;
        #[cfg(unix)]
        crate::process::terminate_tree(&tree, grace).await;
    }

    pub(crate) fn request_group_shutdown(&self) {
        #[cfg(unix)]
        if let Some(group) = self.group {
            crate::send_signal(&group, crate::Signal::Term);
        }
    }

    pub(crate) fn terminate_group(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            crate::send_signal(&group, crate::Signal::Kill);
        }
    }
}

impl Deref for Child {
    type Target = ProcessChild;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Child {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        self.terminate_group();
        if let Some(pid) = self.pid {
            crate::process::registry::forget(pid);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn antigravity_session_markers_are_inherited_but_user_settings_are_not() {
        // What a command an Antigravity agent ran carries.
        for (key, value) in [
            ("ANTIGRAVITY_AGENT", "1"),
            ("ANTIGRAVITY_LS_ADDRESS", "localhost:59214"),
            ("ANTIGRAVITY_LS_VERSION", "cli-1.5.24"),
            ("ANTIGRAVITY_CONVERSATION_ID", "972c0461"),
            ("ANTIGRAVITY_SOURCE_METADATA", "{}"),
            ("ANTIGRAVITY_CSRF_TOKEN", ""),
            ("ANTIGRAVITY_AGENTAPI_EXE", "/x/1.5.24/antigravity"),
            ("ANTIGRAVITY_APP_DATA_DIR", "/Users/u/.gemini/antigravity-acp"),
            ("CLOUD_CODE_URL", "http://127.0.0.1:59211"),
            ("AGY_ACP_CCPA_BASE_URL", "http://127.0.0.1:59211/secret"),
            ("CLOUD_CODE_URL", "http://localhost:8080"),
            ("CLOUD_CODE_URL", "http://[::1]:9000/v1internal"),
            ("CLOUD_CODE_URL", "http://user@127.0.0.2:1"),
        ] {
            assert!(is_inherited_antigravity_marker(key, value), "{key}={value}");
        }
        // The user's own: an executable override, a gateway off this machine.
        for (key, value) in [
            ("ANTIGRAVITY_ACP_EXECUTABLE", "/opt/agy"),
            ("CLOUD_CODE_URL", "https://cloudcode-pa.googleapis.com"),
            ("AGY_ACP_CCPA_BASE_URL", "https://gateway.example.com/localhost"),
            ("CLOUD_CODE_URL", "http://localhost.example.com"),
            ("GEMINI_HOME", "/Users/u/.gemini"),
            ("AGY_CLI_DISABLE_AUTO_UPDATE", "1"),
        ] {
            assert!(!is_inherited_antigravity_marker(key, value), "{key}={value}");
        }
    }

    #[test]
    fn acp_environment_removes_nested_claude_markers() {
        let mut command = Command::new("unused");
        configure(&mut command);
        let removed: Vec<_> = command
            .as_std()
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(key, _)| key.to_str().unwrap())
            // Whatever Antigravity markers this test runs with are removed too.
            .filter(|key| key.starts_with("CLAUDE"))
            .collect();
        assert_eq!(
            removed,
            vec![
                "CLAUDECODE",
                "CLAUDE_AGENT_SDK_VERSION",
                "CLAUDE_CODE_CHILD_SESSION",
                "CLAUDE_CODE_EXECPATH",
                "CLAUDE_CODE_MESSAGING_SOCKET",
                "CLAUDE_CODE_MESSAGING_TOKEN",
                "CLAUDE_CODE_SESSION_ATTENDED",
                "CLAUDE_CODE_SESSION_ID",
                "CLAUDE_CODE_SSE_PORT",
                "CLAUDE_EFFORT",
                "CLAUDE_PID",
            ]
        );
        assert_eq!(
            command
                .as_std()
                .get_envs()
                .find(|(key, _)| *key == "CLAUDE_CODE_ENTRYPOINT")
                .and_then(|(_, value)| value),
            Some(std::ffi::OsStr::new("zeron"))
        );
        for kept in [
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_GIT_BASH_PATH",
            "ANTHROPIC_API_KEY",
        ] {
            assert!(!removed.contains(&kept), "{kept}");
        }
    }

    #[tokio::test]
    async fn shutdown_ends_an_earlier_snapshot_after_the_agent_exited() {
        use std::os::unix::process::CommandExt as _;
        let mut orphan = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let orphan_pid = orphan.id() as i32;
        let mut command = Command::new("true");
        configure(&mut command);
        let mut child = Child::new(command.spawn().unwrap());
        child.wait().await.unwrap();
        child
            .shutdown_with(
                vec![crate::process::Tracked::now(orphan_pid)],
                std::time::Duration::from_secs(2),
            )
            .await;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while orphan.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline, "orphan survived");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
