use std::path::Path;
use std::process::Command;

pub const SOURCES: &[&str] = &[
    "crates/zgx-c/include",
    "crates/zgx-c/src",
    "crates/zgx-script/src",
    "bindings/odin/zgx",
];

fn git(zgx: &Path, args: &[&str]) -> String {
    let ran = Command::new("git")
        .arg("-C")
        .arg(zgx)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("git in {}: {e}", zgx.display()));
    assert!(
        ran.status.success(),
        "git {} in {}: {}",
        args.join(" "),
        zgx.display(),
        String::from_utf8_lossy(&ran.stderr)
    );
    String::from_utf8_lossy(&ran.stdout).into_owned()
}

pub struct Origin {
    pub commit: String,
    pub releases: Vec<String>,
    pub dirty: bool,
}

pub fn origin(zgx: &Path) -> Origin {
    let commit = git(zgx, &["rev-parse", "HEAD"]).trim().to_string();
    let mut releases: Vec<String> = git(zgx, &["tag", "--points-at", "HEAD"])
        .lines()
        .map(str::trim)
        .filter(|t| t.starts_with('v'))
        .map(str::to_string)
        .collect();
    releases.sort();
    let mut status = vec!["status", "--porcelain", "--"];
    status.extend_from_slice(SOURCES);
    let dirty = !git(zgx, &status).trim().is_empty();
    Origin {
        commit,
        releases,
        dirty,
    }
}

impl Origin {
    pub fn toml(&self) -> String {
        let releases: Vec<String> = self.releases.iter().map(|r| format!("\"{r}\"")).collect();
        format!(
            "[zgx]\ncommit = \"{}\"\nreleases = [{}]\ndirty = {}\n",
            self.commit,
            releases.join(", "),
            self.dirty
        )
    }
}
