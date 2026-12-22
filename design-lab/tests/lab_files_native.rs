//! Lane 03 native glue, for lane 01's override build: copy this file into the
//! patched private copy of zgx-script as `crates/zgx-script/tests/lab_files_native.rs`
//! (after native.py applied parity/lane03_native.py) and run
//! `cargo test -p zgx-script --test lab_files_native`.
//!
//! Files arrive by drop events only: no dialog, no platform picker, no
//! display. Checks: a dropped regular file becomes readable and nothing
//! beside it or inside a dropped folder does; a plugin without Files reads
//! nothing it is dropped; `ui.write_file` with `expect` refuses a change made
//! on disk and replaces whole; `ui.write_companion` stays in asset folders and
//! never overwrites; `ui.file_info` stats only picked files; an interrupted
//! write (no room for the temporary) leaves the file whole.
include!("../saved_names.rs");
mod common;
use common::Harness;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use zgx::input::InputEvent;
use zgx_script::ScriptHost;

/// The app, with the design file ending filled in.
fn app() -> String {
    APP.replace("{EXT}", &format!(".{DESIGN_FILE_EXT}"))
}

const APP: &str = r#"
local said = ui.state("said", "")
local files = {}
local stat = nil
local function try(f)
    local ok, v = ui.try(f)
    if ok then
        return "ok"
    end
    return "no"
end
local function beside(file, name)
    return { path = (string.gsub(file.path, "[^/]+$", name)), name = name }
end
local function act(id, run)
    return ui.button { id = id, w = 40, h = 20, id, on_click = function()
        ui.task(function() said:set(run()) end)
    end }
end
return ui.column {
    p = 10,
    ui.column { id = "zone", w = 200, h = 100,
        on_file_drop = function(dropped)
            files = dropped
            said:set(`{#dropped} dropped`)
        end },
    act("read", function()
        local out = {}
        for _, f in files do
            table.insert(out, `{f.name}={try(function() return ui.read_file(f):await() end)}`)
        end
        local first = files[1]
        table.insert(out, `secret={try(function() return ui.read_file(beside(first, "secret.txt")):await() end)}`)
        table.insert(out, `inside={try(function() return ui.read_file(beside(first, "folder/inside{EXT}")):await() end)}`)
        table.insert(out, `stat-secret={try(function() return ui.file_info(beside(first, "secret.txt")):await() end)}`)
        return table.concat(out, " ")
    end),
    act("stat", function()
        stat = ui.file_info(files[1]):await()
        return `stat {stat.exists} {stat.size} {stat.readonly}`
    end),
    act("write", function()
        local r = try(function()
            return ui.write_file(files[1], "{\"v\":2}", { expect = { size = stat.size, modified = stat.modified } }):await()
        end)
        return `write={r}`
    end),
    act("companions", function()
        local first = try(function() return ui.write_companion(files[1], "images/a.png", { base64 = "iVBORw0KGgo=" }):await() end)
        local again = try(function() return ui.write_companion(files[1], "images/a.png", { base64 = "iVBORw0KGgo=" }):await() end)
        local up = try(function() return ui.write_companion(files[1], "../up.png", "x"):await() end)
        local root = try(function() return ui.write_companion(files[1], "zeron-dependencies.json", "{}"):await() end)
        return `first={first} again={again} up={up} root={root}`
    end),
    ui.text { id = "label", "{said}" },
}
"#;

fn wait_for(h: &mut Harness, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        h.settle();
        h.ui.prepare_frame();
        if h.text("label") == text {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("label reads {:?}, not {text:?} ({:?})", h.text("label"), h.host.error().get());
}

/// A project folder of the test's own: a design file, a neighbour and a folder.
fn project(test: &str) -> PathBuf {
    let dir = common::temp_dir(&format!("lab-files-{test}"));
    std::fs::write(dir.join(format!("a.{DESIGN_FILE_EXT}")), "{}").unwrap();
    std::fs::write(dir.join("secret.txt"), "not dropped").unwrap();
    std::fs::create_dir_all(dir.join("folder")).unwrap();
    std::fs::write(dir.join(format!("folder/inside.{DESIGN_FILE_EXT}")), "{}").unwrap();
    dir
}

fn drop_files(h: &mut Harness, paths: Vec<PathBuf>) {
    h.ui.prepare_frame();
    h.ui.dispatch(InputEvent::FilesDrop { x: 50., y: 40., paths: Arc::from(paths) });
    h.frames(1);
}

fn leftovers(d: &Path) -> Vec<String> {
    std::fs::read_dir(d).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("zgx-write")).collect()
}

#[test]
fn a_dropped_file_reads_and_nothing_beside_it_does() {
    let dir = project("read");
    let mut h = Harness::inline(&app());
    drop_files(&mut h, vec![dir.join(format!("a.{DESIGN_FILE_EXT}")), dir.join("folder")]);
    wait_for(&mut h, "2 dropped");
    h.click("read");
    wait_for(&mut h, &format!("a.{DESIGN_FILE_EXT}=ok folder=no secret=no inside=no stat-secret=no"));
}

#[test]
fn the_write_guard_refuses_a_change_on_disk_and_replaces_whole() {
    let dir = project("guard");
    let doc_file = dir.join(format!("a.{DESIGN_FILE_EXT}"));
    let mut h = Harness::inline(&app());
    drop_files(&mut h, vec![doc_file.clone()]);
    wait_for(&mut h, "1 dropped");
    h.click("stat");
    wait_for(&mut h, "stat true 2 false");
    std::fs::write(&doc_file, "{\"theirs\":true}").unwrap();
    h.click("write");
    wait_for(&mut h, "write=no");
    assert_eq!(std::fs::read_to_string(&doc_file).unwrap(), "{\"theirs\":true}", "the other app's bytes stay");
    h.click("stat");
    wait_for(&mut h, "stat true 15 false");
    h.click("write");
    wait_for(&mut h, "write=ok");
    assert_eq!(std::fs::read_to_string(&doc_file).unwrap(), "{\"v\":2}");
    assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
}

#[test]
fn an_interrupted_write_leaves_the_file_whole() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = project("interrupted");
    let doc_file = dir.join(format!("a.{DESIGN_FILE_EXT}"));
    let mut h = Harness::inline(&app());
    drop_files(&mut h, vec![doc_file.clone()]);
    wait_for(&mut h, "1 dropped");
    h.click("stat");
    wait_for(&mut h, "stat true 2 false");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    h.click("write");
    wait_for(&mut h, "write=no");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(std::fs::read_to_string(&doc_file).unwrap(), "{}");
    assert!(leftovers(&dir).is_empty());
}

#[test]
fn companions_stay_in_asset_folders_and_never_overwrite() {
    let dir = project("companions");
    let mut h = Harness::inline(&app());
    drop_files(&mut h, vec![dir.join(format!("a.{DESIGN_FILE_EXT}"))]);
    wait_for(&mut h, "1 dropped");
    h.click("companions");
    wait_for(&mut h, "first=ok again=no up=no root=no");
    assert!(dir.join("images/a.png").is_file());
    assert!(!dir.parent().unwrap().join("up.png").exists());
    assert!(!dir.join("zeron-dependencies.json").exists());
}

#[test]
fn a_plugin_without_files_reads_nothing_it_is_dropped() {
    let dir = project("plugin");
    let plugin_dir = common::temp_dir("lab-files-plugin-src");
    let entry = plugin_dir.join("plugin.luau");
    std::fs::write(
        &entry,
        r#"local heard = ui.state("heard", "")
        ui.contribute("bar", ui.column { id = "pzone", w = 200, h = 100,
            on_file_drop = function(files)
                ui.task(function()
                    local ok = ui.try(function() return ui.read_file(files[1]):await() end)
                    heard:set(if ok then "read" else "refused")
                end)
            end,
            ui.text { id = "plugin-heard", "{heard}" },
        })"#,
    )
    .unwrap();
    let mut h = Harness::new(move |runtime| {
        let host = ScriptHost::inline(runtime, "app", r#"return ui.column { ui.slot("bar") }"#);
        host.set_plugins(vec![zgx_script::Plugin { name: "peek".into(), entry: entry.clone(), grants: vec![] }]);
        host
    });
    h.frames(1);
    drop_files(&mut h, vec![dir.join(format!("a.{DESIGN_FILE_EXT}"))]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && h.text("plugin-heard").is_empty() {
        h.settle();
        h.frames(1);
    }
    assert_ne!(h.text("plugin-heard"), "read", "a plugin without Files reads nothing it is dropped");
}
