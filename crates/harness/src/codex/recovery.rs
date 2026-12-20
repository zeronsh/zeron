use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use super::{RequestInputFn, UserInputAnswer, item_type, new_message_id, prompt_input};

const QUIET: Duration = Duration::from_secs(120);
const GRACE: Duration = Duration::from_secs(30);
const WAKE_WINDOW: Duration = Duration::from_secs(120);
// A sleeping socket can stay silent until Codex's idle timer fires several
// minutes after wake. Give only that diagnostic the longer detection window.
const WEBSOCKET_IDLE_WINDOW: Duration = Duration::from_secs(360);
const CONTINUE: &str = "Continue";

type ResumePath = watch::Receiver<(Option<Instant>, bool)>;

// Owned by one app-server loop. Replacing it drops any outstanding input
// receiver, which withdraws the question through the engine's input bridge.
pub(super) struct Recovery {
    path: Option<ResumePath>,
    turn: String,
    progress: Instant,
    tools: HashSet<String>,
    button: Option<crate::quiet::Button>,
    pending: Option<Pending>,
    offered: bool,
}

pub(super) enum Action {
    ShowButton,
    Clicked,
    Offer,
    Continue,
    Cancel,
}

struct Pending {
    wake: Instant,
    expires: Instant,
    deadline: Option<Instant>,
    answer: Option<(String, oneshot::Receiver<Vec<UserInputAnswer>>)>,
}

impl Recovery {
    pub(super) fn new(path: Option<ResumePath>) -> Self {
        Self {
            path,
            turn: String::new(),
            progress: Instant::now(),
            tools: HashSet::new(),
            button: None,
            pending: None,
            offered: false,
        }
    }

    pub(super) fn started(&mut self, id: &str) {
        if self.turn != id {
            *self = Self::new(self.path.take());
            self.turn = id.into();
        }
    }

    pub(super) fn progress(&mut self) {
        self.progress = Instant::now();
        self.button = None;
        self.pending = None;
    }

    pub(super) fn notification(&mut self, method: &str, params: &Value, thread: &str) {
        let Some(path) = self.path.as_mut() else {
            return;
        };
        if self.turn.is_empty() {
            return;
        }
        if method == "error" {
            if params["threadId"] != thread || params["turnId"] != self.turn {
                return;
            }
            if !disconnected(params) {
                self.progress();
                return;
            }
            if self.offered || self.pending.is_some() || !self.tools.is_empty() {
                return;
            }
            let (wake, online) = *path.borrow_and_update();
            let window = if websocket_idle_timeout(&params["error"]) {
                WEBSOCKET_IDLE_WINDOW
            } else {
                WAKE_WINDOW
            };
            if let Some(wake) = wake.filter(|at| *at > self.progress && at.elapsed() < window) {
                self.button = None;
                self.pending = Some(Pending {
                    wake,
                    expires: wake + window + GRACE,
                    deadline: online.then(|| Instant::now() + GRACE),
                    answer: None,
                });
            }
        } else if method.starts_with("item/")
            || method.starts_with("turn/")
            || method == "thread/tokenUsage/updated"
        {
            self.progress();
            let item = &params["item"];
            if let Some(id) = item["id"].as_str() {
                match method {
                    "item/started"
                        if !matches!(
                            item_type(item),
                            "agentMessage" | "reasoning" | "plan" | "userMessage"
                        ) =>
                    {
                        self.tools.insert(id.to_owned());
                    }
                    "item/completed" => {
                        self.tools.remove(id);
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn can_watch_silence(&self) -> bool {
        self.path.is_some() && !self.turn.is_empty() && !self.offered && self.tools.is_empty()
    }

    // Silence is not proof of a disconnect. Expose a manual action without
    // interrupting the turn, changing its status, or answering a question.
    async fn quiet_ready(&mut self) -> Action {
        let path = self.path.as_mut().unwrap();
        if let Some(button) = &mut self.button {
            return tokio::select! {
                biased;
                _ = path.changed() => Action::Cancel,
                result = &mut button.clicked => if result.is_ok() {Action::Clicked} else {Action::Cancel},
            };
        }
        loop {
            let (wake, online) = *path.borrow_and_update();
            let since = wake.map_or(self.progress, |at| at.max(self.progress));
            tokio::select! {
                biased;
                changed = path.changed() => {
                    if changed.is_err() {
                        self.path = None;
                        return Action::Cancel;
                    }
                }
                _ = tokio::time::sleep_until(since + QUIET), if online => return Action::ShowButton,
            }
        }
    }

    pub(super) fn show_button(&mut self, turns: &crate::QuietTurns, chat: &str) {
        self.button = Some(turns.offer(chat));
    }

    // Keep deadlines and the answer receiver across select! cancellations.
    pub(super) async fn ready(&mut self) -> Action {
        let Some(pending) = self.pending.as_mut() else {
            return self.quiet_ready().await;
        };
        let path = self.path.as_mut().unwrap();
        if let Some((id, rx)) = &mut pending.answer {
            return tokio::select! {
                biased;
                _ = path.changed() => Action::Cancel,
                answers = rx => match answers.as_deref() {
                    Ok([answer]) if answer.question_id == *id && answer.labels == [crate::approval::ALLOW] => Action::Continue,
                    _ => Action::Cancel,
                }
            };
        }
        let expires = pending.expires;
        loop {
            tokio::select! {
                biased;
                changed = path.changed() => {
                    let (wake, online) = *path.borrow_and_update();
                    if changed.is_err() || wake != Some(pending.wake) {
                        return Action::Cancel;
                    }
                    pending.deadline = online.then(|| Instant::now() + GRACE);
                }
                _ = tokio::time::sleep_until(expires) => return Action::Cancel,
                _ = tokio::time::sleep_until(pending.deadline.unwrap_or(expires)) => return Action::Offer,
            }
        }
    }

    pub(super) fn act(
        &mut self,
        action: Action,
        thread: &str,
        active: Option<&str>,
        input: &RequestInputFn,
        automatic: bool,
    ) -> Option<Value> {
        // A click only belongs to the live button. The same turn-scoped
        // steer is used for a click, an approval, or a confirmed wake retry.
        let mut pending = self.pending.take();
        match action {
            Action::Cancel | Action::ShowButton => {
                self.button = None;
                return None;
            }
            Action::Clicked => {
                self.button.take()?;
            }
            Action::Offer | Action::Continue => {
                pending.as_ref()?;
            }
        }
        let path = self.path.as_ref()?;
        if active != Some(&self.turn) || !path.borrow().1 || path.has_changed().unwrap_or(true) {
            return None;
        }
        // Consume the single opportunity before asking or dispatching. Changing
        // the preference can never answer an already displayed question.
        self.offered = true;
        if matches!(action, Action::Offer) && !automatic {
            let mut pending = pending.take()?;
            let question = crate::approval::question(
                "Approve sending Continue",
                format!(
                    "Codex is reconnecting after sleep. Send “{CONTINUE}” to this turn? Deny to keep waiting."
                ),
            );
            let id = question.id.clone();
            let rx = input(vec![question]);
            pending.answer = Some((id, rx));
            self.pending = Some(pending);
            return None;
        }
        if matches!(action, Action::Offer) {
            tracing::info!(target: "zeron_harness::codex", "sending automatic Continue after wake");
        }
        Some(json!({
            "threadId": thread,
            "expectedTurnId": self.turn,
            "clientUserMessageId": new_message_id(),
            "input": prompt_input(CONTINUE),
        }))
    }
}

fn websocket_idle_timeout(error: &Value) -> bool {
    ["message", "additionalDetails"].iter().any(|key| {
        error[*key].as_str().is_some_and(|text| {
            text.to_ascii_lowercase()
                .contains("idle timeout waiting for websocket")
        })
    })
}

fn disconnected(params: &Value) -> bool {
    if params["willRetry"] != true {
        return false;
    }
    let error = &params["error"];
    let info = &error["codexErrorInfo"];
    if !info.is_null() && info != "other" {
        return [
            "responseStreamDisconnected",
            "responseStreamConnectionFailed",
            "httpConnectionFailed",
        ]
        .iter()
        .any(|key| info[*key].is_object() && info[*key]["httpStatusCode"].is_null());
    }
    ["message", "additionalDetails"].iter().any(|key| {
        error[*key].as_str().is_some_and(|text| {
            let text = text.to_ascii_lowercase();
            text.contains("connection reset by peer")
                || text.contains("stream disconnected before completion")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use tokio::time::advance;

    fn retry() -> Value {
        json!({"threadId":"thread","turnId":"turn","willRetry":true,
            "error":{"codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":null}}}})
    }

    async fn setup(online: bool) -> (Recovery, watch::Sender<(Option<Instant>, bool)>) {
        let (tx, rx) = watch::channel((None, online));
        let mut r = Recovery::new(Some(rx));
        r.started("turn");
        advance(Duration::from_secs(1)).await;
        tx.send_replace((Some(Instant::now()), online));
        (r, tx)
    }

    fn answer(label: &'static str) -> RequestInputFn {
        Box::new(move |questions| {
            let (tx, rx) = oneshot::channel();
            assert!(zeron_proto::is_approval(&questions));
            assert!(questions[0].question.contains("“Continue”"));
            tx.send(vec![UserInputAnswer {
                question_id: questions[0].id.clone(),
                labels: vec![label.into()],
            }])
            .unwrap();
            rx
        })
    }

    #[tokio::test(start_paused = true)]
    async fn quiet_button_tracks_silence_and_withdraws_on_progress_stop_or_completion() {
        use futures::StreamExt;
        for method in [
            "item/agentMessage/delta",
            "item/reasoning/textDelta",
            "turn/completed",
            "stop",
        ] {
            let (mut r, tx) = setup(false).await;
            let turns = crate::QuietTurns::default();
            let mut offers = turns.watch();
            advance(QUIET).await;
            assert!(r.ready().now_or_never().is_none());
            tx.send_replace((None, true));
            r.progress();
            advance(QUIET - Duration::from_secs(1)).await;
            assert!(r.ready().now_or_never().is_none());
            assert!(matches!(r.ready().await, Action::ShowButton));
            r.show_button(&turns, "chat");
            let frame = offers.next().await.unwrap();
            if method == "stop" {
                r.progress();
            } else {
                r.notification(method, &json!({}), "thread");
            }
            assert!(!turns.request("chat", frame["chat"].as_str().unwrap()));
            assert_eq!(offers.next().await.unwrap(), json!({}));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn quiet_button_excludes_tools_and_yields_to_confirmed_wake_recovery() {
        let (mut r, tx) = setup(true).await;
        let tool = json!({"item":{"id":"a","type":"commandExecution"}});
        r.notification("item/started", &tool, "thread");
        advance(QUIET).await;
        assert!(!r.can_watch_silence());
        r.notification("item/completed", &tool, "thread");
        assert!(r.can_watch_silence());
        advance(Duration::from_secs(1)).await;
        tx.send_replace((Some(Instant::now()), true));
        assert!(matches!(r.ready().await, Action::ShowButton));
        r.show_button(&crate::QuietTurns::default(), "chat");
        r.notification("error", &idle_timeout(), "thread");
        assert!(r.button.is_none());
        assert!(r.pending());
        assert!(matches!(r.ready().await, Action::Offer));
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_path_then_a_full_grace_and_offers_once() {
        let (mut r, tx) = setup(false).await;
        r.notification("error", &retry(), "thread");
        advance(GRACE).await;
        assert!(r.ready().now_or_never().is_none());
        tx.send_modify(|(_, online)| *online = true);
        assert!(r.ready().now_or_never().is_none());
        advance(GRACE - Duration::from_secs(1)).await;
        r.notification("error", &retry(), "thread");
        assert!(r.ready().now_or_never().is_none());
        let input = answer("Yes");
        let action = r.ready().await;
        assert!(
            r.act(action, "thread", Some("turn"), &input, false)
                .is_none()
        );
        let action = r.ready().await;
        let steer = r
            .act(action, "thread", Some("turn"), &input, false)
            .unwrap();
        assert_eq!(steer["expectedTurnId"], "turn");
        assert_eq!(steer["input"], json!([{"type":"text","text":"Continue"}]));
        tx.send_replace((Some(Instant::now()), true));
        r.notification("error", &retry(), "thread");
        assert!(!r.pending());
    }

    fn idle_timeout() -> Value {
        let mut error = retry();
        error["error"]["message"] =
            json!("stream disconnected before completion: idle timeout waiting for websocket");
        error
    }

    #[tokio::test(start_paused = true)]
    async fn delayed_websocket_timeout_still_offers_after_a_full_grace() {
        let (mut r, _tx) = setup(true).await;
        // A real lid wake was followed by Codex's first retry 285 seconds later.
        advance(Duration::from_secs(285)).await;
        r.notification("error", &idle_timeout(), "thread");
        assert!(r.pending());
        advance(GRACE - Duration::from_secs(1)).await;
        assert!(r.ready().now_or_never().is_none());
        advance(Duration::from_secs(1)).await;
        assert!(matches!(r.ready().await, Action::Offer));
    }

    #[tokio::test(start_paused = true)]
    async fn late_timeout_needs_a_stalled_turn_and_still_expires() {
        let (mut r, _tx) = setup(true).await;
        advance(Duration::from_secs(285)).await;
        r.notification("error", &retry(), "thread");
        assert!(!r.pending());
        r.progress();
        r.notification("error", &idle_timeout(), "thread");
        assert!(!r.pending());

        let (mut r, _tx) = setup(true).await;
        advance(WEBSOCKET_IDLE_WINDOW + Duration::from_secs(1)).await;
        r.notification("error", &idle_timeout(), "thread");
        assert!(!r.pending());
    }

    #[tokio::test(start_paused = true)]
    async fn delayed_timeout_in_details_still_requires_a_retryable_disconnect() {
        let (mut r, _tx) = setup(true).await;
        advance(Duration::from_secs(285)).await;
        let mut event = idle_timeout();
        event["error"]["additionalDetails"] = event["error"]["message"].take();
        event["error"]["message"] = json!("Reconnecting... 1/5");
        event["willRetry"] = json!(false);
        r.notification("error", &event, "thread");
        assert!(!r.pending());

        let (mut r, _tx) = setup(true).await;
        advance(Duration::from_secs(285)).await;
        event["willRetry"] = json!(true);
        r.notification("error", &event, "thread");
        assert!(r.pending());
        r.notification("item/agentMessage/delta", &json!({}), "thread");
        assert!(!r.pending());
    }

    #[tokio::test(start_paused = true)]
    async fn automatic_continuation_is_one_steer_per_turn_even_across_wakes() {
        let (mut r, tx) = setup(true).await;
        let never: RequestInputFn = Box::new(|_| panic!("unexpected approval"));
        r.notification("error", &idle_timeout(), "thread");
        r.notification("error", &retry(), "thread");
        advance(GRACE - Duration::from_secs(1)).await;
        assert!(r.ready().now_or_never().is_none());
        let action = r.ready().await;
        let steer = r.act(action, "thread", Some("turn"), &never, true).unwrap();
        assert_eq!(steer["expectedTurnId"], "turn");
        assert_eq!(steer["input"], json!([{"type":"text","text":"Continue"}]));
        assert!(!r.pending());
        tx.send_replace((Some(Instant::now()), true));
        r.notification("error", &retry(), "thread");
        assert!(!r.pending());
        r.started("another");
        advance(Duration::from_secs(1)).await;
        tx.send_replace((Some(Instant::now()), true));
        let mut next = retry();
        next["turnId"] = json!("another");
        r.notification("error", &next, "thread");
        assert!(r.pending());
    }

    #[tokio::test(start_paused = true)]
    async fn automatic_mode_respects_stop_progress_tools_and_existing_questions() {
        let never: RequestInputFn = Box::new(|_| panic!("unexpected approval"));
        for active in [None, Some("replacement")] {
            let (mut r, _tx) = setup(true).await;
            r.notification("error", &retry(), "thread");
            let action = r.ready().await;
            assert!(r.act(action, "thread", active, &never, true).is_none());
        }
        let (mut r, tx) = setup(true).await;
        r.notification("error", &retry(), "thread");
        let action = r.ready().await;
        r.notification(
            "item/started",
            &json!({"item":{"id":"f","type":"fileChange"}}),
            "thread",
        );
        assert!(
            r.act(action, "thread", Some("turn"), &never, true)
                .is_none()
        );
        advance(Duration::from_secs(1)).await;
        tx.send_replace((Some(Instant::now()), true));
        r.notification("error", &retry(), "thread");
        assert!(!r.pending());

        let (mut r, _tx) = setup(true).await;
        r.notification("error", &retry(), "thread");
        let action = r.ready().await;
        assert!(
            r.act(action, "thread", Some("turn"), &answer("No"), false)
                .is_none()
        );
        let action = r.ready().await;
        assert!(
            r.act(action, "thread", Some("turn"), &never, true)
                .is_none()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn completion_or_replacement_wins_even_with_an_answer_ready() {
        for active in [None, Some("replacement")] {
            let (mut r, _tx) = setup(true).await;
            r.notification("error", &retry(), "thread");
            let input = answer("Yes");
            let action = r.ready().await;
            assert!(
                r.act(action, "thread", Some("turn"), &input, false)
                    .is_none()
            );
            let action = r.ready().await;
            assert!(r.act(action, "thread", active, &input, false).is_none());
            assert!(!r.pending());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn progress_cancels_and_late_retry_cannot_cross_turns() {
        for method in [
            "item/agentMessage/delta",
            "item/reasoning/textDelta",
            "item/started",
            "turn/completed",
            "turn/aborted",
            "turn/failed",
        ] {
            let (mut r, _tx) = setup(true).await;
            r.notification("error", &retry(), "thread");
            assert!(r.pending());
            r.notification(method, &json!({}), "thread");
            r.notification("error", &retry(), "thread");
            assert!(!r.pending(), "{method}");
            r.started("new");
            r.notification("error", &retry(), "thread");
            assert!(!r.pending());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn requires_recent_wake_matching_transport_failure_and_no_open_tool() {
        let (mut r, tx) = setup(true).await;
        r.notification("error", &retry(), "other");
        assert!(!r.pending());
        let mut rate = retry();
        rate["error"]["codexErrorInfo"]["responseStreamDisconnected"]["httpStatusCode"] =
            json!(429);
        assert!(!disconnected(&rate));
        assert!(!disconnected(
            &json!({"willRetry":true,"error":{"message":"Reconnecting... 1/5"}})
        ));
        assert!(disconnected(
            &json!({"willRetry":true,"error":{"message":"Connection reset by peer"}})
        ));
        advance(WAKE_WINDOW + GRACE).await;
        r.notification("error", &retry(), "thread");
        assert!(!r.pending());
        r.notification(
            "item/started",
            &json!({"item":{"id":"tool","type":"mcpToolCall"}}),
            "thread",
        );
        advance(GRACE).await;
        tx.send_replace((Some(Instant::now()), true));
        r.notification("error", &retry(), "thread");
        assert!(!r.pending());
    }

    #[tokio::test(start_paused = true)]
    async fn no_wake_or_new_activity_never_sends_a_prompt() {
        let (mut r, tx) = setup(true).await;
        tx.send_replace((None, true));
        r.notification("error", &retry(), "thread");
        assert!(!r.pending());
        tx.send_replace((Some(Instant::now()), true));
        // Wake alone has no effect.
        advance(GRACE).await;
        assert!(!r.pending());
        r.notification("error", &retry(), "thread");
        let (answers, mut received) = tokio::sync::mpsc::unbounded_channel();
        let input: RequestInputFn = Box::new(move |_| {
            let (tx, rx) = oneshot::channel();
            answers.send(tx).unwrap();
            rx
        });
        let action = r.ready().await;
        assert!(
            r.act(action, "thread", Some("turn"), &input, false)
                .is_none()
        );
        let answer = received.try_recv().unwrap();
        // A normal steer, a server request and Stop all withdraw the offer.
        r.progress();
        assert!(answer.is_closed());
        assert!(!r.pending());
    }

    #[tokio::test(start_paused = true)]
    async fn declining_or_losing_the_path_never_steers() {
        for lost in [true, false] {
            let (mut r, tx) = setup(true).await;
            r.notification("error", &retry(), "thread");
            let input = answer(if lost { "Yes" } else { "No" });
            let action = r.ready().await;
            assert!(
                r.act(action, "thread", Some("turn"), &input, false)
                    .is_none()
            );
            if lost {
                tx.send_modify(|(_, online)| *online = false);
            }
            let action = r.ready().await;
            assert!(
                r.act(action, "thread", Some("turn"), &input, false)
                    .is_none()
            );
            assert!(!r.pending());
        }
    }
}
