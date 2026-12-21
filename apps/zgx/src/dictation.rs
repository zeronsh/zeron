use serde_json::{Value as Json, json};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Value};

use crate::plugins::{json_value, off_thread, value_json};

mod meter;
use meter::Meter;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn zeron_microphone_permission() -> i32;
    fn zeron_request_microphone_then(
        done: extern "C" fn(*mut std::ffi::c_void, i32),
        context: *mut std::ffi::c_void,
    );
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum Access {
    Granted,
    Asked(mpsc::Receiver<bool>),
    Refused(String),
}
const REFUSED: &str =
    "Allow Zeron microphone access in System Settings → Privacy & Security → Microphone.";

fn access() -> Access {
    #[cfg(target_os = "macos")]
    match unsafe { zeron_microphone_permission() } {
        1 => (),
        0 => {
            extern "C" fn answered(context: *mut std::ffi::c_void, granted: i32) {
                let tell = unsafe { Box::from_raw(context.cast::<mpsc::Sender<bool>>()) };
                let _ = tell.send(granted != 0);
            }
            let (tell, answer) = mpsc::channel();
            let context = Box::into_raw(Box::new(tell)).cast();
            unsafe { zeron_request_microphone_then(answered, context) };
            return Access::Asked(answer);
        }
        -2 => return Access::Refused("Microphone access requires a packaged Zeron app.".into()),
        _ => return Access::Refused(REFUSED.into()),
    }
    Access::Granted
}

trait Recording {
    fn poll(&mut self) -> Option<zeron_voice::Event>;
    fn finish(&mut self);
    fn take_level(&self) -> f32;
}
impl Recording for zeron_voice::Session {
    fn poll(&mut self) -> Option<zeron_voice::Event> {
        self.poll()
    }
    fn finish(&mut self) {
        self.finish()
    }
    fn take_level(&self) -> f32 {
        self.take_level()
    }
}
impl Recording for zeron_voice::CloudSession {
    fn poll(&mut self) -> Option<zeron_voice::Event> {
        self.poll()
    }
    fn finish(&mut self) {
        self.finish()
    }
    fn take_level(&self) -> f32 {
        self.take_level()
    }
}

#[derive(Clone)]
enum Source {
    Local(PathBuf),
    Cloud(zeron_voice::cloud::CloudConfig),
}

static DOWNLOADING: AtomicBool = AtomicBool::new(false);
enum Download {
    Progress(u64),
    Done(Result<(), String>),
}
struct DownloadJob {
    cancel: Arc<AtomicBool>,
    events: mpsc::Receiver<Download>,
}
impl Drop for DownloadJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct Service {
    models: Option<PathBuf>,
    session: Option<Box<dyn Recording>>,
    open: Box<dyn Fn(Source, Option<String>) -> Result<Box<dyn Recording>, Option<String>>>,
    waiting: Option<(Source, Option<String>, Instant)>,
    access: Box<dyn Fn() -> Access>,
    asking: Option<(mpsc::Receiver<bool>, Source, Option<String>)>,
    download: Option<DownloadJob>,
    deadline: Option<Instant>,
    listening: Option<Instant>,
    slow: bool,
    cloud: bool,
    state: Json,
    fetched: Json,
    serial: u64,
    meter: Meter,
    levels_changed: bool,
}
fn cloud_config(args: &Json) -> Result<Option<zeron_voice::cloud::CloudConfig>, String> {
    let Some(value) = args.get("cloud") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    if !value.is_object() {
        return Err("Invalid transcription provider".into());
    }
    let config = zeron_voice::cloud::CloudConfig {
        provider: value["provider"].as_str().unwrap_or("").trim().to_string(),
        api_key: value["api_key"].as_str().unwrap_or("").trim().to_string(),
        model: value["model"].as_str().unwrap_or("").trim().to_string(),
        base_url: value["base_url"].as_str().unwrap_or("").trim().to_string(),
    };
    zeron_voice::cloud::validate(&config).map_err(|e| e.to_string())?;
    Ok(Some(config))
}
impl Service {
    fn new(models: Option<PathBuf>) -> Self {
        Self {
            models,
            session: None,
            open: Box::new(|source, device| match source {
                Source::Local(dir) => match zeron_voice::Session::start(dir, device) {
                    Ok(session) => Ok(Box::new(session) as Box<dyn Recording>),
                    Err(_) if zeron_voice::busy() => Err(None),
                    Err(e) => Err(Some(e.to_string())),
                },
                Source::Cloud(config) => match zeron_voice::CloudSession::start(config, device) {
                    Ok(session) => Ok(Box::new(session) as Box<dyn Recording>),
                    Err(_) if zeron_voice::busy() => Err(None),
                    Err(e) => Err(Some(e.to_string())),
                },
            }),
            waiting: None,
            access: Box::new(access),
            asking: None,
            download: None,
            deadline: None,
            listening: None,
            slow: false,
            cloud: false,
            state: json!({"phase":"idle"}),
            fetched: json!({"phase":"idle"}),
            serial: 0,
            meter: Meter::default(),
            levels_changed: false,
        }
    }
    fn dictating(&self) -> bool {
        self.session.is_some() || self.waiting.is_some() || self.asking.is_some()
    }
    fn aim(&mut self, target: &str) {
        if self.dictating() {
            self.state["target"] = json!(target);
        }
    }
    fn needs_poll(&self) -> bool {
        self.dictating() || self.download.is_some()
    }
    fn clear_levels(&mut self) {
        self.meter.reset();
        self.levels_changed = true;
    }
    fn take_levels(&mut self) -> Option<Vec<f32>> {
        std::mem::take(&mut self.levels_changed).then(|| self.meter.newest())
    }
    fn poll_wait(&self) -> Duration {
        const BEAT: Duration = Duration::from_millis(40);
        self.meter
            .until_next(Instant::now())
            .map_or(BEAT, |d| (d + Duration::from_millis(1)).min(BEAT))
    }
    fn cancel(&mut self) {
        self.session = None;
        self.waiting = None;
        self.asking = None;
        self.meter.reset();
        self.deadline = None;
        self.state = json!({"phase":"cancelled", "serial":self.serial});
    }
    fn cancel_download(&self) {
        if let Some(job) = &self.download {
            job.cancel.store(true, Ordering::Release);
        }
    }
    fn stop(&mut self) {
        if self.waiting.take().is_some() || self.asking.take().is_some() {
            self.state = json!({"phase":"cancelled", "serial":self.serial});
            return;
        }
        if let Some(session) = &mut self.session {
            session.finish();
            self.meter.freeze(Instant::now());
            if self.state["phase"] != "late" {
                self.state["phase"] = json!("finalizing");
                self.finalizing();
            }
        }
    }
    fn finalizing(&mut self) {
        let recorded = self.listening.map_or(Duration::ZERO, |at| at.elapsed());
        let (base, per_second) = if self.cloud {
            (120, 1)
        } else if self.slow {
            (30, 3)
        } else {
            (30, 1)
        };
        self.deadline.get_or_insert_with(|| {
            Instant::now() + Duration::from_secs(base) + recorded * per_second
        });
    }
    fn dir(&self, args: &Json) -> Result<PathBuf, String> {
        let models_dir = self
            .models
            .as_ref()
            .ok_or("Zeron's data folder isn't known")?;
        let id = match args["model"].as_str().filter(|id| !id.is_empty()) {
            Some(id) => {
                zeron_voice::models()
                    .into_iter()
                    .find(|m| m.id == id)
                    .ok_or("No such speech model")?
                    .id
            }
            None => zeron_voice::manifest().id,
        };
        Ok(models_dir.join(id))
    }
    fn idle(&self) -> Result<(), String> {
        if self.needs_poll() || zeron_voice::busy() || DOWNLOADING.load(Ordering::Acquire) {
            return Err("Dictation is busy; try again when it finishes".into());
        }
        Ok(())
    }
    fn status(&self) -> Result<Json, String> {
        let models = self
            .models
            .as_ref()
            .ok_or("Zeron's data folder isn't known")?;
        let list: Vec<Json> = zeron_voice::models()
            .into_iter()
            .map(|m| {
                json!({"id":m.id, "name":m.name, "size":m.size(), "languages":m.languages,
                    "installed":m.installed(&models.join(&m.id)),
                    "present":models.join(&m.id).exists(),
                    "memory":m.memory,
                    "marks":m.marks,
                    "clean":m.clean,
                    "slow":m.cpu_slow && cfg!(not(target_os = "macos"))})
            })
            .collect();
        let providers = serde_json::to_value(zeron_voice::cloud::providers()).unwrap_or(Json::Null);
        Ok(json!({
            "models": list,
            "supported": zeron_voice::cpu_supported(),
            "providers": providers,
        }))
    }
    fn start(&mut self, args: &Json) -> Result<Json, String> {
        let cloud = cloud_config(args)?;
        if self.dictating() {
            return Err("Dictation is busy; try again when it finishes".into());
        }
        let source = match cloud {
            Some(config) => {
                self.cloud = true;
                self.slow = false;
                Source::Cloud(config)
            }
            None => {
                let dir = self.dir(args)?;
                if !zeron_voice::cpu_supported() {
                    return Err(zeron_voice::CPU_UNSUPPORTED.into());
                }
                if !zeron_voice::installed(&dir) {
                    return Err("no_model".into());
                }
                self.cloud = false;
                self.slow = zeron_voice::model_for(&dir).is_some_and(|m| m.cpu_slow)
                    && cfg!(not(target_os = "macos"));
                Source::Local(dir)
            }
        };
        let device = args["device"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        match (self.access)() {
            Access::Granted => self.open(source, device)?,
            Access::Asked(answer) => self.asking = Some((answer, source, device)),
            Access::Refused(why) => return Err(why),
        }
        self.listening = None;
        self.clear_levels();
        self.serial += 1;
        self.state = json!({"phase":"starting", "serial":self.serial, "hold":args["hold"], "target":args["target"]});
        if self.asking.is_some() {
            self.state["asking"] = json!(true);
        }
        Ok(self.state.clone())
    }
    fn open(&mut self, source: Source, device: Option<String>) -> Result<(), String> {
        match (self.open)(source.clone(), device.clone()) {
            Ok(session) => self.session = Some(session),
            Err(None) => {
                self.waiting = Some((source, device, Instant::now() + Duration::from_secs(15)))
            }
            Err(Some(e)) => return Err(e),
        }
        Ok(())
    }
    fn download(&mut self, args: &Json) -> Result<Json, String> {
        let dir = self.dir(args)?;
        if !zeron_voice::cpu_supported() {
            return Err(zeron_voice::CPU_UNSUPPORTED.into());
        }
        let (id, total) = zeron_voice::model_for(&dir)
            .map_or_else(Default::default, |m| (m.id.clone(), m.size()));
        if self.download.is_some() {
            return Err("A model is already downloading".into());
        }
        if DOWNLOADING.swap(true, Ordering::AcqRel) {
            return Err("Another window is downloading the model".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tell, events) = mpsc::channel();
        std::thread::spawn(move || {
            let result = zeron_voice::download(&dir, &worker_cancel, |n| {
                let _ = tell.send(Download::Progress(n));
            })
            .map_err(|e| e.to_string());
            DOWNLOADING.store(false, Ordering::Release);
            let _ = tell.send(Download::Done(result));
        });
        self.download = Some(DownloadJob { cancel, events });
        self.fetched = json!({"phase":"downloading", "id":id, "upgrade":args["upgrade"] == true, "bytes":0, "total":total});
        Ok(self.fetched.clone())
    }
    fn remove(&mut self, args: &Json) -> Result<(), String> {
        let dir = self.dir(args)?;
        self.idle()?;
        zeron_voice::unload(&dir);
        if dir.exists() {
            std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        }
        self.state = json!({"phase":"idle"});
        Ok(())
    }
    fn poll(&mut self) {
        if let Some((answer, source, device)) = self.asking.take() {
            match answer.try_recv() {
                Ok(true) => {
                    if let Err(e) = self.open(source, device) {
                        self.state["phase"] = json!("failed");
                        self.state["error"] = json!(e);
                    }
                }
                Ok(false) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.state["phase"] = json!("failed");
                    self.state["error"] = json!(REFUSED);
                }
                Err(mpsc::TryRecvError::Empty) => self.asking = Some((answer, source, device)),
            }
        }
        if let Some((source, device, until)) = self.waiting.take() {
            match (self.open)(source.clone(), device.clone()) {
                Ok(session) => self.session = Some(session),
                Err(None) if Instant::now() < until => self.waiting = Some((source, device, until)),
                Err(e) => {
                    self.state["phase"] = json!("failed");
                    self.state["error"] = json!(e.unwrap_or_else(|| {
                        "Dictation is still finishing the last recording. Try again in a moment."
                            .into()
                    }));
                }
            }
        }
        let mut done = None;
        if let Some(job) = &self.download {
            while let Ok(event) = job.events.try_recv() {
                match event {
                    Download::Progress(n) => self.fetched["bytes"] = json!(n),
                    Download::Done(result) => done = Some(result),
                }
            }
        }
        if let Some(result) = done {
            let cancelled = self
                .download
                .take()
                .is_some_and(|job| job.cancel.load(Ordering::Acquire));
            match result {
                _ if cancelled => self.fetched["phase"] = json!("cancelled"),
                Ok(()) => self.fetched["phase"] = json!("ready"),
                Err(e) => {
                    self.fetched["phase"] = json!("download_failed");
                    self.fetched["error"] = json!(e);
                }
            }
        }
        let mut ended = false;
        let mut due = false;
        if let Some(session) = &mut self.session {
            while let Some(event) = session.poll() {
                match event {
                    zeron_voice::Event::Listening => {
                        if self.deadline.is_none() {
                            self.listening = Some(Instant::now());
                            self.state["phase"] = json!("listening");
                            self.meter.start(Instant::now());
                            session.take_level();
                        }
                    }
                    zeron_voice::Event::Finalizing if self.state["phase"] != "late" => {
                        self.state["phase"] = json!("finalizing");
                        self.meter.freeze(Instant::now());
                        due = true;
                    }
                    zeron_voice::Event::Finalizing => {}
                    zeron_voice::Event::Final(text) => {
                        self.state["phase"] = json!("final");
                        self.state["text"] = json!(text);
                        ended = true;
                    }
                    zeron_voice::Event::Failed(error) => {
                        self.state["phase"] = json!("failed");
                        self.state["error"] = json!(error);
                        ended = true;
                    }
                }
            }
            if !ended && self.meter.record(Instant::now(), session.take_level()) {
                self.levels_changed = true;
            }
        }
        if due {
            self.finalizing();
        }
        if !ended && self.deadline.is_some_and(|end| Instant::now() >= end) {
            self.deadline = None;
            self.state["phase"] = json!("late");
        }
        if ended {
            self.session = None;
            self.deadline = None;
            self.meter.reset();
        }
    }
}

struct EditorLease {
    editor: zgx::widgets::EditorHandle,
}
impl EditorLease {
    fn new(editor: zgx::widgets::EditorHandle) -> Option<Self> {
        if editor.is_read_only() || editor.editor.borrow().preedit().is_some() {
            return None;
        }
        Some(Self { editor })
    }
    fn valid(&self) -> bool {
        !self.editor.is_read_only()
    }
}
fn composing(editor: Option<&zgx::widgets::EditorHandle>) -> Value {
    Value::Bool(editor.is_some_and(|e| e.editor.borrow().preedit().is_some()))
}

struct Dictation {
    service: RefCell<Service>,
    lease: RefCell<Option<EditorLease>>,
    shared: zgx_script::Shared,
    fetched: zgx_script::Shared,
    levels: zgx_script::Shared,
    wake: zgx::task::LatestSender<()>,
}
impl Dictation {
    fn publish(&self) {
        let now = json_value(&self.service.borrow().state);
        if self.shared.signal().with_untracked(Value::clone) != now {
            self.shared.set(now);
        }
        let fetched = json_value(&self.service.borrow().fetched);
        if self.fetched.signal().with_untracked(Value::clone) != fetched {
            self.fetched.set(fetched);
        }
        let levels = self.service.borrow_mut().take_levels();
        if let Some(levels) = levels {
            self.levels.set(levels_value(&levels));
        }
    }
}

fn levels_value(levels: &[f32]) -> Value {
    let rounded: Vec<f64> = levels
        .iter()
        .map(|a| (f64::from(*a) * 1000.0).round() / 1000.0)
        .collect();
    json_value(&json!(rounded))
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    let (wake, mut work) = zgx::task::latest::<()>();
    let models = crate::engine::data_dir().map(|d| d.join("models"));
    static RETIRED: std::sync::Once = std::sync::Once::new();
    if let Some(models) = models.clone() {
        RETIRED.call_once(|| {
            std::thread::spawn(move || zeron_voice::retire_old_models(&models));
        });
    }

    let me = Rc::new(Dictation {
        shared: host.shared("dictation", json_value(&json!({"phase":"idle"}))),
        fetched: host.shared("dictation_download", json_value(&json!({"phase":"idle"}))),
        levels: host.shared("dictation_levels", json_value(&json!([]))),
        service: RefCell::new(Service::new(models)),
        lease: RefCell::default(),
        wake,
    });
    let weak = Rc::downgrade(&me);
    host.async_action("dictation.call", move |asked: Value| {
        let weak = weak.clone();
        async move {
            let me = weak.upgrade().ok_or("The window closed")?;
            let args = value_json(&asked);
            let result = match args["op"].as_str() {
                Some("inputs") => {
                    let inputs = off_thread(zeron_voice::input_devices)
                        .await
                        .ok_or("Could not list microphones")?;
                    let list: Vec<_> = inputs
                        .into_iter()
                        .map(|d| json!({"id":d.id, "name":d.name}))
                        .collect();
                    return Ok(json_value(&json!(list)));
                }
                Some("status") => me.service.borrow().status()?,
                Some("start") => me.service.borrow_mut().start(&args)?,
                Some("download") => me.service.borrow_mut().download(&args)?,
                Some("remove") => {
                    me.service.borrow_mut().remove(&args)?;
                    Json::Null
                }
                Some("use") => {
                    let dir = me.service.borrow().dir(&args)?;
                    zeron_voice::use_model(&dir);
                    Json::Null
                }
                Some("keep") => {
                    let seconds = args["seconds"].as_i64().unwrap_or(300);
                    zeron_voice::keep_ready(u64::try_from(seconds).ok().map(Duration::from_secs));
                    Json::Null
                }
                Some("clean") => {
                    zeron_voice::leave_out_hesitations(args["on"].as_bool().unwrap_or(false));
                    Json::Null
                }
                Some("stop") => {
                    me.service.borrow_mut().stop();
                    Json::Null
                }
                Some("cancel") => {
                    me.lease.borrow_mut().take();
                    me.service.borrow_mut().cancel();
                    Json::Null
                }
                Some("cancel_download") => {
                    me.service.borrow().cancel_download();
                    Json::Null
                }
                _ => return Err("Unknown dictation operation".to_string()),
            };
            me.wake.send(());
            me.publish();
            Ok(json_value(&result))
        }
    });
    let weak = Rc::downgrade(&me);
    let ui = cx.ui.downgrade();
    host.action("dictation.guard", move |asked: Value| {
        let Some(me) = weak.upgrade() else { return };
        let lease = ui
            .upgrade()
            .and_then(|ui| ui.focused_editor())
            .and_then(EditorLease::new);
        if lease.is_none() {
            me.service.borrow_mut().cancel();
        } else if let Some(target) = value_json(&asked)["target"].as_str() {
            me.service.borrow_mut().aim(target);
        }
        *me.lease.borrow_mut() = lease;
        me.publish();
    });
    let weak = Rc::downgrade(&me);
    host.function("dictation.composing", move |_| {
        let me = weak.upgrade();
        let lease = me.as_ref().map(|me| me.lease.borrow());
        composing(lease.as_ref().and_then(|l| l.as_ref()).map(|l| &l.editor))
    });
    cx.tasks.spawn(async move {
        while work.recv().await.is_some() {
            while me.service.borrow().needs_poll() {
                if me.lease.borrow().as_ref().is_some_and(|l| !l.valid()) {
                    me.lease.borrow_mut().take();
                    me.service.borrow_mut().cancel();
                }
                me.service.borrow_mut().poll();
                me.publish();
                let wait = me.service.borrow().poll_wait();
                zgx::timer::sleep(wait).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::VecDeque};
    use zeron_voice::Event;
    struct Fake {
        events: Rc<RefCell<VecDeque<Event>>>,
        cancelled: Rc<Cell<bool>>,
        stopped: Rc<Cell<bool>>,
        level: Rc<Cell<f32>>,
    }
    impl Recording for Fake {
        fn poll(&mut self) -> Option<Event> {
            self.events.borrow_mut().pop_front()
        }
        fn finish(&mut self) {
            self.stopped.set(true);
        }
        fn take_level(&self) -> f32 {
            self.level.replace(0.0)
        }
    }
    impl Drop for Fake {
        fn drop(&mut self) {
            self.cancelled.set(true);
        }
    }
    fn service() -> (
        Service,
        Rc<RefCell<VecDeque<Event>>>,
        Rc<Cell<bool>>,
        Rc<Cell<bool>>,
    ) {
        let events = Rc::new(RefCell::new(VecDeque::new()));
        let cancelled = Rc::new(Cell::new(false));
        let stopped = Rc::new(Cell::new(false));
        let mut s = Service::new(None);
        s.serial = 7;
        s.state = json!({"phase":"starting", "serial":7});
        s.session = Some(Box::new(Fake {
            events: events.clone(),
            cancelled: cancelled.clone(),
            stopped: stopped.clone(),
            level: Rc::default(),
        }));
        (s, events, cancelled, stopped)
    }
    fn metered() -> (Service, Rc<RefCell<VecDeque<Event>>>, Rc<Cell<f32>>) {
        let events = Rc::new(RefCell::new(VecDeque::new()));
        let level = Rc::new(Cell::new(0.0));
        let mut s = Service::new(None);
        s.state = json!({"phase":"starting", "serial":1});
        s.session = Some(Box::new(Fake {
            events: events.clone(),
            cancelled: Rc::default(),
            stopped: Rc::default(),
            level: level.clone(),
        }));
        (s, events, level)
    }
    #[test]
    fn dictation_levels_follow_the_microphone_at_slot_rate_while_listening() {
        let (mut s, events, level) = metered();
        level.set(0.3);
        s.poll();
        assert_eq!(s.take_levels(), None);
        assert_eq!(s.poll_wait(), Duration::from_millis(40));
        events.borrow_mut().push_back(Event::Listening);
        s.poll();
        assert_eq!(s.take_levels(), Some(vec![0.0]));
        level.set(0.1);
        s.poll();
        assert_eq!(s.take_levels(), None);
        let wait = s.poll_wait();
        assert!(
            wait <= Duration::from_millis(61) && wait > Duration::ZERO,
            "{wait:?}"
        );
        std::thread::sleep(meter::STEP);
        s.poll();
        let bars = s.take_levels().unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0], meter::normalize(0.1));
        events.borrow_mut().push_back(Event::Finalizing);
        s.poll();
        let _ = s.take_levels();
        level.set(0.5);
        std::thread::sleep(meter::STEP);
        s.poll();
        assert_eq!(s.take_levels(), None);
        assert_eq!(s.poll_wait(), Duration::from_millis(40));
    }
    #[test]
    fn dictation_cancel_stops_capture_and_publishes_no_stale_text() {
        let (mut s, events, cancelled, _) = service();
        events.borrow_mut().push_back(Event::Listening);
        s.poll();
        assert_eq!(s.state["phase"], "listening");
        s.cancel();
        assert!(cancelled.get());
        events
            .borrow_mut()
            .push_back(Event::Final("private".into()));
        s.poll();
        assert!(s.state["text"].is_null());
    }
    #[test]
    fn dictation_stop_waits_for_final_and_late_words_still_land() {
        let (mut s, events, cancelled, stopped) = service();
        s.stop();
        assert!(stopped.get());
        assert!(!cancelled.get());
        assert_eq!(s.state["phase"], "finalizing");
        events.borrow_mut().push_back(Event::Final("hola".into()));
        s.poll();
        assert_eq!(s.state["text"], "hola");
        assert!(s.session.is_none());
        let (mut s, _, _, _) = service();
        s.listening = Some(Instant::now() - Duration::from_secs(60));
        s.slow = true;
        s.stop();
        let due = s.deadline.unwrap() - Instant::now();
        assert!(
            due > Duration::from_secs(205) && due < Duration::from_secs(211),
            "{due:?}"
        );
        let (mut s, events, cancelled, _) = service();
        s.stop();
        s.deadline = Some(Instant::now());
        s.poll();
        assert!(!cancelled.get());
        assert_eq!(s.state["phase"], "late");
        assert!(s.state["error"].is_null());
        assert!(s.session.is_some());
        s.stop();
        assert_eq!(s.state["phase"], "late");
        events
            .borrow_mut()
            .push_back(Event::Final("late words".into()));
        s.poll();
        assert_eq!(s.state["phase"], "final");
        assert_eq!(s.state["text"], "late words");
    }
    #[test]
    fn dictation_download_cancelled_ends_once_its_files_are_gone() {
        let mut s = Service::new(None);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tell, events) = mpsc::channel();
        s.download = Some(DownloadJob {
            cancel: cancel.clone(),
            events,
        });
        s.fetched = json!({"phase":"downloading", "bytes":0, "total":1});
        s.cancel();
        assert!(
            !cancel.load(Ordering::Acquire),
            "cancelling a dictation leaves the download"
        );
        s.cancel_download();
        assert!(cancel.load(Ordering::Acquire));
        s.poll();
        assert_eq!(s.fetched["phase"], "downloading");
        tell.send(Download::Done(Err("Download cancelled".into())))
            .unwrap();
        s.poll();
        assert_eq!(s.fetched["phase"], "cancelled");
        assert!(s.download.is_none());
    }
    #[test]
    fn dictation_with_an_installed_model_works_while_another_downloads() {
        if !zeron_voice::cpu_supported() {
            return;
        }
        let root = downloaded();
        let (mut s, _, events) = asked(&root, true, Duration::ZERO);
        s.access = Box::new(|| Access::Granted);
        let (tell, progress) = mpsc::channel();
        s.download = Some(DownloadJob {
            cancel: Arc::default(),
            events: progress,
        });
        s.fetched = json!({"phase":"downloading", "bytes":0, "total":9});
        assert_eq!(s.start(&json!({})).unwrap()["phase"], "starting");
        assert!(s.download(&json!({})).is_err());
        tell.send(Download::Progress(5)).unwrap();
        events.borrow_mut().push_back(Event::Listening);
        s.poll();
        assert_eq!(s.state["phase"], "listening");
        assert_eq!(s.fetched["bytes"], 5);
        tell.send(Download::Done(Ok(()))).unwrap();
        events.borrow_mut().push_back(Event::Final("hola".into()));
        s.poll();
        assert_eq!(s.state["text"], "hola");
        assert_eq!(s.fetched["phase"], "ready");
        assert!(!s.needs_poll());
    }
    fn downloaded() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let m = zeron_voice::manifest();
        let dir = root.path().join(&m.id);
        std::fs::create_dir_all(&dir).unwrap();
        for f in &m.files {
            std::fs::File::create(dir.join(&f.name))
                .unwrap()
                .set_len(f.size)
                .unwrap();
        }
        std::fs::write(dir.join("verified"), m.marker()).unwrap();
        root
    }
    fn asked(
        root: &tempfile::TempDir,
        answer: bool,
        after: Duration,
    ) -> (Service, Rc<Cell<u32>>, Rc<RefCell<VecDeque<Event>>>) {
        let opened = Rc::new(Cell::new(0));
        let events = Rc::new(RefCell::new(VecDeque::new()));
        let mut s = Service::new(Some(root.path().to_owned()));
        let (counted, queued) = (opened.clone(), events.clone());
        s.open = Box::new(move |_, _| {
            counted.set(counted.get() + 1);
            Ok(Box::new(Fake {
                events: queued.clone(),
                cancelled: Rc::default(),
                stopped: Rc::default(),
                level: Rc::default(),
            }) as Box<dyn Recording>)
        });
        s.access = Box::new(move || {
            let (tell, answered) = mpsc::channel();
            std::thread::spawn(move || {
                std::thread::sleep(after);
                let _ = tell.send(answer);
            });
            Access::Asked(answered)
        });
        (s, opened, events)
    }
    #[test]
    fn dictation_first_use_waits_for_the_microphone_prompt_instead_of_failing() {
        let root = downloaded();
        let (mut s, opened, events) = asked(&root, true, Duration::from_millis(300));
        let started = s.start(&json!({})).unwrap();
        assert_eq!(started["phase"], "starting");
        assert_eq!(started["asking"], true);
        s.aim("field-1");
        let asked_at = Instant::now();
        while opened.get() == 0 && asked_at.elapsed() < Duration::from_secs(5) {
            s.poll();
            assert_eq!(s.state["phase"], "starting", "no error while macOS asks");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(opened.get(), 1);
        events.borrow_mut().push_back(Event::Listening);
        s.poll();
        assert_eq!(s.state["phase"], "listening");
        assert_eq!(s.state["target"], "field-1");
        let (mut s, opened, _) = asked(&root, false, Duration::from_millis(50));
        s.start(&json!({})).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        s.poll();
        assert_eq!(s.state["phase"], "failed");
        assert!(
            s.state["error"]
                .as_str()
                .unwrap()
                .contains("System Settings")
        );
        assert_eq!(opened.get(), 0);
        assert!(!s.needs_poll());
        let (mut s, opened, _) = asked(&root, true, Duration::from_millis(50));
        s.start(&json!({})).unwrap();
        s.stop();
        assert_eq!(s.state["phase"], "cancelled");
        std::thread::sleep(Duration::from_millis(150));
        s.poll();
        assert_eq!(opened.get(), 0);
        assert_eq!(s.state["phase"], "cancelled");
    }
    #[test]
    fn dictation_pressed_while_the_last_one_finishes_waits_instead_of_failing() {
        let root = downloaded();
        let tries = Rc::new(Cell::new(0));
        let events = Rc::new(RefCell::new(VecDeque::new()));
        let mut s = Service::new(Some(root.path().to_owned()));
        s.access = Box::new(|| Access::Granted);
        let (counted, queued) = (tries.clone(), events.clone());
        s.open = Box::new(move |_, _| {
            counted.set(counted.get() + 1);
            if counted.get() <= 3 {
                return Err(None);
            }
            Ok(Box::new(Fake {
                events: queued.clone(),
                cancelled: Rc::default(),
                stopped: Rc::default(),
                level: Rc::default(),
            }) as Box<dyn Recording>)
        });
        assert_eq!(s.start(&json!({})).unwrap()["phase"], "starting");
        s.poll();
        s.poll();
        assert_eq!(s.state["phase"], "starting");
        assert!(s.session.is_none());
        s.poll();
        assert!(s.session.is_some());
        events.borrow_mut().push_back(Event::Listening);
        s.poll();
        assert_eq!(s.state["phase"], "listening");
        let mut s = Service::new(Some(root.path().to_owned()));
        s.access = Box::new(|| Access::Granted);
        s.open = Box::new(|_, _| Err(None));
        s.start(&json!({})).unwrap();
        s.stop();
        assert_eq!(s.state["phase"], "cancelled");
        assert!(!s.needs_poll());
    }
    #[test]
    fn dictation_without_a_data_folder_says_so_and_never_panics() {
        let mut s = Service::new(None);
        assert!(s.status().is_err());
        assert!(s.start(&json!({})).is_err());
        assert!(s.download(&json!({})).is_err());
        assert!(s.remove(&json!({})).is_err());
    }
    #[test]
    fn dictation_without_the_model_asks_for_it_before_touching_the_microphone() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Service::new(Some(dir.path().to_owned()));
        assert_eq!(s.status().unwrap()["models"][0]["installed"], false);
        let refused = if zeron_voice::cpu_supported() {
            "no_model"
        } else {
            zeron_voice::CPU_UNSUPPORTED
        };
        assert_eq!(s.start(&json!({})).unwrap_err(), refused);
        assert!(s.session.is_none());
    }
    fn fixture() -> (zgx_script::testing::TestApp, Rc<RefCell<Vec<String>>>) {
        let ops = Rc::new(RefCell::new(Vec::<String>::new()));
        let asked = ops.clone();
        let editor = Rc::new(RefCell::new(None::<zgx::widgets::EditorHandle>));
        let leased = editor.clone();
        let mut app = zgx_script::testing::TestApp::new(move |r| {
            let host = zgx_script::ScriptHost::new(
                r,
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui/dictation_fixture.luau"),
            );
            let shared = host.shared("dictation", json_value(&json!({"phase":"idle"})));
            host.async_action("dictation.call", move |args: Value| {
                let args = value_json(&args);
                let op = args["op"].as_str().unwrap_or("").to_owned();
                if !["keep", "use", "clean"].contains(&op.as_str()) {
                    asked.borrow_mut().push(op.clone());
                }
                let state = match op.as_str() {
                    "start" => json!({"phase":"listening", "serial":0, "hold":args["hold"], "target":"main"}),
                    "stop" => json!({"phase":"finalizing", "serial":0, "target":"main"}),
                    _ => json!({"phase":"cancelled", "serial":0}),
                };
                shared.set(json_value(&state));
                async move { Ok::<_, String>(json_value(&state)) }
            });
            host.action("dictation.guard", |_: Value| {});
            host.function("dictation.composing", move |_| {
                composing(leased.borrow().as_ref())
            });
            host
        });
        app.ui.scene.borrow_mut().resize(960., 700.);
        app.frames(30);
        app.click("role:textbox \"Message\"");
        *editor.borrow_mut() = app.ui.focused_editor();
        (app, ops)
    }
    #[test]
    fn dictation_shortcut_key_held_past_its_modifier_never_types_over_the_words() {
        use zgx::input::{InputEvent, Modifiers};
        let (mut app, ops) = fixture();
        app.click("role:textbox \"Message\"");
        let (d, chord) = zgx_script::driver::parse_keys("cmd+d").unwrap();
        let press = |app: &mut zgx_script::testing::TestApp, modifiers: Modifiers, repeat: bool| {
            zgx::input::set_held_modifiers(&app.ui.runtime, modifiers);
            if modifiers == chord {
                assert!(app.host.run_command("shell.dictate"));
            } else {
                let result = app.ui.dispatch(InputEvent::KeyDown {
                    key: d.clone(),
                    modifiers,
                    repeat,
                });
                if !result.default_prevented && !modifiers.control && !modifiers.meta {
                    app.ui.dispatch(InputEvent::Text("d".into()));
                }
            }
            app.settle();
            app.frames(2);
        };
        press(&mut app, chord, false);
        press(&mut app, chord, true);
        std::thread::sleep(Duration::from_millis(350));
        zgx::input::set_held_modifiers(&app.ui.runtime, Modifiers::default());
        app.settle();
        app.frames(2);
        for _ in 0..3 {
            press(&mut app, Modifiers::default(), true);
        }
        app.ui.dispatch(InputEvent::KeyUp {
            key: d.clone(),
            modifiers: Modifiers::default(),
        });
        app.settle();
        app.host.run_command("final");
        app.settle();
        app.frames(5);
        assert_eq!(app.error(), None);
        assert_eq!(*ops.borrow(), ["start", "stop", "cancel"]);
        let editor = app.ui.focused_editor().unwrap();
        assert_eq!(editor.editor.borrow().text().as_ref(), "你好 🌎");
        press(&mut app, Modifiers::default(), false);
        assert_eq!(editor.editor.borrow().text().as_ref(), "你好 🌎d");
    }
    #[test]
    fn dictation_overdue_is_still_under_way_and_its_words_land() {
        let (mut app, ops) = fixture();
        assert!(app.host.run_command("begin"));
        app.settle();
        app.host.run_command("late");
        app.settle();
        app.frames(5);
        assert_eq!(app.error(), None);
        assert!(app.shown("#voice-wave"));
        let toasts = format!(
            "{:?}",
            app.host
                .states()
                .into_iter()
                .find(|(k, _)| k.ends_with("ds_toasts"))
        );
        assert!(toasts.contains("Still transcribing"), "{toasts}");
        assert!(!toasts.contains("Dictation stopped"), "{toasts}");
        assert!(app.host.run_command("shell.dictate"));
        app.settle();
        assert!(
            !ops.borrow().iter().any(|op| op == "start"),
            "{:?}",
            ops.borrow()
        );
        app.host.run_command("final");
        app.settle();
        app.frames(3);
        let editor = app.ui.focused_editor().unwrap();
        assert_eq!(editor.editor.borrow().text().as_ref(), "你好 🌎");
        assert!(app.host.run_command("begin"));
        app.settle();
        app.host.run_command("late");
        app.settle();
        ops.borrow_mut().clear();
        app.host.run_command("cancel");
        app.settle();
        assert_eq!(*ops.borrow(), ["cancel"]);
    }
    #[test]
    fn dictation_typing_on_puts_the_words_at_the_caret_and_another_chat_drops_them() {
        let (mut app, _) = fixture();
        app.type_text("role:textbox \"Message\"", "Hello ");
        let editor = app.ui.focused_editor().unwrap();
        let lease = EditorLease::new(editor.clone()).unwrap();
        let text = |e: &zgx::widgets::EditorHandle| e.editor.borrow().text().to_string();
        assert!(app.host.run_command("begin"));
        app.settle();
        app.ui
            .dispatch(zgx::input::InputEvent::Text("there".into()));
        editor.set_composition("正在", None, &[]);
        editor.set_composition("", None, &[]);
        app.settle();
        assert!(lease.valid());
        editor.set_selection(5, 5);
        app.host.run_command("final");
        app.settle();
        app.frames(3);
        assert_eq!(app.error(), None);
        assert_eq!(text(&editor), "Hello你好 🌎 there");
        app.keys("cmd+z");
        assert_eq!(text(&editor), "Hello there");
        editor.set_selection(11, 11);
        assert!(app.host.run_command("begin"));
        app.settle();
        editor.set_composition("正在", None, &[]);
        app.host.run_command("final");
        app.settle();
        app.frames(3);
        assert_eq!(
            editor
                .editor
                .borrow()
                .preedit()
                .map(|p| p.text.to_string())
                .as_deref(),
            Some("正在")
        );
        assert_eq!(text(&editor), "Hello there");
        app.ui
            .dispatch(zgx::input::InputEvent::ImeCommit("正在".into()));
        app.settle();
        std::thread::sleep(Duration::from_millis(150));
        app.frames(10);
        assert_eq!(text(&editor), "Hello there正在你好 🌎");
        app.keys("cmd+z");
        assert_eq!(text(&editor), "Hello there正在");
        assert!(app.host.run_command("begin"));
        app.settle();
        app.host.run_command("move");
        app.settle();
        app.host.run_command("final");
        app.settle();
        app.frames(3);
        assert_eq!(text(&editor), "Hello there正在");
        editor.set_composition("正在", None, &[]);
        assert!(EditorLease::new(editor.clone()).is_none());
    }
    #[test]
    fn dictation_status_lists_cloud_providers() {
        let dir = tempfile::tempdir().unwrap();
        let s = Service::new(Some(dir.path().to_owned()));
        let status = s.status().unwrap();
        let providers = status["providers"].as_array().unwrap();
        assert!(
            providers
                .iter()
                .any(|p| { p["id"] == "gemini" && p["default_model"] == "gemini-transcribe-1" })
        );
        assert!(
            providers
                .iter()
                .any(|p| { p["id"] == "custom" && p["allow_base_url_edit"] == true })
        );
    }
    #[test]
    fn dictation_cloud_validates_before_touching_the_microphone() {
        let mut s = Service::new(None);
        s.access = Box::new(|| Access::Granted);
        let error = s
            .start(&json!({"cloud": {
                "provider": "gemini",
                "api_key": "",
                "model": "gemini-transcribe-1",
                "base_url": ""
            }}))
            .unwrap_err();
        assert!(error.contains("API key"), "{error}");
        let error = s
            .start(&json!({"cloud": {
                "provider": "custom",
                "api_key": "",
                "model": "",
                "base_url": "http://localhost:8000/v1"
            }}))
            .unwrap_err();
        assert!(error.contains("model"), "{error}");
        assert!(s.session.is_none());
    }
    #[test]
    fn dictation_cloud_starts_without_a_local_model() {
        let mut s = Service::new(None);
        s.access = Box::new(|| Access::Granted);
        let seen = Rc::new(RefCell::new(None::<Source>));
        let captured = seen.clone();
        s.open = Box::new(move |source, _| {
            *captured.borrow_mut() = Some(source);
            Ok(Box::new(Fake {
                events: Rc::default(),
                cancelled: Rc::default(),
                stopped: Rc::default(),
                level: Rc::default(),
            }) as Box<dyn Recording>)
        });
        let started = s
            .start(&json!({"cloud": {
                "provider": "groq",
                "api_key": "gsk-test",
                "model": "whisper-large-v3-turbo",
                "base_url": "https://example.com"
            }}))
            .unwrap();
        assert_eq!(started["phase"], "starting");
        assert!(s.cloud);
        assert!(s.session.is_some());
        match seen.borrow().as_ref().unwrap() {
            Source::Cloud(config) => {
                assert_eq!(config.provider, "groq");
                assert_eq!(config.api_key, "gsk-test");
                assert_eq!(config.model, "whisper-large-v3-turbo");
            }
            Source::Local(_) => panic!("expected a cloud session"),
        }
    }
    #[test]
    fn dictation_cloud_finalizing_waits_for_a_network_response() {
        let (mut s, _, _, _) = service();
        s.cloud = true;
        s.listening = Some(Instant::now() - Duration::from_secs(60));
        s.stop();
        let due = s.deadline.unwrap() - Instant::now();
        assert!(
            due > Duration::from_secs(175) && due < Duration::from_secs(185),
            "{due:?}"
        );
    }
}
