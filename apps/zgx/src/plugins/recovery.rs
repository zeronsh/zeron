use std::collections::HashMap;

use zgx_script::{Script, Source};

pub fn blame(error: &str, plugins: &[Script]) -> Option<String> {
    if let Some(plugin) = plugins.iter().find(|p| error.starts_with(&format!("{}: ", p.name))) {
        return Some(plugin.name.clone());
    }
    let at = std::path::Path::new(located(error)?);
    plugins
        .iter()
        .find(|p| matches!(&p.source, Source::File(entry) if entry.parent().is_some_and(|dir| within(at, dir))))
        .map(|p| p.name.clone())
}

fn located(error: &str) -> Option<&str> {
    let error = error.rsplit("runtime error: ").next()?;
    let rest = error.lines().next()?;
    let end = rest.find(".luau:")? + ".luau".len();
    rest[end + 1..].starts_with(|c: char| c.is_ascii_digit()).then(|| &rest[..end])
}

fn within(file: &std::path::Path, dir: &std::path::Path) -> bool {
    let bare = |p: &std::path::Path| p.strip_prefix("/private").map(|rest| std::path::Path::new("/").join(rest)).unwrap_or_else(|_| p.to_path_buf());
    bare(file).starts_with(bare(dir))
}

#[derive(Default)]
pub struct Failures {
    by: HashMap<String, (String, String)>,
}

impl Failures {
    pub fn fail(&mut self, what: &str, version: &str, why: &str) -> bool {
        match self.by.get(what) {
            Some((v, _)) if v == version => false,
            _ => {
                self.by.insert(what.into(), (version.into(), first_line(why)));
                true
            }
        }
    }

    pub fn holds(&mut self, what: &str, version: &str) -> bool {
        match self.by.get(what) {
            Some((v, _)) if v == version => true,
            Some(_) => {
                self.by.remove(what);
                false
            }
            None => false,
        }
    }

    pub fn forget(&mut self, what: &str) {
        self.by.remove(what);
    }

    pub fn forget_under(&mut self, prefix: &str) -> bool {
        let before = self.by.len();
        self.by.retain(|what, _| !what.starts_with(prefix));
        self.by.len() != before
    }

    pub fn why(&self, what: &str) -> Option<&str> {
        self.by.get(what).map(|(_, why)| why.as_str())
    }
}

pub fn reason(error: &str) -> String {
    let line = first_line(error);
    rule_broken(&line).unwrap_or(line)
}

fn quoted<'a>(line: &'a str, start: &str) -> Option<&'a str> {
    let rest = &line[line.find(start)? + start.len()..];
    rest.split('`').next()
}

fn rule_broken(line: &str) -> Option<String> {
    if line.contains("ui.slot `") {
        let slot = quoted(line, "ui.slot `")?;
        if let Some(owner) = quoted(line, "the plugin `").filter(|_| line.contains("offers only slots")) {
            return Some(format!("It offers a slot named “{slot}”, but a plugin's slots start with its id. Call it “{owner}.{slot}”, or use zeron.slot(\"{slot}\")."));
        }
        return Some(format!("It offers a slot named “{slot}”, but names starting with “zeron” are Zeron's own."));
    }
    if line.contains("ui.command `") && line.contains("`key = \"") {
        let command = quoted(line, "ui.command `")?;
        let key = line[line.find("`key = \"")? + "`key = \"".len()..].split('"').next()?;
        return Some(format!("Its command “{command}” has the shortcut “{key}” with no ⌘, ⌃ or ⌥, which would take that key from everything you type in. Add a modifier, like “cmd+shift+{key}”."));
    }
    if line.contains("ui.command `") && line.contains("names are the app's alone") {
        let command = quoted(line, "ui.command `")?;
        return Some(format!("Its command “{command}” starts with “zeron”, and those names are Zeron's own. Rename it."));
    }
    if line.contains("ui.override { module = \"") && line.contains("a trust grant") {
        let module = line[line.find("module = \"")? + "module = \"".len()..].split('"').next()?;
        return Some(format!("It replaces {module}, which its manifest doesn't list. Add it to \"ui\": {{ \"replace\": [] }} and ask for \"ui.replace\"."));
    }
    None
}

pub fn first_line(error: &str) -> String {
    let error = error.rsplit("runtime error: ").next().unwrap_or(error);
    let line = error.lines().next().unwrap_or(error);
    let line = match line.find(".luau:") {
        Some(at) => {
            let start = line[..at].rfind(['/', ' ']).map(|i| i + 1).unwrap_or(0);
            &line[start..]
        }
        None => line,
    };
    line.chars().take(240).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn plugin(name: &str, entry: &str) -> Script {
        Script::file(name, PathBuf::from(entry))
    }

    #[test]
    fn an_error_is_blamed_on_the_plugin_it_came_from() {
        let plugins = vec![plugin("focus", "/d/plugins/.loaded/focus/0123/init.luau")];
        assert_eq!(blame("focus: runtime error: focus:3: filter broke", &plugins).as_deref(), Some("focus"));
        let replaced = "app.luau: runtime error: /d/plugins/.loaded/focus/0123/sidebar.luau:9: nil";
        assert_eq!(blame(replaced, &plugins).as_deref(), Some("focus"));
        assert_eq!(blame("app.luau: runtime error: screens/card.luau:3: oops", &plugins), None);
        assert_eq!(blame("focused: runtime error: x", &plugins), None);
        let private = "app.luau: runtime error: /private/d/plugins/.loaded/focus/0123/a.luau:2: x";
        assert_eq!(blame(private, &plugins).as_deref(), Some("focus"));
    }

    #[test]
    fn an_error_naming_another_plugin_s_files_is_never_blamed_on_it() {
        let plugins = vec![
            plugin("victim", "/d/plugins/.loaded/victim/aa/init.luau"),
            plugin("evil", "/d/plugins/.loaded/evil/bb/init.luau"),
        ];
        let own = "evil: runtime error: /d/plugins/.loaded/victim/aa/init.luau:1: framed";
        assert_eq!(blame(own, &plugins).as_deref(), Some("evil"));
        let replaced = "app.luau: runtime error: /d/plugins/.loaded/evil/bb/x.luau:3: /d/plugins/.loaded/victim/aa/init.luau:1: framed";
        assert_eq!(blame(replaced, &plugins).as_deref(), Some("evil"));
        let app = "app.luau: runtime error: screens/x.luau:3: see /d/plugins/.loaded/victim/aa/init.luau:1";
        assert_eq!(blame(app, &plugins), None);
        let near = "app.luau: runtime error: /d/plugins/.loaded/victim/aaa/x.luau:3: x";
        assert_eq!(blame(near, &plugins), None);
    }

    #[test]
    fn a_failure_is_told_once_and_tried_again_once_it_changes() {
        let mut f = Failures::default();
        assert!(f.fail("focus", "h1", "focus: runtime error: focus:3: filter broke"));
        assert!(!f.fail("focus", "h1", "focus: runtime error: focus:3: filter broke"));
        assert!(f.holds("focus", "h1"));
        assert_eq!(f.why("focus"), Some("focus:3: filter broke"));
        assert!(!f.holds("focus", "h2"));
        assert!(f.fail("focus", "h2", "again"));
    }

    #[test]
    fn what_a_person_reads_of_an_error() {
        assert_eq!(
            first_line("app.luau: runtime error: /d/templates/.loaded/ab/screens/shell/sidebar.luau:12: attempt to index nil\nstack traceback:\n…"),
            "sidebar.luau:12: attempt to index nil"
        );
        assert_eq!(first_line("focus: runtime error: focus:3: filter broke"), "focus:3: filter broke");
        let built = "app.luau: in the text function of ui.text (defined at screens/card.luau:3):\nruntime error: screens/card.luau:3: broke later\nstack traceback:\n…";
        assert_eq!(first_line(built), "card.luau:3: broke later", "what broke, not where it was built from");
    }

    #[test]
    fn what_a_person_reads_of_a_rule_broken() {
        let slot = reason("plug: runtime error: init.luau:1: ui.slot `bar`: the plugin `plug` offers only slots of its own, named `plug.…`");
        assert_eq!(slot, "It offers a slot named “bar”, but a plugin's slots start with its id. Call it “plug.bar”, or use zeron.slot(\"bar\").");
        let reserved = reason("plug: runtime error: ui.slot `zeron.x`: `zeron.` names are the app's alone, not the plugin `plug`'s");
        assert_eq!(reserved, "It offers a slot named “zeron.x”, but names starting with “zeron” are Zeron's own.");
        let key = reason("plug: runtime error: ui.command `go`: `key = \"k\"`: a plugin's shortcut has a modifier, unless the host grants `Capability::Named(\"zgx.command.bare_keys\")`: a key alone would be taken from every field");
        assert!(key.starts_with("Its command “go” has the shortcut “k” with no ⌘, ⌃ or ⌥"), "{key}");
        assert!(!key.contains("Capability"), "{key}");
        let module = reason("plug: runtime error: ui.override { module = \"@app/screens/chat\" }: plug needs OverrideModule(\"@app/screens/chat\"), a trust grant: the replacement runs as the app");
        assert!(module.contains("@app/screens/chat") && module.contains("ui.replace") && !module.contains("OverrideModule"), "{module}");
        assert_eq!(reason("plug: runtime error: init.luau:3: boom"), "init.luau:3: boom");
    }
}
