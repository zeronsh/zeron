use std::path::PathBuf;

use serde_json::{Value as Json, json};
use zgx_script::{ScriptHost, Value, testing::TestApp};

use crate::transcript_scroll_tests::{moved, shown};

fn ui() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui")
}

type Held = Vec<std::rc::Rc<dyn std::any::Any>>;

fn long_thread(steps: usize) -> (Value, Held) {
    let mut parts: Vec<Json> = Vec::with_capacity(steps * 2 + 1);
    for n in 1..=steps {
        let mut text = format!("Step {n} of {steps}. I read src/invoices.ts and noted what step {n} needs from it.");
        if n % 5 == 0 {
            text.push_str("\n\n```ts\nfunction summarize(invoice: Invoice): InvoiceSummary {\n  const total = invoiceTotal(invoice);\n  return { id: invoice.id, totalCents: total };\n}\n```");
        }
        parts.push(json!({ "id": format!("t{}", 2 * (n - 1)), "kind": "text", "text": text }));
        parts.push(json!({
            "id": format!("toolu_long_{n:04}"),
            "kind": "tool",
            "call": { "kind": "readFile", "path": "/private/tmp/ademark-recording/arena/src/invoices.ts" },
            "isError": false,
            "resolved": true,
        }));
    }
    parts.push(json!({ "id": format!("t{}", 2 * steps), "kind": "text", "text": "All steps done. LONGTHREAD-END" }));
    let at = 1_794_000_000_000_i64;
    let prompt = json!({ "id": "lt-u", "role": "user", "parts": [{ "id": "lt-up", "kind": "text", "text": format!("/longthread {steps}") }], "createdAt": at });
    let reply = json!({ "id": "lt-a", "role": "assistant", "status": "complete", "parts": parts, "createdAt": at + 1000, "durationMs": 28 });
    let mut held: Held = Vec::new();
    let rows: Vec<Value> = [prompt, reply]
        .iter()
        .map(|entry| {
            let (row, aside) = crate::chat::built_as_shown(entry, Some("Opus"));
            held.extend(aside);
            row.unwrap()
        })
        .collect();
    (Value::List(rows.into()), held)
}

fn opened(steps: usize) -> (TestApp, u64, usize, u64, Held) {
    let fixture = ui().join("chat_fixture.luau");
    let mut app = TestApp::with_spare_time(move |runtime| {
        let host = ScriptHost::new(runtime, fixture);
        crate::chat::reply_functions(&host);
        host
    });
    app.ui.scene.borrow_mut().resize(960., 700.);
    app.frames(20);
    assert!(app.host.run_command("go_s7"));
    for _ in 0..30 {
        app.spend_spare_time();
        app.frame();
    }
    let messages = app.host.shared("chat.messages", Value::Nil);
    let calls = app.calls();
    let converted = zgx_script::values_converted();
    let (rows, held) = long_thread(steps);
    messages.set(rows);
    for _ in 0..30 {
        app.spend_spare_time();
        app.frame();
    }
    assert_eq!(app.error(), None);
    let calls = app.calls() - calls;
    let converted = zgx_script::values_converted() - converted;
    let nodes = app.ui.scene.borrow().len();
    let _ = app.find("transcript");
    (app, calls, nodes, converted, held)
}

#[test]
fn a_long_threads_open_costs_what_its_end_costs() {
    let (mut long, calls, nodes, converted, _held) = opened(1000);
    let (_, short_calls, short_nodes, short_converted, _short_held) = opened(100);
    eprintln!(
        "open: 1000 steps {calls} calls, {nodes} nodes, {converted} values; 100 steps {short_calls} calls, {short_nodes} nodes, {short_converted} values"
    );
    assert!(converted < short_converted * 5 / 4, "1000 steps handed the scripts {converted} values, 100 {short_converted}");
    assert!(converted < 3_000, "1000 steps handed the scripts {converted} values as it opened");
    assert!(nodes < short_nodes * 5 / 4, "1000 steps held {nodes} nodes once open, 100 held {short_nodes}");
    assert!(nodes < 2_000, "1000 steps held {nodes} nodes once open");
    assert!(calls < 2_500, "1000 steps took {calls} script calls to open");
    let end = shown(&mut long);
    assert!(end.iter().any(|(words, _)| words == "All steps done. LONGTHREAD-END"), "the end shows: {end:?}");
}

#[test]
fn a_long_thread_scrolled_up_passes_through_every_step_to_its_first() {
    let steps = 300;
    let (mut app, _, _, _, _held) = opened(steps);
    let list = app.find("transcript").expect("the transcript");
    let step = 60.;
    let mut skips = Vec::new();
    let mut first = false;
    for i in 0..2000 {
        let before = shown(&mut app);
        if before.iter().any(|(words, _)| words.starts_with(&format!("Step 1 of {steps}."))) {
            first = true;
            break;
        }
        zgx_script::driver::wheel(&mut app.ui, list, 0., -step, None);
        app.spend_spare_time();
        app.frame();
        let after = shown(&mut app);
        let (d, n) = moved(&before, &after);
        if d.is_none_or(|d| (d - step).abs() > 1.) {
            skips.push(format!("step {i}: moved {d:?} ({n} texts in both)"));
        }
    }
    assert_eq!(app.error(), None);
    assert!(skips.is_empty(), "each step of {step} moved the view by {step}:\n{}", skips.join("\n"));
    assert!(first, "its first step came into view");
    for _ in 0..30 {
        app.spend_spare_time();
        app.frame();
    }
    app.click("role:button \"Jump to latest\"");
    for _ in 0..90 {
        app.spend_spare_time();
        app.frame();
    }
    let end = shown(&mut app);
    assert!(end.iter().any(|(words, _)| words == "All steps done. LONGTHREAD-END"), "back at its end: {end:?}");
    assert_eq!(app.error(), None);
}
