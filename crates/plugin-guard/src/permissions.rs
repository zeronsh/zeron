//! What a plugin can ask of you: three things. Inside Zeron's window a plugin
//! is trusted and asks nothing; these are what reaches past it.

pub const INTERNET: &str = "internet";
pub const FILES: &str = "files";
pub const PROGRAMS: &str = "programs";

pub const ALL: [&str; 3] = [INTERNET, FILES, PROGRAMS];

/// Names from before the three, which installed plugins' manifests still
/// carry. They keep loading; each asks nothing.
pub const FORMER: &[&str] = &[
    "ui.add",
    "ui.change",
    "ui.replace",
    "profile.read",
    "sessions.read",
    "messages.read",
    "account.email",
    "panel.tabs",
    "pages.add",
    "links.open",
    "notifications",
    "navigate",
    "compose",
    "draft",
    "clipboard",
    "windows",
    "scene3d",
    "tools",
    "devices",
    "usage.read",
    "accounts.read",
    "accounts.switch",
    "accounts.pin",
    "models.read",
    "models.set",
    "messages.send",
];

/// Which of the three a permission's name stands for: the three's own names,
/// and the older names that reached past the window (`network`, `commands`,
/// ...). Every other older name stands for none.
pub fn of(name: &str) -> Option<&'static str> {
    match name {
        "internet" | "network" | "github" | "github.write" | "web" => Some(INTERNET),
        "files" | "files.read" => Some(FILES),
        "programs" | "commands" | "native" | "service" => Some(PROGRAMS),
        _ => None,
    }
}

/// A name a manifest may list: one of the three, or an older one.
pub fn known(name: &str) -> bool {
    of(name).is_some() || FORMER.contains(&name)
}

/// The three a list of names stands for, sorted, each once.
pub fn mapped<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        if let Some(p) = of(name.as_ref())
            && !out.iter().any(|have| have == p)
        {
            out.push(p.to_owned());
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_names_map_onto_the_three_or_none() {
        for name in ["network", "github", "github.write", "web", "internet"] {
            assert_eq!(of(name), Some(INTERNET), "{name}");
        }
        for name in ["files", "files.read"] {
            assert_eq!(of(name), Some(FILES), "{name}");
        }
        for name in ["commands", "native", "service", "programs"] {
            assert_eq!(of(name), Some(PROGRAMS), "{name}");
        }
        for name in FORMER {
            assert_eq!(of(name), None, "{name}");
            assert!(known(name));
        }
        assert!(!known("root") && of("root").is_none());
    }

    #[test]
    fn a_list_maps_to_the_three_sorted_once_each() {
        let git = ["ui.add", "sessions.read", "files.read", "panel.tabs", "service", "commands", "clipboard", "compose"];
        assert_eq!(mapped(git), vec!["files", "programs"]);
        let github = ["ui.add", "network", "github", "commands", "links.open", "notifications"];
        assert_eq!(mapped(github), vec!["internet", "programs"]);
        assert!(mapped(["ui.change", "tools", "devices"]).is_empty());
        assert_eq!(mapped(ALL), vec!["files", "internet", "programs"]);
    }
}
