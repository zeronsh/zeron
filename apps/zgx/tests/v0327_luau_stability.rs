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

    // Open Dropdown containing MessageUd fields in items computed state and search it
    app.host.set_state("v0327_dropdown_open", Value::Num(1.)).unwrap();
    app.frames(20);
    assert_eq!(app.error(), None, "Dropdown with MessageUd item fields errored");
    let tree = app.tree();
    assert!(tree.contains("English"), "Dropdown localized label missing:\n{tree}");
    assert!(tree.contains("Choice {k}"), "Dropdown literal brace item missing:\n{tree}");
    assert!(tree.contains("Desc ${var}"), "Dropdown literal brace description missing:\n{tree}");

    // Typing a query must normalize localized items before string.lower / key generation
    app.type_text(r#"role:textbox "Filter messages…""#, "eng");
    app.frames(20);
    assert_eq!(app.error(), None, "searching Dropdown with MessageUd items errored");
    let filtered = app.tree();
    assert!(filtered.contains("English"), "filtered Dropdown should keep matching localized item:\n{filtered}");
    assert!(!filtered.contains("Choice {k}"), "filtered Dropdown should exclude non-matching item:\n{filtered}");
    app.keys("Escape");
    app.frames(15);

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
    let mut app = mount_fixture();

    // Verify Composer starts unfolded at wide width
    let wide_access_w = app.bounds(r#"#sec-composer >> role:button "Access""#).width;
    assert!(
        wide_access_w > 60.0,
        "Composer Access chip should start unfolded at 640px (got {wide_access_w})"
    );

    // Sweep Composer width across all fold/unfold boundaries (level 0 -> 5 -> 0)
    let widths = [640., 480., 420., 380., 350., 330., 310., 280., 240., 180., 240., 320., 360., 410., 500., 640.];
    let mut saw_access_folded = false;
    let mut saw_model_folded = false;
    for w in widths {
        app.host.set_state("v0327_composer_w", Value::Num(w)).unwrap();
        app.frames(12);
        assert_eq!(app.error(), None, "Composer layout oscillated at width {w}");
        if w <= 260. {
            if app.bounds(r#"#sec-composer >> role:button "Access""#).width <= 36.0 {
                saw_access_folded = true;
            }
        }
        if w <= 190. {
            if app.bounds(r#"#sec-composer >> role:button "Model""#).width <= 36.0 {
                saw_model_folded = true;
            }
        }
    }
    assert!(saw_access_folded, "Composer sweep never crossed the Access chip fold boundary");
    assert!(saw_model_folded, "Composer sweep never crossed the Model chip fold boundary");
    let restored_access_w = app.bounds(r#"#sec-composer >> role:button "Access""#).width;
    let restored_model_w = app.bounds(r#"#sec-composer >> role:button "Model""#).width;
    assert!(
        restored_access_w > 60.0 && restored_model_w > 60.0,
        "Composer chips did not unfold back at 640px (access={restored_access_w}, model={restored_model_w})"
    );

    // Fine-grained sweep across the exact fold thresholds (180..440)
    for w in (180..=440).step_by(4) {
        app.host.set_state("v0327_composer_w", Value::Num(w as f64)).unwrap();
        app.frames(6);
        assert_eq!(app.error(), None, "Composer layout oscillated during fine sweep at width {w}");
    }

    // Drive actual Transcript (with >48 virtualized blocks_of runs) & Markdown content viewport widths across narrow/wide reflows and scroll boundaries
    let tr_node = app.find("#transcript").expect("transcript scroll node");
    // Break initial at_end pin so programmatic offset sweeps walk from top to bottom across RUN_OVERSCAN
    zgx_script::driver::wheel(&mut app.ui, tr_node, 0., -40., None);
    app.frames(10);

    let steps = [
        (480., 0., 0.),
        (260., 360., 1200.),
        (640., 900., 2800.),
        (280., 1600., 4500.),
        (560., 2200., 6200.),
        (300., 800., 2400.),
        (480., 0., 0.),
    ];
    let mut saw_deep_md_section = false;
    let mut saw_early_run_mounted = false;
    let mut saw_early_run_unmounted = false;
    let mut saw_late_run_mounted = false;
    let mut saw_late_run_unmounted = false;
    for (content_w, md_offset, tr_offset) in steps {
        app.host.set_state("v0327_content_w", Value::Num(content_w)).unwrap();
        app.host.set_state("v0327_markdown_offset", Value::Num(md_offset)).unwrap();
        app.host.set_state("v0327_transcript_offset", Value::Num(tr_offset)).unwrap();
        app.frames(18);
        assert_eq!(
            app.error(),
            None,
            "Transcript/Markdown layout oscillated at content_w={content_w}, md_offset={md_offset}, tr_offset={tr_offset}"
        );
        let md_w = app.bounds("#sec-markdown").width;
        let tr_w = app.bounds("#sec-transcript").width;
        assert!(
            (md_w - content_w as f32).abs() <= 2.0 && (tr_w - content_w as f32).abs() <= 2.0,
            "content viewports did not resize to {content_w} (markdown={md_w}, transcript={tr_w})"
        );
        let tree = app.tree();
        if md_offset >= 1600. && (tree.contains("Section 12") || tree.contains("Section 15") || tree.contains("Section 20")) {
            saw_deep_md_section = true;
        }
        if tree.contains("RunBlock 1:") {
            saw_early_run_mounted = true;
        } else {
            saw_early_run_unmounted = true;
        }
        if tree.contains("RunBlock 60:") {
            saw_late_run_mounted = true;
        } else {
            saw_late_run_unmounted = true;
        }
    }
    assert!(saw_deep_md_section, "Markdown scroll sweep never mounted deeper virtualized chunks");
    assert!(
        saw_early_run_mounted && saw_early_run_unmounted,
        "Transcript virtualized early run did not mount and unmount across RUN_OVERSCAN (mounted={saw_early_run_mounted}, unmounted={saw_early_run_unmounted})"
    );
    assert!(
        saw_late_run_mounted && saw_late_run_unmounted,
        "Transcript virtualized late run did not mount and unmount across RUN_OVERSCAN (mounted={saw_late_run_mounted}, unmounted={saw_late_run_unmounted})"
    );
    assert!(
        app.tree().contains("Section 1"),
        "Markdown did not return to Section 1 at offset 0"
    );
}
