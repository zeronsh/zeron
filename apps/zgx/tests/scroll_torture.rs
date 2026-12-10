use std::path::PathBuf;

use zgx_script::{ScriptHost, Value, testing::TestApp};

fn ui_dir() -> PathBuf {
    std::env::var_os("ZERON_ZGX_TEST_UI")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui"))
}

fn expand_torture_groups(app: &TestApp) {
    let mut groups = vec![
        ("torture_m2:torture_b_100".to_string(), Value::Bool(true)),
        ("torture_m4:torture_b_40".to_string(), Value::Bool(true)),
    ];
    let mut calls = Vec::new();
    for i in (1..=100).step_by(4) {
        calls.push((format!("torture_g1_t{i}"), Value::Bool(true)));
    }
    for i in (1..=40).step_by(4) {
        calls.push((format!("torture_g2_t{i}"), Value::Bool(true)));
    }
    for s in 1..=10 {
        groups.push((format!("soak_{s}_m2:soak_{s}_b_100"), Value::Bool(true)));
        groups.push((format!("soak_{s}_m4:soak_{s}_b_40"), Value::Bool(true)));
        for i in (1..=60).step_by(4) {
            calls.push((format!("soak_{s}_g1_t{i}"), Value::Bool(true)));
        }
        for i in (1..=20).step_by(4) {
            calls.push((format!("soak_{s}_g2_t{i}"), Value::Bool(true)));
        }
    }
    app.host
        .set_state(
            "ds/activity.luau::activity_groups_chosen",
            Value::record(groups),
        )
        .expect("set activity_groups_chosen");
    app.host
        .set_state(
            "ds/activity.luau::activity_calls_open",
            Value::record(calls),
        )
        .expect("set activity_calls_open");
}

#[test]
fn scroll_torture_100_tools_and_soak_stay_clean() {
    let mut app = TestApp::new(|runtime| {
        let host = ScriptHost::new(runtime, ui_dir().join("scroll_torture_fixture.luau"));
        host.window_size(runtime.signal((1280., 800.)));
        for name in [
            "appearance",
            "chrome_tint",
            "surface_material",
            "chat.open",
            "chat.catalog",
            "chat.catalog_on",
            "sessions.refresh",
            "notifications.sync",
            "sound.play",
        ] {
            host.action(name, |_| {});
        }
        host
    });
    app.ui.scene.borrow_mut().resize(1280., 800.);
    app.frames(20);
    assert_eq!(app.error(), None, "scroll_torture_fixture failed on mount");

    expand_torture_groups(&app);
    assert!(app.host.run_command("torture.open_100tools"));
    app.frames(30);
    assert_eq!(app.error(), None, "opening 100-tool torture chat errored");

    let transcript = app.find("#transcript").expect("#transcript node");
    // Sweep across the entire 100-tool + 40-tool transcript with wheel events.
    for _ in 0..40 {
        zgx_script::driver::wheel(&mut app.ui, transcript, 0., -280., None);
        app.frames(2);
    }
    for _ in 0..40 {
        zgx_script::driver::wheel(&mut app.ui, transcript, 0., 280., None);
        app.frames(2);
    }
    assert_eq!(app.error(), None, "scrolling 100-tool torture chat errored");

    // Verify 10-thread soak + tool toggles + streaming deltas leave zero errors
    // and never accumulate unbounded global markdown_blocks_* state slots.
    for _ in 0..10 {
        assert!(app.host.run_command("torture.soak_step"));
        app.frames(6);
        let tr = app.find("#transcript").expect("#transcript during soak");
        for _ in 0..6 {
            zgx_script::driver::wheel(&mut app.ui, tr, 0., -300., None);
            app.frames(1);
        }
        assert_eq!(app.error(), None, "soak step errored");
    }

    assert!(app.host.run_command("torture.open_100tools"));
    app.frames(12);
    assert_eq!(
        app.error(),
        None,
        "re-opening 100-tool chat after soak errored"
    );

    // Check that leaked markdown_blocks_* slots didn't climb past a reasonable
    // working set across 10 full thread switches (unfixed grew monotonically).
    let non_empty_slots = app
        .host
        .states()
        .into_iter()
        .filter(|(k, v)| {
            k.contains("markdown_blocks_") && matches!(v, Value::List(items) if !items.is_empty())
        })
        .count();
    assert!(
        non_empty_slots <= 64,
        "markdown_blocks_* leaked {non_empty_slots} live lists across soak"
    );
}
