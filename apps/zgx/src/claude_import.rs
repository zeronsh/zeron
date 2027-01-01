//! Claude Code's own transcripts, listed and imported as chats (the engine's
//! `ListClaudeSessions` / `ImportClaudeSessions`), so past CLI work opens here.

use std::cell::RefCell;
use std::rc::Rc;
use std::task::{Poll, Waker};

use serde_json::{Value as Json, json};
use zgx_script::{ScriptHost, Value};

use crate::auth::text;
use crate::engine::{self, rpc::Watch};

pub fn install(host: &ScriptHost) {
    host.async_action("claude_import.list", |_| async {
        let listed = engine::get()
            .call("ListClaudeSessions", json!({}))
            .await
            .map_err(|error| engine::outcome(&error).to_string())?;
        Ok(sessions_value(&listed))
    });
    host.async_action("claude_import.run", |args| {
        let ids: Vec<Json> = match &args {
            Value::List(ids) => ids.iter().map(|id| Json::from(text(id))).collect(),
            _ => Vec::new(),
        };
        async move { run(ids).await }
    });
}

/// Run one import to its end, answering with the stream's terminal summary.
async fn run(session_ids: Vec<Json>) -> Result<Value, String> {
    let Some(rpc) = engine::get().connection(std::time::Duration::from_secs(20)).await else {
        return Err("offline".into());
    };
    // The last item is always the summary; progress items are folded into it
    // so the palette shows counts without a second channel.
    struct Run {
        last: Option<Json>,
        done: Option<Result<(), String>>,
        waker: Option<Waker>,
    }
    let state = Rc::new(RefCell::new(Run { last: None, done: None, waker: None }));
    let (heard, ended) = (state.clone(), state.clone());
    let watch: Watch = rpc.watch_ending(
        "ImportClaudeSessions",
        json!({ "sessionIds": session_ids }),
        move |item| {
            let mut s = heard.borrow_mut();
            if item.get("kind").and_then(Json::as_str) == Some("summary") {
                s.last = Some(item);
            }
        },
        move |why| {
            let mut s = ended.borrow_mut();
            s.done = Some(if why == "done" { Ok(()) } else { Err(why) });
            if let Some(waker) = s.waker.take() {
                waker.wake();
            }
        },
    );
    let outcome = std::future::poll_fn(|cx| {
        let mut s = state.borrow_mut();
        match s.done.take() {
            Some(done) => Poll::Ready(done),
            None => {
                s.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    })
    .await;
    drop(watch);
    outcome?;
    let summary = state.borrow_mut().last.take().ok_or("closed")?;
    Ok(summary_value(&summary))
}

fn num(v: &Json) -> Value {
    v.as_f64().map_or(Value::Nil, Value::from)
}

fn str_or_nil(v: &Json) -> Value {
    v.as_str().filter(|s| !s.is_empty()).map_or(Value::Nil, Value::from)
}

fn sessions_value(listed: &Json) -> Value {
    let sessions: Vec<Value> = listed["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["sessionId"].is_string())
        .map(|s| {
            Value::record([
                ("id", Value::from(s["sessionId"].as_str().unwrap_or_default())),
                ("title", Value::from(s["title"].as_str().unwrap_or_default())),
                ("cwd", str_or_nil(&s["cwd"])),
                ("branch", str_or_nil(&s["gitBranch"])),
                ("started", num(&s["startedMs"])),
                ("modified", num(&s["modifiedMs"])),
                ("size", num(&s["sizeBytes"])),
                ("imported", Value::Bool(s["alreadyImported"].as_bool() == Some(true))),
            ])
        })
        .collect();
    Value::List(sessions.into())
}

fn summary_value(summary: &Json) -> Value {
    let errors: Vec<Value> = summary["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
        .map(Value::from)
        .collect();
    Value::record([
        ("imported", num(&summary["imported"])),
        ("skipped", num(&summary["skipped"])),
        ("messages", num(&summary["messages"])),
        ("errors", Value::List(errors.into())),
    ])
}
