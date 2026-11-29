use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use serde_json::{Map, Value as Json, json};
use zgx_script::{ScriptHost, Shared, Value};

use crate::{
    auth::text,
    chat,
    engine::{self, rpc::Rpc},
    sessions,
};

use super::{Bridge, Item, as_f64, grants, json_value, live};

pub(super) const OWNER: &str = "composer-predictions";
const PERMISSION: &str = "composer.predict";
const SDK_CAPABILITY: &str = "plugin.composer-predictions.prediction_sdk";
const DISPATCH_DEADLINE: Duration = Duration::from_secs(1);
const GHOST_TTL: Duration = Duration::from_secs(60);

struct Offer {
    id: String,
    view: String,
    hash: String,
    session: String,
    completion: String,
    selection: Json,
    picked: Value,
    issued: Instant,
}

enum Stage {
    Offered,
    Running(Rpc),
    Visible,
}

pub(super) struct Predictions {
    connected: Cell<bool>,
    available: Shared,
    ticket: Shared,
    ghost: Shared,
    active: RefCell<Option<(Rc<Offer>, Stage)>>,
}

fn ticket_key() -> String {
    format!("plugin.{OWNER}.prediction_ticket")
}

fn request_action() -> String {
    format!("plugin.{OWNER}.prediction_request")
}

fn exact_setting<'a>(settings: &'a Map<String, Json>, key: &str) -> Option<&'a str> {
    settings
        .get(key)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"))
}

fn selected_route(active: &Json, settings: &Map<String, Json>) -> Result<Json, &'static str> {
    let chat_provider = active["harness"]
        .as_str()
        .ok_or("The chat provider is unresolved.")?;
    let chat_model = active["model"].as_str();
    let provider = exact_setting(settings, "provider");
    let model = exact_setting(settings, "model");
    let chosen_provider = provider.unwrap_or(chat_provider);
    let chosen_model = if chosen_provider == chat_provider {
        model
            .or(chat_model)
            .ok_or("The chat model is unresolved.")?
    } else {
        model.ok_or("Enter a model ID for the selected provider.")?
    };
    if chosen_model.trim().is_empty()
        || chosen_model.len() > 256
        || chosen_model.chars().any(char::is_control)
    {
        return Err("Enter a valid model ID.");
    }

    let mut selection = if chosen_provider == chat_provider && Some(chosen_model) == chat_model {
        active.clone()
    } else {
        json!({
            "harness": chosen_provider,
            "model": chosen_model,
            "reasoning": null,
            "modelOptions": {},
        })
    };
    if provider.is_some() || model.is_some() {
        selection["manualSelection"] = Json::Bool(true);
    }
    Ok(selection)
}

pub(super) fn expose(host: &ScriptHost, id: &str) {
    if id == OWNER {
        host.expose_shared_read(SDK_CAPABILITY, Some(grants::own(id)));
        let grant = grants::prediction(id);
        host.expose_shared_read(ticket_key(), Some(grant.clone()));
        host.expose_action(request_action(), Some(grant));
    }
}

pub(super) fn publish_sdk(host: &ScriptHost, items: &[Item]) {
    let supported = items.iter().any(|item| {
        item.id() == OWNER
            && item
                .permissions()
                .iter()
                .any(|permission| permission == PERMISSION)
    });
    host.shared(SDK_CAPABILITY, Value::Bool(false))
        .set(Value::Bool(supported));
}

impl Predictions {
    pub(super) fn new(host: &ScriptHost) -> Self {
        Self {
            connected: Cell::new(false),
            available: host.shared("chat.predictions.available", Value::Bool(false)),
            ticket: host.shared(&ticket_key(), Value::from("")),
            ghost: host.shared("chat.predictions.ghost", Value::Nil),
            active: RefCell::default(),
        }
    }

    pub(super) fn connected(&self) {
        self.connected.set(true);
    }

    pub(super) fn disconnect(&self) {
        self.connected.set(false);
        self.suspend();
    }

    pub(super) fn suspend(&self) {
        self.available.set(Value::Bool(false));
        self.clear();
    }

    pub(super) fn clear(&self) {
        let Some((offer, stage)) = self.active.borrow_mut().take() else {
            return;
        };
        match stage {
            Stage::Running(rpc) => {
                if !rpc.is_closed() {
                    let cancelled = rpc.call(
                        "CancelComposerPrediction",
                        json!({
                            "requestId": offer.id,
                            "pluginId": OWNER,
                            "pluginHash": offer.hash,
                        }),
                    );
                    engine::get().spawn(async move {
                        let _ = cancelled.await;
                    });
                }
            }
            Stage::Visible => {
                self.ghost.set(Value::Nil);
            }
            Stage::Offered => {
                self.ticket.set(Value::from(""));
            }
        }
    }

    fn disarm(&self, id: &str) {
        if self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|(offer, _)| offer.id == id)
        {
            self.clear();
        }
    }
}

impl Bridge {
    pub(super) fn prediction_actions(&self) {
        let me = Rc::downgrade(&self.me());
        self.host.action("chat.predictions.eligible", {
            let me = me.clone();
            move |args| {
                if let Some(bridge) = me.upgrade() {
                    bridge.offer_prediction(args);
                }
            }
        });
        self.host.action("chat.predictions.invalidate", {
            let me = me.clone();
            move |args| {
                if let Some(bridge) = me.upgrade() {
                    let view = args.field("view").map(text).unwrap_or_default();
                    let matches = bridge
                        .predictions
                        .active
                        .borrow()
                        .as_ref()
                        .is_some_and(|(offer, _)| offer.view == view);
                    if matches {
                        bridge.predictions.clear();
                    }
                }
            }
        });
        self.host.action(request_action(), move |args| {
            if let Some(bridge) = me.upgrade() {
                bridge.request_prediction(&args);
            }
        });
    }

    pub(super) fn update_prediction_availability(&self) {
        let available = self.prediction_hash().is_some();
        if !available {
            self.predictions.suspend();
        } else {
            self.predictions.available.set(Value::Bool(true));
        }
    }

    pub(super) fn prediction_status(&self, text: Option<&str>) {
        let status = text.map_or(
            Json::Null,
            |text| json!({ "badge": "Unavailable", "tone": "warning", "text": text }),
        );
        let changed = self
            .settings
            .borrow_mut()
            .set_status(OWNER, "model", &status);
        if changed == Ok(true) {
            self.publish_settings(true, &[]);
        }
    }

    fn prediction_hash(&self) -> Option<String> {
        if !self.predictions.connected.get()
            || self.overlay.borrow().template != live::BUILTIN
            || self.settings.borrow().values(OWNER).get("enabled") != Some(&Json::Bool(true))
        {
            return None;
        }
        let items = self.items.borrow();
        let loaded = self.loaded.borrow();
        if !loaded.iter().any(|p| p.name == OWNER)
            || items
                .iter()
                .any(|i| i.may("ui.replace") && loaded.iter().any(|p| p.name == i.id()))
        {
            return None;
        }
        let plugin = items.iter().find(|item| item.id() == OWNER)?;
        (plugin.may(PERMISSION) && !plugin.hash().is_empty()).then(|| plugin.hash().to_owned())
    }

    fn prediction_window_active(&self) -> bool {
        ["zgx.window.shown", "zgx.window.active"].iter().all(|key| {
            self.host
                .shared(key, Value::Bool(false))
                .signal()
                .with_untracked(Value::truthy)
        })
    }

    fn offer_prediction(&self, args: Value) {
        if !self.prediction_window_active() {
            return;
        }
        let Some(hash) = self.prediction_hash() else {
            return;
        };
        let (Some(view), Some(session), Some(completion)) = (
            args.field("view").map(text),
            args.field("session").map(text),
            args.field("completion").map(text),
        ) else {
            return;
        };
        if view.is_empty()
            || view.len() > 128
            || self
                .predictions
                .active
                .borrow()
                .as_ref()
                .is_some_and(|(offer, _)| offer.view == view)
        {
            return;
        }
        let Some(selection) = chat::prediction_selection(&session, &completion, &args) else {
            return;
        };
        self.predictions.clear();
        let offer = Rc::new(Offer {
            id: sessions::new_id(),
            view,
            hash,
            session,
            completion,
            selection,
            picked: args,
            issued: Instant::now(),
        });
        *self.predictions.active.borrow_mut() = Some((offer.clone(), Stage::Offered));
        self.predictions.ticket.set(Value::from(offer.id.as_str()));
        let needs_expiry =
            self.predictions
                .active
                .borrow()
                .as_ref()
                .is_some_and(|(current, stage)| {
                    current.id == offer.id && matches!(stage, Stage::Offered)
                });
        if needs_expiry {
            let me = Rc::downgrade(&self.me());
            self.tasks.spawn(async move {
                zgx::timer::sleep(DISPATCH_DEADLINE).await;
                let Some(bridge) = me.upgrade() else { return };
                let unused =
                    bridge
                        .predictions
                        .active
                        .borrow()
                        .as_ref()
                        .is_some_and(|(current, stage)| {
                            current.id == offer.id && matches!(stage, Stage::Offered)
                        });
                if unused {
                    bridge.predictions.clear();
                }
            });
        }
    }

    fn request_prediction(&self, args: &Value) {
        let Some(ticket) = args.field("ticket").map(text) else {
            return;
        };
        let offer = match self.predictions.active.borrow().as_ref() {
            Some((offer, Stage::Offered)) if offer.id == ticket => offer.clone(),
            _ => return,
        };
        let Some(rpc) = engine::get().current().filter(|rpc| !rpc.is_closed()) else {
            self.predictions.clear();
            return;
        };
        if offer.issued.elapsed() >= DISPATCH_DEADLINE || !self.current_prediction(&offer) {
            self.predictions.clear();
            return;
        }
        let settings = self.settings.borrow().values(OWNER);
        let setting_max = settings
            .get("max_chars")
            .and_then(Json::as_f64)
            .unwrap_or(240.0);
        let max_chars = args
            .field("max_chars")
            .and_then(as_f64)
            .unwrap_or(240.0)
            .min(setting_max)
            .clamp(40.0, 240.0) as u16;
        let hint = args.field("show_hint").is_some_and(Value::truthy)
            && settings.get("show_hint") == Some(&Json::Bool(true));
        let mut params = match selected_route(&offer.selection, &settings) {
            Ok(params) => params,
            Err(status) => {
                self.prediction_status(Some(status));
                self.predictions.clear();
                return;
            }
        };
        params["pluginId"] = json!(OWNER);
        params["pluginHash"] = json!(offer.hash);
        params["requestId"] = json!(offer.id);
        params["chatId"] = json!(offer.session);
        params["completedTurn"] = json!(offer.completion);
        params["pendingSelection"] =
            json!(offer.picked.field("pending").is_some_and(Value::truthy));
        params["maxChars"] = json!(max_chars);
        let reply = rpc.call("ComposerPrediction", params);
        *self.predictions.active.borrow_mut() = Some((offer.clone(), Stage::Running(rpc)));
        self.predictions.ticket.set(Value::from(""));
        let me = Rc::downgrade(&self.me());
        self.tasks.spawn(async move {
            let reply = reply.await.ok();
            let Some(bridge) = me.upgrade() else { return };
            bridge.present_prediction(
                &offer,
                reply.as_ref().and_then(|r| r["text"].as_str()),
                reply
                    .as_ref()
                    .is_some_and(|r| r["unsupported"] == Json::Bool(true)),
                hint,
            );
        });
    }

    fn current_prediction(&self, offer: &Offer) -> bool {
        self.prediction_window_active()
            && self.prediction_hash().as_deref() == Some(offer.hash.as_str())
            && chat::prediction_selection(&offer.session, &offer.completion, &offer.picked).as_ref()
                == Some(&offer.selection)
    }

    fn present_prediction(&self, offer: &Offer, text: Option<&str>, unsupported: bool, hint: bool) {
        let live = self
            .predictions
            .active
            .borrow()
            .as_ref()
            .is_some_and(|(current, stage)| {
                current.id == offer.id && matches!(stage, Stage::Running(_))
            });
        if !live {
            return;
        }
        if !self.current_prediction(offer) {
            self.predictions.active.borrow_mut().take();
            return;
        }
        self.prediction_status(unsupported.then_some(
            "This provider and model are unavailable for predictions. Choose Local Mock with mock-1 or mock-fable-5.",
        ));
        let Some(text) = text else {
            self.predictions.active.borrow_mut().take();
            return;
        };
        if let Some((_, stage)) = &mut *self.predictions.active.borrow_mut() {
            *stage = Stage::Visible;
        }
        self.predictions.ghost.set(json_value(
            &json!({ "view": offer.view, "text": text, "hint": hint }),
        ));
        let id = offer.id.clone();
        let me = Rc::downgrade(&self.me());
        self.tasks.spawn(async move {
            zgx::timer::sleep(GHOST_TTL).await;
            if let Some(bridge) = me.upgrade() {
                bridge.predictions.disarm(&id);
            }
        });
    }
}
