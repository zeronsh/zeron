use zgx_script::Value;

use crate::auth::text;

pub fn valid_kind(kind: &str) -> bool {
    if kind == "session" || kind == "file" {
        return true;
    }
    let Some((plugin, name)) = kind.split_once('.') else { return false };
    let id_ok = (2..=40).contains(&plugin.len()) && plugin.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let name_ok = (1..=40).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.'));
    id_ok && name_ok
}

fn offered_by(plugin: &str, kind: &str) -> bool {
    kind.strip_prefix(plugin).is_some_and(|rest| rest.starts_with('.'))
}

pub fn offered_to(plugin: &str, all: &[Value]) -> Vec<Value> {
    all.iter().filter(|item| item.field("kind").map(text).is_some_and(|k| offered_by(plugin, &k))).cloned().collect()
}

pub fn route(offering: &str, asked: &Value, all: &[Value]) -> Option<(String, String)> {
    let kind = asked.field("kind").map(text)?;
    let plugin = asked.field("plugin").map(text)?;
    let id = asked.field("id").map(text)?;
    if !offered_by(offering, &kind) {
        return None;
    }
    all.iter()
        .any(|item| {
            item.field("kind").map(text).as_deref() == Some(kind.as_str())
                && item.field("plugin").map(text).as_deref() == Some(plugin.as_str())
                && item.field("id").map(text).as_deref() == Some(id.as_str())
        })
        .then_some((plugin, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(plugin: &str, kind: &str, id: &str) -> Value {
        Value::record([("plugin", Value::from(plugin)), ("kind", Value::from(kind)), ("id", Value::from(id)), ("label", Value::from("L"))])
    }

    #[test]
    fn a_plugin_offers_menus_under_its_id_and_runs_only_its_own() {
        for ok in ["session", "file", "git.commit", "git.commit.files", "my-plugin.row_menu"] {
            assert!(valid_kind(ok), "{ok}");
        }
        for bad in ["", "git", ".commit", "Git.commit", "git.", "g.commit", "git.Commit", "git.c m"] {
            assert!(!valid_kind(bad), "{bad}");
        }
        let all = vec![item("github", "git.commit", "view"), item("github", "session", "pr"), item("other", "gitx.commit", "x")];
        let mine = offered_to("git", &all);
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].field("id").map(text).as_deref(), Some("view"));
        let ask = |kind: &str, plugin: &str, id: &str| Value::record([("kind", Value::from(kind)), ("plugin", Value::from(plugin)), ("id", Value::from(id))]);
        assert_eq!(route("git", &ask("git.commit", "github", "view"), &all), Some(("github".into(), "view".into())));
        assert_eq!(route("git", &ask("gitx.commit", "other", "x"), &all), None);
        assert_eq!(route("git", &ask("git.commit", "github", "nope"), &all), None);
        assert_eq!(route("git", &ask("session", "github", "pr"), &all), None);
    }
}
