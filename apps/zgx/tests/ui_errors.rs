use std::path::PathBuf;

use zgx_script::{ScriptHost, Value, testing::TestApp};

fn ui_dir() -> PathBuf {
    std::env::var_os("ZERON_ZGX_TEST_UI")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui"))
}

fn mount_fixture() -> TestApp {
    let app = TestApp::new(|runtime| {
        let host = ScriptHost::new(runtime, ui_dir().join("ui_errors_fixture.luau"));
        host.window_size(runtime.signal((1000., 1400.)));
        host
    });
    app.ui.scene.borrow_mut().resize(1000., 1400.);
    app.frames(30);
    assert_eq!(app.error(), None, "ui_errors_fixture failed on mount");
    app
}

#[test]
fn tool_detail_short_truncated_execution_key_and_sparse_blob() {
    let mut app = mount_fixture();

    app.click(r#"role:button "Ran 7 commands · 1 failed""#);
    app.frames(25);
    assert_eq!(app.error(), None, "activity group with duplicate and missing ids errored");

    app.click(r#"role:button "Ran 1 command""#);
    app.frames(20);
    assert_eq!(app.error(), None, "second activity group errored");

    app.click(r#"role:button "Ran missing id""#);
    app.frames(15);
    assert_eq!(app.error(), None, "tool with missing id errored when opened");
    let tree = app.tree();
    assert!(tree.contains("no-id-ok"));
    assert!(
        !tree.contains("other-group-secret"),
        "missing-id tool expansion leaked across activity groups:\n{tree}"
    );
    assert!(
        !tree.contains("Show all 99 lines"),
        "missing-id tool should not offer whole-output fetch:\n{tree}"
    );
    let calls = app
        .host
        .states()
        .into_iter()
        .find(|(k, _)| k == "ui_errors_whole_calls")
        .map(|(_, v)| v);
    assert_eq!(calls, Some(Value::from("")));

    app.click(r#"role:button "Ran short truncated""#);
    app.frames(20);
    assert_eq!(app.error(), None, "short truncated output errored");
    let tree = app.tree();
    assert!(tree.contains("short 4"), "expected folded short truncated output:\n{tree}");

    app.click(r#"role:button "Show all 120 lines""#);
    app.frames(20);
    assert_eq!(app.error(), None, "expanding short truncated output errored");
    assert!(app.tree().contains("full-line-5"), "expected fetched whole output");

    app.click(r#"role:button "Ran exec key truncated""#);
    app.frames(20);
    assert_eq!(app.error(), None, "9-line truncated output with execution_key errored");
    let tree = app.tree();
    assert!(tree.contains("L9"), "expected 9 cleaned lines:\n{tree}");
    assert!(tree.contains("Exit code 1"), "expected exit code pill:\n{tree}");

    app.click(r#"role:button "Show all 50 lines""#);
    app.frames(20);
    assert_eq!(app.error(), None, "expanding execution_key output errored");
    assert!(
        app.tree().contains("exec-full-tail"),
        "expected fetched output keyed by execution_key"
    );

    app.click(r#"role:button "Ran sparse blob""#);
    app.frames(20);
    assert_eq!(app.error(), None, "sparse blob lines errored");
    let tree = app.tree();
    assert!(tree.contains("sparse-first") && tree.contains("sparse-third"));

    app.click(r#"role:button "Ran collision blob""#);
    app.frames(20);
    assert_eq!(app.error(), None, "blob cache isolation check errored");
    let tree = app.tree();
    assert!(
        tree.contains("blob-cache-isolated"),
        "generic blob ref must not reuse whole-output cache:\n{tree}"
    );
}

#[test]
fn session_tabs_mark_install_row_dropdown_and_composer_ask() {
    let mut app = mount_fixture();
    let tree = app.tree();
    assert!(tree.contains("Custom Agent"), "InstallRow without mark failed to render");
    assert!(
        tree.contains("Should users/{uid} sync on legacy devices?"),
        "ComposerAsk.Question dynamic braces failed"
    );
    assert!(tree.contains("Run command on {host}"), "ComposerAsk.Approval dynamic braces failed");
    assert_eq!(tree.matches("strip:t1").count(), 1, "TabStrip should deduplicate tab keys");
    assert_eq!(tree.matches("First row").count(), 1);
    assert_eq!(tree.matches("Duplicate row").count(), 0, "EachList should deduplicate keys");

    for next in [Value::Nil, Value::from("unknown-mark"), Value::from("openai")] {
        app.host.set_state("ui_errors_mark_name", next).unwrap();
        app.frames(10);
        assert_eq!(app.error(), None, "reactive tiled Mark transition errored");
    }

    app.host.set_state("ui_errors_dropdown_open", Value::Num(1.)).unwrap();
    app.frames(20);
    assert_eq!(app.error(), None, "opening Dropdown with duplicate keys errored");
    let tree = app.tree();
    assert!(tree.contains("First Choice"), "expected deduplicated first choice:\n{tree}");
    assert!(!tree.contains("Duplicate Choice"), "duplicate choice should be filtered:\n{tree}");
    assert!(tree.contains("Branch {uid}"), "dynamic dropdown label braces failed");

    app.type_text(r#"role:textbox "Filter choices…""#, "nomatch");
    app.frames(20);
    assert_eq!(app.error(), None, "Dropdown empty callback returning nil errored");

    app.host.set_state("ui_errors_dropdown_empty", Value::Bool(true)).unwrap();
    app.frames(15);
    assert_eq!(app.error(), None, "Dropdown shrinking to empty errored");

    app.keys("Escape");
    app.frames(15);

    app.host.set_state("ui_errors_model_open", Value::Num(1.)).unwrap();
    app.frames(20);
    assert_eq!(app.error(), None, "opening ModelPicker with duplicate models/harnesses errored");
    let tree = app.tree();
    assert!(
        tree.contains("First Account Group") && !tree.contains("Second Account Group"),
        "ModelPicker controls should resolve using the first canonical duplicate model:\n{tree}"
    );
}
