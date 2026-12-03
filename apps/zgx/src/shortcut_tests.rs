use std::{cell::RefCell, rc::Rc};

use zgx::{
    actions::{Action, KeyBinding, Keymap, KeymapBinding},
    input::InputEvent,
};
use zgx_desktop::MenuAction;
use zgx_script::{ScriptHost, Value, testing::TestApp};

struct Window {
    app: TestApp,
    closed: Rc<std::cell::Cell<bool>>,
    heard: Rc<RefCell<Vec<String>>>,
    _keys: KeymapBinding,
}

fn mount() -> Window {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/shell_fixture.luau");
    let closed: Rc<std::cell::Cell<bool>> = Rc::default();
    let asked = closed.clone();
    let app = TestApp::new(|runtime| {
        let host = ScriptHost::new(runtime, path);
        host.action("close", move |_| asked.set(true));
        host
    });
    app.ui.scene.borrow_mut().resize(1200., 800.);
    app.frames(30);
    assert_eq!(app.error(), None, "the shell failed");
    let commands = app.host.commands().get();
    let mut seen: Vec<(String, String)> = Vec::new();
    for command in &commands {
        if let Some(key) = command.key.as_deref().map(str::to_ascii_lowercase) {
            if let Some((_, other)) = seen.iter().find(|(k, _)| *k == key) {
                panic!("`{key}` is both {other}'s and {}'s", command.id);
            }
            seen.push((key, command.id.clone()));
        }
    }
    let mut map = Keymap::new();
    for command in commands {
        let Some(key) = command.key.as_deref() else {
            continue;
        };
        let accelerator = crate::menu_bar::accelerator(key).unwrap_or_else(|| panic!("{}: `{key}` isn't a shortcut", command.id));
        let mut stroke = accelerator.0;
        if let zgx::input::Key::Character(s) = &mut stroke.key {
            *s = s.to_ascii_lowercase();
        }
        map = map.bind(KeyBinding::new([stroke], Action::new(MenuAction(command.id.clone()))).expect("a shortcut"));
    }
    let root = app.ui.scene.borrow().root();
    let keys = app.ui.input.bind_keys(root, map);
    let heard: Rc<RefCell<Vec<String>>> = Rc::default();
    let into = heard.clone();
    let listener = app.ui.input.listen(root, move |event| {
        if event.phase == zgx::input::EventPhase::Capture || event.default_prevented() {
            return;
        }
        if let InputEvent::Action(action) = &event.event
            && let Some(action) = action.downcast_ref::<MenuAction>()
        {
            into.borrow_mut().push(action.0.clone());
            event.prevent_default();
        }
    });
    std::mem::forget(listener);
    Window { app, closed, heard, _keys: keys }
}

impl Window {
    fn press(&mut self, keys: &str) -> Option<String> {
        self.heard.borrow_mut().clear();
        self.app.keys(keys);
        let heard: Vec<String> = self.heard.borrow_mut().drain(..).collect();
        for id in &heard {
            assert!(self.app.host.run_command(id), "{id} didn't run");
        }
        self.app.frames(30);
        heard.into_iter().next()
    }
    fn state(&self, name: &str) -> Value {
        self.app
            .host
            .states()
            .into_iter()
            .find(|(n, _)| n == name || n.ends_with(&format!("::{name}")))
            .map_or(Value::Nil, |(_, v)| v)
    }
    fn route(&mut self) -> String {
        match self.state("shell_route_path") {
            Value::Str(s) => s.to_string(),
            other => format!("{other:?}"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Focus {
    Nothing,
    Composer,
    Sidebar,
    Editor,
}

fn focus(w: &mut Window, focus: Focus) {
    let app = &mut w.app;
    app.key(zgx::input::Key::Escape);
    app.frames(10);
    match focus {
        Focus::Nothing => {
            app.ui.input.focus(&app.ui.scene, None);
            app.frames(5);
        }
        Focus::Composer => {
            app.click("#chat-composer >> role:textbox");
            app.frames(10);
        }
        Focus::Sidebar => {
            app.click("#shell-sidebar >> role:button \"Fix the build\"");
            app.frames(10);
        }
        Focus::Editor => {
            let readme = "#shell-files >> role:treeitem \"README.md\"";
            assert!(app.wait_until(|app| app.find(readme).is_some()), "README.md never showed in the panel");
            app.click(readme);
            app.frames(20);
            let editor = app.target("#shell-files >> role:textbox").expect("the file's editor");
            assert!(app.ui.input.focus(&app.ui.scene, Some(editor)), "the editor takes focus");
            app.frames(5);
        }
    }
}

#[test]
fn the_shortcuts_reach_their_commands_from_any_focus() {
    let mut w = mount();
    w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
    w.app.frames(20);
    w.app.click("#titlebar >> role:button \"Panel\"");
    w.app.frames(40);
    w.app.click("#panel-open-files");
    w.app.frames(40);
    let session = w.route();
    let mut wrong = Vec::new();
    for at in [Focus::Nothing, Focus::Composer, Focus::Sidebar, Focus::Editor] {
        let mut press = |w: &mut Window, keys: &str, id: &str, again: bool, what: &dyn Fn(&mut Window) -> bool| {
            if !again {
                focus(w, at);
            }
            match w.press(keys) {
                Some(heard) if heard == id => {
                    if !what(w) {
                        wrong.push(format!("{at:?}: {keys} ran {id}, which did nothing"));
                    }
                }
                other => wrong.push(format!("{at:?}: {keys} reached {other:?}, not {id}")),
            }
        };
        press(&mut w, "cmd+k", "shell.palette", false, &|w| w.state("shell_palette_open") == Value::Bool(true));
        press(&mut w, "cmd+b", "shell.toggle_sidebar", false, &|w| w.state("shell_collapsed") == Value::Bool(true));
        press(&mut w, "cmd+b", "shell.toggle_sidebar", true, &|w| w.state("shell_collapsed") == Value::Bool(false));
        press(&mut w, "cmd+,", "shell.settings", false, &|w| w.route().starts_with("/settings"));
        w.app.key(zgx::input::Key::Escape);
        w.app.frames(20);
        press(&mut w, "cmd+r", "shell.toggle_files", false, &|w| w.app.bounds("#shell-files").width == 0.);
        press(&mut w, "cmd+r", "shell.toggle_files", true, &|w| w.app.bounds("#shell-files").width > 0.);
        if !matches!(at, Focus::Editor) {
            press(&mut w, "ctrl+tab", "shell.next_session", false, &|w| w.route() != session);
            press(&mut w, "ctrl+shift+tab", "shell.previous_session", true, &|w| w.route() == session);
        }
        let (back, forward) = if cfg!(target_os = "macos") { ("cmd+[", "cmd+]") } else { ("alt+arrowleft", "alt+arrowright") };
        press(&mut w, "cmd+n", "shell.new_chat", false, &|w| w.route() == "/");
        press(&mut w, back, "router.back", true, &|w| w.route() == session);
        press(&mut w, forward, "router.forward", true, &|w| w.route() == "/");
        press(&mut w, back, "router.back", true, &|w| w.route() == session);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn keys_typed_right_after_command_n_land_in_the_new_chat_in_its_first_frame() {
    let field = "#chat-composer >> role:textbox";
    let draft = |w: &mut Window| -> String {
        let node = w.app.find(field).expect("the composer's field");
        let editor = w.app.ui.editor_within(node).expect("its editor");
        editor.editor.borrow().text().to_string()
    };
    let composer = |w: &mut Window| -> zgx::scene::Rect {
        let node = w.app.find("#chat-composer").expect("the composer");
        w.app.ui.scene.borrow().transformed_bounds(node)
    };
    let mut w = mount();
    w.app.ui.scene.borrow_mut().resize(1600., 1000.);
    w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
    w.app.frames(30);
    let session = w.route();
    for at in [Focus::Composer, Focus::Nothing, Focus::Sidebar] {
        if w.route() != session {
            w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
            w.app.frames(30);
        }
        focus(&mut w, at);
        assert_eq!(draft(&mut w), "", "{at:?}: the session's draft starts empty");
        w.heard.borrow_mut().clear();
        w.app.keys("cmd+n");
        let heard: Vec<String> = w.heard.borrow_mut().drain(..).collect();
        assert_eq!(heard, ["shell.new_chat"], "{at:?}: ⌘N reached the new chat");
        assert!(w.app.host.run_command("shell.new_chat"));
        if !matches!(at, Focus::Composer) {
            w.app.frame();
        }
        w.app.ui.dispatch(InputEvent::Text("ad".into()));
        w.app.settle();
        w.app.frame();
        assert_eq!(w.route(), "/", "{at:?}: a new chat");
        assert!(w.app.find("#chat-session").is_none(), "{at:?}: the session's page is gone in the first frame");
        assert!(w.app.find("#chat-home").is_some(), "{at:?}: the new chat's page shows in the first frame");
        assert_eq!(draft(&mut w), "ad", "{at:?}: the keys are the new chat's draft");
        let first = composer(&mut w);
        w.app.frames(30);
        let rest = composer(&mut w);
        assert!(
            (first.y - rest.y).abs() < 0.5 && (first.height - rest.height).abs() < 0.5 && (first.x - rest.x).abs() < 0.5,
            "{at:?}: the composer rests where the first frame put it: {first:?}, then {rest:?}"
        );
        w.app.click(field);
        w.app.keys("cmd+a");
        w.app.key(zgx::input::Key::Backspace);
        w.app.frames(10);
        w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
        w.app.frames(30);
        assert_eq!(draft(&mut w), "", "{at:?}: nothing typed reached the session's draft");
    }
}

#[test]
fn alt_arrows_step_the_history_on_windows_and_linux_only() {
    let mac = cfg!(target_os = "macos");
    let mut wrong = Vec::new();
    for at in [Focus::Nothing, Focus::Composer] {
        let mut w = mount();
        w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
        w.app.frames(20);
        let session = w.route();
        w.press("cmd+n");
        assert_eq!(w.route(), "/");
        let (back, forward) = if mac { ("cmd+[", "cmd+]") } else { ("alt+arrowleft", "alt+arrowright") };
        focus(&mut w, at);
        let heard = w.press(back);
        if heard.as_deref() != Some("router.back") || w.route() != session {
            wrong.push(format!("{at:?}: {back} reached {heard:?}, at {}", w.route()));
        }
        focus(&mut w, at);
        let heard = w.press(forward);
        if heard.as_deref() != Some("router.forward") || w.route() != "/" {
            wrong.push(format!("{at:?}: {forward} reached {heard:?}, at {}", w.route()));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_mouse_side_buttons_step_the_history() {
    use zgx::input::{InputEvent, PointerButton};
    let mut w = mount();
    w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
    w.app.frames(20);
    let session = w.route();
    w.press("cmd+n");
    assert_eq!(w.route(), "/");
    let side = |w: &mut Window, n: u16, id: &str| {
        let b = w.app.bounds(id);
        let (x, y) = (b.x + b.width / 2., b.y + b.height / 2.);
        w.app.ui.dispatch(InputEvent::PointerDown { x, y, button: PointerButton::Other(n) });
        w.app.ui.dispatch(InputEvent::PointerUp { x, y, button: PointerButton::Other(n) });
        w.app.frames(30);
    };
    side(&mut w, 4, "#shell-chats");
    assert_eq!(w.route(), session, "X1 didn't go back");
    side(&mut w, 5, "#shell-chats");
    assert_eq!(w.route(), "/", "X2 didn't go forward");
    side(&mut w, 4, "#shell-sidebar");
    assert_eq!(w.route(), session, "X1 over the sidebar didn't go back");
}

#[test]
fn command_w_closes_the_visible_panels_tab_then_the_chats_tab_then_the_window() {
    for at in [Focus::Nothing, Focus::Composer, Focus::Sidebar, Focus::Editor] {
        let mut w = mount();
        w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
        w.app.frames(20);
        w.app.click("#titlebar >> role:button \"Panel\"");
        w.app.frames(40);
        w.app.click("#panel-open-files");
        w.app.frames(40);
        assert!(w.app.find("#panel-strip >> role:tab").is_some());
        let session = w.route();

        focus(&mut w, at);
        assert_eq!(w.press("cmd+w").as_deref(), Some("shell.close"));
        w.app.frames(30);
        assert!(w.app.find("#panel-strip >> role:tab").is_none(), "{at:?}: tab left open");
        assert!(!w.closed.get(), "{at:?}: window closed with the tab");
        assert_eq!(w.route(), session, "{at:?}: chat changed");

        assert_eq!(w.press("cmd+w").as_deref(), Some("shell.close"));
        w.app.frames(30);
        assert!(!w.closed.get(), "{at:?}: window closed with a chat open");
        assert_eq!(w.route(), "/", "{at:?}: the chat's tab stayed");

        assert_eq!(w.press("cmd+w").as_deref(), Some("shell.close"));
        assert!(w.closed.get(), "{at:?}: no chat, and the window stayed");
    }
}

#[test]
fn command_w_leaves_a_hidden_panels_tabs_intact() {
    let mut w = mount();
    w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
    w.app.frames(20);
    w.app.click("#titlebar >> role:button \"Panel\"");
    w.app.frames(40);
    w.app.click("#panel-open-files");
    w.app.frames(40);
    let tabs = |w: &mut Window| w.app.find("#panel-strip >> role:tab").is_some();
    assert!(tabs(&mut w), "the panel has a tab");
    focus(&mut w, Focus::Composer);
    assert_eq!(w.press("cmd+r").as_deref(), Some("shell.toggle_files"));
    assert_eq!(w.app.bounds("#shell-files").width, 0.);
    assert_eq!(w.press("cmd+w").as_deref(), Some("shell.close"));
    w.app.frames(30);
    assert!(!w.closed.get(), "⌘W with a hidden panel closed the window, with a chat open");
    assert_eq!(w.route(), "/", "⌘W with a hidden panel didn't close the chat's tab");
    w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
    w.app.frames(40);
    if w.app.bounds("#shell-files").width == 0. {
        w.press("cmd+r");
        w.app.frames(40);
    }
    assert!(tabs(&mut w), "⌘W closed a hidden panel's tab");
}

#[test]
fn command_w_active_tab_preserves_visibility_and_unsaved_file_gates() {
    let report = zgx_script::test_runner::run(&std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui"), Some("closing the active tab"), |outcome| {
        if let Some(failure) = &outcome.failure {
            eprintln!("{}: {failure}", outcome.name);
        }
    }).expect("panel tests load");
    assert_eq!(report.outcomes.len(), 3, "all active-tab regression tests ran");
    assert_eq!(report.failed(), 0, "{report:?}");
}

#[test]
fn command_digits_jump_to_the_sidebars_sessions_in_order() {
    let mut w = mount();
    let ids = [
        ("Fix the build", "a1"),
        ("Write the docs", "a2"),
        ("Tidy the tests", "a3"),
        ("Ship the release", "b1"),
        ("Answer the review", "b2"),
    ];
    let tree = w.app.tree();
    let mut rows: Vec<(f32, &str)> = Vec::new();
    for line in tree.lines() {
        for (title, id) in ids {
            if line.contains(&format!("button \"{title}\"")) {
                let y: f32 = line.rsplit(' ').nth(1).and_then(|xy| xy.split(',').nth(1)).and_then(|y| y.parse().ok()).unwrap();
                rows.push((y, id));
            }
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(rows.len(), ids.len(), "every session shows:\n{tree}");
    for (i, (_, id)) in rows.iter().enumerate() {
        assert_eq!(w.press(&format!("cmd+{}", i + 1)).as_deref(), Some(format!("shell.session_{}", i + 1).as_str()));
        assert_eq!(w.route(), format!("/session/{id}"), "⌘{} opens the row {}", i + 1, i + 1);
    }
    let was = w.route();
    w.press(&format!("cmd+{}", rows.len() + 1));
    assert_eq!(w.route(), was, "a digit with no row does nothing");
    w.app.click("#sidebar >> role:button \"Atlas\"");
    w.app.frames(40);
    w.press("cmd+1");
    assert_eq!(w.route(), "/session/a1", "Atlas folded, its working session is still ⌘1's");
    w.press("cmd+2");
    assert_eq!(w.route(), "/session/b1", "Atlas folded, ⌘2 is Borealis's first");
    w.press("cmd+3");
    assert_eq!(w.route(), "/session/b2", "Atlas's idle sessions are out of reach");
}

#[test]
fn the_next_previous_and_archive_shortcuts() {
    let mut w = mount();
    let order = ["a1", "a2", "a3", "b1", "b2"];
    assert_eq!(w.press("ctrl+tab").as_deref(), Some("shell.next_session"));
    assert_eq!(w.route(), "/session/a1", "from a new chat, ⌃Tab opens the first");
    for id in &order[1..] {
        w.press("ctrl+tab");
        assert_eq!(w.route(), format!("/session/{id}"));
    }
    w.press("ctrl+tab");
    assert_eq!(w.route(), "/session/a1", "past the last, round to the first");
    w.press("ctrl+shift+tab");
    assert_eq!(w.route(), "/session/b2", "before the first, round to the last");
    w.press("cmd+n");
    w.press("ctrl+shift+tab");
    assert_eq!(w.route(), "/session/b2", "from a new chat, ⌃⇧Tab opens the last");
    assert_eq!(w.press("cmd+shift+a").as_deref(), Some("shell.archive"));
    assert_eq!(w.route(), "/", "the session archived, a new chat");
    w.press("cmd+1");
    assert_eq!(w.route(), "/session/a1");
    w.press("cmd+shift+a");
    assert_eq!(w.route(), "/session/a1", "a working session isn't archived");
    assert!(!w.closed.get());
}

#[test]
fn command_e_and_j_toggle_the_panels_files_and_terminal() {
    let mut w = mount();
    w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
    w.app.frames(20);
    let open = |w: &mut Window| w.app.bounds("#shell-files").width > 0.;
    let tabs = |w: &mut Window, name: &str| w.app.tree().matches(&format!(" tab \"{name}\"")).count();
    let front = |w: &mut Window| -> Option<String> {
        let shows = |w: &mut Window, target: &str| {
            let t = zgx_script::driver::parse(target).unwrap();
            w.app.ui.prepare_frame();
            let found = zgx_script::driver::find_all(&w.app.ui, &w.app.handle, &t).unwrap_or_default();
            let scene = w.app.ui.scene.borrow();
            found.into_iter().any(|id| scene.layout_visible(id) && scene.bounds(id).width > 0.)
        };
        if !shows(w, "#panel") {
            None
        } else if shows(w, "#files-pane") {
            Some("Files".into())
        } else {
            Some("Terminal".into())
        }
    };
    assert!(!open(&mut w), "the panel starts closed");
    assert_eq!(w.press("cmd+e").as_deref(), Some("shell.toggle_files_tab"));
    w.app.frames(30);
    assert!(open(&mut w), "⌘E opens the panel");
    assert_eq!(front(&mut w).as_deref(), Some("Files"), "on a Files tab:\n{}", w.app.tree());
    assert_eq!(tabs(&mut w, "Files"), 1, "a new one");
    w.press("cmd+e");
    w.app.frames(30);
    assert!(!open(&mut w), "⌘E again, its Files in front: closed");
    assert_eq!(w.press("cmd+j").as_deref(), Some("shell.toggle_terminal"));
    w.app.frames(30);
    assert!(open(&mut w), "⌘J opens the panel");
    assert_eq!(front(&mut w).as_deref(), Some("Terminal"), "on a terminal:\n{}", w.app.tree());
    w.press("cmd+e");
    w.app.frames(30);
    assert!(open(&mut w), "⌘E with the terminal in front: still open");
    assert_eq!(front(&mut w).as_deref(), Some("Files"), "its Files tab brought to the front");
    assert_eq!(tabs(&mut w, "Files"), 1, "the one it had, not another");
    w.press("cmd+j");
    w.app.frames(30);
    assert_eq!(front(&mut w).as_deref(), Some("Terminal"), "and back to the terminal it had");
    w.press("cmd+j");
    w.app.frames(30);
    assert!(!open(&mut w), "⌘J again: closed");
}

#[test]
fn command_slash_opens_the_model_picker() {
    let mut w = mount();
    w.app.click("#shell-sidebar >> role:button \"Fix the build\"");
    w.app.frames(20);
    let open = |app: &mut TestApp| app.tree().lines().any(|l| l.contains(" dialog ") && !l.contains("Tooltip") && !l.ends_with(" hidden"));
    for at in [Focus::Composer, Focus::Sidebar] {
        focus(&mut w, at);
        assert!(!open(&mut w.app), "{at:?}: nothing open before");
        assert_eq!(w.press("cmd+/").as_deref(), Some("shell.model_picker"), "{at:?}");
        assert!(w.app.wait_until(|app| open(app)), "{at:?}: the picker opened");
        w.app.key(zgx::input::Key::Escape);
        w.app.frames(30);
    }
}

#[test]
fn command_slash_survives_a_swapped_composer() {
    let ui = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui");
    let report = zgx_script::test_runner::run(&ui, Some("after the composer is swapped"), |outcome| {
        if let Some(failure) = &outcome.failure {
            eprintln!("{}: {failure}", outcome.name);
        }
    })
    .expect("chat tests load");
    assert_eq!(report.outcomes.len(), 1, "{report:?}");
    assert_eq!(report.failed(), 0, "{report:?}");
}

fn hold(w: &mut Window, command: bool, shift: bool) {
    let mut held = zgx::input::Modifiers { shift, ..Default::default() };
    if cfg!(target_os = "macos") {
        held.meta = command;
    } else {
        held.control = command;
    }
    zgx::input::set_held_modifiers(&w.app.ui.runtime, held);
    w.app.frames(2);
}

fn hints(w: &mut Window) -> bool {
    let keys = if cfg!(target_os = "macos") { "⌘1" } else { "Ctrl+1" };
    w.app.tree().lines().any(|line| line.contains(&format!("text \"{keys}\"")))
}

#[test]
fn jump_hints_follow_command_held_alone() {
    let mut w = mount();
    assert!(!hints(&mut w), "none before ⌘ goes down");
    hold(&mut w, true, false);
    assert!(hints(&mut w), "⌘ alone: at once");
    hold(&mut w, true, true);
    assert!(!hints(&mut w), "⌘⇧: not alone");
    hold(&mut w, true, false);
    assert!(hints(&mut w), "⇧ let go: ⌘ alone again");

    assert_eq!(w.press("cmd+3").as_deref(), Some("shell.session_3"));
    assert!(hints(&mut w), "kept through ⌘3");

    w.app.keys("cmd+c");
    w.app.frames(2);
    assert!(!hints(&mut w), "⌘C hides them");
    hold(&mut w, false, false);
    hold(&mut w, true, false);
    assert!(hints(&mut w), "⌘ down again: back");

    assert_eq!(w.press("cmd+e").as_deref(), Some("shell.toggle_files_tab"));
    assert!(!hints(&mut w), "a command's key hides them");
    hold(&mut w, false, false);
    assert!(!hints(&mut w), "⌘ let go: gone");

    w.app.host.set_state("shell_palette_open", Value::Bool(true)).expect("the palette's state");
    w.app.frames(5);
    hold(&mut w, true, false);
    assert!(!hints(&mut w), "none over the palette");
    hold(&mut w, false, false);
}

#[test]
fn jump_hints_want_the_platforms_command_not_the_other() {
    let mut w = mount();
    let mac = cfg!(target_os = "macos");
    let other = zgx::input::Modifiers { control: mac, meta: !mac, ..Default::default() };
    zgx::input::set_held_modifiers(&w.app.ui.runtime, other);
    w.app.frames(2);
    assert!(!hints(&mut w), "the other alone: none");
    let both = zgx::input::Modifiers { control: true, meta: true, ..Default::default() };
    zgx::input::set_held_modifiers(&w.app.ui.runtime, both);
    w.app.frames(2);
    assert!(!hints(&mut w), "with the other: not alone");
    hold(&mut w, true, false);
    assert!(hints(&mut w), "⌘ alone: shown");
    hold(&mut w, false, false);
}

fn published(w: &Window, id: &str) -> Option<String> {
    w.app.host.commands().get().iter().find(|c| c.id == id).and_then(|c| c.key.clone())
}

#[test]
fn a_rebound_shortcut_takes_effect_at_once() {
    let mut w = mount();
    w.app.host.run_command("shell.settings");
    w.app.frames(20);
    w.app.click("#settings-nav >> role:tab \"Shortcuts\"");
    w.app.frames(30);
    assert_eq!(published(&w, "shell.toggle_terminal").as_deref(), Some("cmd+j"));

    let recorder = "#settings-page >> role:button ~\"Change Toggle terminal\"";
    w.app.click(recorder);
    w.app.frames(5);
    let other = if cfg!(target_os = "macos") { "ctrl+alt+t" } else { "meta+alt+t" };
    w.app.keys(other);
    w.app.frames(10);
    assert_eq!(published(&w, "shell.toggle_terminal").as_deref(), Some(other), "rebound at once");
    assert!(w.app.texts().iter().any(|t| t.contains("Reset")), "a rebound row offers Reset");

    w.app.click(recorder);
    w.app.frames(5);
    assert_eq!(w.press("cmd+b"), None, "⌘B goes to the recorder, not its command");
    assert_eq!(published(&w, "shell.toggle_terminal").as_deref(), Some(other), "a taken key is refused");
    assert_eq!(published(&w, "shell.toggle_sidebar").as_deref(), Some("cmd+b"));
    let said = w.app.texts();
    assert!(
        said.iter().any(|t| t.contains("is already assigned to Toggle sidebar")),
        "the refusal names its owner: {said:?}"
    );
    w.app.click(recorder);
    w.app.frames(5);
    assert_eq!(w.press("cmd+shift+y"), None);
    assert_eq!(published(&w, "shell.toggle_terminal").as_deref(), Some("shift+cmd+y"), "a free ⌘ key records");

    w.app.click("#settings-page >> role:button ~\"Reset Toggle terminal\"");
    w.app.frames(10);
    assert_eq!(published(&w, "shell.toggle_terminal").as_deref(), Some("cmd+j"));
    assert_eq!(w.app.error(), None);
}

#[test]
fn check_for_updates_and_settings_lead_the_application_menu() {
    let w = mount();
    let commands = w.app.host.commands().get();
    let bar = crate::menu_bar::Bar::of(&commands, &[], &[], None);
    assert_eq!(super::menu_bar_tests::refusal(&bar.menus), None);
    let menu = |label: &str| bar.menus.iter().find(|m| m.label == label).cloned();
    let application = menu(zgx_desktop::APPLICATION_MENU).expect("no application menu");
    let shown: Vec<String> = application
        .entries
        .iter()
        .map(|e| match e {
            zgx_desktop::AppMenuEntry::Item { label, action, accelerator, .. } => {
                format!("{label} [{}]{}", action.0, if accelerator.is_some() { " ⌘" } else { "" })
            }
            zgx_desktop::AppMenuEntry::Separator => "—".into(),
            _ => "?".into(),
        })
        .collect();
    assert_eq!(
        shown,
        ["Check for Updates… [shell.check_updates]", "—", "Settings [shell.settings] ⌘"],
        "{shown:?}"
    );
    let file = menu("File").expect("no File menu");
    assert!(
        !file.entries.iter().any(|e| matches!(e, zgx_desktop::AppMenuEntry::Item { action, .. } if action.0 == "shell.settings")),
        "Settings is still in File"
    );
    let mut w = w;
    assert!(w.app.host.run_command("shell.check_updates"), "no shell.check_updates command");
    w.app.frames(20);
    assert_eq!(w.route(), "/settings/about", "Check for Updates… didn't open About & updates");
}
