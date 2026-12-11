use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value as Json, json};
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Shared, Value};

use crate::engine::{self, rpc::Watch};

#[cfg(not(feature = "beta"))]
const STAGING: Env = Env {
    name: "staging",
    edge: "https://staging.zeron.sh",
    client: "client_01KWD0E9SYPV2WE4QN9TP9DP0W",
    port: 27642,
};
const PRODUCTION: Env = Env {
    name: "production",
    edge: "https://edge.zeron.sh",
    client: "client_01KWD0EAKZKD50YCQJNYSRE4BY",
    port: 27641,
};

const SIGN_IN_WAIT: Duration = Duration::from_secs(10 * 60);
const RESTORE_WAIT: Duration = Duration::from_secs(20);
const TOKEN_SLACK: i64 = 30;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

type Outcome = &'static str;

struct Env {
    name: &'static str,
    edge: &'static str,
    client: &'static str,
    port: u16,
}

pub struct Endpoint {
    pub name: &'static str,
    pub edge: String,
    pub client: String,
    pub port: u16,
}

pub fn endpoint() -> Endpoint {
    endpoint_with(|key| std::env::var(key).ok().filter(|v: &String| !v.trim().is_empty()))
}

#[cfg(feature = "beta")]
fn endpoint_with(_var: impl Fn(&str) -> Option<String>) -> Endpoint {
    production()
}

#[cfg(not(feature = "beta"))]
fn endpoint_with(var: impl Fn(&str) -> Option<String>) -> Endpoint {
    let base = match var("ZERON_ZGX_ENV").as_deref() {
        Some("production" | "prod") => &PRODUCTION,
        _ => &STAGING,
    };
    let edge = var("ZERON_ZGX_EDGE");
    let client = var("ZERON_ZGX_WORKOS_CLIENT");
    let port = var("ZERON_ZGX_CALLBACK_PORT").and_then(|p| p.parse().ok());
    let custom = edge.is_some() || client.is_some() || port.is_some();
    Endpoint {
        name: if custom { "custom" } else { base.name },
        edge: edge.unwrap_or_else(|| base.edge.into()).trim_end_matches('/').into(),
        client: client.unwrap_or_else(|| base.client.into()),
        port: port.unwrap_or(base.port),
    }
}

pub fn production() -> Endpoint {
    Endpoint {
        name: PRODUCTION.name,
        edge: PRODUCTION.edge.into(),
        client: PRODUCTION.client.into(),
        port: PRODUCTION.port,
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    fn staging_vars(key: &str) -> Option<String> {
        match key {
            "ZERON_ZGX_ENV" => Some("staging".into()),
            "ZERON_ZGX_EDGE" => Some("https://staging.zeron.sh".into()),
            "ZERON_ZGX_WORKOS_CLIENT" => Some("client_01KWD0E9SYPV2WE4QN9TP9DP0W".into()),
            "ZERON_ZGX_CALLBACK_PORT" => Some("27642".into()),
            _ => None,
        }
    }

    #[cfg(feature = "beta")]
    #[test]
    fn a_beta_build_is_production_only() {
        for vars in [staging_vars as fn(&str) -> Option<String>, |_: &str| None] {
            let at = endpoint_with(vars);
            assert_eq!(
                (at.name, at.edge.as_str(), at.client.as_str(), at.port),
                ("production", "https://edge.zeron.sh", "client_01KWD0EAKZKD50YCQJNYSRE4BY", 27641)
            );
        }
        assert_eq!(endpoint().edge, "https://edge.zeron.sh");
    }

    #[cfg(not(feature = "beta"))]
    #[test]
    fn a_development_build_is_staging_unless_told() {
        let at = endpoint_with(|_| None);
        assert_eq!((at.name, at.edge.as_str(), at.port), ("staging", STAGING.edge, STAGING.port));
        let at = endpoint_with(|key| (key == "ZERON_ZGX_ENV").then(|| "production".into()));
        assert_eq!((at.name, at.edge.as_str(), at.port), ("production", PRODUCTION.edge, PRODUCTION.port));
        assert_eq!(endpoint_with(staging_vars).name, "custom");
    }
}

#[derive(Clone, PartialEq)]
struct User {
    id: String,
    email: String,
    first_name: Option<String>,
}

#[derive(Clone, PartialEq)]
enum Session {
    Unknown,
    SignedOut,
    SignedIn { user: User, org: Option<String> },
}

struct Access {
    token: String,
    expires: i64,
}

struct Auth {
    endpoint: Endpoint,
    accounts: RefCell<Vec<Shared>>,
    session: RefCell<Session>,
    waiting: Cell<bool>,
    failure: Cell<Option<Outcome>>,
    gave_up: Cell<bool>,
    access: RefCell<Option<Access>>,
    generation: Cell<u64>,
    signed_out_here: Cell<bool>,
    watch: RefCell<Option<Watch>>,
    started: Cell<bool>,
    set_up_waiters: RefCell<Vec<zgx::task::LatestSender<()>>>,
}

pub const SETUP_INCOMPLETE: &str = "setup_incomplete";

pub fn setup_incomplete(error: &str) -> bool {
    error.contains(SETUP_INCOMPLETE)
}

pub fn is_set_up() -> bool {
    AUTH.with(|a| matches!(&*a.session.borrow(), Session::SignedIn { org: Some(_), .. }))
}

pub async fn set_up() {
    if is_set_up() {
        return;
    }
    let (tell, mut heard) = zgx::task::latest::<()>();
    AUTH.with(|a| a.set_up_waiters.borrow_mut().push(tell));
    heard.recv().await;
}

pub async fn after_setup<T, F, Fut>(call: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    retry_after(call, set_up).await
}

const SETUP_RETRIES: usize = 3;

async fn retry_after<T, F, Fut, W, WFut>(mut call: F, mut wait: W) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
    W: FnMut() -> WFut,
    WFut: std::future::Future<Output = ()>,
{
    for _ in 0..SETUP_RETRIES {
        match call().await {
            Err(error) if setup_incomplete(&error) => wait().await,
            other => return other,
        }
    }
    call().await
}

thread_local! {
    static AUTH: Rc<Auth> = Rc::new(Auth::new());
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    engine::install(cx);
    let auth = AUTH.with(Rc::clone);
    auth.accounts
        .borrow_mut()
        .push(host.shared("account", auth.value()));
    if !auth.started.get() {
        auth.started.set(true);
        auth.clone().follow();
        cx.tasks.spawn(auth.clone().restore_deadline());
    }

    let a = auth.clone();
    host.async_action("account.sign_in", move |kind| {
        let a = a.clone();
        let create = text(&kind) == "create";
        { let allowed = crate::plugins::preview::refuse("account.sign_in"); async move { allowed?; a.sign_in(create).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.action("account.cancel", move |_| a.cancel());
    let a = auth.clone();
    host.async_action("account.sign_out", move |_| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.sign_out"); async move { allowed?;
            a.sign_out().await;
            Ok(Value::Nil)
        } }
    });
    host.async_action("account.keeps_chats_local", move |_| async move {
        Ok(Value::Bool(engine::get().keeps_chats_local()))
    });
    host.async_action("account.keep_chats_local", move |on| { let allowed = crate::plugins::preview::refuse("account.keep_chats_local"); async move {
        allowed?;
        engine::get().keep_chats_local(matches!(on, Value::Bool(true)))?;
        Ok(Value::Nil)
    } });
    let a = auth.clone();
    host.async_action("account.username", move |_| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.username"); async move { allowed?; a.username().await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.check_username", move |name| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.check_username"); async move { allowed?; a.check_username(text(&name)).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.claim_username", move |name| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.claim_username"); async move { allowed?; a.claim_username(text(&name)).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.card", move |name| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.card"); async move { allowed?; a.card(text(&name)).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.orgs", move |_| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.orgs"); async move { allowed?; a.orgs().await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.create_org", move |name| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.create_org"); async move { allowed?; a.create_org(text(&name)).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.choose_org", move |id| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.choose_org"); async move { allowed?; a.choose_org(text(&id)).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.switch_org", move |args| {
        let a = a.clone();
        let id = org_arg(&args);
        { let allowed = crate::plugins::preview::refuse("account.switch_org"); async move { allowed?; a.switch_org(id).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.leave_org", move |args| {
        let a = a.clone();
        let id = org_arg(&args);
        { let allowed = crate::plugins::preview::refuse("account.leave_org"); async move { allowed?; a.leave_org(id).await.map_err(String::from) } }
    });
    host.async_action("account.delete_org", move |args| {
        let id = org_arg(&args);
        let confirm = args.field("confirm").map(text).unwrap_or_default();
        { let allowed = crate::plugins::preview::refuse("account.delete_org"); async move { allowed?; delete_org(&id, &confirm).await.map(|()| Value::Bool(true)).map_err(String::from) } }
    });
    host.async_action("account.delete_org_signed_in", move |args| {
        let id = org_arg(&args);
        let confirm = args.field("confirm").map(text).unwrap_or_default();
        { let allowed = crate::plugins::preview::refuse("account.delete_org_signed_in"); async move { allowed?; crate::settings::retry_with_step_up(|| delete_org(&id, &confirm)).await.map(|()| Value::Bool(true)).map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.pending_invitations", move |_| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.pending_invitations"); async move { allowed?; a.pending_invitations().await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.accept_invitation", move |args| {
        let a = a.clone();
        let id = id_arg(&args);
        { let allowed = crate::plugins::preview::refuse("account.accept_invitation"); async move { allowed?; a.accept_invitation(id).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.decline_invitation", move |args| {
        let a = a.clone();
        let id = id_arg(&args);
        { let allowed = crate::plugins::preview::refuse("account.decline_invitation"); async move { allowed?; a.decline_invitation(id).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.org_policies", move |args| {
        let a = a.clone();
        let id = org_arg(&args);
        { let allowed = crate::plugins::preview::refuse("account.org_policies"); async move { allowed?; a.org_policies(id).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.update_org_policies", move |args| {
        let a = a.clone();
        let id = org_arg(&args);
        let patch = args.field("policies").map(crate::plugins::value_json).unwrap_or_else(|| json!({}));
        { let allowed = crate::plugins::preview::refuse("account.update_org_policies"); async move { allowed?; a.update_org_policies(id, patch).await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.onboarding", move |_| {
        let a = a.clone();
        { let allowed = crate::plugins::preview::refuse("account.onboarding"); async move { allowed?; a.onboarding().await.map_err(String::from) } }
    });
    let a = auth.clone();
    host.async_action("account.onboarded", move |ids| {
        let a = a.clone();
        let ids: Vec<String> = match &ids {
            Value::List(list) => list.iter().map(text).collect(),
            _ => Vec::new(),
        };
        { let allowed = crate::plugins::preview::refuse("account.onboarded"); async move { allowed?; a.onboarded(ids).await.map_err(String::from) } }
    });
    let a = auth;
    host.async_action("account.invite", move |args| {
        let a = a.clone();
        let id = args.field("organization_id").map(text).unwrap_or_default();
        let emails: Vec<String> = match args.field("emails") {
            Some(Value::List(list)) => list.iter().map(text).collect(),
            _ => Vec::new(),
        };
        { let allowed = crate::plugins::preview::refuse("account.invite"); async move { allowed?; a.invite(id, emails).await.map_err(String::from) } }
    });
}

pub(crate) fn signed_in() -> Option<(String, Option<String>)> {
    AUTH.with(|a| match &*a.session.borrow() {
        Session::SignedIn { user, org } => Some((user.id.clone(), org.clone())),
        _ => None,
    })
}

pub(crate) async fn edge(method: &'static str, path: String, body: Option<Json>) -> Result<(u16, Json), Outcome> {
    let auth = AUTH.with(Rc::clone);
    auth.authed(method, path, body).await
}

pub(crate) async fn edge_bytes(method: &'static str, path: String, bytes: Vec<u8>, content_type: &'static str) -> Result<(u16, Json), Outcome> {
    let auth = AUTH.with(Rc::clone);
    auth.authed_bytes(method, path, bytes, content_type).await
}

pub(crate) fn encode_path(value: &str) -> String {
    encode(value)
}

pub fn session_exists() -> bool {
    let account = endpoint();
    engine::manager::Config::from_env(&account.edge, &account.client, account.port)
        .is_ok_and(|config| config.data_dir.join("session.json").is_file())
}

fn gives_up_on_session(session_kept: bool) -> bool {
    !session_kept
}

impl Auth {
    fn new() -> Self {
        let endpoint = endpoint();
        eprintln!(
            "zeron-zgx: account: {} ({}, callback port {}), kept by the engine",
            endpoint.name, endpoint.edge, endpoint.port
        );
        Self {
            endpoint,
            accounts: RefCell::default(),
            session: RefCell::new(Session::Unknown),
            waiting: Cell::new(false),
            failure: Cell::new(None),
            gave_up: Cell::new(false),
            access: RefCell::default(),
            generation: Cell::new(0),
            signed_out_here: Cell::new(false),
            watch: RefCell::default(),
            started: Cell::new(false),
            set_up_waiters: RefCell::default(),
        }
    }

    fn value(&self) -> Value {
        let session = self.session.borrow();
        let state = match &*session {
            Session::SignedIn { .. } => "signed_in",
            _ if self.waiting.get() => "waiting",
            Session::Unknown if !self.gave_up.get() => "restoring",
            _ => "signed_out",
        };
        let user = match &*session {
            Session::SignedIn { user, .. } => Value::record([
                ("id", Value::from(user.id.as_str())),
                ("email", Value::from(user.email.as_str())),
                ("first_name", user.first_name.as_deref().map_or(Value::Nil, Value::from)),
            ]),
            _ => Value::Nil,
        };
        Value::record([
            ("state", Value::from(state)),
            ("user", user),
            ("failure", self.failure.get().map_or(Value::Nil, Value::from)),
            ("env", Value::from(self.endpoint.name)),
            (
                "organization_id",
                match &*session {
                    Session::SignedIn { org: Some(org), .. } => Value::from(org.as_str()),
                    _ => Value::Nil,
                },
            ),
        ])
    }

    fn publish(&self) {
        let value = self.value();
        for account in self.accounts.borrow().iter() {
            account.set(value.clone());
        }
    }

    fn signed_in(&self) -> bool {
        matches!(&*self.session.borrow(), Session::SignedIn { .. })
    }

    fn follow(self: Rc<Self>) {
        let weak = Rc::downgrade(&self);
        engine::get().on_connect(move |rpc| {
            let Some(auth) = weak.upgrade() else { return };
            let heard = Rc::downgrade(&auth);
            let watch = rpc.watch("AuthStatus", json!({}), move |item| {
                if let Some(auth) = heard.upgrade() {
                    let was_signed_in = auth.signed_in();
                    auth.heard(session_from(&item));
                    if auth.signed_in() && (!was_signed_in || auth.access.borrow().is_none()) {
                        let warm = auth.clone();
                        engine::get().spawn(async move {
                            let _ = warm.bearer().await;
                        });
                    }
                }
            });
            *auth.watch.borrow_mut() = Some(watch);
        });
    }

    fn heard(&self, session: Session) {
        let was_signed_in = self.signed_in();
        let changed = *self.session.borrow() != session;
        if changed {
            self.access.borrow_mut().take();
            crate::errors::set_bearer(None);
        }
        let now_signed_in = matches!(session, Session::SignedIn { .. });
        let now_set_up = matches!(session, Session::SignedIn { org: Some(_), .. });
        let observed_org = match &session {
            Session::SignedIn { org, .. } => org.clone(),
            _ => None,
        };
        *self.session.borrow_mut() = session;
        if now_set_up {
            for waiter in std::mem::take(&mut *self.set_up_waiters.borrow_mut()) {
                waiter.send(());
            }
        }
        if now_signed_in {
            self.failure.set(None);
        } else if was_signed_in && self.failure.get().is_none() && !self.signed_out_here.get() {
            eprintln!("zeron-zgx: account: the session ended");
            self.failure.set(Some("expired"));
        }
        engine::get().set_observed_org(observed_org);
        engine::get().session(now_signed_in);
        if changed {
            crate::errors::record_breadcrumb("auth", if now_signed_in { "signed_in" } else { "signed_out" });
            self.publish();
        }
    }

    async fn restore_deadline(self: Rc<Self>) {
        zgx::timer::sleep(RESTORE_WAIT).await;
        let kept = session_exists() && engine::get().can_start();
        if *self.session.borrow() == Session::Unknown && gives_up_on_session(kept) {
            eprintln!("zeron-zgx: account: no answer from the engine yet; shown signed out");
            self.gave_up.set(true);
            self.publish();
        }
    }

    fn next_generation(&self) -> u64 {
        self.generation.set(self.generation.get() + 1);
        self.generation.get()
    }

    async fn sign_in(self: Rc<Self>, create: bool) -> Result<Value, Outcome> {
        if self.signed_in() {
            return Ok(self.value());
        }
        let generation = self.next_generation();
        self.waiting.set(true);
        self.failure.set(None);
        self.publish();
        let result = self.browser_sign_in(create, generation).await;
        if self.generation.get() != generation {
            return Err("cancelled");
        }
        self.waiting.set(false);
        match result {
            Ok(()) => {
                self.signed_out_here.set(false);
                self.publish();
                eprintln!("zeron-zgx: account: signed in");
                Ok(self.value())
            }
            Err(outcome) => {
                eprintln!("zeron-zgx: account: sign-in didn't finish ({outcome})");
                self.failure.set(Some(outcome));
                self.publish();
                Err(outcome)
            }
        }
    }

    async fn browser_sign_in(&self, create: bool, generation: u64) -> Result<(), Outcome> {
        let params = if create {
            json!({ "screenHint": "sign-up", "fresh": true })
        } else {
            json!({ "screenHint": "sign-in", "fresh": self.signed_out_here.get() })
        };
        let answer = engine::get()
            .call_soon("SignIn", params)
            .await
            .map_err(|error| {
                eprintln!("zeron-zgx: account: the engine didn't start a sign-in: {error}");
                engine::outcome(&error)
            })?;
        if let Some(url) = answer["url"].as_str().filter(|url| !url.is_empty()) {
            if !url.starts_with("https://") {
                return Err("failed");
            }
            if let Err(error) = open_sign_in(url) {
                eprintln!("zeron-zgx: account: the browser didn't open: {error}");
                return Err("failed");
            }
        }
        let until = Instant::now() + SIGN_IN_WAIT;
        loop {
            if self.generation.get() != generation {
                return Err("cancelled");
            }
            if self.signed_in() {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err("timed_out");
            }
            zgx::timer::sleep(Duration::from_millis(200)).await;
        }
    }

    fn cancel(&self) {
        if !self.waiting.get() {
            return;
        }
        self.next_generation();
        self.waiting.set(false);
        self.failure.set(Some("cancelled"));
        self.publish();
    }

    async fn sign_out(&self) {
        self.next_generation();
        self.waiting.set(false);
        self.signed_out_here.set(true);
        self.access.borrow_mut().take();
        crate::errors::set_bearer(None);
        if let Err(error) = engine::get().call("SignOut", json!({})).await {
            eprintln!("zeron-zgx: account: the engine didn't sign out: {error}");
        }
        *self.session.borrow_mut() = Session::SignedOut;
        self.failure.set(None);
        engine::get().session(false);
        self.publish();
        eprintln!("zeron-zgx: account: signed out");
    }

    async fn bearer(&self) -> Result<String, Outcome> {
        if let Some(access) = &*self.access.borrow()
            && access.expires - now() > TOKEN_SLACK
        {
            return Ok(access.token.clone());
        }
        let answer = engine::get()
            .call("AccessToken", json!({}))
            .await
            .map_err(|error| engine::outcome(&error))?;
        let token = answer["token"].as_str().ok_or("failed")?.to_string();
        let expires = answer["expiresAt"].as_i64().unwrap_or_else(now);
        crate::errors::set_bearer(Some(token.clone()));
        *self.access.borrow_mut() = Some(Access {
            token: token.clone(),
            expires,
        });
        Ok(token)
    }

    async fn authed(
        &self,
        method: &'static str,
        path: String,
        body: Option<Json>,
    ) -> Result<(u16, Json), Outcome> {
        let url = format!("{}{path}", self.endpoint.edge);
        for attempt in 0..2 {
            let bearer = self.bearer().await?;
            let (url, body) = (url.clone(), body.clone());
            let answer = off_thread(move || request(method, &url, Some(&bearer), body))
                .await
                .unwrap_or(Http::Offline);
            match answer {
                Http::Ok(json) => return Ok((200, json)),
                Http::Status(401, _) if attempt == 0 => {
                    self.access.borrow_mut().take();
                }
                Http::Status(401, _) => return Err("signed_out"),
                Http::Status(status, json) => return Ok((status, json)),
                Http::Offline => return Err("offline"),
            }
        }
        Err("failed")
    }

    async fn authed_bytes(
        &self,
        method: &'static str,
        path: String,
        bytes: Vec<u8>,
        content_type: &'static str,
    ) -> Result<(u16, Json), Outcome> {
        let url = format!("{}{path}", self.endpoint.edge);
        let bytes = std::sync::Arc::new(bytes);
        for attempt in 0..2 {
            let bearer = self.bearer().await?;
            let (url, bytes) = (url.clone(), bytes.clone());
            let answer = off_thread(move || request_bytes(method, &url, &bearer, &bytes, content_type))
                .await
                .unwrap_or(Http::Offline);
            match answer {
                Http::Ok(json) => return Ok((200, json)),
                Http::Status(401, _) if attempt == 0 => {
                    self.access.borrow_mut().take();
                }
                Http::Status(401, _) => return Err("signed_out"),
                Http::Status(status, json) => return Ok((status, json)),
                Http::Offline => return Err("offline"),
            }
        }
        Err("failed")
    }

    async fn username(&self) -> Result<Value, Outcome> {
        match self.authed("GET", "/username".into(), None).await? {
            (200, body) => Ok(body["username"].as_str().map_or(Value::Nil, Value::from)),
            _ => Err("failed"),
        }
    }

    async fn onboarding(&self) -> Result<Value, Outcome> {
        match self.authed("GET", "/onboarding".into(), None).await? {
            (200, body) => Ok(done_ids(&body)),
            _ => Err("failed"),
        }
    }

    async fn onboarded(&self, ids: Vec<String>) -> Result<Value, Outcome> {
        let body = json!({ "done": ids });
        match self.authed("POST", "/onboarding".into(), Some(body)).await? {
            (200, body) => Ok(done_ids(&body)),
            (400, _) => Err("invalid"),
            _ => Err("failed"),
        }
    }

    async fn check_username(&self, name: String) -> Result<Value, Outcome> {
        let path = format!("/username/check?username={}", encode(&name));
        match self.authed("GET", path, None).await? {
            (200, body) => Ok(Value::record([
                ("available", Value::Bool(body["available"].as_bool() == Some(true))),
                ("reason", body["reason"].as_str().map_or(Value::Nil, Value::from)),
            ])),
            (429, _) => Err("rate_limited"),
            _ => Err("failed"),
        }
    }

    async fn claim_username(&self, name: String) -> Result<Value, Outcome> {
        let body = json!({ "username": name });
        match self.authed("POST", "/username".into(), Some(body)).await? {
            (200, card) => Ok(card_value(&card)),
            (status, body) => Err(match (status, body["error"].as_str()) {
                (400, _) => "invalid",
                (403, Some("reserved_username")) => "reserved",
                (409, Some("username_taken")) => "taken",
                (409, Some("already_claimed")) => "already_claimed",
                (409, Some("not_ready")) => "not_ready",
                (429, _) => "rate_limited",
                _ => "failed",
            }),
        }
    }

    async fn orgs(&self) -> Result<Value, Outcome> {
        match self.authed("GET", "/auth/orgs".into(), None).await? {
            (200, body) => {
                let orgs: Vec<Value> = body["orgs"]
                    .as_array()
                    .map(|orgs| {
                        orgs.iter()
                            .map(|o| {
                                let str = |key: &str| o[key].as_str().map_or(Value::Nil, Value::from);
                                let role = o["role"].as_str().or_else(|| o["role"]["slug"].as_str());
                                Value::record([
                                    ("id", str("id")),
                                    ("organization_id", str("organizationId")),
                                    ("name", str("name")),
                                    ("role", role.map_or(Value::Nil, Value::from)),
                                ])
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Value::List(orgs.into()))
            }
            _ => Err("failed"),
        }
    }

    async fn create_org(&self, name: String) -> Result<Value, Outcome> {
        let body = json!({ "name": name });
        match self.authed("POST", "/auth/orgs".into(), Some(body)).await? {
            (200, body) => Ok(Value::record([(
                "organization_id",
                body["organizationId"].as_str().map_or(Value::Nil, Value::from),
            )])),
            (409, body) if body["error"].as_str() == Some("org_limit") => Err("org_limit"),
            (409, body) if body["error"].as_str() == Some("org_exists") => match body["organizationId"].as_str() {
                Some(id) => Ok(Value::record([
                    ("organization_id", Value::from(id)),
                    ("existing", Value::Bool(true)),
                ])),
                None => Err("failed"),
            },
            (400, _) => Err("invalid"),
            (429, _) => Err("rate_limited"),
            _ => Err("failed"),
        }
    }

    async fn choose_org(&self, id: String) -> Result<Value, Outcome> {
        match engine::get()
            .call("SelectOrg", json!({ "organizationId": id }))
            .await
        {
            Ok(_) => {
                self.access.borrow_mut().take();
                Ok(Value::record([("organization_id", Value::from(id.as_str()))]))
            }
            Err(error) => Err(select_org_outcome(&error)),
        }
    }

    async fn switch_org(&self, id: String) -> Result<Value, Outcome> {
        if id.trim().is_empty() {
            return Err("invalid");
        }
        let user = match &*self.session.borrow() {
            Session::SignedIn { user, .. } => user.clone(),
            _ => return Err("signed_out"),
        };
        engine::get().switch_org(&id, &user.id).await.map_err(|error| match error.as_str() {
            "cancelled" => "cancelled",
            "timed out" => "timed_out",
            "invalid" => "invalid",
            "offline" => "offline",
            other => select_org_outcome(other),
        })?;
        match engine::get().call("SelectOrg", json!({ "organizationId": id })).await {
            Ok(_) => {
                self.access.borrow_mut().take();
                crate::errors::set_bearer(None);
                *self.session.borrow_mut() = Session::SignedIn {
                    user,
                    org: Some(id.clone()),
                };
                self.publish();
                Ok(Value::record([("organization_id", Value::from(id.as_str()))]))
            }
            Err(error) => Err(select_org_outcome(&error)),
        }
    }

    async fn leave_org(&self, id: String) -> Result<Value, Outcome> {
        if id.trim().is_empty() {
            return Err("invalid");
        }
        let (status, body) = self
            .authed("POST", format!("/auth/orgs/{}/leave", encode(&id)), None)
            .await?;
        leave_org_outcome(status, &body)?;
        Ok(Value::Bool(true))
    }

    async fn pending_invitations(&self) -> Result<Value, Outcome> {
        let (status, body) = self.authed("GET", "/auth/invitations".into(), None).await?;
        match status {
            200..=299 => Ok(pending_invitations_value(&body)),
            403 => Err("refused"),
            429 => Err("rate_limited"),
            _ => Err("failed"),
        }
    }

    async fn accept_invitation(&self, id: String) -> Result<Value, Outcome> {
        if id.trim().is_empty() {
            return Err("invalid");
        }
        let (status, body) = self
            .authed("POST", format!("/auth/invitations/{}/accept", encode(&id)), None)
            .await?;
        match status {
            200..=299 => Ok(Value::record([
                ("ok", Value::Bool(true)),
                ("organization_id", body["organizationId"].as_str().map_or(Value::Nil, Value::from)),
                ("role", body["role"].as_str().map_or(Value::Nil, Value::from)),
            ])),
            _ => Err(invitation_outcome(status, &body)),
        }
    }

    async fn decline_invitation(&self, id: String) -> Result<Value, Outcome> {
        if id.trim().is_empty() {
            return Err("invalid");
        }
        let (status, body) = self
            .authed("POST", format!("/auth/invitations/{}/decline", encode(&id)), None)
            .await?;
        match status {
            200..=299 => Ok(Value::Bool(true)),
            _ => Err(invitation_outcome(status, &body)),
        }
    }

    async fn org_policies(&self, id: String) -> Result<Value, Outcome> {
        if id.trim().is_empty() {
            return Err("invalid");
        }
        let (status, body) = self
            .authed("GET", format!("/org/{}/policies", encode(&id)), None)
            .await?;
        match status {
            200..=299 => Ok(policies_value(&body)),
            400 => Err("invalid"),
            403 => Err("refused"),
            404 => Err("not_found"),
            429 => Err("rate_limited"),
            _ => Err("failed"),
        }
    }

    async fn update_org_policies(&self, id: String, patch: Json) -> Result<Value, Outcome> {
        if id.trim().is_empty() {
            return Err("invalid");
        }
        let (status, body) = self
            .authed("PATCH", format!("/org/{}/policies", encode(&id)), Some(patch))
            .await?;
        match status {
            200..=299 => Ok(policies_value(&body)),
            400 => Err("invalid"),
            403 => Err("refused"),
            404 => Err("not_found"),
            429 => Err("rate_limited"),
            _ => Err("failed"),
        }
    }

    async fn invite(&self, id: String, emails: Vec<String>) -> Result<Value, Outcome> {
        let body = json!({ "emails": emails });
        match self.authed("POST", format!("/auth/orgs/{}/invitations", encode(&id)), Some(body)).await? {
            (200, body) => {
                let sent: Vec<Value> = body["sent"]
                    .as_array()
                    .map(|l| l.iter().filter_map(|e| e.as_str()).map(Value::from).collect())
                    .unwrap_or_default();
                let failed: Vec<Value> = body["failed"]
                    .as_array()
                    .map(|l| {
                        l.iter()
                            .map(|f| {
                                let str = |key: &str| f[key].as_str().map_or(Value::Nil, Value::from);
                                Value::record([("email", str("email")), ("error", str("error"))])
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Value::record([
                    ("sent", Value::List(sent.into())),
                    ("failed", Value::List(failed.into())),
                ]))
            }
            (400, _) => Err("invalid"),
            (403, _) => Err("refused"),
            (429, _) => Err("rate_limited"),
            _ => Err("failed"),
        }
    }

    async fn card(&self, name: String) -> Result<Value, Outcome> {
        let url = format!("{}/cards/{}", self.endpoint.edge, encode(&name));
        match off_thread(move || request("GET", &url, None, None))
            .await
            .unwrap_or(Http::Offline)
        {
            Http::Ok(card) => Ok(card_value(&card)),
            Http::Status(404, _) => Ok(Value::Nil),
            Http::Status(..) => Err("failed"),
            Http::Offline => Err("offline"),
        }
    }
}

fn session_from(item: &Json) -> Session {
    let user = || {
        let u = &item["user"];
        Some(User {
            id: u["id"].as_str()?.into(),
            email: u["email"].as_str()?.into(),
            first_name: u["name"]
                .as_str()
                .and_then(|name| name.split_whitespace().next())
                .map(Into::into),
        })
    };
    match item["state"].as_str() {
        Some("signedIn") | Some("needsOrganization") => match user() {
            Some(user) => Session::SignedIn {
                user,
                org: item["orgId"].as_str().map(Into::into),
            },
            None => Session::SignedOut,
        },
        _ => Session::SignedOut,
    }
}

fn card_value(card: &Json) -> Value {
    let str = |key: &str| card[key].as_str().map_or(Value::Nil, Value::from);
    let num = |key: &str| card[key].as_f64().map_or(Value::Nil, Value::from);
    let badges: Vec<Value> = card["badges"]
        .as_array()
        .map(|badges| {
            badges
                .iter()
                .map(|b| {
                    Value::record([
                        ("id", b["id"].as_str().map_or(Value::Nil, Value::from)),
                        ("name", b["name"].as_str().map_or(Value::Nil, Value::from)),
                        ("icon", b["icon"].as_str().map_or(Value::Nil, Value::from)),
                    ])
                })
                .collect()
        })
        .unwrap_or_default();
    Value::record([
        ("username", str("username")),
        ("first_name", str("firstName")),
        ("number", num("userNumber")),
        ("joined_on", str("joinedOn")),
        ("badges", Value::List(badges.into())),
        ("scene", num("scene")),
        ("holo", str("holo")),
        ("sky", num("sky")),
    ])
}

pub fn open_sign_in(url: &str) -> std::io::Result<()> {
    if no_browser(url) {
        return Ok(());
    }
    if cfg!(target_os = "macos") && std::env::var_os("ZERON_ZGX_PRIVATE_SIGNIN").is_some() {
        return std::process::Command::new("/usr/bin/open")
            .args(["-na", "Google Chrome", "--args", "--incognito", url])
            .spawn()
            .map(|_| ());
    }
    open::that_detached(url)
}

pub fn no_browser(url: &str) -> bool {
    let Some(setting) = crate::dev::smoke_switch("ZERON_ZGX_NO_BROWSER") else {
        return false;
    };
    let host = url.split("://").nth(1).and_then(|rest| rest.split(['/', '?']).next()).unwrap_or("");
    eprintln!("zeron-zgx: (not opened: a page on {host})");
    if setting != "1" {
        #[cfg(unix)]
        {
            use std::{io::Write, os::unix::fs::OpenOptionsExt};
            let written = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&setting)
                .and_then(|mut file| file.write_all(url.as_bytes()));
            if let Err(error) = written {
                eprintln!("zeron-zgx: the page couldn't be written for the rig: {error}");
            }
        }
    }
    true
}

fn done_ids(body: &Json) -> Value {
    let ids: Vec<Value> = body["done"]
        .as_object()
        .map(|done| done.keys().map(|id| Value::from(id.as_str())).collect())
        .unwrap_or_default();
    Value::List(ids.into())
}

pub fn text(value: &Value) -> String {
    match value {
        Value::Str(s) => s.to_string(),
        _ => String::new(),
    }
}

fn org_arg(args: &Value) -> String {
    args.field("organization_id")
        .map(text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| text(args))
}

fn id_arg(args: &Value) -> String {
    args.field("id")
        .map(text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| text(args))
}

fn select_org_outcome(error: &str) -> Outcome {
    let lower = error.to_ascii_lowercase();
    if lower.contains("could not switch") || lower.contains("no longer be a member") {
        "refused"
    } else {
        engine::outcome(error)
    }
}

fn leave_org_outcome(status: u16, body: &Json) -> Result<(), Outcome> {
    if (200..=299).contains(&status) {
        return Ok(());
    }
    Err(match (status, body["error"].as_str()) {
        (409, Some("last_admin")) => "last_admin",
        (409, Some("sole_member")) => "sole_member",
        (409, Some("busy")) => "busy",
        (403, _) => "refused",
        (404, _) => "not_found",
        (400, _) => "invalid",
        (429, _) => "rate_limited",
        _ => "failed",
    })
}

async fn delete_org(organization_id: &str, confirm: &str) -> Result<(), Outcome> {
    if organization_id.trim().is_empty() {
        return Err("invalid");
    }
    let answer = engine::get()
        .call(
            "DeleteOrg",
            json!({ "organizationId": organization_id, "confirm": confirm }),
        )
        .await
        .map_err(|error| engine::outcome(&error))?;
    delete_org_answer(&answer)
}

fn delete_org_answer(answer: &Json) -> Result<(), Outcome> {
    if answer["ok"].as_bool() == Some(true) {
        return Ok(());
    }
    Err(match answer["error"].as_str().unwrap_or_default() {
        "step_up_required" => "step_up_required",
        "signed_out" => "signed_out",
        "offline" => "offline",
        "invalid" => "invalid",
        "forbidden" => "refused",
        "not_found" => "not_found",
        "busy" => "busy",
        "upstream" => "try_again",
        _ => "failed",
    })
}

fn invitation_outcome(status: u16, body: &Json) -> Outcome {
    match (status, body["error"].as_str()) {
        (400, _) => "invalid",
        (403, _) => "refused",
        (404, _) => "not_found",
        (409, Some("expired")) => "expired",
        (409, _) => "not_found",
        (429, _) => "rate_limited",
        _ => "failed",
    }
}

fn pending_invitations_value(body: &Json) -> Value {
    let items: Vec<Value> = body["invitations"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|inv| {
                    let s = |key: &str| inv[key].as_str().map_or(Value::Nil, Value::from);
                    let role = inv["role"].as_str().or_else(|| inv["role"]["slug"].as_str());
                    Value::record([
                        ("id", s("id")),
                        ("organization_id", s("organizationId")),
                        ("organization_name", s("organizationName")),
                        ("email", s("email")),
                        ("role", role.map_or(Value::Nil, Value::from)),
                        ("state", s("state")),
                        ("expires_at", s("expiresAt")),
                        ("created_at", s("createdAt")),
                    ])
                })
                .collect()
        })
        .unwrap_or_default();
    Value::List(items.into())
}

fn policies_value(body: &Json) -> Value {
    let source = body.get("policies").unwrap_or(body);
    crate::plugins::json_value(source)
}

enum Http {
    Ok(Json),
    Status(u16, Json),
    Offline,
}

fn request(method: &str, url: &str, bearer: Option<&str>, body: Option<Json>) -> Http {
    let agent = ureq::AgentBuilder::new()
        .timeout(HTTP_TIMEOUT)
        .user_agent("zeron-zgx")
        .build();
    let mut req = agent.request(method, url).set("accept", "application/json");
    if let Some(token) = bearer {
        req = req.set("authorization", &format!("Bearer {token}"));
    }
    let answer = match body {
        Some(body) => req.send_json(body),
        None => req.call(),
    };
    match answer {
        Ok(res) => Http::Ok(res.into_json().unwrap_or(Json::Null)),
        Err(ureq::Error::Status(status, res)) => Http::Status(status, res.into_json().unwrap_or(Json::Null)),
        Err(ureq::Error::Transport(_)) => Http::Offline,
    }
}

fn request_bytes(method: &str, url: &str, bearer: &str, bytes: &[u8], content_type: &str) -> Http {
    let agent = ureq::AgentBuilder::new()
        .timeout(HTTP_TIMEOUT)
        .user_agent("zeron-zgx")
        .build();
    let answer = agent
        .request(method, url)
        .set("accept", "application/json")
        .set("authorization", &format!("Bearer {bearer}"))
        .set("content-type", content_type)
        .send_bytes(bytes);
    match answer {
        Ok(res) => Http::Ok(res.into_json().unwrap_or(Json::Null)),
        Err(ureq::Error::Status(status, res)) => Http::Status(status, res.into_json().unwrap_or(Json::Null)),
        Err(ureq::Error::Transport(_)) => Http::Offline,
    }
}

async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, mut rx) = zgx::task::latest();
    std::thread::spawn(move || {
        tx.send(work());
    });
    rx.recv().await
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        struct Unpark(std::thread::Thread);
        impl std::task::Wake for Unpark {
            fn wake(self: std::sync::Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = std::task::Waker::from(std::sync::Arc::new(Unpark(std::thread::current())));
        let mut cx = std::task::Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            if let std::task::Poll::Ready(v) = future.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::park_timeout(std::time::Duration::from_millis(50));
        }
    }

    #[test]
    fn a_kept_session_is_never_given_up_on() {
        assert!(!gives_up_on_session(true));
        assert!(gives_up_on_session(false));
    }

    #[test]
    fn a_call_answered_setup_incomplete_asks_again_once_set_up() {
        let asked = Cell::new(0);
        let waited = Cell::new(0);
        let got = block_on(retry_after(
            || {
                asked.set(asked.get() + 1);
                let n = asked.get();
                async move { if n == 1 { Err::<&str, _>("capability: setup_incomplete".to_string()) } else { Ok("templates") } }
            },
            || {
                waited.set(waited.get() + 1);
                async {}
            },
        ));
        assert_eq!((got, asked.get(), waited.get()), (Ok("templates"), 2, 1));
        asked.set(0);
        let got = block_on(retry_after(
            || {
                asked.set(asked.get() + 1);
                async { Err::<(), _>("offline".to_string()) }
            },
            || async {},
        ));
        assert_eq!((got, asked.get()), (Err("offline".to_string()), 1));
        asked.set(0);
        let got = block_on(retry_after(
            || {
                asked.set(asked.get() + 1);
                async { Err::<(), _>(SETUP_INCOMPLETE.to_string()) }
            },
            || async {},
        ));
        assert!(got.is_err_and(|e| setup_incomplete(&e)) && asked.get() == SETUP_RETRIES + 1);
    }

    #[test]
    fn set_up_resolves_when_an_organization_is_chosen() {
        let auth = AUTH.with(Rc::clone);
        auth.heard(session_from(&json!({ "state": "needsOrganization", "user": { "id": "u", "email": "a@b.c" } })));
        assert!(!is_set_up());
        let (tell, mut heard) = zgx::task::latest::<()>();
        auth.set_up_waiters.borrow_mut().push(tell);
        auth.heard(session_from(&json!({ "state": "signedIn", "orgId": "org_1", "user": { "id": "u", "email": "a@b.c" } })));
        assert!(is_set_up());
        assert_eq!(block_on(heard.recv()), Some(()));
        assert!(auth.set_up_waiters.borrow().is_empty());
        block_on(set_up());
    }

    #[test]
    fn the_engines_auth_status_reads_as_a_session() {
        assert!(matches!(session_from(&json!({ "state": "signedOut" })), Session::SignedOut));
        let user = json!({ "id": "u1", "email": "a@example.com", "name": "Ada Lovelace" });
        match session_from(&json!({ "state": "signedIn", "user": user, "orgId": "org_1" })) {
            Session::SignedIn { user, org } => {
                assert_eq!(user.first_name.as_deref(), Some("Ada"));
                assert_eq!(org.as_deref(), Some("org_1"));
            }
            _ => panic!("signed in"),
        }
        assert!(matches!(
            session_from(&json!({ "state": "needsOrganization", "user": user })),
            Session::SignedIn { org: None, .. }
        ));
        assert!(matches!(session_from(&json!({ "state": "signedIn" })), Session::SignedOut));
    }

    #[test]
    fn org_outcome_helpers_map_expected_errors_and_payloads() {
        assert_eq!(leave_org_outcome(200, &json!({ "ok": true })), Ok(()));
        assert_eq!(leave_org_outcome(409, &json!({ "error": "last_admin" })), Err("last_admin"));
        assert_eq!(leave_org_outcome(409, &json!({ "error": "sole_member" })), Err("sole_member"));
        assert_eq!(leave_org_outcome(409, &json!({ "error": "busy" })), Err("busy"));
        assert_eq!(leave_org_outcome(403, &json!({})), Err("refused"));

        assert_eq!(delete_org_answer(&json!({ "ok": true })), Ok(()));
        assert_eq!(delete_org_answer(&json!({ "ok": false, "error": "step_up_required" })), Err("step_up_required"));
        assert_eq!(delete_org_answer(&json!({ "ok": false, "error": "forbidden" })), Err("refused"));
        assert_eq!(delete_org_answer(&json!({ "ok": false, "error": "not_found" })), Err("not_found"));
        assert_eq!(delete_org_answer(&json!({ "ok": false, "error": "upstream" })), Err("try_again"));

        assert_eq!(invitation_outcome(409, &json!({ "error": "expired" })), "expired");
        assert_eq!(invitation_outcome(403, &json!({})), "refused");
        assert_eq!(invitation_outcome(404, &json!({})), "not_found");
    }

    #[test]
    fn pending_invitations_and_policies_transform_cleanly() {
        let invites = pending_invitations_value(&json!({
            "invitations": [{
                "id": "inv_1",
                "organizationId": "org_2",
                "organizationName": "Beta Org",
                "email": "ada@example.net",
                "role": "admin",
                "state": "pending",
                "expiresAt": "2027-01-01T00:00:00Z",
                "createdAt": "2026-12-01T00:00:00Z"
            }]
        }));
        let Value::List(list) = invites else { panic!("expected list") };
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].field("organization_id").map(text).as_deref(), Some("org_2"));
        assert_eq!(list[0].field("organization_name").map(text).as_deref(), Some("Beta Org"));

        let policies = policies_value(&json!({
            "policies": {
                "allowWholeOrgShare": true,
                "allowLocalHostDrivers": false,
                "allowLocalVaultLeases": false,
                "defaultLocalApprovalOwnerOnly": true,
                "orgCloudEnabled": false,
                "orgCloudMemberMonthlyCreditCap": null
            }
        }));
        assert_eq!(policies.field("allowWholeOrgShare"), Some(&Value::Bool(true)));
        assert_eq!(policies.field("allowLocalHostDrivers"), Some(&Value::Bool(false)));
    }
}
