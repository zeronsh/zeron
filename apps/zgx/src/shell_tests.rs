use zgx::{
    scene::Rect,
    input::{InputEvent, Modifiers, PointerButton},
    widgets::WindowGesture,
};
use zgx_script::{ScriptHost, testing::TestApp};

const W: f32 = 1200.;
const H: f32 = 800.;
const STRIP_Y: f32 = 21.;

fn mount() -> TestApp {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/shell_fixture.luau");
    let app = TestApp::new(|runtime| ScriptHost::new(runtime, path));
    app.ui.scene.borrow_mut().resize(W, H);
    app.frames(30);
    app
}

fn press(app: &mut TestApp, x: f32, y: f32) -> Option<WindowGesture> {
    let _ = app.ui.take_window_gesture();
    let button = PointerButton::Primary;
    app.ui.dispatch_with_modifiers(InputEvent::PointerMove { x, y }, Modifiers::default());
    app.ui.dispatch_with_modifiers(InputEvent::PointerDown { x, y, button }, Modifiers::default());
    let gesture = app.ui.take_window_gesture();
    app.ui.dispatch_with_modifiers(InputEvent::PointerUp { x, y, button }, Modifiers::default());
    app.ui.input.forget_clicks();
    app.settle();
    gesture
}

fn controls(app: &mut TestApp, targets: &[&str]) -> Vec<Rect> {
    targets
        .iter()
        .filter_map(|target| {
            app.find(target)?;
            Some(app.bounds(target))
        })
        .filter(|b| b.y < STRIP_Y && b.y + b.height > STRIP_Y)
        .collect()
}

fn dead_zones(app: &mut TestApp, targets: &[&str]) -> Vec<f32> {
    let on = controls(app, targets);
    let mut dead = Vec::new();
    let mut x = 2.;
    while x < W - 2. {
        let near = on.iter().any(|b| x >= b.x - 2. && x <= b.x + b.width + 2.);
        if !near && press(app, x, STRIP_Y) != Some(WindowGesture::Drag) {
            dead.push(x);
        }
        x += 10.;
    }
    dead
}

const BAR: &[&str] = &[
    "role:button \"Toggle sidebar\"",
    "role:button \"Back\"",
    "role:button \"Forward\"",
    "role:button \"Sidebar view options\"",
    "role:button \"Panel\"",
    "#session-tabs >> role:tab",
    "role:button \"Expand panel\"",
    "role:button \"Show session details\"",
    "role:button \"Hide session details\"",
    "role:button \"Collapse panel\"",
    "\"Resize sidebar\"",
    "\"Resize files\"",
];

#[test]
fn the_title_bar_moves_the_window_across_its_width() {
    let mut app = mount();
    let mut dead: Vec<(&str, Vec<f32>)> = Vec::new();
    dead.push(("a new chat's strip", dead_zones(&mut app, BAR)));

    app.click("#shell-sidebar >> role:button \"Fix the build\"");
    app.frames(10);
    app.click("#titlebar >> role:button \"Panel\"");
    app.frames(40);
    assert!(app.find("#panel-strip").is_some(), "the panel's tabs show in its card");
    dead.push(("a session's strip, its files open", dead_zones(&mut app, BAR)));

    let files = app.bounds("#titlebar >> role:button \"Panel\"");
    let gesture = press(&mut app, files.x + files.width / 2., files.y + files.height / 2.);
    assert_eq!(gesture, None, "the files toggle keeps its press");
    app.frames(40);
    assert_eq!(app.bounds("#shell-files").width, 0., "the files toggle closed them");

    app.click("#titlebar >> role:button \"Toggle sidebar\"");
    app.frames(40);
    dead.push(("the collapsed window's strip", dead_zones(&mut app, BAR)));
    collapsed_alone(&mut app, "collapsed");
    let tab = app.bounds("#session-tabs >> role:tab \"Fix the build\"");
    let forward = app.bounds("#titlebar >> role:button \"Forward\"");
    assert!(tab.x >= forward.x + forward.width, "the tab {tab:?} runs under the controls (Forward {forward:?})");
    let mid = |b: Rect| b.y + b.height / 2.;
    assert!((mid(tab) - mid(forward)).abs() <= 1., "the tab {tab:?} isn't on the controls' line ({forward:?})");
    app.host.reload().expect("the reload failed");
    app.frames(40);
    collapsed_alone(&mut app, "reloaded");
    assert!(app.host.run_command("shell.new_chat"));
    app.frames(40);
    collapsed_alone(&mut app, "a new chat");
    app.click("#titlebar >> role:button \"Back\"");
    app.frames(40);
    app.click("#titlebar >> role:button \"Toggle sidebar\"");
    app.frames(40);

    app.click("#shell-sidebar >> role:button \"Local\"");
    app.frames(30);
    assert!(app.find("#settings").is_some(), "settings opened");
    dead.push(("settings' strip", dead_zones(&mut app, BAR)));
    let dead: Vec<_> = dead.into_iter().filter(|(_, zones)| !zones.is_empty()).collect();
    assert!(dead.is_empty(), "points on the strip that don't move the window: {dead:?}");
}

const EDGE: f32 = 5.;

fn collapsed_alone(app: &mut TestApp, when: &str) {
    assert!(app.find("#shell-rail").is_none(), "{when}: a rail shows");
    assert_eq!(app.bounds("#shell-sidebar").width, 0., "{when}: the sidebar still shows");
    let want = W - 2. * EDGE;
    app.wait_until(|app| app.bounds("#shell-page").width == want);
    assert_eq!(app.bounds("#shell-page").width, want, "{when}: the page isn't the window's width");
}

#[test]
fn a_double_click_on_the_strip_asks_for_the_title_bars_double_click() {
    let mut app = mount();
    let (x, y, button) = (700., STRIP_Y, PointerButton::Primary);
    let mut last = None;
    for _ in 0..2 {
        app.ui.dispatch_with_modifiers(InputEvent::PointerDown { x, y, button }, Modifiers::default());
        last = app.ui.take_window_gesture();
        app.ui.dispatch_with_modifiers(InputEvent::PointerUp { x, y, button }, Modifiers::default());
    }
    app.ui.input.forget_clicks();
    assert_eq!(last, Some(WindowGesture::DoubleClick));
}

fn preview_off(app: &mut TestApp, row: &str, dx: f32, dy: f32) -> (f32, f32) {
    let node = app.target(row).expect("the row");
    let b = app.ui.scene.borrow().hit_bounds(node);
    let (x, y) = (b.x + 40., b.y + b.height / 2.);
    let button = PointerButton::Primary;
    let m = Modifiers::default();
    app.ui.dispatch_with_modifiers(InputEvent::PointerMove { x, y }, m);
    app.ui.dispatch_with_modifiers(InputEvent::PointerDown { x, y, button }, m);
    for step in 1..=4 {
        let part = step as f32 / 4.;
        app.ui.dispatch_with_modifiers(InputEvent::PointerMove { x: x + dx * part, y: y + dy * part }, m);
        app.frames(2);
    }
    let drag = app.ui.input.drag_state().expect("a drag under way");
    let preview = drag.preview.expect("its preview");
    let at = drag.preview_origin.unwrap_or_else(|| {
        let p = app.ui.scene.borrow().transformed_bounds(preview);
        (p.x, p.y)
    });
    app.key(zgx::input::Key::Escape);
    app.ui.dispatch_with_modifiers(InputEvent::PointerUp { x: x + dx, y: y + dy, button }, m);
    app.ui.input.forget_clicks();
    app.frames(30);
    (at.0 - (b.x + dx), at.1 - (b.y + dy))
}

fn assert_under_pointer(app: &mut TestApp, what: &str, title: &str) {
    let off = preview_off(app, &format!("#shell-sidebar >> role:button \"{title}\""), 30., 60.);
    assert!(
        off.0.abs() < 0.5 && off.1.abs() < 0.5,
        "{what}: the preview stood {off:?} from where \"{title}\" was grabbed"
    );
}

#[test]
fn a_dragged_session_stays_where_it_was_grabbed() {
    let mut app = mount();
    assert_under_pointer(&mut app, "a project's row", "Fix the build");
    assert_under_pointer(&mut app, "a later project's row", "Ship the release");
    assert!(app.host.run_command("section"));
    app.frames(30);
    assert_under_pointer(&mut app, "a section's row", "Answer the review");
    assert!(app.host.run_command("pin"));
    app.frames(30);
    assert_under_pointer(&mut app, "a pinned row", "Write the docs");
    assert_under_pointer(&mut app, "a project's row, with pins", "Fix the build");
    assert!(app.host.run_command("many"));
    app.frames(30);
    app.scroll("#shell-sidebar >> role:button \"Ship the release\"", 1500.);
    app.frames(30);
    let row = (1..=400)
        .map(|i| format!("Many {i}"))
        .find(|title| {
            let target = format!("#shell-sidebar >> role:button \"{title}\"");
            app.find(&target).is_some_and(|_| {
                let b = app.bounds(&target);
                b.y > 200. && b.y < 600.
            })
        })
        .expect("a row in view, scrolled");
    assert_under_pointer(&mut app, "a row down a scrolled list", &row);
}

#[test]
fn a_plugins_title_bar_controls_stand_on_glass_over_art() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/titlebar_fixture.luau");
    let mut app = TestApp::new(|runtime| ScriptHost::new(runtime, path));
    app.ui.scene.borrow_mut().resize(W, H);
    app.frames(60);
    let island = "#titlebar-actions-island";
    assert!(app.opacity(island) > 0.99, "over art, holding Focus: its island");
    let row = app.bounds("#titlebar-actions");
    let glass = app.bounds(island);
    assert!(glass.x < row.x && glass.x + glass.width > row.x + row.width, "round the row");
    assert!(app.host.run_command("art"));
    app.frames(60);
    assert!(app.opacity(island) < 0.01, "no art, no island");
    assert!(app.host.run_command("art"));
    assert!(app.host.run_command("empty"));
    app.frames(60);
    assert!(app.opacity(island) < 0.01, "an empty row, no island");
}

#[test]
fn the_panels_edge_follows_the_pointer_at_once_and_opening_eases() {
    let mut app = mount();
    app.ui.scene.borrow_mut().resize(1600., 800.);
    app.frames(30);
    app.click("#shell-sidebar >> role:button \"Fix the build\"");
    app.frames(5);
    app.click("#titlebar >> role:button \"Panel\"");
    app.frames(2);
    let opening = app.bounds("#shell-files").width;
    app.frames(60);
    let open = app.bounds("#shell-files").width;
    assert!(opening > 0. && opening < open, "opening eases ({opening} of {open})");
    let edge = app.bounds("\"Resize files\"");
    let (x, y) = (edge.x + edge.width / 2., edge.y + edge.height / 2.);
    let (button, m) = (PointerButton::Primary, Modifiers::default());
    app.ui.dispatch_with_modifiers(InputEvent::PointerMove { x, y }, m);
    app.ui.dispatch_with_modifiers(InputEvent::PointerDown { x, y, button }, m);
    for step in 1..=5 {
        let to = x - 10. * step as f32;
        app.ui.dispatch_with_modifiers(InputEvent::PointerMove { x: to, y }, m);
        app.frames(1);
        let w = app.bounds("#shell-files").width;
        assert!((w - (open + 10. * step as f32)).abs() < 0.5, "step {step}: {w}, wanted {}", open + 10. * step as f32);
    }
    app.ui.dispatch_with_modifiers(InputEvent::PointerUp { x: x - 50., y, button }, m);
    app.ui.input.forget_clicks();
    app.frames(30);
    assert!((app.bounds("#shell-files").width - (open + 50.)).abs() < 0.5, "it stays where it was let go");
}

#[test]
fn the_places_plugins_target_are_there() {
    let mut app = mount();
    for target in ["#shell", "#shell-sidebar", "#sidebar", "#sidebar-actions", "#titlebar", "#titlebar-actions"] {
        assert!(app.find(target).is_some(), "no {target}:\n{}", app.tree());
    }
    assert!(app.find("#sidebar-actions >> role:button \"New chat\"").is_some(), "New chat isn't in #sidebar-actions");
    assert!(app.find("#shell-sidebar >> #sidebar").is_some(), "#sidebar isn't the sidebar's");
    assert!(app.find("#rail").is_none(), "a rail with the rail off");
    app.click("#shell-sidebar >> role:button \"Local\"");
    app.frames(30);
    for target in ["#settings-nav", "#settings-page"] {
        assert!(app.find(target).is_some(), "no {target}:\n{}", app.tree());
    }
}

#[test]
fn a_rested_on_session_shows_its_card() {
    let mut app = mount();
    let row = "#sidebar >> role:button \"Write the docs\"";
    let shown = |app: &mut TestApp, text: &str| x_of(app, &format!("\"{text}\"")).is_some();
    let r = app.bounds(row);
    for dx in [20., 24., 28.] {
        zgx_script::driver::hover_at(&mut app.ui, (r.x + dx, r.y + r.height / 2.));
        app.frames(1);
    }
    assert!(!shown(&mut app, "1h ago"), "not at once");
    assert!(app.wait_until(|app| shown(app, "1h ago")), "the card shows after a rest");
    app.frames(20);
    for text in ["MacBook Pro", "Atlas", "docs"] {
        assert!(shown(&mut app, text), "the card says {text:?}");
    }
    let (x, _) = x_of(&mut app, "\"1h ago\"").unwrap();
    assert!(x > r.x + r.width + 10., "the card's text at {x} stands right of the row {r:?}");
    assert!(app.find("role:dialog \"Tooltip\"").is_none(), "no tooltip around it");
    app.click(row);
    app.frames(20);
    assert!(!shown(&mut app, "1h ago"), "a press puts it away");
}

#[test]
fn a_session_is_renamed_in_its_row() {
    let mut app = mount();
    let calls = |app: &TestApp| {
        app.host
            .states()
            .into_iter()
            .find(|(n, _)| n == "calls" || n.ends_with("::calls"))
            .map_or(String::new(), |(_, v)| match v {
                zgx_script::Value::Str(s) => s.to_string(),
                _ => String::new(),
            })
    };
    let field = "#sidebar >> role:textbox \"Session name\"";
    app.double_click("#sidebar >> role:button \"Write the docs\"");
    app.wait_until(|app| app.find(field).is_some());
    assert!(app.find(field).is_some(), "a double click opens the field");
    assert!(app.ui.input.focused() == app.target(field).ok(), "focused, to type");
    app.ui.dispatch(zgx::input::InputEvent::Text("Write the guide".into()));
    app.key(zgx::input::Key::Enter);
    app.frames(10);
    assert!(app.find(field).is_none(), "↩ closes it");
    assert!(calls(&app).contains("rename:a2:Write the guide"), "↩ keeps it: {}", calls(&app));
    assert!(app.find("#sidebar >> role:button \"Write the guide\"").is_some(), "the row says so");
    app.double_click("#sidebar >> role:button \"Write the guide\"");
    assert!(app.wait_until(|app| app.find(field).is_some()), "open again");
    app.ui.dispatch(zgx::input::InputEvent::Text("Nope".into()));
    app.key(zgx::input::Key::Escape);
    app.frames(10);
    assert!(app.find(field).is_none(), "Esc closes it");
    assert!(!calls(&app).contains("Nope"), "Esc keeps the old name");
    crate::focus_tests::keys_on_row(&mut app, "#sidebar >> role:button \"Tidy the tests\"");
    app.keys("shift+F10");
    assert!(app.wait_until(|app| app.find("role:menuitem \"Rename\"").is_some()));
    app.frames(30);
    app.click("role:menuitem \"Rename\"");
    app.wait_until(|app| app.find(field).is_some());
    assert!(app.find(field).is_some(), "the menu's Rename opens the field in the row");
    assert!(app.find("role:dialog \"Rename session\"").is_none(), "not the dialog");
}

fn shift_click(app: &mut TestApp, target: &str) {
    held_click(app, target, Modifiers { shift: true, ..Modifiers::default() });
}

fn cmd_click(app: &mut TestApp, target: &str) {
    held_click(app, target, cmd(false));
}

fn cmd_shift_click(app: &mut TestApp, target: &str) {
    held_click(app, target, cmd(true));
}

/// ⌘ on macOS, Ctrl elsewhere: the platform's own.
fn cmd(shift: bool) -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers { meta: true, shift, ..Modifiers::default() }
    } else {
        Modifiers { control: true, shift, ..Modifiers::default() }
    }
}

fn held_click(app: &mut TestApp, target: &str, held: Modifiers) {
    let b = app.bounds(target);
    let (x, y) = (b.x + b.width / 2., b.y + b.height / 2.);
    let button = PointerButton::Primary;
    app.ui.dispatch_with_modifiers(InputEvent::PointerMove { x, y }, held);
    app.ui.dispatch_with_modifiers(InputEvent::PointerDown { x, y, button }, held);
    app.ui.dispatch_with_modifiers(InputEvent::PointerUp { x, y, button }, held);
    app.ui.input.forget_clicks();
    app.frames(10);
}
fn menu_on(app: &mut TestApp, target: &str, item: &str) {
    let b = app.bounds(target);
    zgx_script::driver::right_click_at(&mut app.ui, (b.x + b.width / 2., b.y + b.height / 2.));
    app.wait_until(|app| app.find(item).is_some());
    app.frames(20);
}
fn state_text(app: &TestApp, name: &str) -> String {
    let own = format!("::{name}");
    app.host
        .states()
        .into_iter()
        .find(|(n, _)| n == name || n.ends_with(&own))
        .map_or(String::new(), |(_, v)| format!("{v:?}"))
}

#[test]
fn shift_clicked_sessions_are_acted_on_together() {
    const BUILD: &str = "#sidebar >> role:button \"Fix the build\"";
    const DOCS: &str = "#sidebar >> role:button \"Write the docs\"";
    const TESTS: &str = "#sidebar >> role:button \"Tidy the tests\"";
    const RELEASE: &str = "#sidebar >> role:button \"Ship the release\"";
    const REVIEW: &str = "#sidebar >> role:button \"Answer the review\"";
    const PIN: &str = "role:menuitem \"Pin\"";
    const RENAME: &str = "role:menuitem \"Rename\"";
    let marks = |app: &TestApp| {
        let text = state_text(app, "shell_sidebar_marked");
        ["a1", "a2", "a3", "b1", "b2"].into_iter().filter(|id| text.contains(id)).collect::<Vec<_>>()
    };
    let mut app = mount();
    app.click(RELEASE);
    app.frames(20);
    let open = state_text(&app, "shell_selected");
    assert!(open.contains("b1"), "opened: {open}");

    shift_click(&mut app, BUILD);
    assert_eq!(marks(&app), ["a1", "a2", "a3", "b1"], "everything between");
    shift_click(&mut app, TESTS);
    assert_eq!(marks(&app), ["a3", "b1"], "nearer, fewer");
    shift_click(&mut app, REVIEW);
    assert_eq!(marks(&app), ["b1", "b2"], "the other way");
    shift_click(&mut app, DOCS);
    assert_eq!(marks(&app), ["a2", "a3", "b1"]);
    assert_eq!(state_text(&app, "shell_selected"), open, "nothing opened");

    menu_on(&mut app, TESTS, PIN);
    assert!(app.find(PIN).is_some(), "their menu:\n{}", app.tree());
    for single in [RENAME, "role:menuitem \"Copy\""] {
        assert!(app.find(single).is_none(), "{single} is one session's");
    }
    for several in ["role:menuitem \"Move to\"", "role:menuitem \"Archive\"", "role:menuitem \"Delete…\""] {
        assert!(app.find(several).is_some(), "{several}");
    }
    app.click(PIN);
    app.wait_until(|app| state_text(app, "shell_places").contains("a2"));
    app.frames(30);
    let places = state_text(&app, "shell_places");
    assert!(["a2", "a3", "b1"].iter().all(|id| places.contains(id)) && !places.contains("b2"), "those pinned: {places}");

    menu_on(&mut app, DOCS, "role:menuitem \"Unpin\"");
    app.click("role:menuitem \"Unpin\"");
    app.wait_until(|app| !state_text(app, "shell_places").contains("a2"));
    app.frames(30);
    let places = state_text(&app, "shell_places");
    assert!(!places.contains("a3") && !places.contains("b1"), "all unpinned: {places}");

    menu_on(&mut app, REVIEW, RENAME);
    assert!(app.find(RENAME).is_some(), "its own menu");
    assert!(marks(&app).is_empty(), "let go");
    app.key(zgx::input::Key::Escape);
    app.frames(30);

    shift_click(&mut app, DOCS);
    assert_eq!(marks(&app), ["a2", "a3", "b1"]);
    app.click(RELEASE);
    app.frames(10);
    assert!(marks(&app).is_empty(), "a plain click lets them go");
    shift_click(&mut app, DOCS);
    assert!(!marks(&app).is_empty());
    app.click("#sidebar-actions >> role:button \"New chat\"");
    app.frames(20);
    assert!(marks(&app).is_empty(), "a new chat lets them go");

    shift_click(&mut app, TESTS);
    assert_eq!(marks(&app), ["a3"], "the first alone");
    shift_click(&mut app, REVIEW);
    assert_eq!(marks(&app), ["a3", "b1", "b2"]);
    menu_on(&mut app, TESTS, "role:menuitem \"Delete…\"");
    app.click("role:menuitem \"Delete…\"");
    let dialog = "role:dialog \"Delete 3 sessions?\"";
    assert!(app.wait_until(|app| app.find(dialog).is_some()), "{}", app.tree());
    app.frames(30);
    app.click(&format!("{dialog} >> role:button \"Delete\""));
    assert!(app.wait_until(|app| [TESTS, RELEASE, REVIEW].iter().all(|row| app.find(row).is_none())), "all gone");
    assert!(app.find(DOCS).is_some(), "the rest stay");
}

#[test]
fn cmd_clicked_sessions_are_picked_one_by_one() {
    const BUILD: &str = "#sidebar >> role:button \"Fix the build\"";
    const DOCS: &str = "#sidebar >> role:button \"Write the docs\"";
    const TESTS: &str = "#sidebar >> role:button \"Tidy the tests\"";
    const RELEASE: &str = "#sidebar >> role:button \"Ship the release\"";
    const REVIEW: &str = "#sidebar >> role:button \"Answer the review\"";
    let marks = |app: &TestApp| {
        let text = state_text(app, "shell_sidebar_marked");
        ["a1", "a2", "a3", "b1", "b2"].into_iter().filter(|id| text.contains(id)).collect::<Vec<_>>()
    };
    let mut app = mount();
    app.click(RELEASE);
    app.frames(20);
    let open = state_text(&app, "shell_selected");
    assert!(open.contains("b1"), "opened: {open}");

    cmd_click(&mut app, BUILD);
    assert_eq!(marks(&app), ["a1", "b1"], "the open one and it");
    cmd_click(&mut app, TESTS);
    assert_eq!(marks(&app), ["a1", "a3", "b1"], "one more, none between");
    cmd_click(&mut app, BUILD);
    assert_eq!(marks(&app), ["a3", "b1"], "taken away again");
    assert_eq!(state_text(&app, "shell_selected"), open, "nothing opened");

    cmd_click(&mut app, RELEASE);
    assert_eq!(marks(&app), ["a3"], "the open one taken away, others kept");
    let fill = |app: &mut TestApp, row: &str| {
        let id = app.target(row).unwrap_or_else(|e| panic!("{row}: {e:?}"));
        match app.ui.scene.borrow().kind(id) {
            zgx::scene::NodeKind::Panel { quad, .. } | zgx::scene::NodeKind::Quad(quad) => quad.fill,
            other => panic!("{row} paints no box: {other:?}"),
        }
    };
    app.ui.dispatch_with_modifiers(InputEvent::PointerMove { x: W - 40., y: H / 2. }, Modifiers::default());
    app.frames(40);
    let (opened, plain, picked) = (fill(&mut app, RELEASE), fill(&mut app, BUILD), fill(&mut app, TESTS));
    assert_ne!(opened, plain, "the open one unmarked still shows as open");
    assert_ne!(opened, picked, "and not as marked");
    cmd_click(&mut app, RELEASE);
    assert_eq!(marks(&app), ["a3", "b1"], "back in");

    cmd_click(&mut app, BUILD);
    shift_click(&mut app, DOCS);
    assert_eq!(marks(&app), ["a1", "a2"], "⇧ alone marks the run from the last one picked, and only it");

    cmd_click(&mut app, REVIEW);
    assert_eq!(marks(&app), ["a1", "a2", "b2"]);
    cmd_shift_click(&mut app, RELEASE);
    assert_eq!(marks(&app), ["a1", "a2", "b1", "b2"], "⌘⇧ adds the run, keeping the rest");
    shift_click(&mut app, TESTS);
    assert_eq!(marks(&app), ["a3", "b1", "b2"], "the anchor stayed where ⌘ last put it");
    cmd_click(&mut app, TESTS);
    assert_eq!(marks(&app), ["b1", "b2"], "one taken out of the run");

    menu_on(&mut app, RELEASE, "role:menuitem \"Archive\"");
    assert!(app.find("role:menuitem \"Move to\"").is_some(), "their menu:\n{}", app.tree());
    assert!(app.find("role:menuitem \"Rename\"").is_none(), "not one session's");
    app.key(zgx::input::Key::Escape);
    app.frames(30);

    app.click(BUILD);
    app.frames(10);
    assert!(marks(&app).is_empty(), "a plain click lets them go");
    cmd_click(&mut app, BUILD);
    assert!(marks(&app).is_empty(), "the open one alone, taken away, leaves none");
}

#[test]
fn a_shift_click_skips_what_is_folded_away() {
    let mut app = mount();
    app.click("#sidebar >> role:button \"Answer the review\"");
    app.frames(20);
    app.click("#sidebar >> role:button \"Atlas\"");
    app.frames(60);
    assert!(app.find("#sidebar >> role:button \"Write the docs\"").is_none(), "folded:\n{}", app.tree());
    shift_click(&mut app, "#sidebar >> role:button \"Fix the build\"");
    let marked = state_text(&app, "shell_sidebar_marked");
    assert!(["a1", "b1", "b2"].iter().all(|id| marked.contains(id)), "{marked}");
    assert!(!marked.contains("a2") && !marked.contains("a3"), "hidden ones left: {marked}");
}

fn x_of(app: &mut TestApp, selector: &str) -> Option<(f32, f32)> {
    let target = zgx_script::driver::parse(selector).ok()?;
    app.ui.prepare_frame();
    let found = zgx_script::driver::find_all(&app.ui, &app.handle, &target).unwrap_or_default();
    let scene = app.ui.scene.borrow();
    let id = found.into_iter().find(|&id| scene.layout_visible(id))?;
    let b = scene.transformed_bounds(id);
    Some((b.x, b.width))
}

#[test]
fn a_sessions_copy_menu_copies_and_says_so() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/shell_fixture.luau");
    let mut app = TestApp::with_desktop(|runtime| ScriptHost::new(runtime, path.clone()));
    app.ui.scene.borrow_mut().resize(W, H);
    app.frames(30);
    crate::focus_tests::keys_on_row(&mut app, "#sidebar >> role:button \"Write the docs\"");
    app.keys("shift+F10");
    assert!(app.wait_until(|app| app.find("role:menuitem \"Copy\"").is_some()));
    app.frames(20);
    app.click("role:menuitem \"Copy\"");
    assert!(app.wait_until(|app| app.find("role:menuitem \"Harness session ID\"").is_some()), "the submenu:\n{}", app.tree());
    assert!(app.find("role:menuitem \"Codex conversation link\"").is_some(), "a Codex thread's link");
    app.frames(20);
    app.click("role:menuitem \"Codex conversation link\"");
    app.wait_until(|app| !app.desktop.as_ref().unwrap().clipboard().is_empty());
    assert_eq!(app.desktop.as_ref().unwrap().clipboard(), "codex://threads/th%207%2Fa", "its id encoded, as production's");
    assert!(app.wait_until(|app| app.find("\"Codex conversation link copied\"").is_some()), "said so");
    let mut app = TestApp::with_desktop(|runtime| ScriptHost::new(runtime, path.clone()));
    app.ui.scene.borrow_mut().resize(W, H);
    app.frames(30);
    crate::focus_tests::keys_on_row(&mut app, "#sidebar >> role:button \"Tidy the tests\"");
    app.keys("shift+F10");
    assert!(app.wait_until(|app| app.find("role:menuitem \"Copy\"").is_some()));
    app.frames(20);
    app.click("role:menuitem \"Copy\"");
    assert!(app.wait_until(|app| app.find("role:menuitem \"Session ID\"").is_some()));
    assert!(app.find("role:menuitem \"Harness session ID\"").is_none(), "no harness id, none offered");
    app.frames(20);
    app.click("role:menuitem \"Zeron conversation link\"");
    assert!(
        app.wait_until(|app| app.desktop.as_ref().unwrap().clipboard().starts_with("zeron://open/chat/a3?workspace=")),
        "the Zeron link: {:?}",
        app.desktop.as_ref().unwrap().clipboard()
    );
    assert!(app.wait_until(|app| app.find("\"Zeron conversation link copied\"").is_some()), "said so");
}

#[test]
fn deleting_a_session_asks_first() {
    let mut app = mount();
    let calls = |app: &TestApp| {
        app.host.states().into_iter().find(|(n, _)| n == "calls" || n.ends_with("::calls")).map_or(String::new(), |(_, v)| match v {
            zgx_script::Value::Str(s) => s.to_string(),
            _ => String::new(),
        })
    };
    let ask = |app: &mut TestApp| {
        crate::focus_tests::keys_on_row(app, "#sidebar >> role:button \"Tidy the tests\"");
        app.keys("shift+F10");
        assert!(app.wait_until(|app| app.find("role:menuitem \"Delete…\"").is_some()));
        app.frames(20);
        app.click("role:menuitem \"Delete…\"");
        let open = |app: &mut TestApp| {
            app.host.states().into_iter().any(|(n, v)| n.ends_with("::shell_delete_open") && v == zgx_script::Value::Bool(true))
        };
        assert!(app.wait_until(|app| open(app)), "the question");
        app.frames(60);
        app.ui.prepare_frame();
    };
    ask(&mut app);
    assert!(app.find("\"“Tidy the tests” will be permanently deleted. This can’t be undone.\"").is_some(), "its title in it:\n{}", app.tree());
    app.click("role:dialog \"Delete session?\" >> role:button \"Cancel\"");
    app.frames(30);
    assert!(!calls(&app).contains("delete:a3"), "Cancel keeps it");
    let mut app = mount();
    ask(&mut app);
    app.click("role:dialog \"Delete session?\" >> role:button \"Delete\"");
    assert!(app.wait_until(|app| calls(app).contains("delete:a3")), "Delete deletes it: {}", calls(&app));
}

#[test]
fn the_panels_edge_resizes_from_the_keys() {
    let mut app = mount();
    app.click("#shell-sidebar >> role:button \"Fix the build\"");
    app.frames(20);
    app.click("#titlebar >> role:button \"Panel\"");
    app.frames(60);
    let edge = app.target("role:slider \"Resize files\"").expect("the edge, a slider of the panel's width");
    assert!(app.ui.input.focus(&app.ui.scene, Some(edge)), "it takes focus");
    let w = |app: &mut TestApp| app.bounds("#shell-files").width;
    let open = w(&mut app);
    app.keys("shift+ArrowRight");
    app.frames(40);
    assert!((w(&mut app) - (open - 64.)).abs() < 0.5, "⇧→ four steps narrower: {} from {open}", w(&mut app));
    app.key(zgx::input::Key::ArrowLeft);
    app.frames(40);
    assert!((w(&mut app) - (open - 64. + 16.)).abs() < 0.5, "← a step wider: {}", w(&mut app));
    for _ in 0..40 {
        app.key(zgx::input::Key::ArrowLeft);
    }
    app.frames(40);
    let side = app.bounds("#shell-sidebar").width;
    assert!(W - side - w(&mut app) >= 300. - 0.5, "the chat keeps its least");
}

#[test]
fn a_session_dropped_on_the_chat_is_mentioned() {
    use zgx::input::{InputEvent, PointerButton};
    let mut app = mount();
    app.click("#sidebar >> role:button \"Fix the build\"");
    app.frames(20);
    let row = app.bounds("#sidebar >> role:button \"Write the docs\"");
    let to = app.bounds("#chat-composer");
    let (x0, y0) = (row.x + 40., row.y + row.height / 2.);
    let (x1, y1) = (to.x + to.width / 2., to.y + to.height / 2.);
    let button = PointerButton::Primary;
    app.ui.dispatch(InputEvent::PointerMove { x: x0, y: y0 });
    app.ui.dispatch(InputEvent::PointerDown { x: x0, y: y0, button });
    for i in 1..=12 {
        let t = i as f32 / 12.;
        app.ui.dispatch(InputEvent::PointerMove { x: x0 + (x1 - x0) * t, y: y0 + (y1 - y0) * t });
        app.frames(1);
    }
    app.frames(5);
    assert!(app.find("#chat-drop-mention").is_some(), "carried over the chat: Drop to mention\n{}", app.tree());
    assert!(app.find("#chat-drop").is_none(), "not Drop to attach");
    app.ui.dispatch(InputEvent::PointerUp { x: x1, y: y1, button });
    app.ui.input.forget_clicks();
    app.frames(20);
    assert!(app.find("#chat-drop-mention").is_none(), "dropped: gone");
    assert!(app.find("#chat-composer >> \"Write the docs\"").is_some(), "a chip for it on the composer:\n{}", app.tree());
}

fn said(app: &TestApp) -> String {
    app.host.states().into_iter().find(|(n, _)| n == "calls" || n.ends_with("::calls")).map_or(String::new(), |(_, v)| match v {
        zgx_script::Value::Str(s) => s.to_string(),
        _ => String::new(),
    })
}

fn project_menu(app: &mut TestApp, project: &str, item: &str) {
    let head = app.bounds(&format!("#sidebar >> \"{project}\""));
    zgx_script::driver::right_click_at(&mut app.ui, (head.x + head.width / 2., head.y + head.height / 2.));
    let item = format!("role:menuitem \"{item}\"");
    assert!(app.wait_until(|app| app.find(&item).is_some()), "the project's menu:\n{}", app.tree());
    app.frames(20);
    app.click(&item);
}

fn dialog_open(app: &TestApp, name: &str) -> bool {
    app.host.states().into_iter().any(|(n, v)| n.ends_with(&format!("::{name}")) && v == zgx_script::Value::Bool(true))
}

#[test]
fn a_projects_header_renames_it() {
    let mut app = mount();
    project_menu(&mut app, "Borealis", "Edit project…");
    assert!(app.wait_until(|app| dialog_open(app, "project_edit_open")), "the question");
    app.frames(60);
    assert_eq!(app.text("role:dialog \"Edit project\" >> role:textbox"), "Borealis", "its name to start from");
    app.fill("role:dialog \"Edit project\" >> role:textbox", "  Aurora  ");
    app.frames(10);
    app.click("role:dialog \"Edit project\" >> role:button \"Save\"");
    assert!(app.wait_until(|app| said(app).contains("rename_project:borealis:Aurora")), "renamed, trimmed: {}", said(&app));
    assert!(app.wait_until(|app| app.find("#sidebar >> \"Aurora\"").is_some()), "its header says so");
}

#[test]
fn removing_a_project_asks_first() {
    let mut app = mount();
    project_menu(&mut app, "Borealis", "Remove…");
    assert!(app.wait_until(|app| dialog_open(app, "shell_project_remove_open")), "the question");
    app.frames(60);
    app.ui.prepare_frame();
    assert!(
        app.find("\"Removing “Borealis” permanently deletes its 2 sessions on devbox. This can’t be undone.\"").is_some(),
        "what goes with it:\n{}",
        app.tree()
    );
    app.click("role:dialog \"Remove project?\" >> role:button \"Cancel\"");
    app.frames(30);
    assert!(!said(&app).contains("delete_project"), "Cancel keeps it");
    let mut app = mount();
    project_menu(&mut app, "Borealis", "Remove…");
    assert!(app.wait_until(|app| dialog_open(app, "shell_project_remove_open")));
    app.frames(60);
    app.click("role:dialog \"Remove project?\" >> role:button \"Remove\"");
    assert!(app.wait_until(|app| said(app).contains("delete_project:borealis")), "Remove removes it: {}", said(&app));
    assert!(
        app.wait_until(|app| {
            app.frames(1);
            app.find("#sidebar >> role:button \"Ship the release\"").is_none()
        }),
        "its sessions with it"
    );
}

#[test]
fn a_tab_carried_near_an_end_of_its_strip_scrolls_it() {
    let mut app = mount();
    app.ui.scene.borrow_mut().resize(800., H);
    app.frames(30);
    assert!(app.host.run_command("partner_chats"));
    app.frames(10);
    app.click("#shell-sidebar >> role:button \"Answer the review\"");
    app.frames(30);
    let rows: Vec<String> = ["a1", "a2", "a3", "b1", "b2"]
        .iter()
        .enumerate()
        .map(|(i, id)| format!(r#"{{"kind":"row","key":"{id}","children":[{{"kind":"leaf","id":"{id}"}},{{"kind":"leaf","id":"p{}"}}]}}"#, i + 1))
        .collect();
    let tabs = zgx_script::Value::from_json(&format!("[{}]", rows.join(","))).unwrap();
    app.host.set_state("screens/shell/split.luau::inset_split_trees", tabs).unwrap();
    app.frames(60);
    let room = app.bounds("#session-tabs-scroll");
    let first = app.bounds("#session-tab-a1").x;
    assert!(first < room.x - 1., "the strip overflows, scrolled past its start: a1 at {first}, the strip at {}", room.x);
    let from = app.bounds("#session-tab-b2");
    let (x, y) = (from.x + from.width / 2., from.y + from.height / 2.);
    let button = PointerButton::Primary;
    app.ui.dispatch(InputEvent::PointerMove { x, y });
    app.ui.dispatch(InputEvent::PointerDown { x, y, button });
    app.frames(2);
    let to = room.x + 8.;
    for i in 1..=20 {
        let px = x + (to - x) * i as f32 / 20.;
        app.ui.dispatch(InputEvent::PointerMove { x: px, y });
        app.frames(1);
    }
    let held = app.bounds("#session-tab-a1").x;
    app.frames(60);
    let after = app.bounds("#session-tab-a1").x;
    assert!(after > held + 20., "held near the start, the strip scrolls toward it: a1 {held} then {after}");
    app.ui.dispatch(InputEvent::PointerUp { x: to, y, button });
    app.ui.input.forget_clicks();
    app.frames(60);
    let shell = app.bounds("#shell");
    let from = app.bounds("#session-tab-a2");
    let (x, y) = (from.x + from.width / 2., from.y + from.height / 2.);
    app.ui.dispatch(InputEvent::PointerMove { x, y });
    app.ui.dispatch(InputEvent::PointerDown { x, y, button });
    app.frames(2);
    for i in 1..=20 {
        app.ui.dispatch(InputEvent::PointerMove { x: x + i as f32 * 5., y: y + i as f32 * 15. });
        app.frames(1);
    }
    app.frames(20);
    let held = app.bounds("#shell");
    assert_eq!(held, shell, "held off the strip, the window's content keeps its room");
    app.ui.dispatch(InputEvent::PointerUp { x: x + 100., y: y + 300., button });
    app.ui.input.forget_clicks();
    app.frames(60);
    assert_eq!(app.error(), None);
}

#[test]
fn multi_org_switcher_and_settings_luau_suites_pass() {
    let ui = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui");
    for filter in [
        "multi-org:",
        "each heading shows once, its pages under it, ahead of Archived",
        "opening a page asks once a visit, not again as it builds again",
        "a member who isn't an admin sees roles, not the ways to change them",
    ] {
        let report = zgx_script::test_runner::run(&ui, Some(filter), |outcome| {
            if let Some(failure) = &outcome.failure {
                eprintln!("{}: {failure}", outcome.name);
            }
        })
        .expect("luau tests run");
        assert!(!report.outcomes.is_empty(), "no test matched {filter:?}");
        assert_eq!(report.failed(), 0, "{filter}: {report:?}");
    }
}

#[test]
fn multiplayer_m2_luau_suite_passes() {
    let ui = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui");
    let report = zgx_script::test_runner::run(&ui, Some("multiplayer-m2:"), |outcome| {
        if let Some(failure) = &outcome.failure {
            eprintln!("{}: {failure}", outcome.name);
        }
    })
    .expect("luau tests run");
    assert!(!report.outcomes.is_empty(), "no test matched multiplayer-m2:");
    assert_eq!(report.failed(), 0, "multiplayer-m2: {report:?}");
}
