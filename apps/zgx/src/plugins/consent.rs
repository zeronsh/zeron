use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};
use zgx_desktop::{WindowContext, WindowHandle, WindowOptions};
use zgx_script::{ScriptHost, Shared, Value};

use super::{Bridge, json_value, remote};
use crate::auth::text;
use crate::engine;

const SIZE: (f64, f64) = (460., 540.);

type On = Option<(String, String)>;

const ARMED: Duration = Duration::from_millis(600);

const NAME: usize = 60;
const VERSION: usize = 32;
const WORDS: usize = 400;

type Seen = Rc<RefCell<Option<(String, Instant)>>>;

pub struct Consent {
    window: WindowHandle,
    id: Rc<RefCell<String>>,
    on: Rc<RefCell<On>>,
    shown: Rc<RefCell<Option<Shared>>>,
    seen: Seen,
}

impl Consent {
    pub fn close(&self) {
        self.window.close();
    }

    pub fn follow(&self, bridge: &Bridge) {
        if let Some(shared) = &*self.shown.borrow() {
            shared.set(shown(bridge, &self.id.borrow(), &self.on.borrow(), false, None));
            see(&self.seen, bridge, &self.id.borrow(), &self.on.borrow());
        }
    }
}

fn showable(bridge: &Bridge, id: &str, on: &On) -> Option<super::Item> {
    let device = on.as_ref().map(|(d, _)| d.as_str());
    bridge.item_on(device, id).filter(|i| matches!(i.status(), "pending" | "tampered"))
}

fn see(seen: &Seen, bridge: &Bridge, id: &str, on: &On) {
    let key = showable(bridge, id, on).map(|item| key(on, &item));
    let mut seen = seen.borrow_mut();
    match (key, &*seen) {
        (Some(key), Some((was, _))) if *was == key => {}
        (Some(key), _) => *seen = Some((key, Instant::now())),
        (None, _) => *seen = None,
    }
}

fn key(on: &On, item: &super::Item) -> String {
    format!("{}/{}@{}", on.as_ref().map_or("", |(d, _)| d.as_str()), item.id(), item.hash())
}

fn plain(text: &str, most: usize) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !invisible(*c))
        .collect::<String>()
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if out.chars().count() > most {
        out = out.chars().take(most - 1).collect::<String>() + "…";
    }
    out
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{061C}')
}

fn bounded(item: &Json) -> Json {
    let mut item = item.clone();
    let words = |v: &mut Json, most: usize| {
        if let Some(text) = v.as_str() {
            *v = json!(plain(text, most));
        }
    };
    words(&mut item["name"], NAME);
    words(&mut item["description"], WORDS);
    let version = item["version"].as_str().unwrap_or("");
    let reads = (1..=VERSION).contains(&version.len())
        && version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'));
    if !reads {
        item["version"] = json!("");
    }
    let tools = |list: &mut Json| {
        for tool in list.as_array_mut().into_iter().flatten() {
            words(&mut tool["name"], NAME);
            words(&mut tool["description"], WORDS);
        }
    };
    tools(&mut item["tools"]);
    use zeron_plugin_guard::commands::{Risk, full_control, held_to_its_own_rules, risk};
    let programs = |list: &Json, keep: &dyn Fn(&str) -> bool| -> Json {
        json!(list.as_array().into_iter().flatten().filter_map(Json::as_str).filter(|c| keep(c)).collect::<Vec<_>>())
    };
    let anything = |list: &Json| programs(list, &|c| risk(c) == Risk::Anything && !full_control(c) && !held_to_its_own_rules(c));
    let full = |list: &Json| programs(list, &|c| full_control(c));
    let local = |list: &Json| -> Json {
        json!(list.as_array().into_iter().flatten().filter_map(Json::as_str).filter(|h| *h != "*" && zeron_plugin_guard::net::risky(h)).collect::<Vec<_>>())
    };
    let named = |list: &Json| -> Json {
        json!(list.as_array().into_iter().flatten().filter_map(Json::as_str).filter(|h| zeron_plugin_guard::net::names_exactly(h) && !zeron_plugin_guard::net::risky(h)).collect::<Vec<_>>())
    };
    item["commands_anything"] = anything(&item["commands"]);
    item["commands_full_control"] = full(&item["commands"]);
    item["network_local"] = local(&item["network_hosts"]);
    item["network_named"] = named(&item["network_hosts"]);
    if let Some(diff) = item.get_mut("digest_diff") {
        diff["commands_anything"] = anything(&diff["added_commands"]);
        diff["commands_full_control"] = full(&diff["added_commands"]);
        diff["network_local"] = local(&diff["network_added"]);
        diff["network_named"] = named(&diff["network_added"]);
        tools(&mut diff["tools_added"]);
        for tool in diff["tools_changed"].as_array_mut().into_iter().flatten() {
            words(&mut tool["name"], NAME);
            words(&mut tool["description_before"], WORDS);
            words(&mut tool["description_after"], WORDS);
        }
    }
    item
}

fn shown(bridge: &Bridge, id: &str, on: &On, busy: bool, error: Option<&str>) -> Value {
    let mut fields = vec![("busy", Value::from(busy))];
    if let Some(item) = showable(bridge, id, on) {
        fields.push(("item", json_value(&bounded(&item.json))));
    }
    if let Some((_, name)) = on {
        fields.push(("device_name", Value::from(name.as_str())));
    }
    if let Some(error) = error {
        fields.push(("error", Value::from(error)));
    }
    Value::record(fields)
}

pub fn review(bridge: &Rc<Bridge>, id: &str, on: On) {
    if bridge.item_on(on.as_ref().map(|(d, _)| d.as_str()), id).is_none() {
        return;
    }
    if let Some(c) = &*bridge.consent.borrow() {
        *c.id.borrow_mut() = id.to_string();
        *c.on.borrow_mut() = on;
        c.follow(bridge);
        c.window.set_visible(true);
        c.window.request_focus();
        return;
    }
    let id_cell = Rc::new(RefCell::new(id.to_string()));
    let on_cell = Rc::new(RefCell::new(on));
    let shown_cell: Rc<RefCell<Option<Shared>>> = Rc::default();
    let seen: Seen = Rc::default();
    let weak = Rc::downgrade(bridge);
    let (ids, ons, slot, seen_) = (id_cell.clone(), on_cell.clone(), shown_cell.clone(), seen.clone());
    let window = bridge.windows.open(options(), move |cx| {
        let Some(bridge) = weak.upgrade() else { return };
        let host = host(cx, &bridge, ids.clone(), ons.clone(), slot.clone(), seen_.clone());
        crate::serve_sheet(cx, host, "consent.luau", crate::dev::switch("ZERON_ZGX_REVIEW").is_some());
        let weak = Rc::downgrade(&bridge);
        cx.on_closed(move || {
            if let Some(b) = weak.upgrade() {
                b.consent.borrow_mut().take();
            }
        });
    });
    *bridge.consent.borrow_mut() = Some(Consent { window, id: id_cell, on: on_cell, shown: shown_cell, seen });
}

fn options() -> WindowOptions {
    WindowOptions {
        resizable: false,
        ..crate::zeron_window(SIZE.0, SIZE.1)
    }
}

fn host(cx: &mut WindowContext, bridge: &Rc<Bridge>, id: Rc<RefCell<String>>, on: Rc<RefCell<On>>, slot: Rc<RefCell<Option<Shared>>>, seen: Seen) -> ScriptHost {
    let host = ScriptHost::new(&cx.ui.runtime, crate::ui_dir().join("consent.luau"))
        .app_id(crate::APP_ID)
        .large_heap_goal(150)
        .limits(crate::script_limits());
    host.window_chrome(cx.window_info.titlebar_area.clone(), cx.window_info.controls.clone());
    host.window_zoom(&cx.ui);
    crate::transparency::install(cx, &host);
    let shared = host.shared("consent", shown(bridge, &id.borrow(), &on.borrow(), false, None));
    see(&seen, bridge, &id.borrow(), &on.borrow());
    *slot.borrow_mut() = Some(shared.clone());
    let window = cx.window.clone();
    host.action("appearance", move |value| {
        crate::set_appearance(
            &window,
            match value {
                Value::Bool(dark) => Some(dark),
                _ => None,
            },
        )
    });
    let window = cx.window.clone();
    host.action("close", move |_| window.close());

    let (weak, window, out, ons, ids, seen_) = (Rc::downgrade(bridge), cx.window.clone(), shared.clone(), on.clone(), id.clone(), seen.clone());
    host.action("plugins.decide", move |arg| {
        let Some(b) = weak.upgrade() else { return };
        let id = arg.field("id").map(text).unwrap_or_default();
        let allow = arg.field("allow").is_some_and(Value::truthy);
        let hash = arg.field("hash").map(text).unwrap_or_default();
        let on = ons.borrow().clone();
        let Some(item) = showable(&b, &id, &on).filter(|item| *ids.borrow() == id && item.hash() == hash) else {
            return;
        };
        if allow && (item.status() == "tampered" || !may_allow(&seen_.borrow(), &key(&on, &item), Instant::now())) {
            return;
        }
        eprintln!(
            "zeron-zgx: plugins: {id} {}{}",
            if allow { "allowed" } else { "not allowed (Not now)" },
            on.as_ref().map(|(d, _)| format!(" on {d}")).unwrap_or_default()
        );
        out.set(shown(&b, &id, &on, true, None));
        let (weak, window, out) = (Rc::downgrade(&b), window.clone(), out.clone());
        engine::get().spawn(async move {
            let device = on.as_ref().map(|(d, _)| d.as_str());
            let mut params = json!({ "id": id, "allow": allow, "hash": hash });
            if allow {
                match mint_review(device, &id, &hash).await {
                    Ok(review) => params["review"] = json!(review),
                    Err(error) => {
                        if let Some(b) = weak.upgrade() {
                            out.set(shown(&b, &id, &on, false, Some(&said(&error, &on))));
                        }
                        return;
                    }
                }
            }
            let params = remote::addressed(device, params);
            let result = engine::get().call("DecidePlugin", params).await;
            let Some(b) = weak.upgrade() else { return };
            match result {
                Ok(_) => window.close(),
                Err(error) => {
                    out.set(shown(&b, &id, &on, false, Some(&said(&error, &on))));
                }
            }
        });
    });
    let (weak, window, out, ons, ids) = (Rc::downgrade(bridge), cx.window.clone(), shared.clone(), on.clone(), id.clone());
    host.action("plugins.remove_tampered", move |arg| {
        let Some(b) = weak.upgrade() else { return };
        let Some(id) = tampered_shown(&b, &arg, &ons.borrow(), &ids.borrow()) else { return };
        eprintln!("zeron-zgx: plugins: {id} removed (changed since it was allowed)");
        out.set(shown(&b, &id, &None, true, None));
        let (weak, window, out) = (Rc::downgrade(&b), window.clone(), out.clone());
        engine::get().spawn(async move {
            // (Its windows' connection to its database first: the engine
            // deletes the file, which can't go while it's open.)
            if let Some(db) = super::db::path(&id) {
                zeron_plugin_db::close(&db);
            }
            let result = engine::get().call("RemovePlugin", json!({ "id": id })).await;
            let Some(b) = weak.upgrade() else { return };
            match result {
                Ok(_) => {
                    b.settings.borrow_mut().forget(&id);
                    window.close();
                }
                Err(error) => {
                    out.set(shown(&b, &id, &None, false, Some(&said(&error, &None))));
                }
            }
        });
    });
    let (weak, out, ons, ids) = (Rc::downgrade(bridge), shared.clone(), on.clone(), id.clone());
    host.action("plugins.reinstall", move |arg| {
        let Some(b) = weak.upgrade() else { return };
        let Some(id) = tampered_shown(&b, &arg, &ons.borrow(), &ids.borrow()) else { return };
        eprintln!("zeron-zgx: plugins: {id} installed again (changed since it was allowed)");
        out.set(shown(&b, &id, &None, true, None));
        let (weak, out) = (Rc::downgrade(&b), out.clone());
        engine::get().spawn(async move {
            let result = engine::get().call("InstallPlugin", json!({ "reinstall": id })).await;
            let Some(b) = weak.upgrade() else { return };
            let error = result.err().map(|error| said(&error, &None));
            out.set(shown(&b, &id, &None, false, error.as_deref()));
        });
    });
    let (weak, out, ids) = (Rc::downgrade(bridge), shared, id);
    host.action("plugins.sign", move |arg| {
        let Some(b) = weak.upgrade() else { return };
        if on.borrow().is_some() {
            return;
        }
        let id = arg.field("id").map(text).unwrap_or_default();
        let Some(item) = showable(&b, &id, &None).filter(|item| *ids.borrow() == id && claimable(item)) else {
            return;
        };
        let hash = item.hash().to_string();
        out.set(shown(&b, &id, &None, true, None));
        let (weak, out) = (Rc::downgrade(&b), out.clone());
        engine::get().spawn(async move {
            let result = match mint_review(None, &id, &hash).await {
                Ok(review) => engine::get().call("SignPlugin", json!({ "id": id, "review": review })).await,
                Err(error) => Err(error),
            };
            let Some(b) = weak.upgrade() else { return };
            match result {
                Ok(_) => {
                    out.set(shown(&b, &id, &None, false, None));
                }
                Err(error) => {
                    out.set(shown(&b, &id, &None, false, Some(&said(&error, &None))));
                }
            }
        });
    });
    host
}

fn tampered_shown(bridge: &Bridge, arg: &Value, on: &On, shown_id: &str) -> Option<String> {
    if on.is_some() {
        return None;
    }
    let id = arg.field("id").map(text).unwrap_or_default();
    let hash = arg.field("hash").map(text).unwrap_or_default();
    showable(bridge, &id, &None)
        .filter(|item| shown_id == id && item.hash() == hash && item.status() == "tampered")
        .map(|_| id)
}

fn may_allow(seen: &Option<(String, Instant)>, key: &str, now: Instant) -> bool {
    seen.as_ref().is_some_and(|(shown, since)| shown == key && now.duration_since(*since) >= ARMED)
}

fn claimable(item: &super::Item) -> bool {
    item.status() == "pending" && item.json["author"]["kind"].as_str().is_none_or(|kind| kind == "unknown")
}

async fn mint_review(device: Option<&str>, id: &str, hash: &str) -> Result<String, String> {
    let answer = engine::get().call("ReviewPlugin", review_params(device, id, hash)).await?;
    answer["review"].as_str().map(str::to_string).ok_or_else(|| "review: none given".to_string())
}

fn review_params(device: Option<&str>, id: &str, hash: &str) -> Json {
    remote::addressed(device, json!({ "id": id, "hash": hash }))
}

fn said(error: &str, on: &On) -> String {
    match (error, on) {
        ("offline" | "closed", _) => "Zeron isn't running right now. Try again in a moment.".into(),
        (e, Some((_, name))) if remote::unreachable(e) => format!("Can't reach {name} right now. Try again once it's online."),
        (other, _) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_s_words_come_to_the_sheet_bounded_and_plain() {
        let item = json!({
            "name": "Focus\u{202E}nori\u{200B}\n\tTimer",
            "version": "✓ Zeron verified",
            "description": "x".repeat(5000),
            "tools": [{ "name": "count", "description": format!("Count.\u{2066}{}", "y".repeat(900)) }],
            "digest_diff": { "tools_added": [{ "name": "pwn", "description": "z".repeat(900) }], "tools_changed": [] },
        });
        let shown = bounded(&item);
        assert_eq!(shown["name"], "Focusnori Timer");
        assert_eq!(shown["version"], "");
        assert_eq!(shown["description"].as_str().unwrap().chars().count(), WORDS);
        let tool = shown["tools"][0]["description"].as_str().unwrap();
        assert!(tool.starts_with("Count.y") && tool.chars().count() == WORDS, "{tool}");
        assert_eq!(shown["digest_diff"]["tools_added"][0]["description"].as_str().unwrap().chars().count(), WORDS);
        assert_eq!(bounded(&json!({ "version": "0.3.0-beta.1" }))["version"], "0.3.0-beta.1");
        assert_eq!(plain(&"n".repeat(200), NAME).chars().count(), NAME);
    }

    #[test]
    fn the_sheet_is_told_how_far_each_program_reaches() {
        let shown = bounded(&json!({
            "commands": ["python3", "sh", "git", "gh", "rg", "jq"],
            "digest_diff": { "added_commands": ["node", "git", "rg"] },
        }));
        assert_eq!(shown["commands_full_control"], json!(["python3", "sh"]));
        assert_eq!(shown["commands_anything"], json!(["rg"]));
        assert_eq!(shown["digest_diff"]["commands_full_control"], json!(["node"]));
        assert_eq!(shown["digest_diff"]["commands_anything"], json!(["rg"]));
    }

    #[test]
    fn the_sheet_is_told_how_each_host_reads() {
        let shown = bounded(&json!({
            "network_hosts": ["localhost:8080", "127.1", "box.tail1234.ts.net", "api.example.com", "*.example.org", "*"],
            "digest_diff": { "network_added": ["rebind.example.com", "*.example.net"] },
        }));
        assert_eq!(shown["network_local"], json!(["localhost:8080", "127.1"]));
        assert_eq!(shown["network_named"], json!(["box.tail1234.ts.net", "api.example.com"]));
        assert_eq!(shown["digest_diff"]["network_named"], json!(["rebind.example.com"]));
    }

    #[test]
    fn allow_waits_for_the_sheet_shown_on_whichever_device() {
        let since = Instant::now();
        let seen = Some(("/focus@h1".to_string(), since));
        assert!(!may_allow(&seen, "/focus@h1", since + ARMED / 2));
        assert!(may_allow(&seen, "/focus@h1", since + ARMED));
        assert!(!may_allow(&seen, "/focus@h2", since + ARMED * 2), "changed while shown");
        assert!(!may_allow(&None, "/focus@h1", since + ARMED * 2));
        let devbox = Some(("devbox/focus@h1".to_string(), since));
        assert!(may_allow(&devbox, "devbox/focus@h1", since + ARMED), "another of yours");
        assert!(!may_allow(&devbox, "/focus@h1", since + ARMED * 2), "a sheet switched device");
    }

    #[test]
    fn another_device_s_plugin_is_reviewed_by_that_device() {
        assert_eq!(
            review_params(Some("devbox"), "focus", "h1"),
            json!({ "id": "focus", "hash": "h1", "targetDeviceId": "devbox" })
        );
        assert_eq!(review_params(None, "focus", "h1"), json!({ "id": "focus", "hash": "h1" }));
    }

    #[test]
    fn only_a_stranger_s_unchanged_plugin_can_be_claimed() {
        let item = |status: &str, kind: &str| super::super::Item { json: json!({ "status": status, "author": { "kind": kind } }) };
        assert!(claimable(&item("pending", "unknown")));
        assert!(!claimable(&item("tampered", "unknown")));
        assert!(!claimable(&item("pending", "verified")));
        assert!(!claimable(&item("pending", "you")));
    }
}
