//! A new plugin's files (contract "Scaffold").

use std::path::Path;

use super::manifest::MANIFEST_FILE;

/// The plugin SDK, kept by the app side.
pub const SDK: &str = include_str!("../../../../apps/zgx/plugins-sdk/zeron.luau");

pub fn init_luau(id: &str, name: &str) -> String {
    format!(
        r#"local zeron = require("./zeron")("{id}")

-- {name}
--
-- Zeron loads this file when the plugin is on, and reloads it as you save.
-- zeron.luau's header (next to this file) lists what each helper does and
-- which permission in zeron-plugin.json it needs. This plugin asks for none
-- yet: add the ones you use there.
--
-- For example, with "ui.add":
--
--   zeron.menu {{ kind = "session", id = "hello", label = zeron.s("hello.label"),
--     run = function(session) zeron.toast(zeron.s("hello.toast")) end }}
--
-- Its words are in locales/: en.json, and a file per language beside it
-- (zh-Hans.json, …). zeron.t(key) shows one in Zeron's language as it
-- changes, zeron.s(key) gives it as text now; a language or a key the
-- plugin lacks shows its English.
"#
    )
}

/// The plugin's English words (`locales/en.json`), what `zeron.t` shows.
pub fn english(name: &str) -> serde_json::Value {
    serde_json::json!({
        "hello": {
            "label": "Say hello",
            "toast": format!("Hello from {name}"),
        }
    })
}

pub fn manifest(
    id: &str,
    name: &str,
    description: &str,
    permissions: &[String],
) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "name": name,
        "version": "0.1.0",
        "description": description,
        "entry": "init.luau",
        "permissions": permissions,
    })
}

/// Write the folder's files (not yet signed) strictly relative to an
/// already-existing real parent directory handle, never following a symlink or
/// junction at the parent or recreating a missing `<data>/plugins/` root.
pub fn write(
    dir: &Path,
    id: &str,
    name: &str,
    description: &str,
    permissions: &[String],
) -> Result<(), String> {
    let Some(parent) = dir.parent() else {
        return Err(
            "Your plugins folder is temporarily unavailable; try again once it's back".into(),
        );
    };
    let child = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(id);
    let init = init_luau(id, name);
    let en = super::signing::pretty(&english(name));
    let manifest_bytes =
        super::signing::pretty(&manifest(id, name, description, permissions));
    let files: Vec<(&str, &[u8])> = vec![
        ("init.luau", init.as_bytes()),
        ("zeron.luau", SDK.as_bytes()),
        ("locales/en.json", &en),
        (MANIFEST_FILE, &manifest_bytes),
    ];
    map_tree_err(
        super::snapshot::create_dir_tree_nofollow(parent, child, &files),
        id,
    )
}

/// Stage a new plugin's scaffold files (including its README and signed
/// `zeron-plugin.json`) inside a private `.new-<id>-<uuid>` directory strictly
/// relative to a verified nofollow handle on `plugins_dir`, without publishing
/// `<plugins>/<id>` yet. Callers commit `.state.json` (with rollback journal)
/// and then call [`super::snapshot::StagedDirTree::publish`].
pub fn stage_signed_in_root(
    plugins_dir: &Path,
    id: &str,
    name: &str,
    description: &str,
    permissions: &[String],
    readme: &str,
    key: &super::signing::SigningKey,
) -> Result<(Vec<u8>, super::snapshot::StagedDirTree), String> {
    let init = init_luau(id, name);
    let en = super::signing::pretty(&english(name));
    let mut hashes = super::signing::FileHashes::new();
    hashes.insert("init.luau".to_string(), super::signing::sha256_hex(init.as_bytes()));
    hashes.insert("zeron.luau".to_string(), super::signing::sha256_hex(SDK.as_bytes()));
    hashes.insert("locales/en.json".to_string(), super::signing::sha256_hex(&en));
    hashes.insert(
        super::guides::README.to_string(),
        super::signing::sha256_hex(readme.as_bytes()),
    );
    let raw_manifest = manifest(id, name, description, permissions);
    let signed_bytes = super::signing::pretty(&key.sign_manifest(&raw_manifest, &hashes));
    let files: Vec<(&str, &[u8])> = vec![
        ("init.luau", init.as_bytes()),
        ("zeron.luau", SDK.as_bytes()),
        ("locales/en.json", &en),
        (super::guides::README, readme.as_bytes()),
        (MANIFEST_FILE, &signed_bytes),
    ];
    let staged = map_tree_err(
        super::snapshot::stage_dir_tree_nofollow(plugins_dir, id, &files),
        id,
    )?;
    Ok((signed_bytes, staged))
}

fn map_tree_err<T>(
    res: Result<T, super::snapshot::CreateDirTreeError>,
    id: &str,
) -> Result<T, String> {
    match res {
        Ok(val) => Ok(val),
        Err(super::snapshot::CreateDirTreeError::AlreadyExists) => {
            Err(format!("There's already a plugin called {id}"))
        }
        Err(super::snapshot::CreateDirTreeError::RootUnavailable) => Err(
            "Your plugins folder is temporarily unavailable; try again once it's back".into(),
        ),
        Err(super::snapshot::CreateDirTreeError::Failed(_)) => {
            Err(format!("Couldn't make the folder for {id}"))
        }
    }
}
