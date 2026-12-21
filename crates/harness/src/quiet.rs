//! Ephemeral desktop offers. Only the running adapter can consume a click.
//! Nothing here is persisted, synced, or added to the chat's message queue.
use futures::{StreamExt, stream::BoxStream};
use std::collections::HashMap;
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

#[derive(Clone, Default)]
pub struct QuietTurns(watch::Sender<HashMap<String, Entry>>);

struct Entry {
    token: String,
    click: oneshot::Sender<()>,
}

impl QuietTurns {
    pub fn watch(&self) -> BoxStream<'static, serde_json::Value> {
        futures::stream::unfold((self.0.subscribe(), false), |(mut rx, sent)| async move {
            if sent {
                rx.changed().await.ok()?;
            }
            let value = rx
                .borrow_and_update()
                .iter()
                .map(|(chat, entry)| (chat.clone(), serde_json::Value::String(entry.token.clone())))
                .collect();
            Some((serde_json::Value::Object(value), (rx, true)))
        })
        .boxed()
    }

    pub fn request(&self, chat: &str, token: &str) -> bool {
        self.take(chat, token)
            .is_some_and(|entry| entry.click.send(()).is_ok())
    }

    fn take(&self, chat: &str, token: &str) -> Option<Entry> {
        let mut taken = None;
        self.0.send_if_modified(|map| {
            if map.get(chat).is_some_and(|e| e.token == token) {
                taken = map.remove(chat);
            }
            taken.is_some()
        });
        taken
    }

    pub(crate) fn offer(&self, chat: &str) -> Button {
        let token = Uuid::new_v4().to_string();
        let (click, clicked) = oneshot::channel();
        self.0.send_modify(|map| {
            map.insert(
                chat.to_owned(),
                Entry {
                    token: token.clone(),
                    click,
                },
            );
        });
        Button {
            turns: self.clone(),
            chat: chat.to_owned(),
            token,
            clicked,
        }
    }
}

pub(crate) struct Button {
    turns: QuietTurns,
    chat: String,
    token: String,
    pub clicked: oneshot::Receiver<()>,
}

impl Drop for Button {
    fn drop(&mut self) {
        self.turns.take(&self.chat, &self.token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_stale_click_cannot_reach_a_replacement_or_a_different_chat() {
        let turns = QuietTurns::default();
        let mut updates = turns.watch();
        let first = turns.offer("a");
        let old = updates.next().await.unwrap();
        let mut current = turns.offer("a");
        drop(first);
        let now = updates.next().await.unwrap();
        let token = now["a"].as_str().unwrap();
        assert!(!turns.request("a", old["a"].as_str().unwrap()));
        assert!(!turns.request("b", token));
        assert!(turns.request("a", token));
        assert!(!turns.request("a", token));
        assert!(current.clicked.try_recv().is_ok());
        assert_eq!(updates.next().await.unwrap(), serde_json::json!({}));
    }
}
