use std::path::PathBuf;

use zgx_script::{ScriptHost, Value, testing::TestApp};

fn ui_dir() -> PathBuf {
    std::env::var_os("ZERON_ZGX_TEST_UI")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui"))
}

fn mount_fixture() -> TestApp {
    let app = TestApp::new(|runtime| {
        let host = ScriptHost::new(runtime, ui_dir().join("v0327_luau_stability_fixture.luau"));
        host.window_size(runtime.signal((1000., 1200.)));
        host
    });
    app.ui.scene.borrow_mut().resize(1000., 1200.);
    app.frames(30);
    assert_eq!(app.error(), None, "v0327_luau_stability_fixture failed on mount");
    app
}

#[test]
fn literal_braces_and_long_roll_text_never_crash() {
    let mut app = mount_fixture();

    // Exact telemetry payload pattern from err_14c0f558f51680d1
    let python_cmd = "Working 1m 11s: Ran cd /repo && python -c \"mod+=f'\\t{k} = {art[k]},\\n'\"";
    app.host.set_state("v0327_roll_text", Value::from(python_cmd)).unwrap();
    app.frames(20);
    assert_eq!(app.error(), None, "RollText crashed on Python f-string braces");

    let json_braces = r#"JSON {"user": "{uid}", "fmt": "{:?}"} and ${SHELL_VAR}"#;
    app.host.set_state("v0327_brace_text", Value::from(json_braces)).unwrap();
    app.host.set_state("v0327_roll_text", Value::from(json_braces)).unwrap();
    app.frames(25);
    assert_eq!(app.error(), None, "dynamic text components crashed on JSON/shell braces");

    let tree = app.tree();
    assert!(
        tree.contains(r#"JSON {\"user\": \"{uid}\", \"fmt\": \"{:?}\"} and ${SHELL_VAR}"#),
        "literal brace text was missing or mangled in tree:\n{tree}"
    );
    assert!(
        tree.contains("Body with {unknown_var} and {:?}"),
        "Banner body literal brace text missing:\n{tree}"
    );
    assert!(
        tree.contains("Static tip with {k} and {art[k]}"),
        "Tooltip literal brace text missing:\n{tree}"
    );

    // 1,500-char transition should bypass per-glyph roll animation cleanly (no time budget crash)
    let long_cmd = format!(
        "Working 2m 05s: --format '{{k}}={{art[k]}}' {}",
        "echo segment_payload ".repeat(70)
    );
    assert!(long_cmd.len() > 1400);
    app.host.set_state("v0327_roll_text", Value::from(long_cmd.as_str())).unwrap();
    app.frames(20);
    assert_eq!(app.error(), None, "long RollText transition exceeded budget or errored");
    assert!(
        app.tree().contains("--format '{k}={art[k]}'"),
        "long RollText did not settle to final literal string"
    );
}

#[test]
fn userdata_messages_and_function_tooltips_mount_cleanly() {
    let mut app = mount_fixture();

    // Open Dropdown containing MessageUd fields in items computed state
    app.host.set_state("v0327_dropdown_open", Value::Num(1.)).unwrap();
    app.frames(20);
    assert_eq!(app.error(), None, "Dropdown with MessageUd item fields errored");
    let tree = app.tree();
    assert!(tree.contains("Choice {k}"), "Dropdown literal brace item missing:\n{tree}");
    assert!(tree.contains("Desc ${var}"), "Dropdown literal brace description missing:\n{tree}");

    // Open CommandPalette with MessageUd title in breadcrumb computed state
    app.host.set_state("v0327_palette_open", Value::Bool(true)).unwrap();
    app.frames(20);
    assert_eq!(app.error(), None, "CommandPalette with MessageUd title errored");
    let tree = app.tree();
    assert!(tree.contains("Command {k}"), "CommandPalette literal brace item missing:\n{tree}");
}

#[test]
fn file_tree_survives_deleted_and_detached_nodes() {
    let app = mount_fixture();

    for action in ["delete_alpha", "detach_parent_mid_render", "delete_nested"] {
        app.host.set_state("v0327_tree_action", Value::from(action)).unwrap();
        app.frames(20);
        assert_eq!(app.error(), None, "FileTree errored after {action}");
    }
}

#[test]
fn composer_transcript_and_markdown_do_not_oscillate_across_resizes() {
    let app = mount_fixture();

    // Sweep Composer width across tight fold/unfold boundaries in both directions
    let widths = [640., 480., 420., 380., 350., 330., 310., 280., 320., 360., 410., 500., 640.];
    for w in widths {
        app.host.set_state("v0327_composer_w", Value::Num(w)).unwrap();
        app.frames(12);
        assert_eq!(app.error(), None, "Composer layout oscillated at width {w}");
    }

    // Fine-grained sweep across the exact fold threshold (340..440)
    for w in (340..=440).step_by(5) {
        app.host.set_state("v0327_composer_w", Value::Num(w as f64)).unwrap();
        app.frames(8);
        assert_eq!(app.error(), None, "Composer layout oscillated during fine sweep at width {w}");
    }

    // Scroll Transcript & Markdown across virtualized chunk boundaries while resizing window
    for (i, offset) in [0., 120., 360., 720., 1100., 480., 90., 0.].into_iter().enumerate() {
        let win_w = if i % 2 == 0 { 420. } else { 960. };
        app.ui.scene.borrow_mut().resize(win_w, 720.);
        app.host.set_state("v0327_transcript_offset", Value::Num(offset)).unwrap();
        app.host.set_state("v0327_markdown_offset", Value::Num(offset)).unwrap();
        app.frames(12);
        assert_eq!(
            app.error(),
            None,
            "Transcript/Markdown layout oscillated at win_w={win_w}, offset={offset}"
        );
    }
}
