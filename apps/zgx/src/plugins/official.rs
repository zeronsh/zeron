use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde_json::json;

use super::live;

pub const MARK: &str = "builtin_template";
pub const SOURCE: &str = "templates";
const MANIFEST: &str = "zeron-template.json";
const BASE: &str = ".base.json";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Official {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

pub const OFFICIAL: &[Official] =
    &[Official { id: "zeron-v2", name: "Zeron v2", description: "The single-page layout from before Zeron v3." }];

pub const DEFAULT_NAME: &str = "Zeron v3";
pub const DEFAULT_DESCRIPTION: &str = "The default interface. Chats can sit side by side.";

pub fn find(id: &str) -> Option<Official> {
    OFFICIAL.iter().copied().find(|o| o.id == id)
}

pub fn source_file(rel: &str) -> bool {
    rel.strip_prefix(SOURCE).is_some_and(|r| r.starts_with('/'))
}

fn source(ui: &Path, o: &Official) -> PathBuf {
    ui.join(SOURCE).join(o.id)
}

fn read_json(path: &Path) -> serde_json::Value {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn manifest(o: &Official, id: &str) -> serde_json::Value {
    json!({
        "id": id,
        "name": o.name,
        "description": o.description,
        "author": "Zeron",
        "version": live::ZERON_VERSION,
        "zeron_version": live::ZERON_VERSION,
        MARK: o.id,
    })
}

pub fn wanted(ui: &Path, o: &Official, id: &str) -> BTreeMap<String, Vec<u8>> {
    let dir = source(ui, o);
    let mut out: BTreeMap<String, Vec<u8>> = live::files(&dir, |rel| !live::template_meta(rel))
        .into_iter()
        .filter_map(|(rel, path)| std::fs::read(path).ok().map(|b| (rel, b)))
        .collect();
    if out.is_empty() {
        return out;
    }
    out.insert(BASE.to_string(), std::fs::read(dir.join(BASE)).unwrap_or_else(|_| b"{}".to_vec()));
    out.insert(MANIFEST.to_string(), serde_json::to_vec_pretty(&manifest(o, id)).unwrap_or_default());
    out
}

fn contents(dir: &Path) -> Option<BTreeMap<String, PathBuf>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).ok()?.flatten() {
            let kind = entry.file_type().ok()?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                if name.starts_with('.') && name.ends_with(".tmp") {
                    continue;
                }
                let rel = path.strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/");
                out.insert(rel, path);
            } else {
                return None;
            }
        }
    }
    Some(out)
}

fn ours(dir: &Path, o: &Official, want: &BTreeMap<String, Vec<u8>>) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return true };
    if !meta.is_dir() {
        return false;
    }
    if read_json(&dir.join(MANIFEST))[MARK].as_str() != Some(o.id) {
        return false;
    }
    let Some(held) = contents(dir) else { return false };
    let before = read_json(&dir.join(BASE));
    held.keys().all(|rel| want.contains_key(rel) || before.get(rel).is_some())
}

fn place(ui: &Path, templates: &Path, o: &Official) -> (String, PathBuf) {
    let mut id = o.id.to_string();
    let mut n = 2;
    loop {
        let dir = templates.join(&id);
        if ours(&dir, o, &wanted(ui, o, &id)) {
            return (id, dir);
        }
        id = format!("{}-{n}", o.id);
        n += 1;
    }
}

/// `o` written into `templates` from `ui` (or brought up to date there):
/// its id. Files an earlier Zeron wrote that this one doesn't, go (a stale
/// copy would stand in for the default's own). Its `.base.json` is what
/// names them as Zeron's, so it's written only once they've gone: an update
/// cut short still finds the folder its own. Its manifest goes last (a
/// folder with a manifest is a template).
pub fn install_one(ui: &Path, templates: &Path, o: &Official) -> Result<String, String> {
    let (id, dir) = place(ui, templates, o);
    let want = wanted(ui, o, &id);
    if want.is_empty() {
        return Err(format!("This build has no files for {}", o.name));
    }
    let write = |rel: &str, bytes: &[u8]| live::put(&dir.join(rel), bytes).map_err(|e| format!("Couldn't write {}'s {rel}: {e}", o.name));
    for (rel, bytes) in &want {
        if rel != MANIFEST && rel != BASE {
            write(rel, bytes)?;
        }
    }
    for (rel, path) in contents(&dir).unwrap_or_default() {
        if !want.contains_key(&rel) {
            std::fs::remove_file(path).map_err(|e| format!("Couldn't remove {}'s {rel}: {e}", o.name))?;
        }
    }
    write(BASE, &want[BASE])?;
    write(MANIFEST, &want[MANIFEST])?;
    forget(&dir);
    Ok(id)
}

pub fn install(ui: &Path, templates: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    for o in OFFICIAL {
        match install_one(ui, templates, o) {
            Ok(id) => ids.push(id),
            Err(error) => eprintln!("zeron-zgx: the {} template wasn't installed: {error}", o.name),
        }
    }
    ids
}

pub fn missing(ui: &Path, templates: &Path) -> bool {
    let names: Vec<String> =
        std::fs::read_dir(templates).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    OFFICIAL.iter().filter(|o| source(ui, o).is_dir()).any(|o| {
        !names.iter().any(|id| {
            let ours = id == o.id || id.strip_prefix(&format!("{}-", o.id)).is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
            ours && read_json(&templates.join(id).join(MANIFEST))[MARK].as_str() == Some(o.id)
        })
    })
}

pub fn verified_at(ui: &Path, dir: &Path) -> Option<Official> {
    let o = find(read_json(&dir.join(MANIFEST))[MARK].as_str()?)?;
    let id = dir.file_name()?.to_str()?;
    let at_its_id = id == o.id || id.strip_prefix(&format!("{}-", o.id)).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    if !at_its_id || !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    let want = wanted(ui, &o, id);
    let held = contents(dir)?;
    let same = !want.is_empty()
        && held.len() == want.len()
        && want.iter().all(|(rel, bytes)| held.get(rel).and_then(|p| std::fs::read(p).ok()).is_some_and(|b| b == *bytes));
    same.then_some(o)
}

fn folder_stamp(dir: &Path) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    match contents(dir) {
        Some(files) => {
            for (rel, path) in files {
                rel.hash(&mut h);
                live::file_stamp(&path).hash(&mut h);
            }
        }
        None => "not a plain folder".hash(&mut h),
    }
    format!("{:016x}", h.finish())
}

static VERIFIED: Mutex<Option<HashMap<PathBuf, (String, Option<Official>)>>> = Mutex::new(None);

fn forget(dir: &Path) {
    if let Ok(mut cache) = VERIFIED.lock()
        && let Some(map) = cache.as_mut()
    {
        map.remove(dir);
    }
}

pub fn verified(dir: &Path) -> Option<Official> {
    let stamp = folder_stamp(dir);
    if let Ok(cache) = VERIFIED.lock()
        && let Some((at, found)) = cache.as_ref().and_then(|m| m.get(dir))
        && *at == stamp
    {
        return *found;
    }
    let found = verified_at(&crate::ui_dir(), dir);
    if let Ok(mut cache) = VERIFIED.lock() {
        cache.get_or_insert_with(HashMap::new).insert(dir.to_path_buf(), (stamp, found));
    }
    found
}

pub fn order(id: &str, official: Option<Official>) -> usize {
    match official {
        _ if id == live::BUILTIN => 0,
        Some(o) => 1 + OFFICIAL.iter().position(|x| *x == o).unwrap_or(0),
        None => usize::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zgx-official-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn ui() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")
    }

    const V2: Official = OFFICIAL[0];

    fn overlay() -> Vec<String> {
        live::files(&source(&ui(), &V2), |_| true).into_keys().collect()
    }

    #[test]
    fn zeron_v2_is_in_step_with_the_default() {
        let src = source(&ui(), &V2);
        let base_path = src.join(BASE);
        let base: BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(&base_path).unwrap_or_default()).unwrap_or_default();
        let now: BTreeMap<String, String> = overlay()
            .into_iter()
            .map(|rel| {
                let bytes = std::fs::read(ui().join(&rel)).unwrap_or_default();
                let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
                (rel, live::hash(text.as_bytes()))
            })
            .collect();
        if std::env::var_os("ZERON_V2_BLESS").is_some() {
            let mut json = serde_json::to_vec_pretty(&now).unwrap();
            json.push(b'\n');
            std::fs::write(&base_path, json).unwrap();
            return;
        }
        let moved: Vec<&String> = now.keys().filter(|rel| base.get(*rel) != now.get(*rel)).collect();
        let gone: Vec<&String> = base.keys().filter(|rel| !now.contains_key(*rel)).collect();
        assert!(
            moved.is_empty() && gone.is_empty(),
            "The default's {moved:?} changed since Zeron v2 was last brought in step with it (and {gone:?} left v2). \
             v2 keeps its own copy of each (ui/templates/zeron-v2/). Bring your change over to v2's copy if it \
             applies to the single-page layout, then record it: ZERON_V2_BLESS=1 cargo test --bin zeron-zgx zeron_v2_is_in_step"
        );
    }

    #[test]
    fn zeron_v2_differs_from_v3_where_the_layouts_part() {
        let files = overlay();
        assert_eq!(
            files,
            ["ds/tokens.luau", "screens/panel/init.luau", "screens/shell/init.luau", "screens/shell/page.luau", "screens/shell/view.luau"],
            "Zeron v2's files"
        );
        for rel in &files {
            let v2 = std::fs::read_to_string(source(&ui(), &V2).join(rel)).unwrap();
            let v3 = std::fs::read_to_string(ui().join(rel)).unwrap();
            assert_ne!(v2, v3, "{rel}: v2's copy is the default's own; leave it out of v2");
            assert!(!live::never_templated(rel), "{rel}");
            assert!(!v2.contains("screens/shell/split") && !v2.contains("zeron.inset"), "{rel}: v2 has v3's split or inset");
        }
        let page = std::fs::read_to_string(ui().join("screens/shell/page.luau")).unwrap();
        assert!(page.contains("@app/screens/shell/split"), "v3's page lays out split chats");
        assert!(ui().join("screens/shell/split.luau").is_file());
    }

    #[test]
    fn zeron_v2_installs_as_zeron_s_and_never_over_yours() {
        let t = dir("install");
        write(&t, "zeron-v2/zeron-template.json", r#"{"name":"My v2","author":"you"}"#);
        write(&t, "zeron-v2/screens/shell/page.luau", "-- mine");
        let ids = install(&ui(), &t);
        assert_eq!(ids, ["zeron-v2-2"]);
        assert_eq!(std::fs::read_to_string(t.join("zeron-v2/screens/shell/page.luau")).unwrap(), "-- mine", "yours, untouched");
        assert!(verified_at(&ui(), &t.join("zeron-v2")).is_none());
        let at = t.join("zeron-v2-2");
        assert_eq!(verified_at(&ui(), &at), Some(V2));
        let held: Vec<String> = contents(&at).unwrap().into_keys().collect();
        let mut want: Vec<String> = overlay();
        want.extend([BASE.to_string(), MANIFEST.to_string()]);
        want.sort();
        assert_eq!(held, want, "its interface, its .base.json and its manifest: nothing else");
        let m = read_json(&at.join(MANIFEST));
        assert_eq!((m["name"].as_str(), m["author"].as_str(), m[MARK].as_str()), (Some("Zeron v2"), Some("Zeron"), Some("zeron-v2")));
        assert_eq!(m["zeron_version"], live::ZERON_VERSION);
        let stamp = live::template_stamp(&at);
        assert_eq!(install(&ui(), &t), ids);
        assert_eq!(live::template_stamp(&at), stamp);
        write(&t, "zeron-v2-2/screens/shell/page.luau", "ui.call('terminal.start', {})");
        assert!(verified_at(&ui(), &at).is_none());
        install(&ui(), &t);
        assert_eq!(verified_at(&ui(), &at), Some(V2));
        write(&t, "zeron-v2-2/.base.json", r#"{"screens/old.luau":"x"}"#);
        write(&t, "zeron-v2-2/screens/old.luau", "-- an earlier v2's");
        install(&ui(), &t);
        assert!(!at.join("screens/old.luau").exists());
        assert_eq!(verified_at(&ui(), &at), Some(V2));
        write(&t, "zeron-v2-2/screens/extra.luau", "-- an agent's");
        assert!(!ours(&at, &V2, &wanted(&ui(), &V2, "zeron-v2-2")));
        assert!(!missing(&ui(), &t));
        let gone = dir("missing");
        assert!(missing(&ui(), &gone));
        assert!(!missing(&gone.join("no-ui"), &gone), "only what this build ships");
        install(&ui(), &gone);
        assert!(!missing(&ui(), &gone));
        std::fs::remove_dir_all(gone.join("zeron-v2")).unwrap();
        assert!(missing(&ui(), &gone));
        assert_eq!(install(&ui(), &t), ["zeron-v2-3"]);
        assert_eq!(std::fs::read_to_string(at.join("screens/extra.luau")).unwrap(), "-- an agent's");
    }

    /// An update that takes files out of v2 (they're the default's again):
    /// the copies an earlier Zeron installed go, or they'd go on standing in
    /// for the default's, and the folder stays Zeron's, also when the update
    /// is cut short before they've gone.
    #[test]
    fn an_update_takes_what_v2_no_longer_ships_out_of_its_folder() {
        let t = dir("update");
        install(&ui(), &t);
        let at = t.join("zeron-v2");
        let earlier = |t: &Path| {
            let mut base: BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(t.join("zeron-v2/.base.json")).unwrap()).unwrap();
            for rel in ["ds/sidebar.luau", "screens/chat/composer.luau", "screens/chat/lane_tab.luau"] {
                write(t, &format!("zeron-v2/{rel}"), "-- an earlier v2's copy");
                base.insert(rel.to_string(), "0".to_string());
            }
            std::fs::write(t.join("zeron-v2/.base.json"), serde_json::to_vec_pretty(&base).unwrap()).unwrap();
        };
        earlier(&t);
        assert!(verified_at(&ui(), &at).is_none(), "an earlier v2's folder isn't this build's");
        assert_eq!(install(&ui(), &t), ["zeron-v2"], "still Zeron's folder, at its own id");
        for rel in ["ds/sidebar.luau", "screens/chat/composer.luau", "screens/chat/lane_tab.luau"] {
            assert!(!at.join(rel).exists(), "{rel}: a stale copy would shadow the default's");
        }
        assert_eq!(verified_at(&ui(), &at), Some(V2));
        // What the window runs: the default's own for each of them.
        write(&t, ".zeron/ds/sidebar.luau", "-- the default's");
        let (want, overlay) = live::plan(&t, "zeron-v2", &Default::default(), false);
        assert_eq!(want["ds/sidebar.luau"], t.join(".zeron/ds/sidebar.luau"));
        assert!(!overlay.from_template.contains("ds/sidebar.luau"));
        // Cut short (a file that can't go yet): its record still names what's
        // left, so the next launch finishes the job at the same id.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            earlier(&t);
            let mut base: BTreeMap<String, String> = serde_json::from_slice(&std::fs::read(at.join(".base.json")).unwrap()).unwrap();
            base.insert("old/stuck.luau".to_string(), "0".to_string());
            std::fs::write(at.join(".base.json"), serde_json::to_vec_pretty(&base).unwrap()).unwrap();
            write(&at, "old/stuck.luau", "-- an earlier v2's");
            let old = at.join("old");
            std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o555)).unwrap();
            let failed = install_one(&ui(), &t, &V2);
            std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(failed.is_err());
            assert!(read_json(&at.join(BASE)).get("old/stuck.luau").is_some(), "its record outlives what it names");
            assert_eq!(install(&ui(), &t), ["zeron-v2"]);
            assert!(!at.join("old/stuck.luau").exists());
            assert_eq!(verified_at(&ui(), &at), Some(V2));
        }
    }

    /// R18, as for the retired theme templates: a folder that says it's
    /// Zeron's (an imported package's, one written by hand) is never
    /// listed or trusted as Zeron's unless it's this build's, byte for byte.
    #[test]
    fn a_folder_posing_as_zeron_v2_is_never_zeron_s() {
        let t = dir("posing");
        install(&ui(), &t);
        let at = t.join("zeron-v2");
        assert!(verified_at(&ui(), &at).is_some());
        write(&t, "zeron-v2/.imported.json", r#"{"key":"k","author":{"kind":"unknown"}}"#);
        assert!(verified_at(&ui(), &at).is_none());
        let elsewhere = t.join("my-v2");
        for (rel, bytes) in wanted(&ui(), &V2, "my-v2") {
            let path = elsewhere.join(&rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        assert!(verified_at(&ui(), &elsewhere).is_none());
        #[cfg(unix)]
        {
            let linked = dir("linked");
            install(&ui(), &linked);
            let page = linked.join("zeron-v2/screens/shell/page.luau");
            std::fs::remove_file(&page).unwrap();
            std::os::unix::fs::symlink(ui().join("templates/zeron-v2/screens/shell/page.luau"), &page).unwrap();
            assert!(verified_at(&ui(), &linked.join("zeron-v2")).is_none());
        }
        let listed = live::installed(&t);
        assert!(listed.iter().find(|i| i.id == "zeron-v2").unwrap().official.is_none());
        std::fs::remove_file(t.join("zeron-v2/.imported.json")).unwrap();
        write(&t, ".zeron/zeron-template.json", r#"{"name":"Zeron v3","author":"Zeron"}"#);
        let listed = live::installed(&t);
        assert_eq!(listed.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), [live::BUILTIN, "zeron-v2", "my-v2"], "the default, Zeron's, then the rest");
        assert_eq!(listed[1].official, Some(V2));
    }
}
