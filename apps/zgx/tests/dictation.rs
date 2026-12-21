use serde_json::{Value as Json, json};
use std::{cell::RefCell, path::PathBuf, rc::Rc};
use zgx_script::{ScriptHost, Value, testing::TestApp};
type Heard = Rc<RefCell<Vec<Json>>>;
const ULTRA: &str = "parakeet-ultra-q8";
const DICTATION_ON: &str = "screens/settings/prefs.luau::settings_dictation";
fn models(installed: &Rc<RefCell<Vec<String>>>) -> Json {
    let here = |id: &str| installed.borrow().iter().any(|i| i == id);
    json!({
        "supported": true,
        "models": [
            {"id":ULTRA, "name":"Parakeet Ultra", "size":740363168, "memory":1150000000,
                "installed":here(ULTRA), "present":here(ULTRA), "marks":["nvidia", "moondream"],
                "languages":vec![""; 25]},
            {"id":"cohere-transcribe-2-q6", "name":"Cohere Transcribe 2", "size":1864739200u64, "memory":2200000000u64,
                "installed":here("cohere-transcribe-2-q6"), "present":here("cohere-transcribe-2-q6"),
                "slow":true, "clean":true, "marks":["cohere"], "languages":vec![""; 14]},
        ],
    })
}
fn played(host: &ScriptHost, installed: Rc<RefCell<Vec<String>>>) -> Heard {
    let heard: Heard = Rc::default();
    let said = heard.clone();
    let shared = host.shared("dictation", Value::from_json(r#"{"phase":"idle"}"#).unwrap());
    let fetched = host.shared("dictation_download", Value::from_json(r#"{"phase":"idle"}"#).unwrap());
    host.async_action("dictation.call", move |v: Value| {
        let args: Json = serde_json::from_str(&v.to_json()).unwrap();
        said.borrow_mut().push(args.clone());
        let state = |s: Json| shared.set(Value::from_json(&s.to_string()).unwrap());
        let fetch = |s: Json| fetched.set(Value::from_json(&s.to_string()).unwrap());
        let wanted = args["model"].as_str().filter(|id| !id.is_empty()).unwrap_or(ULTRA).to_string();
        let missing = args["op"] == "start" && !installed.borrow().contains(&wanted);
        let answer = match args["op"].as_str() {
            Some("start") if missing => Json::Null,
            Some("start") => {
                let s = json!({"phase":"starting", "serial":1, "target":args["target"], "hold":args["hold"]});
                state(s.clone());
                s
            }
            Some("stop") => {
                state(json!({"phase":"finalizing", "serial":1}));
                Json::Null
            }
            Some("cancel") => {
                state(json!({"phase":"cancelled", "serial":1}));
                Json::Null
            }
            Some("download") => {
                fetch(json!({"phase":"downloading", "id":wanted, "upgrade":args["upgrade"] == true, "bytes":201000000, "total":740363168}));
                Json::Null
            }
            Some("cancel_download") => {
                fetch(json!({"phase":"cancelled", "id":"cohere-transcribe-2-q6"}));
                Json::Null
            }
            Some("remove") => {
                installed.borrow_mut().retain(|id| args["model"] != id.as_str());
                Json::Null
            }
            Some("status") => models(&installed),
            Some("inputs") => json!([{"id":"usb", "name":"USB microphone"}]),
            _ => Json::Null,
        };
        async move {
            if missing {
                return Err("no_model".to_string());
            }
            Ok(Value::from_json(&answer.to_string()).unwrap())
        }
    });
    heard
}
fn at(fixture: &str, installed: Rc<RefCell<Vec<String>>>) -> (TestApp, Heard) {
    kept_at(fixture, installed, None)
}
fn kept_at(fixture: &str, installed: Rc<RefCell<Vec<String>>>, kept: Option<PathBuf>) -> (TestApp, Heard) {
    let fixture = fixture.to_string();
    let heard: Rc<RefCell<Option<Heard>>> = Rc::default();
    let keep = heard.clone();
    let mut app = TestApp::new(move |r| {
        let host = ScriptHost::new(r, PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui").join(&fixture));
        *keep.borrow_mut() = Some(played(&host, installed.clone()));
        host.action("dictation.guard", |_| {});
        match &kept {
            Some(dir) => host.storage(dir),
            None => host,
        }
    });
    app.ui.scene.borrow_mut().resize(960., 700.);
    app.frames(30);
    assert_eq!(app.error(), None, "{}", app.tree());
    let heard = heard.borrow().clone().unwrap();
    (app, heard)
}
fn ultra() -> Rc<RefCell<Vec<String>>> {
    Rc::new(RefCell::new(vec![ULTRA.to_string()]))
}
fn app() -> TestApp {
    let (mut app, _) = at("dictation_fixture.luau", ultra());
    app.click("role:textbox \"Message\"");
    app.frames(2);
    app
}
fn ops(heard: &Heard, op: &str) -> usize {
    heard.borrow().iter().filter(|a| a["op"] == op).count()
}
fn last(heard: &Heard, op: &str) -> Json {
    heard.borrow().iter().rev().find(|a| a["op"] == op).cloned().unwrap_or_default()
}
fn flag(app: &TestApp, key: &str) -> Option<bool> {
    app.host.states().into_iter().find_map(|(k, v)| match v {
        Value::Bool(b) if k.replace('\\', "/") == key => Some(b),
        _ => None,
    })
}
fn state(app: &TestApp, key: &str) -> String {
    app.host
        .states()
        .into_iter()
        .find_map(|(k, v)| {
            if k.replace('\\', "/") == key {
                if let Value::Str(s) = v {
                    Some(s.to_string())
                } else {
                    None
                }
            } else {
                None
            }
        })
        .unwrap_or_default()
}
fn command(app: &mut TestApp, key: &str) {
    assert!(app.host.run_command(key));
    app.frames(10);
    assert_eq!(app.error(), None);
}
#[test]
fn dictation_replaces_unicode_selection_as_one_undo_step() {
    let mut a = app();
    a.type_text("role:textbox \"Message\"", "hola mundo");
    a.frames(3);
    a.ui.focused_editor().unwrap().set_selection(5, 10);
    a.frames(2);
    command(&mut a, "begin");
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_draft"), "hola 你好 🌎");
    a.keys("cmd+z");
    a.frames(5);
    assert_eq!(state(&a, "dictation_draft"), "hola mundo");
}
#[test]
fn dictation_discards_stale_cancelled_and_failed_results() {
    for op in ["move", "cancel", "fail", "send_other"] {
        let mut a = app();
        a.type_text("role:textbox \"Message\"", "draft");
        a.frames(3);
        command(&mut a, "begin");
        command(&mut a, op);
        command(&mut a, "final");
        assert_eq!(state(&a, "dictation_draft"), "draft", "{op}");
        assert_eq!(state(&a, "dictation_sent"), "");
    }
}
#[test]
fn dictation_typing_on_while_it_listens_lands_the_words_after_what_was_typed() {
    let mut a = app();
    command(&mut a, "begin");
    a.type_text("role:textbox \"Message\"", "edited ");
    a.frames(3);
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_draft"), "edited 你好 🌎");
}
#[test]
fn dictation_send_waits_for_final_and_empty_speech_never_sends() {
    let mut a = app();
    command(&mut a, "begin");
    a.keys("Enter");
    a.frames(3);
    assert_eq!(state(&a, "dictation_sent"), "");
    command(&mut a, "final");
    assert_eq!(
        state(&a, "dictation_sent"),
        "你好 🌎",
        "states: {:?} tree: {}",
        a.host.states(),
        a.tree()
    );
    let mut a = app();
    a.type_text("role:textbox \"Message\"", "draft");
    a.frames(3);
    command(&mut a, "begin");
    a.keys("Enter");
    a.frames(3);
    command(&mut a, "empty");
    assert_eq!(state(&a, "dictation_sent"), "");
    assert_eq!(state(&a, "dictation_draft"), "draft");
}

#[test]
fn dictation_send_button_preserves_the_draft_until_finalization() {
    let mut a = app();
    a.type_text("role:textbox \"Message\"", "draft ");
    a.frames(3);
    command(&mut a, "begin");
    a.click("role:button \"Send message\"");
    a.frames(3);
    assert_eq!(state(&a, "dictation_sent"), "");
    assert_eq!(state(&a, "dictation_draft"), "draft ");
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_sent"), "draft 你好 🌎");
}

#[test]
fn dictation_lands_at_the_caret_moved_meanwhile_and_leaving_the_editor_drops_it() {
    let mut a = app();
    a.type_text("role:textbox \"Message\"", "draft");
    a.frames(3);
    command(&mut a, "begin");
    a.keys("ArrowLeft");
    a.frames(2);
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_draft"), "draf你好 🌎t");
    command(&mut a, "begin");
    a.click("role:button \"Model\"");
    a.frames(3);
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_draft"), "draf你好 🌎t");
    assert_eq!(state(&a, "dictation_sent"), "");
}

#[test]
fn dictation_can_finalize_a_queue_send_while_the_agent_is_running() {
    let mut a = app();
    a.host
        .set_state("dictation_running", Value::Bool(true))
        .unwrap();
    command(&mut a, "begin");
    assert!(a.find("role:button \"Queue message\"").is_some());
    a.keys("Enter");
    a.frames(3);
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_sent"), "你好 🌎");
}

#[test]
fn dictation_holds_from_the_shortcut_and_a_repeat_starts_nothing() {
    let (mut a, heard) = at("dictation_fixture.luau", ultra());
    a.click("role:textbox \"Message\"");
    a.frames(2);
    let mut held = zgx::input::Modifiers::default();
    if cfg!(target_os = "macos") {
        held.meta = true;
    } else {
        held.control = true;
    }
    zgx::input::set_held_modifiers(&a.ui.runtime, held);
    a.frames(2);
    assert!(a.host.run_command("shell.dictate"));
    assert!(a.wait_until(|_| ops(&heard, "start") == 1));
    assert!(a.host.run_command("shell.dictate"));
    a.frames(3);
    assert_eq!(ops(&heard, "start"), 1, "key repeat must not start another session");
    zgx::input::set_held_modifiers(&a.ui.runtime, zgx::input::Modifiers::default());
    assert!(a.wait_until(|_| ops(&heard, "cancel") >= 1));
    assert_eq!(ops(&heard, "stop"), 0);
    assert_eq!(a.error(), None);
}
#[test]
fn dictation_stops_when_the_microphone_is_released_outside_it() {
    let (mut a, heard) = at("dictation_fixture.luau", ultra());
    a.click("role:textbox \"Message\"");
    a.frames(2);
    let b = a.bounds("#dictation-microphone");
    let (x, y) = (b.x + b.width / 2., b.y + b.height / 2.);
    a.ui.dispatch(zgx::input::InputEvent::PointerDown { x, y, button: zgx::input::PointerButton::Primary });
    assert!(a.wait_until(|_| ops(&heard, "start") == 1));
    assert_eq!(heard.borrow().iter().find(|o| o["op"] == "start").unwrap()["target"], "main");
    a.ui.dispatch(zgx::input::InputEvent::PointerMove { x: 500., y: 50. });
    a.ui.dispatch(zgx::input::InputEvent::PointerUp { x: 500., y: 50., button: zgx::input::PointerButton::Primary });
    assert!(a.wait_until(|_| ops(&heard, "cancel") + ops(&heard, "stop") >= 1), "release outside stops capture");
    assert_eq!(a.error(), None);
}
#[test]
fn voice_page_downloads_the_default_model_on_first_turning_on_and_removes_it() {
    let installed: Rc<RefCell<Vec<String>>> = Rc::default();
    let (mut a, heard) = at("voice_fixture.luau", installed.clone());
    assert!(a.wait_until(|_| ops(&heard, "status") >= 1));
    a.frames(5);
    assert!(a.tree().contains("downloads a 740 MB speech model"), "{}", a.tree());
    assert!(a.find("role:button \"Remove\"").is_none(), "{}", a.tree());
    a.click("role:switch \"Dictation\"");
    assert!(a.wait_until(|_| ops(&heard, "download") == 1));
    assert_eq!(last(&heard, "download")["model"], ULTRA);
    a.frames(5);
    assert!(a.tree().contains("Downloading · 201 MB of 740 MB"), "{}", a.tree());
    installed.borrow_mut().push(ULTRA.into());
    a.host.shared("dictation_download", Value::Nil).set(Value::from_json(r#"{"phase":"ready"}"#).unwrap());
    assert!(a.wait_until(|a| a.tree().contains("In use")), "{}", a.tree());
    assert_eq!(flag(&a, DICTATION_ON), Some(true));
    a.click("role:button \"Remove\"");
    assert!(a.wait_until(|_| ops(&heard, "remove") == 1));
    assert_eq!(last(&heard, "remove")["model"], ULTRA);
    a.frames(10);
    assert!(a.tree().contains("downloads a 740 MB speech model"), "{}", a.tree());
    assert!(!a.tree().contains("In use"), "{}", a.tree());
    assert_eq!(flag(&a, DICTATION_ON), Some(false));
    assert_eq!(a.error(), None);
}
#[test]
fn voice_page_turned_off_mid_download_cancels_it() {
    let (mut a, heard) = at("voice_fixture.luau", Rc::default());
    assert!(a.wait_until(|_| ops(&heard, "status") >= 1));
    a.frames(5);
    a.click("role:switch \"Dictation\"");
    assert!(a.wait_until(|_| ops(&heard, "download") == 1));
    a.frames(5);
    a.click("role:switch \"Dictation\"");
    assert!(a.wait_until(|_| ops(&heard, "cancel_download") == 1));
    a.frames(5);
    assert!(a.tree().contains("downloads a 740 MB speech model"), "{}", a.tree());
    assert_eq!(flag(&a, DICTATION_ON), Some(false));
    assert_eq!(a.error(), None);
}
#[test]
fn dictation_waveform_follows_levels_with_no_script_between_slots() {
    let (mut a, _) = at("dictation_fixture.luau", ultra());
    let levels = a.host.shared("dictation_levels", Value::Nil);
    let before = a.calls();
    a.frames(30);
    assert_eq!(a.calls() - before, 0, "idle frames call scripts");
    assert!(a.find("#voice-wave").is_none());
    command(&mut a, "listen");
    a.frames(30);
    assert!(a.find("#voice-bar-1").is_some(), "{}", a.tree());
    assert_eq!(a.bounds("#voice-bar-1").height, 3.0);
    let mut bars: Vec<f64> = Vec::new();
    let (mut per_slot, mut times, mut between) = (Vec::new(), Vec::new(), 0);
    for n in 0..60u32 {
        bars.insert(0, if n % 4 == 0 { 1.0 } else { 0.25 });
        bars.truncate(128);
        let value = Value::from_json(&serde_json::to_string(&bars).unwrap()).unwrap();
        let calls = a.calls();
        let start = std::time::Instant::now();
        levels.set(value);
        a.frame();
        times.push(start.elapsed());
        per_slot.push(a.calls() - calls);
        let calls = a.calls();
        a.frames(3);
        between += a.calls() - calls;
    }
    assert!(between <= 9, "frames between slots call scripts: {between}");
    let newest = a.bounds("#voice-bar-1");
    let older = a.bounds("#voice-bar-2");
    assert!((newest.height - (0.08 + 0.92 * 0.25) * 16.0).abs() < 0.01, "{newest:?}");
    assert!(older.x + 6.0 - newest.x < 0.01, "6 points a slot: {older:?} {newest:?}");
    assert_eq!(a.bounds("#voice-bar-4").height, 16.0);
    per_slot.sort();
    times.sort();
    eprintln!(
        "voice waveform: per slot {} script calls (median, max {}), {:?} median / {:?} max for the update and its frame; {between} calls in the 180 frames between slots (the clock)",
        per_slot[per_slot.len() / 2],
        per_slot[per_slot.len() - 1],
        times[times.len() / 2],
        times[times.len() - 1]
    );
    command(&mut a, "finalizing");
    let held = a.bounds("#voice-bar-4").height;
    let calls = a.calls();
    a.frames(30);
    let sweep = a.calls() - calls;
    assert!(sweep <= 2, "the sweep calls scripts: {sweep}");
    assert_eq!(a.bounds("#voice-bar-4").height, held);
    command(&mut a, "starting");
    assert!(a.find("#voice-bar-1").is_none());
    let calls = a.calls();
    a.frames(30);
    let breath = a.calls() - calls;
    assert!(breath <= 2, "the breath calls scripts: {breath}");
    eprintln!("voice waveform: 30 frames finalizing {sweep} calls, 30 frames starting {breath} calls (the clock)");
    assert_eq!(a.error(), None);
}

fn field() -> (TestApp, Heard) {
    let (mut a, heard) = at("text_area_dictation_fixture.luau", ultra());
    a.click("role:textbox \"Notes\"");
    a.frames(2);
    (a, heard)
}
#[test]
fn a_text_area_takes_dictation_into_itself_not_the_composer() {
    let (mut a, _) = field();
    a.type_text("role:textbox \"Notes\"", "notes ");
    a.frames(3);
    command(&mut a, "begin");
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_notes"), "notes 你好 🌎");
    assert_eq!(state(&a, "dictation_draft"), "");
}
#[test]
fn a_text_area_offers_the_microphone_only_with_dictation_on_and_never_in_mono() {
    let (mut a, _) = field();
    assert!(a.find("#notes-box >> #field-microphone").is_some(), "{}", a.tree());
    assert!(a.find("#command-box >> #field-microphone").is_none());
    command(&mut a, "off");
    assert!(a.find("#notes-box >> #field-microphone").is_none());
    command(&mut a, "on");
    assert!(a.find("#notes-box >> #field-microphone").is_some());
}
#[test]
fn a_text_area_microphone_dictates_into_its_own_field() {
    let (mut a, heard) = field();
    let b = a.bounds("#notes-box >> #field-microphone");
    let (x, y) = (b.x + b.width / 2., b.y + b.height / 2.);
    a.ui.dispatch(zgx::input::InputEvent::PointerDown { x, y, button: zgx::input::PointerButton::Primary });
    assert!(a.wait_until(|_| ops(&heard, "start") == 1));
    let target = last(&heard, "start")["target"].as_str().unwrap_or_default().to_string();
    assert!(target.starts_with("field-"), "{target}");
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_notes"), "你好 🌎");
    assert_eq!(state(&a, "dictation_draft"), "");
}
#[test]
fn the_shortcut_dictates_into_the_focused_text_area_and_after_it_closes_the_composer() {
    let (mut a, _) = field();
    command(&mut a, "begin");
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_notes"), "你好 🌎");
    command(&mut a, "drop");
    command(&mut a, "begin");
    command(&mut a, "final");
    assert_eq!(state(&a, "dictation_draft"), "你好 🌎");
}

fn reply(typed: &str) -> (TestApp, Heard) {
    let (mut a, heard) = at("reply_dictation_fixture.luau", ultra());
    a.click("role:textbox \"Reply\"");
    a.frames(2);
    if !typed.is_empty() {
        a.type_text("role:textbox \"Reply\"", typed);
        a.frames(3);
    }
    (a, heard)
}
const SUBMIT: &str = if cfg!(target_os = "macos") { "cmd+enter" } else { "ctrl+enter" };
fn submit(a: &mut TestApp, button: bool) {
    if button {
        a.click("role:button \"Comment\"");
    } else {
        a.keys(SUBMIT);
    }
    a.frames(10);
    assert_eq!(a.error(), None);
}
#[test]
fn a_reply_sent_while_dictating_waits_for_the_words() {
    for button in [false, true] {
        for typed in ["notes ", ""] {
            for released in [false, true] {
                let (mut a, heard) = reply(typed);
                command(&mut a, "begin");
                if released {
                    command(&mut a, "finalizing");
                }
                submit(&mut a, button);
                let case = format!("button {button}, typed {typed:?}, released {released}");
                assert_eq!(state(&a, "reply_sent"), "", "{case}");
                assert_eq!(state(&a, "dictation_notes"), typed, "{case}");
                assert_eq!(ops(&heard, "stop"), 1, "{case}");
                command(&mut a, "final");
                assert_eq!(state(&a, "reply_sent"), format!("{typed}你好 🌎"), "{case}");
                assert_eq!(state(&a, "reply_times"), "x", "{case}");
                assert_eq!(state(&a, "dictation_notes"), "", "{case}");
            }
        }
    }
}
#[test]
fn a_reply_whose_dictation_gives_no_words_keeps_its_draft_unsent() {
    for button in [false, true] {
        for end in ["fail", "empty", "escape"] {
            let (mut a, _) = reply("notes ");
            command(&mut a, "begin");
            submit(&mut a, button);
            if end == "escape" {
                command(&mut a, "finalizing");
                a.click("role:textbox \"Reply\"");
                a.keys("Escape");
                a.frames(10);
            } else {
                command(&mut a, end);
            }
            assert_eq!(state(&a, "reply_sent"), "", "{end}, button {button}");
            assert_eq!(state(&a, "dictation_notes"), "notes ", "{end}, button {button}");
            submit(&mut a, button);
            assert_eq!(state(&a, "reply_sent"), "notes ", "{end}, button {button}");
        }
    }
}
#[test]
fn a_reply_without_dictation_is_sent_at_once() {
    for button in [false, true] {
        let (mut a, heard) = reply("notes");
        submit(&mut a, button);
        assert_eq!(state(&a, "reply_sent"), "notes");
        assert_eq!(state(&a, "reply_times"), "x");
        assert_eq!(ops(&heard, "stop"), 0);
    }
}

const COHERE: &str = "cohere-transcribe-2-q6";
const UPGRADE: &str = "screens/settings/prefs.luau::settings_dictation_upgrade";
const MODEL: &str = "screens/settings/prefs.luau::settings_dictation_model";
thread_local! { static KEPT: RefCell<Vec<tempfile::TempDir>> = RefCell::default(); }
fn upgrading(installed: Rc<RefCell<Vec<String>>>) -> (TestApp, Heard) {
    let dir = tempfile::tempdir().unwrap();
    for (key, value) in [(DICTATION_ON, "true"), (MODEL, "\"cohere-transcribe-q5\"")] {
        let script = dir.path().join("dictation_fixture.luau");
        std::fs::create_dir_all(&script).unwrap();
        let name = key.replace('/', "%2F").replace(':', "%3A");
        std::fs::write(script.join(format!("{name}.json")), value).unwrap();
        #[cfg(windows)]
        {
            let win_name = key.replace('/', "%5C").replace(':', "%3A");
            std::fs::write(script.join(format!("{win_name}.json")), value).unwrap();
        }
    }
    let (mut a, heard) = kept_at("dictation_fixture.luau", installed, Some(dir.path().to_owned()));
    KEPT.with(|k| k.borrow_mut().push(dir));
    assert!(a.wait_until(|_| ops(&heard, "download") == 1));
    assert_eq!(last(&heard, "download")["model"], COHERE);
    assert_eq!(last(&heard, "download")["upgrade"], true);
    a.click("role:textbox \"Message\"");
    a.frames(5);
    (a, heard)
}
fn fetched(a: &mut TestApp, phase: &str) {
    a.host
        .shared("dictation_download", Value::Nil)
        .set(Value::from_json(&json!({"phase":phase, "id":COHERE, "upgrade":true}).to_string()).unwrap());
    a.frames(10);
    assert_eq!(a.error(), None);
}
fn toasts(a: &TestApp) -> String {
    format!("{:?}", a.host.states().into_iter().find(|(k, _)| k.ends_with("ds_toasts")))
}
fn press(a: &mut TestApp) {
    let b = a.bounds("#dictation-microphone");
    let (x, y) = (b.x + b.width / 2., b.y + b.height / 2.);
    a.ui.dispatch(zgx::input::InputEvent::PointerDown { x, y, button: zgx::input::PointerButton::Primary });
    a.frames(15);
    assert_eq!(a.error(), None);
}
#[test]
fn the_old_cohere_model_is_replaced_by_itself_with_parakeet_meanwhile() {
    let installed = ultra();
    let (mut a, heard) = upgrading(installed.clone());
    press(&mut a);
    assert_eq!(ops(&heard, "start"), 2);
    assert_eq!(last(&heard, "start")["model"], "");
    assert_eq!(ops(&heard, "cancel_download"), 0);
    installed.borrow_mut().push(COHERE.into());
    fetched(&mut a, "ready");
    assert_eq!(state(&a, UPGRADE), "");
    assert_eq!(state(&a, MODEL), COHERE);
    assert_eq!(last(&heard, "use")["model"], COHERE);
}
#[test]
fn with_no_model_meanwhile_the_microphone_says_the_download_is_under_way() {
    let (mut a, _) = upgrading(Rc::default());
    press(&mut a);
    let toasts = toasts(&a);
    assert!(toasts.contains("still downloading"), "{toasts}");
    assert_eq!(state(&a, UPGRADE), COHERE);
}
#[test]
fn a_replacement_cancelled_goes_to_an_installed_model_or_turns_dictation_off() {
    for (installed, model, on) in [(ultra(), ULTRA, true), (Rc::default(), COHERE, false)] {
        let (mut a, _) = upgrading(installed);
        fetched(&mut a, "cancelled");
        assert_eq!(state(&a, UPGRADE), "");
        assert_eq!(state(&a, MODEL), model);
        assert_eq!(flag(&a, DICTATION_ON), Some(on));
    }
}
#[test]
fn a_replacement_that_fails_is_tried_again_and_another_choice_is_kept() {
    let (mut a, heard) = upgrading(Rc::default());
    assert!(toasts(&a).contains("dictation-upgrade\""), "{}", toasts(&a));
    fetched(&mut a, "download_failed");
    assert!(!toasts(&a).contains("dictation-upgrade\""), "{}", toasts(&a));
    assert_eq!(state(&a, UPGRADE), COHERE);
    press(&mut a);
    assert!(a.wait_until(|_| ops(&heard, "download") == 2));
    let model_key = if cfg!(windows) {
        MODEL.replace('/', "\\")
    } else {
        MODEL.to_owned()
    };
    a.host.set_state(&model_key, Value::from_json("\"parakeet-ultra-q8\"").unwrap()).unwrap();
    a.frames(5);
    assert_eq!(state(&a, UPGRADE), "");
    fetched(&mut a, "ready");
    assert_eq!(state(&a, MODEL), ULTRA);
    assert_eq!(state(&a, UPGRADE), "");
}

fn closing_the_first_of_two_fields(visited: &[&str]) -> [String; 3] {
    let (mut a, _) = at("two_fields_dictation_fixture.luau", ultra());
    command(&mut a, "open");
    for name in visited {
        a.click(&format!("role:textbox \"{name}\""));
        a.frames(2);
    }
    a.click("role:button \"Close first\"");
    a.frames(10);
    assert!(a.find("role:textbox \"First\"").is_none());
    command(&mut a, "begin");
    command(&mut a, "final");
    ["dictation_draft", "dictation_first", "dictation_second"].map(|key| state(&a, key))
}
#[test]
fn the_shortcut_after_a_field_closes_never_goes_to_one_not_visited() {
    for visited in [&["First"][..], &["Message", "First"]] {
        assert_eq!(closing_the_first_of_two_fields(visited), ["你好 🌎", "", ""], "{visited:?}: draft, first, second");
    }
}
#[test]
fn the_shortcut_after_a_field_closes_goes_to_the_last_one_visited() {
    let words = "你好 🌎";
    assert_eq!(closing_the_first_of_two_fields(&["Second", "First"]), ["", "", words], "draft, first, second");
    assert_eq!(closing_the_first_of_two_fields(&["Second", "Message", "First"]), [words, "", ""], "draft, first, second");
}
