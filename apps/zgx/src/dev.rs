use std::ffi::OsString;

pub const SWITCHES: &[&str] = &[
    "ZERON_ZGX_DEV_PLUGINS",
    "ZERON_ZGX_DEV_GITHUB",
    "ZERON_ZGX_DEV_SERVICE",
    "ZERON_ZGX_REVIEW",
    "ZERON_ZGX_TEMPLATE_REVIEW",
    "ZGX_INSPECT_SOCKET",
    "ZERON_ZGX_REPLY_MODULE",
    "ZERON_ZGX_SESSIONS_MODULE",
];

pub const SMOKE_SWITCHES: &[&str] = &["ZERON_ZGX_UI", "ZERON_ZGX_NO_BROWSER"];

pub const ON: bool = cfg!(debug_assertions);

pub fn switch(name: &str) -> Option<OsString> {
    switch_in(ON, name)
}

pub fn smoke_switch(name: &str) -> Option<OsString> {
    switch_in(!cfg!(feature = "beta"), name)
}

fn switch_in(on: bool, name: &str) -> Option<OsString> {
    on.then(|| std::env::var_os(name)).flatten().filter(|v| !v.is_empty())
}

pub fn inspect_asked() -> bool {
    switch("ZGX_INSPECT_SOCKET").is_some_and(|v| v != "0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_build_reads_no_development_switch() {
        assert!(std::env::var_os("PATH").is_some());
        assert_eq!(switch_in(false, "PATH"), None);
        assert!(switch_in(true, "PATH").is_some());
    }

    #[test]
    fn every_development_switch_is_read_through_switch() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") || path.ends_with("dev.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for (n, line) in text.lines().enumerate() {
                    let reads = line.contains("env::var") || line.contains("inspect::asked");
                    if reads
                        && (line.contains("inspect::asked")
                            || SWITCHES.iter().chain(SMOKE_SWITCHES).any(|s| line.contains(&format!("\"{s}\""))))
                    {
                        found.push(format!("{}:{}", path.display(), n + 1));
                    }
                }
            }
        }
        assert!(found.is_empty(), "read without dev::switch: {found:?}");
    }
}
