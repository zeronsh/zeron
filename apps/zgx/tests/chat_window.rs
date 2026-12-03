use std::path::PathBuf;

use zgx_script::{ScriptHost, testing::TestApp};

fn ui_dir() -> PathBuf {
    std::env::var_os("ZERON_ZGX_TEST_UI")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui"))
}

fn long_chat() -> TestApp {
    let app = TestApp::new(|runtime| ScriptHost::new(runtime, ui_dir().join("chat_fixture.luau")));
    app.ui.scene.borrow_mut().resize(960., 700.);
    app.frames(2);
    assert!(app.host.run_command("go_s6"));
    app.frames(20);
    assert!(app.host.run_command("long_reply"));
    app.frames(30);
    settle(&app);
    app
}

fn settle(app: &TestApp) {
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(12));
        app.frames(3);
    }
}

fn nodes(app: &mut TestApp) -> usize {
    app.ui.scene.borrow().len()
}

fn parts_in_view(app: &mut TestApp) -> Vec<u32> {
    app.tree()
        .lines()
        .filter_map(|l| {
            let (_, rest) = l.split_once("heading \"Part ")?;
            let (n, geo) = rest.split_once('"')?;
            let y: f32 = geo.trim().split(',').nth(1)?.split_whitespace().next()?.parse().ok()?;
            ((38.0..652.0).contains(&y)).then(|| n.parse().ok()).flatten()
        })
        .collect()
}

#[test]
fn a_long_reply_mounts_about_what_shows() {
    let app = TestApp::new(|runtime| ScriptHost::new(runtime, ui_dir().join("chat_fixture.luau")));
    app.ui.scene.borrow_mut().resize(960., 700.);
    app.frames(2);
    assert!(app.host.run_command("go_s6"));
    app.frames(20);
    let page = app.ui.scene.borrow().len();
    drop(app);

    let mut app = long_chat();
    let at_end = nodes(&mut app);
    assert!(parts_in_view(&mut app).contains(&100), "the reply's end shows");
    let mut most = at_end;
    let mut seen: Vec<u32> = Vec::new();
    for _ in 0..80 {
        let list = app.target("#transcript").expect("the transcript");
        zgx_script::driver::scroll(&mut app.ui, list, -450.);
        settle(&app);
        most = most.max(nodes(&mut app));
        let shown = parts_in_view(&mut app);
        assert!(!shown.is_empty(), "a screen of the reply showed none of its words (built late)");
        seen.extend(shown);
    }
    let at_top = nodes(&mut app);
    assert!(seen.contains(&1), "the scroll reached the reply's top");
    eprintln!("nodes: the page alone {page}, with the reply at its end {at_end}, at its top {at_top}, most while scrolling {most}");
    if std::env::var_os("CHAT_WINDOW_MEASURE").is_none() {
        assert!(most < page + 700, "scrolling a long reply mounted {most} nodes (the page alone {page})");
    }
}


#[test]
fn a_selection_across_two_runs_of_a_long_reply_copies_both() {
    let mut app = long_chat();
    for _ in 0..20 {
        let shown = parts_in_view(&mut app);
        if shown.contains(&96) && shown.contains(&97) {
            break;
        }
        let list = app.target("#transcript").expect("the transcript");
        zgx_script::driver::scroll(&mut app.ui, list, -150.);
        settle(&app);
    }
    let shown = parts_in_view(&mut app);
    assert!(shown.contains(&96) && shown.contains(&97), "Parts 96 and 97 in view: {shown:?}");
    app.drag("~\"Part 96 explains\"", "~\"Part 97 explains\"");
    settle(&app);
    assert!(app.ui.has_text_selection(), "the drag selected the reply's words");
    let copied = app.ui.selected_text();
    assert!(copied.contains("section 96"), "copied: {copied:?}");
    assert!(copied.contains("fn part_96"), "the code between, in the run before: {copied:?}");
    assert!(copied.contains("Part 97"), "into the next run: {copied:?}");
}
