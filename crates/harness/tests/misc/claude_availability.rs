use zeron_harness::{ClaudeHarness, Harness};

#[test]
fn availability_child() {
    let Ok(expected) = std::env::var("CLAUDE_AVAILABILITY_EXPECTED") else {
        return;
    };
    assert_eq!(
        ClaudeHarness::new().installed(),
        expected == "true",
        "installed() must agree with the launch resolver"
    );
}

fn probe(path: &std::path::Path, override_path: Option<&std::path::Path>, expected: bool) {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "availability_child", "--nocapture"]);
    for key in [
        "HOME",
        "USERPROFILE",
        "FNM_DIR",
        "FNM_MULTISHELL_PATH",
        "LOCALAPPDATA",
        "NVM_SYMLINK",
        "VOLTA_HOME",
        "PNPM_HOME",
        "APPDATA",
        "CLAUDE_CODE_EXECUTABLE",
    ] {
        command.env_remove(key);
    }
    command.env("ZERON_NO_LOGIN_SHELL", "1");
    command
        .env("PATH", path)
        .env("CLAUDE_AVAILABILITY_EXPECTED", expected.to_string());
    if let Some(path) = override_path {
        command.env("CLAUDE_CODE_EXECUTABLE", path);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn claude_availability_honors_override_without_path_cli() {
    let dir = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) {
        "claude-custom.exe"
    } else {
        "claude-custom"
    };
    let exe = dir.path().join(name);
    std::fs::write(&exe, if cfg!(windows) { b"MZ" } else { b"sh" }).unwrap();
    probe(dir.path(), Some(&exe), true);
    if !system_wide_claude_present() {
        probe(dir.path(), None, false);
    }
}

fn system_wide_claude_present() -> bool {
    std::path::Path::new("/opt/homebrew/bin/claude").exists()
        || std::path::Path::new("/usr/local/bin/claude").exists()
}

#[test]
fn claude_availability_reports_not_installed_without_any_cli() {
    if system_wide_claude_present() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    probe(dir.path(), None, false);
}
