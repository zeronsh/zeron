use zgx::scene::NodeKind;
use zgx_script::{ScriptHost, testing::TestApp};

fn mount() -> TestApp {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/shell_fixture.luau");
    let app = TestApp::new(|runtime| ScriptHost::new(runtime, path));
    app.ui.scene.borrow_mut().resize(1240., 820.);
    app.frames(30);
    assert_eq!(app.error(), None, "the shell failed");
    app
}

fn focused(app: &mut TestApp) -> Option<String> {
    app.ui.input.focused()?;
    app.tree().lines().find(|l| l.split(' ').any(|w| w == "focused")).map(|l| l.trim().to_owned())
}

fn paint(app: &TestApp, id: zgx::scene::NodeId) -> Option<zgx::scene::QuadStyle> {
    match app.ui.scene.borrow().kind(id) {
        NodeKind::Panel { quad, .. } | NodeKind::Quad(quad) => Some(quad.clone()),
        _ => None,
    }
}

fn ring(app: &mut TestApp) -> bool {
    let Some(id) = app.ui.input.focused() else {
        return false;
    };
    app.frames(2);
    let focused = paint(app, id);
    app.ui.input.focus(&app.ui.scene, None);
    app.frames(2);
    let plain = paint(app, id);
    app.ui.input.focus(&app.ui.scene, Some(id));
    app.frames(2);
    focused != plain
}

const FIELD: &str = "#palette-search";

fn is_open(app: &mut TestApp) -> bool {
    app.find(FIELD).is_some() && app.tree().lines().any(|l| l.contains("#palette-search") && !l.contains(" hidden"))
}

#[derive(Clone, Copy, Debug)]
enum From {
    Nothing,
    Composer,
    Row,
}
fn start(app: &mut TestApp, from: From) {
    match from {
        From::Nothing => {
            app.ui.input.focus(&app.ui.scene, None);
        }
        From::Composer => app.click("#chat-composer >> role:textbox"),
        From::Row => crate::focus_tests::keys_on_row(app, "#shell-sidebar >> role:button \"Fix the build\""),
    }
    app.frames(20);
}

#[derive(Clone, Copy, Debug)]
enum Open {
    Command,
    Search,
}
fn open(app: &mut TestApp, how: Open) {
    match how {
        Open::Command => assert!(app.host.run_command("shell.palette")),
        Open::Search => app.click("#shell-sidebar >> role:button \"Search\""),
    }
    app.wait_until(|app| app.find(FIELD).is_some());
    app.frames(30);
    assert!(app.find(FIELD).is_some(), "the palette never opened ({how:?})");
}

#[derive(Clone, Copy, Debug)]
enum Close {
    Escape,
    Typed,
    KeysTyped,
    Page,
    Toggle,
    Reloaded,
    Changed,
}
fn close(app: &mut TestApp, how: Close) {
    match how {
        Close::Escape => {}
        Close::Typed => {
            app.type_text(FIELD, "zz");
            app.frames(10);
            app.key(zgx::input::Key::Escape);
            app.frames(10);
            assert!(is_open(app), "the first Escape clears, not closes");
        }
        Close::Page => {
            app.click("role:option ~\"New chat in\"");
            app.frames(30);
            app.key(zgx::input::Key::Escape);
            app.frames(20);
            assert!(is_open(app), "Escape on a page goes back, not out");
        }
        Close::KeysTyped => {
            for _ in 0..2 {
                app.keys("z");
                app.ui.dispatch(zgx::input::InputEvent::Text("z".into()));
            }
            app.frames(10);
            app.key(zgx::input::Key::Escape);
            app.frames(10);
            assert!(is_open(app), "the first Escape clears, not closes");
        }
        Close::Reloaded => {
            app.host.reload().expect("the reload");
            app.frames(40);
            assert!(is_open(app), "a reload keeps it open");
        }
        Close::Changed => {
            for change in ["work", "finish", "rename_elsewhere"] {
                assert!(app.host.run_command(change), "{change}");
                app.frames(10);
            }
        }
        Close::Toggle => {
            assert!(app.host.run_command("shell.palette"));
            app.frames(40);
            return;
        }
    }
    app.key(zgx::input::Key::Escape);
    app.frames(40);
}

fn want(from: From, how: Open) -> Option<&'static str> {
    match (how, from) {
        (Open::Search, _) => Some("button \"Search\""),
        (_, From::Nothing) => None,
        (_, From::Composer) => Some("textbox \"Message\""),
        (_, From::Row) => Some("button \"Fix the build\""),
    }
}

fn run(from: From, how: Open, shut: Close, faults: &mut Vec<String>) {
    let mut app = mount();
    start(&mut app, from);
    open(&mut app, how);
    close(&mut app, shut);
    let what = format!("{from:?}, opened by {how:?}, closed by {shut:?}");
    if is_open(&mut app) {
        faults.push(format!("{what}: still open"));
        return;
    }
    let after = focused(&mut app);
    let right = match (want(from, how), &after) {
        (None, None) => true,
        (Some(w), Some(a)) => a.contains(w) && !a.contains(" hidden "),
        _ => false,
    };
    eprintln!("{what}: focus {after:?}");
    if !right {
        faults.push(format!("{what}: focus is {after:?}, wanted {:?}", want(from, how)));
    } else if !after.as_deref().is_some_and(|a| a.contains(" textbox ")) && ring(&mut app) {
        faults.push(format!("{what}: a ring on {after:?}"));
    }
}

#[test]
fn every_way_the_palette_closes_gives_focus_back() {
    let mut faults = Vec::new();
    for from in [From::Nothing, From::Composer, From::Row] {
        for how in [Open::Command, Open::Search] {
            for shut in [Close::Escape, Close::Typed, Close::KeysTyped, Close::Page, Close::Toggle, Close::Changed] {
                run(from, how, shut, &mut faults);
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}


#[test]
fn a_save_before_the_palette_keeps_focus_to_give_back() {
    let mut faults = Vec::new();
    for from in [From::Composer, From::Row] {
        let mut app = mount();
        start(&mut app, from);
        app.host.reload().expect("the reload");
        app.frames(40);
        let after_reload = focused(&mut app);
        if !after_reload.as_deref().is_some_and(|a| a.contains(want(from, Open::Command).unwrap())) {
            faults.push(format!("{from:?}: after the reload, focus is {after_reload:?}"));
        }
        open(&mut app, Open::Command);
        close(&mut app, Close::Escape);
        let after = focused(&mut app);
        if !after.as_deref().is_some_and(|a| a.contains(want(from, Open::Command).unwrap())) {
            faults.push(format!("{from:?}: after ⌘K and Escape, focus is {after:?}"));
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn a_save_while_the_palette_is_open_keeps_focus_to_give_back() {
    let mut faults = Vec::new();
    for from in [From::Composer, From::Row] {
        for how in [Open::Command, Open::Search] {
            run(from, how, Close::Reloaded, &mut faults);
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

const BARE: &str = r#"
local open = ui.state("open", false)
ui.command { id = "open", title = "Open", run = function() open:set(true) end }
return ui.column {
    w = 400, h = 300,
    ui.button { id = "first", "First" },
    ui.button { id = "second", "Second" },
    ui.input { id = "field", value = "" },
    ui.modal {
        open = open,
        build = function()
            return ui.input { id = "search", value = "" }
        end,
    },
}
"#;

#[test]
fn zgx_repro_a_reload_keeps_focus_and_a_modal_gives_it_back() {
    let mut app = TestApp::inline(BARE);
    app.frames(5);
    app.click("field");
    app.frames(5);
    assert!(focused(&mut app).is_some_and(|f| f.contains("#field")), "the field has focus");
    app.host.reload().expect("the reload");
    app.frames(10);
    let after_reload = focused(&mut app);
    assert!(app.host.run_command("open"));
    app.frames(10);
    app.key(zgx::input::Key::Escape);
    app.frames(10);
    let after_escape = focused(&mut app);
    assert!(
        after_reload.as_deref().is_some_and(|f| f.contains("#field")) && after_escape.as_deref().is_some_and(|f| f.contains("#field")),
        "after the reload: {after_reload:?}; after the modal's Escape: {after_escape:?}"
    );
}

#[test]
fn a_save_keeps_the_file_trees_row_focused() {
    let mut app = mount();
    app.click("#shell-sidebar >> role:button \"Fix the build\"");
    app.frames(20);
    if app.find("#shell-files >> role:treeitem \"README.md\"").is_none() {
        assert!(app.host.run_command("shell.toggle_files_tab"));
        app.frames(30);
    }
    let readme = "#shell-files >> role:treeitem \"README.md\"";
    assert!(app.wait_until(|app| app.find(readme).is_some()), "README.md never showed in the panel");
    app.frames(20);
    app.click(readme);
    app.frames(10);
    app.key(zgx::input::Key::ArrowDown);
    app.frames(10);
    let before = focused(&mut app).expect("a row has the keyboard");
    assert!(before.contains("treeitem"), "a tree row has focus: {before}");
    let name = before.split('"').nth(1).unwrap_or_default().to_owned();
    app.host.reload().expect("the reload");
    app.frames(60);
    let after = focused(&mut app);
    assert!(
        after.as_deref().is_some_and(|a| a.contains("treeitem") && a.contains(&format!("\"{name}\""))),
        "after the reload, focus is {after:?}, was {before}"
    );
}
