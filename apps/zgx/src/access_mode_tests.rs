use zgx_script::{ScriptHost, Value, testing::TestApp};

#[test]
fn unsupported_modes_block_sending_until_explicitly_changed() {
    for (mode, label) in [
        ("auto", "Auto"),
        ("supervised", "Supervised"),
        ("edits", "Auto-accept edits"),
    ] {
        check_unavailable(mode, label);
    }
}

fn check_unavailable(mode: &str, label: &str) {
    let path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/auto_access_fixture.luau");
    let mut app = TestApp::new(|runtime| ScriptHost::new(runtime, path));
    app.ui.scene.borrow_mut().resize(900., 600.);
    app.frames(30);

    let offered = app.host.shared("test_composer_auto", Value::Bool(true));
    let access = app.host.shared("test_composer_access", Value::from("auto"));
    access.set(Value::from(mode));
    app.frames(10);
    assert!(app.wait_until(|app| app.texts().concat().contains(label)));
    let unavailable = format!("{label} unavailable");
    offered.set(Value::Bool(false));
    app.frames(30);
    assert!(app.texts().concat().contains(&unavailable));
    assert_eq!(
        access.get(),
        Value::from(mode),
        "never silently grant full access"
    );
    let draft = app.host.shared("test_composer_draft", Value::from(""));
    let sent = app.host.shared("test_composer_sent", Value::from(""));
    draft.set(Value::from("hello"));
    app.frames(10);
    app.click("role:button \"Send message\"");
    app.frames(10);
    assert_eq!(sent.get(), Value::from(""), "sent with an unavailable mode");
    assert_eq!(draft.get(), Value::from("hello"), "the draft stays");
    app.hover("role:button \"Access\"");
    app.frames(10);
    app.hover("role:button \"Send message\"");
    assert!(app.wait_until(|app| app.texts().concat().contains("Choose another access mode to send.")));
    app.click("role:button \"Access\"");
    app.frames(30);
    assert!(
        app.texts()
            .iter()
            .any(|text| text.contains("Choose another access mode or agent."))
    );
    app.click("role:option \"Full access Run commands and edits without asking.\"");
    app.frames(30);
    assert_eq!(access.get(), Value::from("full"));
    assert!(app.wait_until(|app| !app.texts().concat().contains(&unavailable)));
    app.click("role:button \"Send message\"");
    app.frames(10);
    assert_eq!(sent.get(), Value::from("hello"));
    assert_eq!(app.error(), None);
}
