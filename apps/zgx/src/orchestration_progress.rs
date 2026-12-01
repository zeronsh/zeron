//! How far each chat's work has got, for the scripts: the rows the engine
//! streams (`WatchProgress`), kept whole by chat id, and the one call that
//! asks for a fresh note (`Orchestrate{op: progressCheck}`). Progress is
//! read, never asked of the agent: a check never touches the chat itself.
//! docs/design/orchestrators.md ("Progress") is the contract;
//! ui/account/orchestration_sample.luau has one of each state.
//!
//! What scripts see, `orchestration.progress` (snake_case keys, times in
//! Unix seconds, a field that isn't there is nil):
//!   { [chat id] = { state, device_id, started?, last_step?, step?,
//!                   steps? = { done, total }, note?, note_at?, stalled,
//!                   tool?, tool_since?, refreshing, eta_secs?, updated,
//!                   proxy } }
//! `state`: "working", "waiting" (on background work), "awaiting_input",
//! "idle", "failed", "done" or "other". The clocks tick in the scripts:
//! elapsed = now − `started`, since the last step = now − `last_step`, time
//! left = `eta_secs` − (now − `updated`). `proxy`: a row the engine keeps
//! for a chat whose host writes none of its own (drawn as any other).
//!
//! and call:
//!   orchestration.progress_check(chat)   (async) the chat's row with its
//!                                        note made fresh now (or on its
//!                                        way: `refreshing`), also put in
//!                                        `orchestration.progress` at once

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use zeron_proto::orchestration::{Progress, ProgressState};
use zgx_script::{ScriptHost, Value};

use crate::engine::{self, lists, rpc::Rpc};
use crate::orchestrators::Key;

/// One open window's state.
struct Window {
    id: u64,
    shared: Key,
}

#[derive(Default)]
struct Tracker {
    windows: RefCell<Vec<Window>>,
    next_window: Cell<u64>,
    rows: RefCell<Rows>,
    /// Whether something the engine sent couldn't be read, said once.
    complained: Cell<bool>,
    watch: RefCell<Option<lists::Listening>>,
}

thread_local! {
    static TRACKER: Rc<Tracker> = Rc::new(Tracker::default());
}

/// `host`'s window, its rows given now while Orchestrators is on
/// (src/orchestrators.rs opens the stream).
pub(crate) fn add(host: &ScriptHost) -> u64 {
    let t = TRACKER.with(Rc::clone);
    let window = t.next_window.get();
    t.next_window.set(window + 1);
    let shared = Key::new(host, "orchestration.progress");
    if crate::orchestrators::on() {
        shared.set(t.rows.borrow().value());
    }
    t.windows.borrow_mut().push(Window { id: window, shared });
    window
}

/// `window` closed.
pub(crate) fn remove(window: u64) {
    TRACKER.with(|t| t.windows.borrow_mut().retain(|w| w.id != window));
}

/// Orchestrators on: each window given the rows as they are.
pub(crate) fn show() {
    TRACKER.with(|t| t.publish());
}

/// `WatchProgress` on `rpc` (a connection, Orchestrators on).
pub(crate) fn open(rpc: &Rpc) {
    let t = TRACKER.with(Rc::clone);
    let heard = Rc::downgrade(&t);
    // (As changes: the whole list once, then the rows that moved; an engine
    // from before sends the whole list each time.)
    let watch = lists::listen(rpc, "WatchProgress", move |frame| {
        if let Some(t) = heard.upgrade() {
            t.heard(frame.list);
        }
    });
    *t.watch.borrow_mut() = Some(watch);
}

/// Orchestrators off: the stream closed, its rows let go of, and each
/// window's nil.
pub(crate) fn close() {
    let t = TRACKER.with(Rc::clone);
    let watch = t.watch.borrow_mut().take();
    drop(watch);
    *t.rows.borrow_mut() = Rows::default();
    let keys: Vec<Key> = t.windows.borrow().iter().map(|w| w.shared.clone()).collect();
    for key in keys {
        key.clear();
    }
}

/// The window's actions: refused while Orchestrators is off.
pub(crate) fn actions(host: &ScriptHost) {
    host.async_action("orchestration.progress_check", move |chat| {
        let chat = crate::auth::text(&chat);
        // (Decided at the call, never as the future is first polled: a
        // switch in the same turn mustn't let it through.)
        let allowed = crate::orchestrators::refuse().and_then(|()| crate::plugins::preview::refuse("orchestration.progress_check"));
        async move {
            allowed?;
            if chat.is_empty() {
                return Err("invalid".to_string());
            }
            let reply = engine::get().call("Orchestrate", json!({ "op": "progressCheck", "chatId": chat })).await?;
            let Some(row) = Heard::read(&reply) else { return Ok(Value::Nil) };
            let value = row.value();
            TRACKER.with(|t| t.checked(row));
            Ok(value)
        }
    });
}

impl Tracker {
    /// A frame of `WatchProgress`: every row, whole.
    fn heard(&self, item: &Json) {
        let Some(list) = item.as_array() else {
            return self.complain(&"not a list");
        };
        // (A row this build can't read costs that row, not the rest.)
        let rows: Vec<Heard> = list.iter().filter_map(Heard::read).collect();
        if rows.len() < list.len() {
            self.complain(&format!("{} unreadable rows", list.len() - rows.len()));
        }
        if self.rows.borrow_mut().replace(rows) {
            self.publish();
        }
    }

    /// A check's reply: its row, unless the stream already has a newer one.
    fn checked(&self, row: Heard) {
        if self.rows.borrow_mut().upsert(row) {
            self.publish();
        }
    }

    fn publish(&self) {
        let value = self.rows.borrow().value();
        // (Taken out first: setting one may run a script that calls back in.)
        let targets: Vec<Key> = self.windows.borrow().iter().map(|w| w.shared.clone()).collect();
        for shared in targets {
            shared.set(value.clone());
        }
    }

    fn complain(&self, error: &dyn std::fmt::Display) {
        if !self.complained.replace(true) {
            eprintln!("zeron-zgx: progress: WatchProgress sent what this build can't read ({error}); keeping what it had");
        }
    }
}

/// A row as the engine sent it: the wire's, and whether it's a proxy's
/// (`proxy`, a field newer engines add).
#[derive(Clone, Debug, PartialEq)]
struct Heard {
    row: Progress,
    proxy: bool,
}

impl Heard {
    fn read(json: &Json) -> Option<Heard> {
        let row = Progress::deserialize(json).ok()?;
        Some(Heard { row, proxy: json["proxy"].as_bool().unwrap_or(false) })
    }

    fn value(&self) -> Value {
        progress_value(&self.row, self.proxy)
    }
}

impl From<Progress> for Heard {
    fn from(row: Progress) -> Heard {
        Heard { row, proxy: false }
    }
}

/// Every chat's row, by chat id, and each as scripts were given it (a row
/// that didn't change keeps its value, so what reads it does nothing).
#[derive(Default)]
struct Rows {
    by_chat: BTreeMap<String, Heard>,
    values: BTreeMap<String, Value>,
}

impl Rows {
    /// The stream's whole list in place of what was held. Whether anything
    /// changed.
    fn replace(&mut self, rows: Vec<Heard>) -> bool {
        let by_chat: BTreeMap<String, Heard> = rows.into_iter().map(|r| (r.row.chat_id.clone(), r)).collect();
        if by_chat == self.by_chat {
            return false;
        }
        let old = std::mem::take(&mut self.by_chat);
        let mut values = std::mem::take(&mut self.values);
        self.values = by_chat
            .iter()
            .map(|(id, row)| {
                let kept = (old.get(id) == Some(row)).then(|| values.remove(id)).flatten();
                (id.clone(), kept.unwrap_or_else(|| row.value()))
            })
            .collect();
        self.by_chat = by_chat;
        true
    }

    /// One row in, unless the one held is newer. Whether anything changed.
    fn upsert(&mut self, row: Heard) -> bool {
        if let Some(held) = self.by_chat.get(&row.row.chat_id) {
            if *held == row || held.row.updated_at > row.row.updated_at {
                return false;
            }
        }
        self.values.insert(row.row.chat_id.clone(), row.value());
        self.by_chat.insert(row.row.chat_id.clone(), row);
        true
    }

    fn value(&self) -> Value {
        Value::record(self.values.iter().map(|(id, v)| (id.as_str(), v.clone())))
    }
}

/// The word a state goes by in scripts.
fn state_word(s: ProgressState) -> &'static str {
    match s {
        ProgressState::Working => "working",
        ProgressState::Waiting => "waiting",
        ProgressState::AwaitingInput => "awaiting_input",
        ProgressState::Idle => "idle",
        ProgressState::Failed => "failed",
        ProgressState::Done => "done",
        ProgressState::Other => "other",
    }
}

/// One chat's row, as scripts see it.
fn progress_value(p: &Progress, proxy: bool) -> Value {
    let secs = |t: Option<&DateTime<Utc>>| t.map_or(Value::Nil, |t| Value::from(t.timestamp() as f64));
    let text = |s: Option<&str>| s.map_or(Value::Nil, Value::from);
    let steps = p.steps.map_or(Value::Nil, |s| {
        Value::record([("done", Value::from(f64::from(s.done))), ("total", Value::from(f64::from(s.total)))])
    });
    Value::record([
        ("chat_id", Value::from(p.chat_id.as_str())),
        ("state", Value::from(state_word(p.state))),
        ("device_id", Value::from(p.device_id.as_str())),
        ("started", secs(p.started_at.as_ref())),
        ("last_step", secs(p.last_step_at.as_ref())),
        ("step", text(p.step.as_deref())),
        ("steps", steps),
        ("note", text(p.note.as_deref())),
        ("note_at", secs(p.note_at.as_ref())),
        ("stalled", Value::Bool(p.stalled)),
        ("tool", text(p.tool.as_deref())),
        ("tool_since", secs(p.tool_since.as_ref())),
        ("refreshing", Value::Bool(p.refreshing)),
        ("eta_secs", p.eta_secs.map_or(Value::Nil, |s| Value::from(f64::from(s)))),
        ("updated", secs(Some(&p.updated_at))),
        ("proxy", Value::Bool(proxy)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_794_470_400;

    fn iso(secs: i64) -> String {
        DateTime::<Utc>::from_timestamp(secs, 0).unwrap().to_rfc3339()
    }

    fn text(v: Option<&Value>) -> Option<String> {
        v.map(crate::auth::text)
    }

    fn num(v: Option<&Value>) -> Option<f64> {
        v.and_then(Value::as_f64)
    }

    fn nil(v: Option<&Value>) -> bool {
        v.is_none_or(|v| matches!(v, Value::Nil))
    }

    fn working() -> Json {
        json!({
            "chatId": "th-engine-state", "deviceId": "dev-desk", "state": "working",
            "startedAt": iso(NOW - 1260), "lastStepAt": iso(NOW - 130), "step": "WatchOrchestration stream",
            "steps": { "done": 5, "total": 8 }, "note": "Wiring the stream; ops next.", "noteAt": iso(NOW - 200),
            "tool": "cargo test -p zeron-engine", "toolSince": iso(NOW - 540), "etaSecs": 840, "updatedAt": iso(NOW - 30),
        })
    }

    #[test]
    fn a_row_reads_in_snake_case_and_seconds() {
        let row = Progress::deserialize(&working()).unwrap();
        let v = progress_value(&row, false);
        assert_eq!(text(v.field("chat_id")).as_deref(), Some("th-engine-state"));
        assert_eq!(text(v.field("state")).as_deref(), Some("working"));
        assert_eq!(text(v.field("device_id")).as_deref(), Some("dev-desk"));
        assert_eq!(num(v.field("started")), Some((NOW - 1260) as f64));
        assert_eq!(num(v.field("last_step")), Some((NOW - 130) as f64));
        assert_eq!(text(v.field("step")).as_deref(), Some("WatchOrchestration stream"));
        let steps = v.field("steps").unwrap();
        assert_eq!((num(steps.field("done")), num(steps.field("total"))), (Some(5.), Some(8.)));
        assert_eq!(text(v.field("note")).as_deref(), Some("Wiring the stream; ops next."));
        assert_eq!(num(v.field("note_at")), Some((NOW - 200) as f64));
        assert_eq!(v.field("stalled"), Some(&Value::Bool(false)));
        assert_eq!(text(v.field("tool")).as_deref(), Some("cargo test -p zeron-engine"));
        assert_eq!(num(v.field("tool_since")), Some((NOW - 540) as f64));
        assert_eq!(v.field("refreshing"), Some(&Value::Bool(false)));
        assert_eq!(num(v.field("eta_secs")), Some(840.));
        assert_eq!(num(v.field("updated")), Some((NOW - 30) as f64));
    }

    #[test]
    fn what_a_row_lacks_is_nil_and_states_are_words() {
        let row: Progress = serde_json::from_value(json!({
            "chatId": "c", "deviceId": "d", "state": "awaitingInput", "stalled": true, "refreshing": true, "updatedAt": iso(NOW),
        }))
        .unwrap();
        let v = progress_value(&row, false);
        assert_eq!(text(v.field("state")).as_deref(), Some("awaiting_input"));
        assert_eq!(v.field("stalled"), Some(&Value::Bool(true)));
        assert_eq!(v.field("refreshing"), Some(&Value::Bool(true)));
        for key in ["started", "last_step", "step", "steps", "note", "note_at", "tool", "tool_since", "eta_secs"] {
            assert!(nil(v.field(key)), "{key}");
        }
        for (wire, word) in [
            ("working", "working"),
            ("waiting", "waiting"),
            ("idle", "idle"),
            ("failed", "failed"),
            ("done", "done"),
            ("somethingNew", "other"),
        ] {
            let row: Progress = serde_json::from_value(json!({
                "chatId": "c", "deviceId": "d", "state": wire, "updatedAt": iso(NOW),
            }))
            .unwrap();
            assert_eq!(text(progress_value(&row, false).field("state")).as_deref(), Some(word), "{wire}");
        }
    }

    #[test]
    fn the_stream_replaces_and_a_check_upserts_unless_older() {
        let t = Tracker::default();
        let other = json!({ "chatId": "th-b", "deviceId": "dev-mac", "state": "done", "updatedAt": iso(NOW - 600) });
        t.heard(&json!([working(), other, { "chatId": "broken" }]));
        let v = t.rows.borrow().value();
        assert!(v.field("th-engine-state").is_some());
        assert_eq!(text(v.field("th-b").unwrap().field("state")).as_deref(), Some("done"));
        assert!(v.field("broken").is_none());
        // The same again: nothing new.
        assert!(!t.rows.borrow_mut().replace(vec![
            Progress::deserialize(&working()).unwrap().into(),
            serde_json::from_value::<Progress>(json!({ "chatId": "th-b", "deviceId": "dev-mac", "state": "done", "updatedAt": iso(NOW - 600) }))
                .unwrap()
                .into(),
        ]));
        // A check's reply, newer: in its place, refreshing.
        let mut fresh = Progress::deserialize(&working()).unwrap();
        fresh.refreshing = true;
        fresh.updated_at = DateTime::<Utc>::from_timestamp(NOW, 0).unwrap();
        t.checked(fresh.clone().into());
        let v = t.rows.borrow().value();
        assert_eq!(v.field("th-engine-state").unwrap().field("refreshing"), Some(&Value::Bool(true)));
        // An older one doesn't replace it.
        let mut stale = fresh.clone();
        stale.refreshing = false;
        stale.updated_at = DateTime::<Utc>::from_timestamp(NOW - 100, 0).unwrap();
        assert!(!t.rows.borrow_mut().upsert(stale.into()));
        // A frame without a chat: it goes (the stream is whole).
        t.heard(&json!([working()]));
        assert!(t.rows.borrow().value().field("th-b").is_none());
        // Not a list: told once, kept.
        t.heard(&json!({ "nope": 1 }));
        assert!(t.rows.borrow().value().field("th-engine-state").is_some());
    }

    /// A frame where one chat's row moved: that row's value is made again,
    /// every other chat's is the very value scripts already have.
    #[test]
    fn a_frame_keeps_the_rows_it_does_not_change() {
        let t = Tracker::default();
        let other = json!({ "chatId": "th-b", "deviceId": "dev-mac", "state": "done", "updatedAt": iso(NOW - 600) });
        t.heard(&json!([working(), other.clone()]));
        let before = t.rows.borrow().value();
        let mut moved = working();
        moved["note"] = json!("further along");
        t.heard(&json!([moved, other]));
        let after = t.rows.borrow().value();
        let same = |id: &str| match (before.field(id), after.field(id)) {
            (Some(Value::Map(a)), Some(Value::Map(b))) => Rc::ptr_eq(a, b),
            _ => false,
        };
        assert!(same("th-b"));
        assert!(!same("th-engine-state"));
        assert_eq!(text(after.field("th-engine-state").unwrap().field("note")).as_deref(), Some("further along"));
    }

    #[test]
    fn a_proxy_row_reads_as_any_other_flagged() {
        let mut proxy = working();
        proxy["proxy"] = json!(true);
        let t = Tracker::default();
        t.heard(&json!([proxy, { "chatId": "th-b", "deviceId": "dev-mac", "state": "working", "updatedAt": iso(NOW) }]));
        let v = t.rows.borrow().value();
        let row = v.field("th-engine-state").unwrap();
        assert_eq!(row.field("proxy"), Some(&Value::Bool(true)));
        assert_eq!(text(row.field("state")).as_deref(), Some("working"));
        assert_eq!(v.field("th-b").unwrap().field("proxy"), Some(&Value::Bool(false)));
    }

    #[test]
    fn a_preview_can_t_check_progress() {
        use crate::plugins::preview;
        preview::set(Some(preview::Preview { id: "sleek".into(), name: "Sleek".into() }));
        assert!(preview::refuse("orchestration.progress_check").is_err());
        preview::set(None);
        assert!(preview::refuse("orchestration.progress_check").is_ok());
    }
}
