use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Shared, Value};

use crate::auth::{set_up, setup_incomplete, text};
use crate::engine::{self, rpc::Rpc, rpc::Watch};

const MAX_SETUP_RETRIES: u32 = 4;

fn default_host_kind() -> String {
    "local".to_string()
}

fn default_org_role() -> String {
    "none".to_string()
}

fn default_role() -> String {
    "viewer".to_string()
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShareMember {
    #[serde(default)]
    pub user_id: String,
    #[serde(default = "default_role")]
    pub role: String,
    #[serde(default)]
    pub invited_by: Option<String>,
    #[serde(default)]
    pub created_at: Json,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShareSummary {
    #[serde(default)]
    pub chat_id: String,
    #[serde(default)]
    pub root_chat_id: Option<String>,
    #[serde(default)]
    pub org_id: String,
    #[serde(default)]
    pub owner_user_id: String,
    #[serde(default)]
    pub host_device_id: Option<String>,
    #[serde(default = "default_host_kind")]
    pub host_kind: String,
    #[serde(default)]
    pub space_id: Option<String>,
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub github_repo: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default = "default_org_role")]
    pub org_role: String,
    #[serde(default)]
    pub local_terminal_opt_in: bool,
    #[serde(default)]
    pub local_write_opt_in: bool,
    #[serde(default)]
    pub owner_only_approvals: bool,
    #[serde(default)]
    pub frozen: bool,
    #[serde(default)]
    pub acl_version: i64,
    #[serde(default)]
    pub updated_at: Json,
    #[serde(default = "default_role")]
    pub role: String,
    #[serde(default)]
    pub members: Vec<ShareMember>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PresenceMember {
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub updated_at: Json,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatComment {
    #[serde(default)]
    pub seq: i64,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub chat_id: String,
    #[serde(default)]
    pub author_user_id: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub reply_to_message_id: Option<String>,
    #[serde(default)]
    pub mentions: Vec<String>,
    #[serde(default)]
    pub created_at: Json,
    #[serde(default)]
    pub edited_at: Json,
    #[serde(default)]
    pub deleted_at: Json,
}

struct Multiplayer {
    installed: Cell<bool>,
    epoch: Cell<u64>,
    shares: RefCell<HashMap<String, ShareSummary>>,
    shares_order: RefCell<Vec<String>>,
    shares_state: RefCell<&'static str>,
    shares_retries: Cell<u32>,
    active_chat: RefCell<Option<String>>,
    watching_chat: RefCell<Option<String>>,
    active_retries: Cell<u32>,
    presence: RefCell<Vec<PresenceMember>>,
    presence_state: RefCell<&'static str>,
    comments: RefCell<Vec<ChatComment>>,
    comments_state: RefCell<&'static str>,
    shares_watch: RefCell<Option<Watch>>,
    presence_watch: RefCell<Option<Watch>>,
    comments_watch: RefCell<Option<Watch>>,
    shares_shared: RefCell<Vec<(u64, Shared)>>,
    presence_shared: RefCell<Vec<(u64, Shared)>>,
    comments_shared: RefCell<Vec<(u64, Shared)>>,
    next_window: Cell<u64>,
}

impl Default for Multiplayer {
    fn default() -> Self {
        Self {
            installed: Cell::new(false),
            epoch: Cell::new(0),
            shares: RefCell::new(HashMap::new()),
            shares_order: RefCell::new(Vec::new()),
            shares_state: RefCell::new("idle"),
            shares_retries: Cell::new(0),
            active_chat: RefCell::new(None),
            watching_chat: RefCell::new(None),
            active_retries: Cell::new(0),
            presence: RefCell::new(Vec::new()),
            presence_state: RefCell::new("idle"),
            comments: RefCell::new(Vec::new()),
            comments_state: RefCell::new("idle"),
            shares_watch: RefCell::new(None),
            presence_watch: RefCell::new(None),
            comments_watch: RefCell::new(None),
            shares_shared: RefCell::new(Vec::new()),
            presence_shared: RefCell::new(Vec::new()),
            comments_shared: RefCell::new(Vec::new()),
            next_window: Cell::new(0),
        }
    }
}

thread_local! {
    static MULTIPLAYER: Rc<Multiplayer> = Rc::new(Multiplayer::default());
}

fn opt_str(v: &Option<String>) -> Value {
    v.as_deref().filter(|s| !s.is_empty()).map_or(Value::Nil, Value::from)
}

fn json_scalar(v: &Json) -> Value {
    match v {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => n.as_f64().map(Value::from).unwrap_or(Value::Nil),
        Json::String(s) => Value::from(s.as_str()),
        _ => crate::plugins::json_value(v),
    }
}

fn extract_array<'a>(item: &'a Json, keys: &[&str]) -> Option<&'a Vec<Json>> {
    if let Some(arr) = item.as_array() {
        return Some(arr);
    }
    for key in keys {
        if let Some(arr) = item.get(*key).and_then(Json::as_array) {
            return Some(arr);
        }
    }
    None
}

fn str_field(args: &Value, snake: &str, camel: &str) -> Option<String> {
    args.field(snake)
        .or_else(|| args.field(camel))
        .map(text)
        .filter(|s| !s.trim().is_empty())
}

fn bool_field(args: &Value, snake: &str, camel: &str) -> Option<bool> {
    args.field(snake)
        .or_else(|| args.field(camel))
        .and_then(|v| match v {
            Value::Bool(b) => Some(*b),
            _ => None,
        })
}

fn string_list_field(args: &Value, snake: &str, camel: &str) -> Option<Vec<String>> {
    let list = args.field(snake).or_else(|| args.field(camel))?;
    match list {
        Value::List(items) => {
            let values: Vec<String> = items
                .iter()
                .map(text)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            Some(values)
        }
        _ => None,
    }
}

fn member_value(member: &ShareMember) -> Value {
    Value::record([
        ("user_id", Value::from(member.user_id.as_str())),
        ("role", Value::from(member.role.as_str())),
        ("invited_by", opt_str(&member.invited_by)),
        ("created_at", json_scalar(&member.created_at)),
    ])
}

pub(crate) fn share_value(share: &ShareSummary) -> Value {
    let members: Vec<Value> = share.members.iter().map(member_value).collect();
    Value::record([
        ("chat_id", Value::from(share.chat_id.as_str())),
        ("root_chat_id", opt_str(&share.root_chat_id)),
        ("org_id", Value::from(share.org_id.as_str())),
        ("owner_user_id", Value::from(share.owner_user_id.as_str())),
        ("host_device_id", opt_str(&share.host_device_id)),
        ("host_kind", Value::from(share.host_kind.as_str())),
        ("space_id", opt_str(&share.space_id)),
        ("repo_id", opt_str(&share.repo_id)),
        ("github_repo", opt_str(&share.github_repo)),
        ("branch", opt_str(&share.branch)),
        ("title", opt_str(&share.title)),
        ("org_role", Value::from(share.org_role.as_str())),
        ("local_terminal_opt_in", Value::Bool(share.local_terminal_opt_in)),
        ("local_write_opt_in", Value::Bool(share.local_write_opt_in)),
        ("owner_only_approvals", Value::Bool(share.owner_only_approvals)),
        ("frozen", Value::Bool(share.frozen)),
        ("acl_version", Value::from(share.acl_version as f64)),
        ("updated_at", json_scalar(&share.updated_at)),
        ("role", Value::from(share.role.as_str())),
        ("members", Value::List(members.into())),
    ])
}

fn presence_value(member: &PresenceMember) -> Value {
    Value::record([
        ("user_id", Value::from(member.user_id.as_str())),
        ("device_id", opt_str(&member.device_id)),
        ("state", Value::from(member.state.as_str())),
        ("role", opt_str(&member.role)),
        ("updated_at", json_scalar(&member.updated_at)),
    ])
}

fn comment_value(comment: &ChatComment) -> Value {
    let mentions: Vec<Value> = comment.mentions.iter().map(|m| Value::from(m.as_str())).collect();
    Value::record([
        ("seq", Value::from(comment.seq as f64)),
        ("id", Value::from(comment.id.as_str())),
        ("chat_id", Value::from(comment.chat_id.as_str())),
        ("author_user_id", Value::from(comment.author_user_id.as_str())),
        ("body", Value::from(comment.body.as_str())),
        ("reply_to_message_id", opt_str(&comment.reply_to_message_id)),
        ("mentions", Value::List(mentions.into())),
        ("created_at", json_scalar(&comment.created_at)),
        ("edited_at", json_scalar(&comment.edited_at)),
        ("deleted_at", json_scalar(&comment.deleted_at)),
    ])
}

fn map_rpc_error(error: &str) -> String {
    let outcome = engine::outcome(error);
    if outcome == "offline" || outcome == "signed_out" {
        return outcome.to_string();
    }
    let lower = error.to_ascii_lowercase();
    if lower.contains("unknown method") {
        "outdated".to_string()
    } else if lower.contains("frozen") {
        "frozen".to_string()
    } else if lower.contains("policy") {
        "policy_denied".to_string()
    } else if lower.contains("forbidden") || lower.contains("unauthorized") || lower.contains("permission") || lower.contains("not_allowed") {
        "forbidden".to_string()
    } else if lower.contains("not_found") || lower.contains("not found") {
        "not_found".to_string()
    } else {
        outcome.to_string()
    }
}

fn end_state(why: &str) -> &'static str {
    let lower = why.to_ascii_lowercase();
    if lower.contains("unknown method") {
        "unavailable"
    } else if lower.contains("not_found") || lower.contains("not found") || lower.contains("not_shared") || lower.contains("unshared") {
        "idle"
    } else if engine::outcome(why) == "offline" {
        "offline"
    } else {
        "error"
    }
}

fn parse_share_answer(answer: &Json) -> Option<ShareSummary> {
    let candidate = answer.get("share").unwrap_or(answer);
    if candidate.is_null() || !candidate.is_object() {
        return None;
    }
    let share: ShareSummary = serde_json::from_value(candidate.clone()).ok()?;
    if share.chat_id.is_empty() {
        return None;
    }
    Some(share)
}

fn parse_comment_answer(answer: &Json) -> Option<ChatComment> {
    let candidate = answer.get("comment").unwrap_or(answer);
    if candidate.is_null() || !candidate.is_object() {
        return None;
    }
    let comment: ChatComment = serde_json::from_value(candidate.clone()).ok()?;
    if comment.id.is_empty() {
        return None;
    }
    Some(comment)
}

impl Multiplayer {
    fn bump_epoch(&self) -> u64 {
        let next = self.epoch.get().wrapping_add(1);
        self.epoch.set(next);
        next
    }

    fn shares_value(&self) -> Value {
        let map = self.shares.borrow();
        let order = self.shares_order.borrow();
        let mut items = Vec::with_capacity(order.len());
        for id in order.iter() {
            if let Some(share) = map.get(id) {
                items.push(share_value(share));
            }
        }
        Value::record([
            ("shares", Value::List(items.into())),
            ("state", Value::from(*self.shares_state.borrow())),
        ])
    }

    fn presence_value(&self) -> Value {
        let active = self.active_chat.borrow();
        let items: Vec<Value> = self.presence.borrow().iter().map(presence_value).collect();
        Value::record([
            ("chat_id", active.as_deref().map_or(Value::Nil, Value::from)),
            ("members", Value::List(items.into())),
            ("state", Value::from(*self.presence_state.borrow())),
        ])
    }

    fn comments_value(&self) -> Value {
        let active = self.active_chat.borrow();
        let items: Vec<Value> = self.comments.borrow().iter().map(comment_value).collect();
        Value::record([
            ("chat_id", active.as_deref().map_or(Value::Nil, Value::from)),
            ("comments", Value::List(items.into())),
            ("state", Value::from(*self.comments_state.borrow())),
        ])
    }

    fn publish_shares(&self) {
        let value = self.shares_value();
        for (_, shared) in self.shares_shared.borrow().iter() {
            shared.set(value.clone());
        }
    }

    fn publish_presence(&self) {
        let value = self.presence_value();
        for (_, shared) in self.presence_shared.borrow().iter() {
            shared.set(value.clone());
        }
    }

    fn publish_comments(&self) {
        let value = self.comments_value();
        for (_, shared) in self.comments_shared.borrow().iter() {
            shared.set(value.clone());
        }
    }

    fn clear_active_watches(&self) {
        *self.presence_watch.borrow_mut() = None;
        *self.comments_watch.borrow_mut() = None;
        *self.watching_chat.borrow_mut() = None;
        self.presence.borrow_mut().clear();
        self.comments.borrow_mut().clear();
        *self.presence_state.borrow_mut() = "idle";
        *self.comments_state.borrow_mut() = "idle";
        self.publish_presence();
        self.publish_comments();
    }

    fn reset_for_connection(&self) -> u64 {
        let epoch = self.bump_epoch();
        *self.shares_watch.borrow_mut() = None;
        *self.presence_watch.borrow_mut() = None;
        *self.comments_watch.borrow_mut() = None;
        *self.watching_chat.borrow_mut() = None;
        self.shares_retries.set(0);
        self.active_retries.set(0);
        self.shares.borrow_mut().clear();
        self.shares_order.borrow_mut().clear();
        *self.shares_state.borrow_mut() = "loading";
        self.presence.borrow_mut().clear();
        self.comments.borrow_mut().clear();
        *self.presence_state.borrow_mut() = if self.active_chat.borrow().is_some() { "loading" } else { "idle" };
        *self.comments_state.borrow_mut() = if self.active_chat.borrow().is_some() { "loading" } else { "idle" };
        self.publish_shares();
        self.publish_presence();
        self.publish_comments();
        crate::chat::refresh_sessions();
        epoch
    }

    fn clear_on_unreachable(&self) {
        self.bump_epoch();
        *self.shares_watch.borrow_mut() = None;
        *self.presence_watch.borrow_mut() = None;
        *self.comments_watch.borrow_mut() = None;
        *self.watching_chat.borrow_mut() = None;
        self.shares.borrow_mut().clear();
        self.shares_order.borrow_mut().clear();
        *self.shares_state.borrow_mut() = "offline";
        self.presence.borrow_mut().clear();
        self.comments.borrow_mut().clear();
        *self.presence_state.borrow_mut() = "offline";
        *self.comments_state.borrow_mut() = "offline";
        self.publish_shares();
        self.publish_presence();
        self.publish_comments();
        crate::chat::refresh_sessions();
    }

    fn apply_shares_list(&self, list: Vec<ShareSummary>) {
        let mut map = HashMap::with_capacity(list.len());
        let mut order = Vec::with_capacity(list.len());
        for share in list {
            if share.chat_id.is_empty() {
                continue;
            }
            order.push(share.chat_id.clone());
            map.insert(share.chat_id.clone(), share);
        }
        *self.shares.borrow_mut() = map;
        *self.shares_order.borrow_mut() = order;
        *self.shares_state.borrow_mut() = "ready";
        self.shares_retries.set(0);
        self.publish_shares();
        crate::chat::refresh_sessions();
    }

    fn upsert_share(&self, share: ShareSummary) {
        if share.chat_id.is_empty() {
            return;
        }
        let id = share.chat_id.clone();
        self.shares.borrow_mut().insert(id.clone(), share);
        let mut order = self.shares_order.borrow_mut();
        if !order.iter().any(|existing| existing == &id) {
            order.insert(0, id);
        }
        drop(order);
        if *self.shares_state.borrow() == "idle" {
            *self.shares_state.borrow_mut() = "ready";
        }
        self.publish_shares();
        crate::chat::refresh_sessions();
    }

    fn remove_share(&self, chat_id: &str) {
        let removed = self.shares.borrow_mut().remove(chat_id).is_some();
        if removed {
            self.shares_order.borrow_mut().retain(|id| id != chat_id);
            self.publish_shares();
            crate::chat::refresh_sessions();
        }
    }

    fn upsert_comment(&self, comment: ChatComment) {
        if self.active_chat.borrow().as_deref() != Some(comment.chat_id.as_str()) {
            return;
        }
        let mut comments = self.comments.borrow_mut();
        if let Some(existing) = comments.iter_mut().find(|c| c.id == comment.id) {
            *existing = comment;
        } else {
            comments.push(comment);
            comments.sort_by_key(|c| c.seq);
        }
        drop(comments);
        *self.comments_state.borrow_mut() = "ready";
        self.publish_comments();
    }

    fn watch_shares(self: &Rc<Self>, rpc: &Rpc, epoch: u64) {
        if self.epoch.get() != epoch || rpc.is_closed() {
            return;
        }
        *self.shares_state.borrow_mut() = "loading";
        self.publish_shares();

        let weak = Rc::downgrade(self);
        let ended = weak.clone();
        let watch = rpc.watch_ending(
            "WatchSharedChats",
            json!({}),
            move |item| {
                let Some(me) = weak.upgrade() else { return };
                if me.epoch.get() != epoch {
                    return;
                }
                let Some(arr) = extract_array(&item, &["shares", "items"]) else { return };
                let parsed: Vec<ShareSummary> = arr
                    .iter()
                    .filter_map(|v| serde_json::from_value::<ShareSummary>(v.clone()).ok())
                    .collect();
                me.apply_shares_list(parsed);
            },
            move |why| {
                let Some(me) = ended.upgrade() else { return };
                if me.epoch.get() != epoch {
                    return;
                }
                *me.shares_watch.borrow_mut() = None;
                if setup_incomplete(&why) && me.shares_retries.get() < MAX_SETUP_RETRIES {
                    me.shares_retries.set(me.shares_retries.get() + 1);
                    let retry = Rc::downgrade(&me);
                    engine::get().spawn(async move {
                        set_up().await;
                        let Some(me) = retry.upgrade() else { return };
                        if me.epoch.get() == epoch {
                            if let Some(rpc) = engine::get().current() {
                                me.watch_shares(&rpc, epoch);
                            }
                        }
                    });
                    return;
                }
                *me.shares_state.borrow_mut() = end_state(&why);
                me.publish_shares();
            },
        );
        *self.shares_watch.borrow_mut() = Some(watch);
    }

    fn watch_active(self: &Rc<Self>, rpc: &Rpc, chat_id: &str, epoch: u64) {
        if self.epoch.get() != epoch || rpc.is_closed() || self.active_chat.borrow().as_deref() != Some(chat_id) {
            return;
        }
        *self.watching_chat.borrow_mut() = Some(chat_id.to_string());
        *self.presence_state.borrow_mut() = "loading";
        *self.comments_state.borrow_mut() = "loading";
        self.publish_presence();
        self.publish_comments();

        let chat = chat_id.to_string();
        let weak_p = Rc::downgrade(self);
        let ended_p = weak_p.clone();
        let chat_p = chat.clone();
        let chat_pe = chat.clone();
        let presence_watch = rpc.watch_ending(
            "WatchChatPresence",
            json!({ "chatId": chat_id }),
            move |item| {
                let Some(me) = weak_p.upgrade() else { return };
                if me.epoch.get() != epoch || me.active_chat.borrow().as_deref() != Some(chat_p.as_str()) {
                    return;
                }
                let Some(arr) = extract_array(&item, &["presence", "members", "items"]) else { return };
                let parsed: Vec<PresenceMember> = arr
                    .iter()
                    .filter_map(|v| serde_json::from_value::<PresenceMember>(v.clone()).ok())
                    .filter(|p| !p.user_id.is_empty() && p.state != "left")
                    .collect();
                *me.presence.borrow_mut() = parsed;
                *me.presence_state.borrow_mut() = "ready";
                me.active_retries.set(0);
                me.publish_presence();
            },
            move |why| {
                let Some(me) = ended_p.upgrade() else { return };
                if me.epoch.get() != epoch || me.active_chat.borrow().as_deref() != Some(chat_pe.as_str()) {
                    return;
                }
                *me.presence_watch.borrow_mut() = None;
                if setup_incomplete(&why) && me.active_retries.get() < MAX_SETUP_RETRIES {
                    me.schedule_active_retry(&chat_pe, epoch);
                    return;
                }
                *me.presence_state.borrow_mut() = end_state(&why);
                me.publish_presence();
            },
        );

        let weak_c = Rc::downgrade(self);
        let ended_c = weak_c.clone();
        let chat_c = chat.clone();
        let chat_ce = chat.clone();
        let comments_watch = rpc.watch_ending(
            "WatchChatComments",
            json!({ "chatId": chat_id }),
            move |item| {
                let Some(me) = weak_c.upgrade() else { return };
                if me.epoch.get() != epoch || me.active_chat.borrow().as_deref() != Some(chat_c.as_str()) {
                    return;
                }
                let Some(arr) = extract_array(&item, &["comments", "items"]) else { return };
                let mut parsed: Vec<ChatComment> = arr
                    .iter()
                    .filter_map(|v| serde_json::from_value::<ChatComment>(v.clone()).ok())
                    .filter(|c| !c.id.is_empty())
                    .collect();
                parsed.sort_by_key(|c| c.seq);
                *me.comments.borrow_mut() = parsed;
                *me.comments_state.borrow_mut() = "ready";
                me.active_retries.set(0);
                me.publish_comments();
            },
            move |why| {
                let Some(me) = ended_c.upgrade() else { return };
                if me.epoch.get() != epoch || me.active_chat.borrow().as_deref() != Some(chat_ce.as_str()) {
                    return;
                }
                *me.comments_watch.borrow_mut() = None;
                if setup_incomplete(&why) && me.active_retries.get() < MAX_SETUP_RETRIES {
                    me.schedule_active_retry(&chat_ce, epoch);
                    return;
                }
                *me.comments_state.borrow_mut() = end_state(&why);
                me.publish_comments();
            },
        );

        *self.presence_watch.borrow_mut() = Some(presence_watch);
        *self.comments_watch.borrow_mut() = Some(comments_watch);
    }

    fn schedule_active_retry(self: &Rc<Self>, chat_id: &str, epoch: u64) {
        self.active_retries.set(self.active_retries.get() + 1);
        let retry = Rc::downgrade(self);
        let target = chat_id.to_string();
        engine::get().spawn(async move {
            set_up().await;
            let Some(me) = retry.upgrade() else { return };
            if me.epoch.get() != epoch || me.active_chat.borrow().as_deref() != Some(target.as_str()) {
                return;
            }
            if me.watching_chat.borrow().as_deref() == Some(target.as_str())
                && me.presence_watch.borrow().is_some()
                && me.comments_watch.borrow().is_some()
            {
                return;
            }
            if let Some(rpc) = engine::get().current() {
                me.watch_active(&rpc, &target, epoch);
            }
        });
    }

    fn set_active_chat(self: &Rc<Self>, chat_id: Option<&str>) {
        let next = chat_id.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if *self.active_chat.borrow() == next {
            if let Some(id) = next.as_deref() {
                if self.presence_watch.borrow().is_none() && self.comments_watch.borrow().is_none() {
                    if let Some(rpc) = engine::get().current() {
                        self.watch_active(&rpc, id, self.epoch.get());
                    }
                }
            }
            return;
        }
        *self.active_chat.borrow_mut() = next.clone();
        self.active_retries.set(0);
        self.clear_active_watches();
        if let Some(id) = next {
            if let Some(rpc) = engine::get().current() {
                self.watch_active(&rpc, &id, self.epoch.get());
            }
        }
    }
}

pub(crate) fn share_for(chat_id: &str) -> Option<ShareSummary> {
    MULTIPLAYER.with(|m| m.shares.borrow().get(chat_id).cloned())
}

pub(crate) fn on_chat_open(chat_id: Option<&str>) {
    MULTIPLAYER.with(|m| m.set_active_chat(chat_id));
}

fn chat_id_arg(args: &Value) -> Result<String, String> {
    str_field(args, "chat_id", "chatId")
        .or_else(|| {
            let direct = text(args);
            let trimmed = direct.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .ok_or_else(|| "invalid".to_string())
}

fn build_update_share_params(args: &Value, cached: Option<&ShareSummary>) -> Result<Json, String> {
    let chat_id = chat_id_arg(args)?;
    let org_role = str_field(args, "org_role", "orgRole")
        .or_else(|| cached.map(|s| s.org_role.clone()))
        .unwrap_or_else(default_org_role);
    let mut map = serde_json::Map::new();
    map.insert("chatId".into(), Json::String(chat_id));
    map.insert("orgRole".into(), Json::String(org_role));

    let opt_strings = [
        ("root_chat_id", "rootChatId", cached.and_then(|s| s.root_chat_id.clone())),
        ("host_device_id", "hostDeviceId", cached.and_then(|s| s.host_device_id.clone())),
        ("host_kind", "hostKind", cached.map(|s| s.host_kind.clone())),
        ("space_id", "spaceId", cached.and_then(|s| s.space_id.clone())),
        ("repo_id", "repoId", cached.and_then(|s| s.repo_id.clone())),
        ("github_repo", "githubRepo", cached.and_then(|s| s.github_repo.clone())),
        ("branch", "branch", cached.and_then(|s| s.branch.clone())),
        ("title", "title", cached.and_then(|s| s.title.clone())),
    ];
    for (snake, camel, fallback) in opt_strings {
        if let Some(val) = str_field(args, snake, camel).or(fallback) {
            map.insert(camel.into(), Json::String(val));
        }
    }

    let opt_bools = [
        ("local_terminal_opt_in", "localTerminalOptIn", cached.map(|s| s.local_terminal_opt_in)),
        ("local_write_opt_in", "localWriteOptIn", cached.map(|s| s.local_write_opt_in)),
        ("owner_only_approvals", "ownerOnlyApprovals", cached.map(|s| s.owner_only_approvals)),
    ];
    for (snake, camel, fallback) in opt_bools {
        if let Some(val) = bool_field(args, snake, camel).or(fallback) {
            map.insert(camel.into(), Json::Bool(val));
        }
    }

    if let Some(Value::List(items)) = args.field("members") {
        let mut members = Vec::new();
        for item in items.iter() {
            if let Some(uid) = str_field(item, "user_id", "userId") {
                let role = str_field(item, "role", "role").unwrap_or_else(default_role);
                members.push(json!({ "userId": uid, "role": role }));
            }
        }
        map.insert("members".into(), Json::Array(members));
    }

    Ok(Json::Object(map))
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    let mp = MULTIPLAYER.with(Rc::clone);

    let window_id = mp.next_window.get() + 1;
    mp.next_window.set(window_id);

    let shares_shared = host.shared("multiplayer.shares", mp.shares_value());
    let presence_shared = host.shared("multiplayer.presence", mp.presence_value());
    let comments_shared = host.shared("multiplayer.comments", mp.comments_value());
    mp.shares_shared.borrow_mut().push((window_id, shares_shared));
    mp.presence_shared.borrow_mut().push((window_id, presence_shared));
    mp.comments_shared.borrow_mut().push((window_id, comments_shared));

    let cleanup = mp.clone();
    cx.on_closed(move || {
        cleanup.shares_shared.borrow_mut().retain(|(id, _)| *id != window_id);
        cleanup.presence_shared.borrow_mut().retain(|(id, _)| *id != window_id);
        cleanup.comments_shared.borrow_mut().retain(|(id, _)| *id != window_id);
    });

    if !mp.installed.replace(true) {
        let weak = Rc::downgrade(&mp);
        engine::get().on_connect(move |rpc| {
            let Some(me) = weak.upgrade() else { return };
            if rpc.is_closed() {
                me.clear_on_unreachable();
                return;
            }
            let epoch = me.reset_for_connection();
            me.watch_shares(rpc, epoch);
            let active = me.active_chat.borrow().clone();
            if let Some(chat_id) = active {
                me.watch_active(rpc, &chat_id, epoch);
            }
        });

        let weak = Rc::downgrade(&mp);
        engine::get().on_unreachable(move || {
            if let Some(me) = weak.upgrade() {
                me.clear_on_unreachable();
            }
        });
    }

    let m = mp.clone();
    host.async_action("multiplayer.get_share", move |args| {
        let m = m.clone();
        let chat_id = chat_id_arg(&args);
        async move {
            let chat_id = chat_id?;
            let answer = engine::get()
                .call("GetChatShare", json!({ "chatId": chat_id }))
                .await
                .map_err(|e| map_rpc_error(&e))?;
            if let Some(share) = parse_share_answer(&answer) {
                let value = share_value(&share);
                m.upsert_share(share);
                Ok(Value::record([("share", value)]))
            } else {
                Ok(Value::record([("share", Value::Nil)]))
            }
        }
    });

    let m = mp.clone();
    host.async_action("multiplayer.update_share", move |args| {
        let m = m.clone();
        let allowed = crate::plugins::preview::refuse("multiplayer.update_share");
        let cached = str_field(&args, "chat_id", "chatId").and_then(|id| m.shares.borrow().get(&id).cloned());
        let params = build_update_share_params(&args, cached.as_ref());
        async move {
            allowed?;
            let params = params?;
            let answer = engine::get()
                .call("UpdateChatShare", params)
                .await
                .map_err(|e| map_rpc_error(&e))?;
            if let Some(share) = parse_share_answer(&answer) {
                let value = share_value(&share);
                m.upsert_share(share);
                Ok(Value::record([("share", value)]))
            } else {
                Ok(Value::record([("share", Value::Nil)]))
            }
        }
    });

    let m = mp.clone();
    host.async_action("multiplayer.unshare", move |args| {
        let m = m.clone();
        let allowed = crate::plugins::preview::refuse("multiplayer.unshare");
        let chat_id = chat_id_arg(&args);
        async move {
            allowed?;
            let chat_id = chat_id?;
            engine::get()
                .call("DeleteChatShare", json!({ "chatId": chat_id }))
                .await
                .map_err(|e| map_rpc_error(&e))?;
            m.remove_share(&chat_id);
            Ok(Value::record([("ok", Value::Bool(true))]))
        }
    });

    let m = mp.clone();
    host.async_action("multiplayer.add_member", move |args| {
        let m = m.clone();
        let allowed = crate::plugins::preview::refuse("multiplayer.add_member");
        let chat_id = str_field(&args, "chat_id", "chatId");
        let user_id = str_field(&args, "user_id", "userId");
        let role = str_field(&args, "role", "role").unwrap_or_else(default_role);
        async move {
            allowed?;
            let (Some(chat_id), Some(user_id)) = (chat_id, user_id) else {
                return Err("invalid".to_string());
            };
            let answer = engine::get()
                .call("AddChatShareMember", json!({ "chatId": chat_id, "userId": user_id, "role": role }))
                .await
                .map_err(|e| map_rpc_error(&e))?;
            if let Some(share) = parse_share_answer(&answer) {
                let value = share_value(&share);
                m.upsert_share(share);
                Ok(Value::record([("share", value)]))
            } else {
                Ok(Value::record([("share", Value::Nil)]))
            }
        }
    });

    let m = mp.clone();
    host.async_action("multiplayer.remove_member", move |args| {
        let m = m.clone();
        let allowed = crate::plugins::preview::refuse("multiplayer.remove_member");
        let chat_id = str_field(&args, "chat_id", "chatId");
        let user_id = str_field(&args, "user_id", "userId");
        async move {
            allowed?;
            let (Some(chat_id), Some(user_id)) = (chat_id, user_id) else {
                return Err("invalid".to_string());
            };
            let answer = engine::get()
                .call("RemoveChatShareMember", json!({ "chatId": chat_id, "userId": user_id }))
                .await
                .map_err(|e| map_rpc_error(&e))?;
            if let Some(share) = parse_share_answer(&answer) {
                let value = share_value(&share);
                m.upsert_share(share);
                Ok(Value::record([("share", value)]))
            } else {
                Ok(Value::record([("share", Value::Nil)]))
            }
        }
    });

    host.async_action("multiplayer.set_presence", move |args| {
        let allowed = crate::plugins::preview::refuse("multiplayer.set_presence");
        let chat_id = str_field(&args, "chat_id", "chatId");
        let state = str_field(&args, "state", "state");
        async move {
            allowed?;
            let (Some(chat_id), Some(state)) = (chat_id, state) else {
                return Err("invalid".to_string());
            };
            engine::get()
                .call("SetChatPresence", json!({ "chatId": chat_id, "state": state }))
                .await
                .map_err(|e| map_rpc_error(&e))?;
            Ok(Value::record([("ok", Value::Bool(true))]))
        }
    });

    let m = mp.clone();
    host.async_action("multiplayer.post_comment", move |args| {
        let m = m.clone();
        let allowed = crate::plugins::preview::refuse("multiplayer.post_comment");
        let chat_id = str_field(&args, "chat_id", "chatId");
        let body = str_field(&args, "body", "body");
        let reply_to = str_field(&args, "reply_to_message_id", "replyToMessageId");
        let mentions = string_list_field(&args, "mentions", "mentions");
        async move {
            allowed?;
            let (Some(chat_id), Some(body)) = (chat_id, body) else {
                return Err("invalid".to_string());
            };
            let mut params = serde_json::Map::new();
            params.insert("chatId".into(), Json::String(chat_id));
            params.insert("body".into(), Json::String(body));
            if let Some(reply_to) = reply_to {
                params.insert("replyToMessageId".into(), Json::String(reply_to));
            }
            if let Some(mentions) = mentions {
                params.insert("mentions".into(), Json::Array(mentions.into_iter().map(Json::String).collect()));
            }
            let answer = engine::get()
                .call("PostChatComment", Json::Object(params))
                .await
                .map_err(|e| map_rpc_error(&e))?;
            if let Some(comment) = parse_comment_answer(&answer) {
                let value = comment_value(&comment);
                m.upsert_comment(comment);
                Ok(Value::record([("comment", value)]))
            } else {
                Ok(Value::record([("comment", Value::Nil)]))
            }
        }
    });

    let m = mp.clone();
    host.async_action("multiplayer.edit_comment", move |args| {
        let m = m.clone();
        let allowed = crate::plugins::preview::refuse("multiplayer.edit_comment");
        let chat_id = str_field(&args, "chat_id", "chatId");
        let comment_id = str_field(&args, "comment_id", "commentId");
        let body = str_field(&args, "body", "body");
        async move {
            allowed?;
            let (Some(chat_id), Some(comment_id), Some(body)) = (chat_id, comment_id, body) else {
                return Err("invalid".to_string());
            };
            let answer = engine::get()
                .call("EditChatComment", json!({ "chatId": chat_id, "commentId": comment_id, "body": body }))
                .await
                .map_err(|e| map_rpc_error(&e))?;
            if let Some(comment) = parse_comment_answer(&answer) {
                let value = comment_value(&comment);
                m.upsert_comment(comment);
                Ok(Value::record([("comment", value)]))
            } else {
                Ok(Value::record([("comment", Value::Nil)]))
            }
        }
    });

    host.async_action("multiplayer.delete_comment", move |args| {
        let m = mp.clone();
        let allowed = crate::plugins::preview::refuse("multiplayer.delete_comment");
        let chat_id = str_field(&args, "chat_id", "chatId");
        let comment_id = str_field(&args, "comment_id", "commentId");
        async move {
            allowed?;
            let (Some(chat_id), Some(comment_id)) = (chat_id, comment_id) else {
                return Err("invalid".to_string());
            };
            let answer = engine::get()
                .call("DeleteChatComment", json!({ "chatId": chat_id, "commentId": comment_id }))
                .await
                .map_err(|e| map_rpc_error(&e))?;
            if let Some(comment) = parse_comment_answer(&answer) {
                let value = comment_value(&comment);
                m.upsert_comment(comment);
                Ok(Value::record([("comment", value)]))
            } else {
                Ok(Value::record([("ok", Value::Bool(true))]))
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_summary_parses_defaults_and_serializes_value() {
        let raw = json!({
            "chatId": "c_shared_1",
            "orgId": "org_1",
            "ownerUserId": "user_ada",
            "hostDeviceId": "dev_1",
            "hostKind": "org_cloud",
            "title": "Auth refactor",
            "orgRole": "viewer",
            "localTerminalOptIn": false,
            "localWriteOptIn": true,
            "ownerOnlyApprovals": true,
            "frozen": false,
            "aclVersion": 3,
            "updatedAt": "2026-04-01T12:00:00Z",
            "role": "driver",
            "members": [
                { "userId": "user_grace", "role": "driver", "invitedBy": "user_ada", "createdAt": 1743508800 }
            ]
        });
        let parsed: ShareSummary = serde_json::from_value(raw).expect("valid ShareSummary");
        assert_eq!(parsed.chat_id, "c_shared_1");
        assert_eq!(parsed.host_kind, "org_cloud");
        assert_eq!(parsed.org_role, "viewer");
        assert_eq!(parsed.role, "driver");
        assert_eq!(parsed.acl_version, 3);
        assert_eq!(parsed.members.len(), 1);
        assert_eq!(parsed.members[0].user_id, "user_grace");

        let val = share_value(&parsed);
        assert_eq!(val.field("chat_id").map(text).as_deref(), Some("c_shared_1"));
        assert_eq!(val.field("host_kind").map(text).as_deref(), Some("org_cloud"));
        assert_eq!(val.field("role").map(text).as_deref(), Some("driver"));
        assert_eq!(val.field("frozen"), Some(&Value::Bool(false)));
    }

    #[test]
    fn extract_array_accepts_direct_array_or_wrapped_object() {
        let direct = json!([{"chatId": "c1"}]);
        assert_eq!(extract_array(&direct, &["shares", "items"]).map(Vec::len), Some(1));

        let wrapped = json!({ "shares": [{"chatId": "c1"}, {"chatId": "c2"}] });
        assert_eq!(extract_array(&wrapped, &["shares", "items"]).map(Vec::len), Some(2));
    }

    #[test]
    fn update_share_params_preserves_cached_fields_and_requires_org_role() {
        let cached = ShareSummary {
            chat_id: "c_local_1".into(),
            root_chat_id: None,
            org_id: "org_1".into(),
            owner_user_id: "user_ada".into(),
            host_device_id: Some("mac-1".into()),
            host_kind: "local".into(),
            space_id: Some("sp_1".into()),
            repo_id: None,
            github_repo: None,
            branch: Some("main".into()),
            title: Some("Local session".into()),
            org_role: "viewer".into(),
            local_terminal_opt_in: false,
            local_write_opt_in: false,
            owner_only_approvals: true,
            frozen: false,
            acl_version: 1,
            updated_at: Json::Null,
            role: "owner".into(),
            members: Vec::new(),
        };
        let args = Value::record([
            ("chat_id", Value::from("c_local_1")),
            ("local_write_opt_in", Value::Bool(true)),
        ]);
        let params = build_update_share_params(&args, Some(&cached)).expect("params");
        assert_eq!(params["chatId"], "c_local_1");
        assert_eq!(params["orgRole"], "viewer");
        assert_eq!(params["hostKind"], "local");
        assert_eq!(params["localWriteOptIn"], true);
        assert_eq!(params["ownerOnlyApprovals"], true);
        assert!(params.get("members").is_none());
    }

    #[test]
    fn epoch_reset_clears_cached_shares_and_active_state() {
        let mp = Rc::new(Multiplayer::default());
        let share: ShareSummary = serde_json::from_value(json!({
            "chatId": "c_org_1",
            "orgId": "org_1",
            "ownerUserId": "user_ada",
            "hostKind": "org_cloud",
            "orgRole": "driver",
            "role": "driver"
        }))
        .unwrap();
        mp.upsert_share(share);
        assert_eq!(mp.shares.borrow().get("c_org_1").map(|s| s.role.as_str()), Some("driver"));

        let epoch1 = mp.reset_for_connection();
        assert_eq!(epoch1, 1);
        assert!(mp.shares.borrow().is_empty());
        assert_eq!(*mp.shares_state.borrow(), "loading");

        mp.clear_on_unreachable();
        assert_eq!(mp.epoch.get(), 2);
        assert_eq!(*mp.shares_state.borrow(), "offline");
    }

    #[test]
    fn upsert_comment_orders_by_seq_for_active_chat() {
        let mp = Rc::new(Multiplayer::default());
        *mp.active_chat.borrow_mut() = Some("c_1".into());
        mp.upsert_comment(ChatComment {
            seq: 2,
            id: "n2".into(),
            chat_id: "c_1".into(),
            author_user_id: "user_grace".into(),
            body: "Second".into(),
            reply_to_message_id: None,
            mentions: vec!["user_ada".into()],
            created_at: Json::String("2026-04-01T12:01:00Z".into()),
            edited_at: Json::Null,
            deleted_at: Json::Null,
        });
        mp.upsert_comment(ChatComment {
            seq: 1,
            id: "n1".into(),
            chat_id: "c_1".into(),
            author_user_id: "user_ada".into(),
            body: "First".into(),
            reply_to_message_id: None,
            mentions: vec![],
            created_at: Json::String("2026-04-01T12:00:00Z".into()),
            edited_at: Json::Null,
            deleted_at: Json::Null,
        });
        let comments = mp.comments.borrow();
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0].id, "n1");
        assert_eq!(comments[1].id, "n2");
    }
}
