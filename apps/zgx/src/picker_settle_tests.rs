use zgx_script::{ScriptHost, testing::TestApp};

fn on_the_box() -> TestApp {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/chat_fixture.luau");
    let app = TestApp::new(|runtime| ScriptHost::new(runtime, path));
    app.ui.scene.borrow_mut().resize(900., 700.);
    app.frames(30);
    assert_eq!(app.error(), None, "the fixture failed");
    assert!(app.host.run_command("go_s2"));
    app.frames(30);
    assert!(app.host.run_command("session_on_box"));
    app.frames(30);
    app
}

#[test]
fn a_device_that_doesnt_answer_leaves_the_picker_at_rest_once_settled() {
    let mut app = on_the_box();
    assert!(app.host.run_command("catalog_box_looking"));
    app.frames(60);
    assert!(app.clock.wants_frame(), "looking: the picker's skeleton breathes");
    assert!(app.host.run_command("catalog_box_settled"));
    app.frames(60);
    assert_eq!(app.error(), None);
    assert!(!app.clock.wants_frame(), "settled: nothing breathes, no frames asked for");
    assert!(app.target("role:button \"Model\"").is_ok(), "the model chip still there");
}

#[test]
fn new_projects_loading_rows_stop_breathing_once_loaded() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/shell_fixture.luau");
    let mut app = TestApp::new(|runtime| ScriptHost::new(runtime, path));
    app.ui.scene.borrow_mut().resize(1200., 800.);
    app.frames(30);
    assert_eq!(app.error(), None, "the shell failed");
    assert!(app.host.run_command("fixture.no_sessions"));
    app.frames(60);
    assert!(!app.clock.wants_frame(), "at rest before: no frames asked for");
    assert!(app.host.run_command("fixture.slow_folders"));
    assert!(app.host.run_command("shell.new_project"));
    app.frames(30);
    let option = |label: &str| format!("#palette-list >> role:option \"{label}\"");
    for (pick, then) in [("MacBook Pro", "Home"), ("Home", "code")] {
        app.click(&option(pick));
        app.frames(20);
        assert!(app.clock.wants_frame(), "loading {pick}: its rows breathe");
        let next = option(then);
        assert!(app.wait_until(|app| app.find(&next).is_some()), "{then} listed");
    }
    app.frames(60);
    assert_eq!(app.error(), None);
    for _ in 0..4 {
        app.key(zgx::input::Key::Escape);
        app.frames(30);
    }
    app.frames(60);
    assert!(!app.clock.wants_frame(), "loaded and closed: nothing breathes, no frames asked for");
}
