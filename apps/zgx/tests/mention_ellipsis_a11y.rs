use std::path::PathBuf;

use zgx::scene::{NodeId, NodeKind, Scene};
use zgx_gpu::TextServices;
use zgx_script::{ScriptHost, Value, testing::TestApp};

fn ui_dir() -> PathBuf {
    std::env::var_os("ZERON_ZGX_TEST_UI")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui"))
}

fn verify_text_lines(scene: &Scene, root: NodeId) -> (usize, usize) {
    let mut visited = 0usize;
    let mut rich_nodes = 0usize;
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let text = match scene.kind(id) {
            NodeKind::Text { text, .. } => Some((text.as_ref(), false)),
            NodeKind::RichText { text } => Some((text.text(), true)),
            _ => None,
        };
        if let Some((content, is_rich)) = text {
            visited += 1;
            if is_rich {
                rich_nodes += 1;
            }
            if let Some(lines) = scene.text_lines(id) {
                for pair in lines.windows(2) {
                    assert!(
                        pair[0].range.end <= pair[1].range.start,
                        "non-monotonic text_lines ranges {:?} {:?} for {content:?}",
                        pair[0].range,
                        pair[1].range
                    );
                }
                for line in &lines {
                    assert!(
                        line.range.start <= line.range.end && line.range.end <= content.len(),
                        "out-of-bounds range {:?} for {content:?} (len {})",
                        line.range,
                        content.len()
                    );
                    assert!(
                        content.is_char_boundary(line.range.start)
                            && content.is_char_boundary(line.range.end),
                        "non-UTF-8-boundary range {:?} for {content:?}",
                        line.range
                    );
                    assert!(
                        line.rect.x.is_finite()
                            && line.rect.y.is_finite()
                            && line.rect.width.is_finite()
                            && line.rect.height.is_finite(),
                        "non-finite line rect {:?} for {content:?}",
                        line.rect
                    );
                    assert!(
                        line.carets.iter().all(|x| x.is_finite()),
                        "non-finite carets {:?} for {content:?}",
                        line.carets
                    );
                }
            }
        }
        stack.extend(scene.children(id).iter().copied());
    }
    (visited, rich_nodes)
}

#[test]
fn mention_launcher_projects_text_lines_without_panicking() {
    let text_services = TextServices::new();
    let mut app =
        TestApp::new(|runtime| ScriptHost::new(runtime, ui_dir().join("chat_fixture.luau")));
    text_services.install(&mut app.ui.scene.borrow_mut());
    app.ui.scene.borrow_mut().resize(640., 720.);
    app.frames(20);
    assert_eq!(app.error(), None, "chat_fixture failed on mount");
    assert!(app.host.run_command("go_s2"));
    assert!(app.host.run_command("drop_pictures"));
    app.frames(30);
    app.type_text(r#"role:textbox "Message""#, "@");
    app.frames(30);
    assert_eq!(app.error(), None, "mention launcher errored after typing @");

    let launcher = app
        .find("mention-launcher")
        .unwrap_or_else(|| panic!("no #mention-launcher:\n{}", app.tree()));
    app.ui.prepare_frame();
    let (visited, rich_nodes) = verify_text_lines(&app.ui.scene.borrow(), launcher);
    assert!(
        visited >= 5 && rich_nodes >= 1,
        "expected mention launcher rich text nodes, visited={visited} rich={rich_nodes}"
    );
}

#[test]
fn truncated_ascii_and_utf8_labels_project_text_lines_across_widths() {
    let script = r#"
local w = ui.state("w", 120)
local labels = {
    "mention_target_file.txt",
    "WWWWWWWWWWWWWWWWWW",
    "café hôtel résumé naïve",
    "aôbôcôdôeôfôgôhô",
    "中文测试文本截断边界",
    "alpha βeta 👩‍💻 gamma δelta",
    "שלום עולם ועוד מילים ארוכות",
}
local rows = {}
for i, label in labels do
    table.insert(rows, ui.rich {
        id = `row-{i}`,
        truncate = true,
        text_size = 14,
        shrink = 1,
        min_w = 0,
        w_full = true,
        ui.span { label, literal = true },
    })
end
return ui.column {
    id = "truncated-root",
    w = function(): number
        return w:get()
    end,
    gap = 4,
    table.unpack(rows),
}
"#;
    let text_services = TextServices::new();
    let mut app = TestApp::inline(script);
    text_services.install(&mut app.ui.scene.borrow_mut());
    app.ui.scene.borrow_mut().resize(480., 360.);
    app.frames(4);
    assert_eq!(app.error(), None);

    let root = app
        .find("truncated-root")
        .unwrap_or_else(|| panic!("no #truncated-root:\n{}", app.tree()));
    for width in [
        1., 4., 12., 20., 32., 48., 64., 80., 96., 112., 128., 144., 160., 176., 192., 208., 224.,
        240., 280., 360.,
    ] {
        app.host.set_state("w", Value::Num(width)).unwrap();
        app.frames(2);
        app.ui.prepare_frame();
        let (visited, rich_nodes) = verify_text_lines(&app.ui.scene.borrow(), root);
        assert_eq!((visited, rich_nodes), (7, 7), "width={width}");
    }
}
