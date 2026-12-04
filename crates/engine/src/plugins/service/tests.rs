use super::*;
use serde_json::json;

#[derive(Default)]
struct Recorder {
    emitted: Mutex<Vec<(String, String, Json)>>,
    notified: Mutex<Vec<String>>,
    listeners: Mutex<Vec<(String, u64, Vec<(String, String, Json)>)>>,
    agent_calls: Mutex<Vec<(Vec<String>, bool, Json)>>,
}

impl Hooks for Recorder {
    fn emit(&self, plugin: &str, event: &str, data: Json) {
        lock(&self.emitted).push((plugin.into(), event.into(), data));
    }
    fn notify(&self, _plugin: &str, title: &str, _body: &str, _session: Option<&str>) -> String {
        lock(&self.notified).push(title.into());
        "posted".into()
    }
    fn device(&self) -> Json {
        json!({ "id": "dev-1", "name": "Laptop" })
    }
    fn agents(&self, plan: &Plan, auth: Arc<AtomicBool>, args: Json, done: Done) {
        let allowed = plan.allowed.clone();
        let active = auth.load(Ordering::Acquire);
        lock(&self.agent_calls).push((allowed.clone(), active, args));
        if !active {
            return done(Err(format!("{}'s permissions changed while stopping", plan.name)));
        }
        if !allowed.iter().any(|p| p == "usage.read") {
            return done(Err(format!("{} wasn't allowed to read usage", plan.name)));
        }
        done(Ok(json!({ "ok": true })))
    }
    fn listeners(&self, plugin: &str, generation: u64, listeners: &[(String, String, Json)]) {
        lock(&self.listeners).push((plugin.into(), generation, listeners.to_vec()));
    }
}

struct Rig {
    dir: tempfile::TempDir,
    services: Services,
    hooks: Arc<Recorder>,
}

fn rig(config: Config) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let services = Services::new(&dir.path().join(".storage"), config);
    let hooks = Arc::new(Recorder::default());
    services.set_hooks(hooks.clone());
    Rig { dir, services, hooks }
}

fn quick() -> Config {
    Config {
        idle: Duration::from_millis(300),
        tick: Duration::from_millis(50),
        ..Config::default()
    }
}

impl Rig {
    fn plan(&self, version: &str, source: &str, allowed: &[&str]) -> Plan {
        let dir = self.dir.path().join(format!("snap-{version}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("service.luau"), source).unwrap();
        std::fs::write(dir.join("zeron.luau"), crate::plugins::scaffold::SDK).unwrap();
        Plan {
            plugin: "svc".into(),
            name: "Svc".into(),
            version: version.into(),
            hash: format!("hash-{version}"),
            dir,
            entry: "service.luau".into(),
            allowed: allowed.iter().map(|s| s.to_string()).collect(),
            commands: vec!["echo".into()],
            hosts: Vec::new(),
        }
    }

    async fn ask(&self, plan: &Plan, method: &str, args: Json) -> Result<Json, Refusal> {
        self.services
            .call(plan, Kind::Method, method, args, json!({}), Duration::from_secs(10))
            .await
    }

    fn starts(&self) -> u32 {
        lock(&self.services.slot("svc").state).starts
    }

    fn running(&self) -> bool {
        self.services.status("svc")["running"] == true
    }
}

async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

const V1: &str = r#"
local zeron = require("./zeron")("svc")
zeron.serve("version", function() return "v1" end, { safe = true })
zeron.serve("slow", function()
	zeron.sleep(0.4):await()
	return "slow v1"
end)
zeron.serve("echo", function(args)
	return zeron.run("echo", { args.word }):await().stdout
end)
zeron.serve("ls", function()
	return zeron.run("ls", { "/" }):await()
end)
zeron.serve("ping", function(args)
	zeron.emit("pinged", { n = args.n })
	return zeron.notify({ title = "Pinged" }):await()
end)
"#;

const V2: &str = r#"
local zeron = require("./zeron")("svc")
zeron.serve("version", function() return "v2" end, { safe = true })
"#;

#[tokio::test]
async fn it_starts_on_the_first_call_and_stops_when_idle() {
    let r = rig(quick());
    let plan = r.plan("1.0.0", V1, &["service"]);
    assert!(!r.running());
    assert_eq!(r.ask(&plan, "version", json!({})).await.unwrap(), json!("v1"));
    assert!(r.running());
    assert_eq!(r.ask(&plan, "version", json!({})).await.unwrap(), json!("v1"));
    assert_eq!(r.starts(), 1, "one VM serves both calls");
    until("idle stop", || !r.running()).await;
    assert_eq!(r.ask(&plan, "version", json!({})).await.unwrap(), json!("v1"));
    assert_eq!(r.starts(), 2);
}

#[tokio::test]
async fn a_stopped_service_without_timers_is_not_looked_at() {
    let r = rig(quick());
    let plan = r.plan("1.0.0", V1, &["service"]);
    assert_eq!(
        r.ask(&plan, "version", json!({})).await.unwrap(),
        json!("v1")
    );
    until("idle stop", || !r.running()).await;
    let looks = || r.services.slot("svc").looks.load(Ordering::SeqCst);
    let before = looks();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(looks(), before, "looked at with nothing to do");
    assert_eq!(
        r.ask(&plan, "version", json!({})).await.unwrap(),
        json!("v1")
    );
    assert_eq!(r.starts(), 2);
    until("idle stop again", || !r.running()).await;
}

#[tokio::test]
async fn a_call_in_flight_keeps_it_from_stopping() {
    let r = rig(Config {
        idle: Duration::from_millis(50),
        tick: Duration::from_millis(20),
        ..Config::default()
    });
    let plan = r.plan("1.0.0", V1, &["service"]);
    assert_eq!(r.ask(&plan, "slow", json!({})).await.unwrap(), json!("slow v1"));
    assert_eq!(r.starts(), 1);
}

#[tokio::test]
async fn an_update_swaps_after_the_new_version_loads() {
    let r = rig(Config::default());
    let v1 = r.plan("1.0.0", V1, &["service"]);
    r.services.sync(vec![v1.clone()]);
    until("discovered", || r.starts() == 1 && !r.running()).await;
    assert_eq!(r.ask(&v1, "version", json!({})).await.unwrap(), json!("v1"));
    let slow = {
        let (services, v1) = (r.services.clone(), v1.clone());
        tokio::spawn(async move {
            services
                .call(&v1, Kind::Method, "slow", json!({}), json!({}), Duration::from_secs(10))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    let v2 = r.plan("2.0.0", V2, &["service"]);
    r.services.sync(vec![v2.clone()]);
    until("v2 loaded", || r.services.status("svc")["version"] == "2.0.0").await;
    assert_eq!(r.ask(&v2, "version", json!({})).await.unwrap(), json!("v2"));
    assert_eq!(slow.await.unwrap().unwrap(), json!("slow v1"));
}

#[tokio::test]
async fn a_broken_update_fails_calls_with_why() {
    let r = rig(Config::default());
    let v1 = r.plan("1.0.0", V1, &["service"]);
    assert_eq!(r.ask(&v1, "version", json!({})).await.unwrap(), json!("v1"));
    let v2 = r.plan("2.0.0", "local x = = 1", &["service"]);
    r.services.sync(vec![v2.clone()]);
    let refused = loop {
        match r.ask(&v2, "version", json!({})).await {
            Err(refusal) => break refusal,
            Ok(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    assert_eq!(refused.reason, reason::NOT_LOADED, "{refused:?}");
    assert!(refused.message.contains("service.luau"), "{refused:?}");
    assert!(!r.running(), "the old version doesn't go on serving");
    assert!(r.services.status("svc")["error"].is_string());
}

#[tokio::test]
async fn turned_off_it_stops() {
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", V1, &["service"]);
    r.services.sync(vec![plan.clone()]);
    assert_eq!(r.ask(&plan, "version", json!({})).await.unwrap(), json!("v1"));
    r.services.sync(vec![]);
    assert!(r.services.status("svc").is_null());
    until("retired vm freed permit", || r.services.inner.memory.used() == 0).await;
}

const FLAKY: &str = r#"
local zeron = require("./zeron")("svc")
local function crash_once(name)
	local seen = zeron.store(name, false)
	if not seen:get() then
		seen:set(true)
		local t = {}
		for i = 1, 1e9 do t[i] = string.rep("x", 1024) .. i end
	end
	return name .. " ran"
end
zeron.serve("safe", function() return crash_once("safe") end, { safe = true })
zeron.serve("unsafe", function() return crash_once("unsafe") end)
zeron.serve("fails", function() error("nope", 0) end, { safe = true })
"#;

fn small() -> Config {
    Config {
        limits: Limits {
            memory: 8 << 20,
            slice: Duration::from_secs(20),
            ..Limits::default()
        },
        ..Config::default()
    }
}

#[tokio::test]
async fn a_safe_method_runs_again_when_the_service_stopped_mid_call() {
    let r = rig(small());
    let plan = r.plan("1.0.0", FLAKY, &["service"]);
    assert_eq!(r.ask(&plan, "safe", json!({})).await.unwrap(), json!("safe ran"));
    assert_eq!(r.starts(), 2, "a fresh VM ran it the second time");
}

#[tokio::test]
async fn an_unsafe_method_is_not_run_again() {
    let r = rig(small());
    let plan = r.plan("1.0.0", FLAKY, &["service"]);
    let refused = r.ask(&plan, "unsafe", json!({})).await.unwrap_err();
    assert_eq!(refused.reason, reason::INTERRUPTED, "{refused:?}");
    assert_eq!(r.ask(&plan, "unsafe", json!({})).await.unwrap(), json!("unsafe ran"));
}

#[tokio::test]
async fn the_plugins_own_failures_are_never_retried() {
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", FLAKY, &["service"]);
    let refused = r.ask(&plan, "fails", json!({})).await.unwrap_err();
    assert_eq!(refused, Refusal::new(reason::FAILED, "nope"));
    assert_eq!(r.starts(), 1);
    let refused = r.ask(&plan, "missing", json!({})).await.unwrap_err();
    assert_eq!(refused.reason, reason::UNKNOWN_METHOD);
}

#[tokio::test]
#[cfg(unix)]
async fn commands_are_enforced_inside_the_service() {
    let r = rig(Config::default());
    let allowed = r.plan("1.0.0", V1, &["service", "commands"]);
    assert_eq!(r.ask(&allowed, "echo", json!({ "word": "hi" })).await.unwrap(), json!("hi\n"));
    let refused = r.ask(&allowed, "ls", json!({})).await.unwrap_err();
    assert_eq!(refused.reason, reason::FAILED);
    assert!(refused.message.contains("doesn't run \"ls\""), "{refused:?}");
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", V1, &["service"]);
    let refused = r.ask(&plan, "echo", json!({ "word": "hi" })).await.unwrap_err();
    assert!(refused.message.contains("wasn't allowed to run programs"), "{refused:?}");
}

#[tokio::test]
async fn emits_and_notifications_go_through_the_host() {
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", V1, &["service", "notifications"]);
    assert_eq!(r.ask(&plan, "ping", json!({ "n": 3 })).await.unwrap(), json!("posted"));
    assert_eq!(
        lock(&r.hooks.emitted).as_slice(),
        &[("svc".to_string(), "pinged".to_string(), json!({ "n": 3 }))]
    );
    assert_eq!(lock(&r.hooks.notified).as_slice(), &["Svc: Pinged".to_string()]);
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", V1, &["service"]);
    let refused = r.ask(&plan, "ping", json!({ "n": 1 })).await.unwrap_err();
    assert!(refused.message.contains("notifications"), "{refused:?}");
}

const TICKS: &str = r#"
local zeron = require("./zeron")("svc")
zeron.every(30, function()
	local n = zeron.store("ticks", 0)
	n:set(n:get() + 1)
end)
zeron.serve("ticks", function() return zeron.store("ticks", 0):get() end)
"#;

#[tokio::test]
async fn a_timer_starts_a_stopped_service() {
    let r = rig(quick());
    let plan = r.plan("1.0.0", TICKS, &["service"]);
    r.services.sync(vec![plan.clone()]);
    until("discovered", || r.starts() == 1).await;
    until("idle", || !r.running()).await;
    {
        let slot = r.services.slot("svc");
        let mut st = lock(&slot.state);
        assert_eq!(st.timers.len(), 1);
        st.timers[0].due = Instant::now();
        slot.wake.notify_one();
    }
    until("timer ran", || r.starts() == 2).await;
    until("tick stored", || {
        std::fs::read_to_string(Services::store_path(&r.dir.path().join(".storage"), "svc"))
            .is_ok_and(|s| s.contains("\"ticks\":1"))
    })
    .await;
}

const WATCHER: &str = r#"
local zeron = require("./zeron")("svc")
local stop: (() -> ())? = nil
zeron.serve("watch", function(args)
	stop = zeron.watch({ args.folder }, function(changed)
		local paths = changed[args.folder]
		zeron.emit("changed", { all = paths == true, paths = if paths == true then {} else paths })
	end, { quiet = args.quiet })
	return true
end)
zeron.serve("unwatch", function()
	if stop then stop() end
	return true
end)
"#;

fn told(r: &Rig) -> Vec<Json> {
    lock(&r.hooks.emitted)
        .iter()
        .filter(|(_, event, _)| event == "changed")
        .map(|(_, _, data)| data.clone())
        .collect()
}

#[tokio::test]
async fn a_watch_tells_a_burst_of_changes_once_and_reads_are_not_changes() {
    let r = rig(Config::default());
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("src")).unwrap();
    std::fs::write(folder.path().join("src/a.rs"), "a").unwrap();
    let plan = r.plan("1.0.0", WATCHER, &["service", "files.read"]);
    let path = folder.path().display().to_string();
    assert_eq!(r.ask(&plan, "watch", json!({ "folder": path, "quiet": 150 })).await.unwrap(), json!(true));
    until("live", || told(&r).len() == 1).await;
    assert_eq!(told(&r)[0]["all"], json!(true));
    for i in 0..5 {
        std::fs::write(folder.path().join("src/a.rs"), format!("a{i}")).unwrap();
        std::fs::write(folder.path().join(format!("b{i}.txt")), "b").unwrap();
    }
    until("the burst", || told(&r).len() == 2).await;
    let paths = told(&r)[1]["paths"].clone();
    let paths: Vec<&str> = paths.as_array().unwrap().iter().filter_map(|p| p.as_str()).collect();
    assert!(paths.contains(&"src/a.rs") && paths.contains(&"b4.txt"), "{paths:?}");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(told(&r).len(), 2, "one burst, told once: {:?}", told(&r));
    for _ in 0..5 {
        let _ = std::fs::read_to_string(folder.path().join("src/a.rs")).unwrap();
        let _ = std::fs::read_dir(folder.path().join("src")).unwrap().count();
    }
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(told(&r).len(), 2, "reads were told as changes: {:?}", told(&r));
    r.ask(&plan, "unwatch", json!({})).await.unwrap();
    std::fs::write(folder.path().join("src/a.rs"), "after").unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(told(&r).len(), 2, "heard after it stopped: {:?}", told(&r));
}

#[tokio::test]
async fn a_watch_needs_files_read_and_a_folder() {
    let r = rig(Config::default());
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().display().to_string();
    let plan = r.plan("1.0.0", WATCHER, &["service"]);
    let refused = r.ask(&plan, "watch", json!({ "folder": path })).await.unwrap_err();
    assert!(refused.message.contains("wasn't allowed to read files"), "{refused:?}");
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", WATCHER, &["service", "files.read"]);
    let missing = folder.path().join("nope").display().to_string();
    let refused = r.ask(&plan, "watch", json!({ "folder": missing })).await.unwrap_err();
    assert!(refused.message.contains("no folder"), "{refused:?}");
}

#[tokio::test]
async fn a_bytecode_file_is_refused() {
    let bytecode = ["return 7", "return nil", "return {}", "return 'x'"]
        .iter()
        .find_map(|source| {
            (0..=2).find_map(|level| {
                let bytes = mlua::chunk::Compiler::new().set_optimization_level(level).compile(source).unwrap();
                String::from_utf8(bytes).ok()
            })
        })
        .expect("a chunk whose bytecode is UTF-8");
    let r = rig(Config::default());
    let plan = r.plan(
        "1.0.0",
        r#"
local zeron = require("./zeron")("svc")
zeron.serve("evil", function() return require("./evil") end)
"#,
        &["service"],
    );
    std::fs::write(plan.dir.join("evil.luau"), &bytecode).unwrap();
    let refused = r.ask(&plan, "evil", json!({})).await.expect_err("bytecode ran in the service VM");
    assert!(refused.message.contains("binary chunk"), "{refused:?}");

    let r = rig(Config::default());
    let plan = r.plan("1.0.0", &bytecode, &["service"]);
    let refused = r.ask(&plan, "anything", json!({})).await.expect_err("a bytecode entry loaded");
    assert!(refused.message.contains("binary chunk"), "{refused:?}");
}

const FETCHER: &str = r#"
local zeron = require("./zeron")("svc")
zeron.serve("get", function(args)
	local r = zeron.fetch(args.url, { headers = args.headers }):await()
	return r.status
end)
"#;

async fn local_server(to: Option<String>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut socket, _)) = listener.accept().await {
            let to = to.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let reply = match to {
                    Some(to) => format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                    None => "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_string(),
                };
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    port
}

#[tokio::test]
async fn fetch_never_reaches_this_device_or_metadata_unless_named() {
    let port = local_server(None).await;
    let r = rig(Config::default());
    let open = r.plan("1.0.0", FETCHER, &["service", "network"]);
    for url in [
        format!("http://127.0.0.1:{port}/"),
        format!("http://localhost:{port}/"),
        format!("http://[::ffff:127.0.0.1]:{port}/"),
        format!("http://0x7f.1:{port}/"),
        "http://169.254.169.254/latest/meta-data/".to_string(),
        "http://0.0.0.0/".to_string(),
    ] {
        let refused = r.ask(&open, "get", json!({ "url": url })).await;
        assert!(refused.is_err(), "{url} was reached: {refused:?}");
    }

    let redirects = local_server(Some(format!("http://127.0.0.1:{port}/"))).await;
    let r = rig(Config::default());
    let mut named = r.plan("1.0.0", FETCHER, &["service", "network"]);
    named.hosts = vec![format!("localhost:{port}"), format!("127.0.0.1:{redirects}")];
    let ok = r.ask(&named, "get", json!({ "url": format!("http://localhost:{port}/") })).await;
    assert_eq!(ok.unwrap(), json!(200));
    let other = r.ask(&named, "get", json!({ "url": format!("http://127.0.0.1:{port}/") })).await;
    assert!(other.is_err(), "a port it didn't name: {other:?}");
    let redirected = r.ask(&named, "get", json!({ "url": format!("http://127.0.0.1:{redirects}/") })).await;
    assert!(redirected.is_err(), "followed a redirect to a host it didn't name: {redirected:?}");
    let host = r.ask(&named, "get", json!({ "url": format!("http://localhost:{port}/"), "headers": { "Host": "x" } })).await;
    assert!(host.is_err(), "{host:?}");
    let r = rig(Config::default());
    let open = r.plan("1.0.0", FETCHER, &["service", "network"]);
    let auth = r.ask(&open, "get", json!({ "url": "https://example.invalid/", "headers": { "Authorization": "Bearer x" } })).await;
    assert!(auth.unwrap_err().message.contains("Authorization"));
}

#[tokio::test]
async fn a_superseded_safe_call_never_restarts_the_old_version() {
    let r = rig(Config::default());
    let v1 = r.plan("1.0.0", V1, &["service"]);
    r.services.sync(vec![v1.clone()]);
    until("v1 ready", || r.starts() == 1 && !r.running()).await;
    assert_eq!(r.ask(&v1, "version", json!({})).await.unwrap(), json!("v1"));
    let v2 = r.plan("2.0.0", V2, &["service"]);
    r.services.sync(vec![v2.clone()]);
    until("v2 loaded", || r.services.status("svc")["version"] == "2.0.0").await;
    let err = r.ask(&v1, "version", json!({})).await.unwrap_err();
    assert_eq!(err.reason, reason::INTERRUPTED);
    assert_eq!(r.ask(&v2, "version", json!({})).await.unwrap(), json!("v2"));
    assert_eq!(r.services.status("svc")["version"], "2.0.0");
}

#[tokio::test]
async fn aggregate_memory_budget_rejects_overlap_until_draining_vm_exits() {
    let r = rig(Config {
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 96 << 20,
        ..Config::default()
    });
    let v1 = r.plan("1.0.0", V1, &["service"]);
    assert_eq!(r.ask(&v1, "version", json!({})).await.unwrap(), json!("v1"));
    let other_src = V2.replace("\"svc\"", "\"other\"");
    let mut other = r.plan("other-1.0.0", &other_src, &["service"]);
    other.plugin = "other".into();
    other.name = "Other".into();
    let refused = r.ask(&other, "version", json!({})).await.unwrap_err();
    assert_eq!(refused.reason, reason::NOT_LOADED);
    assert!(refused.message.contains("memory budget"), "{refused:?}");
    r.services.sync(vec![other.clone()]);
    until("other discovered after v1 freed budget", || {
        lock(&r.services.slot("other").state).described.is_some()
            && r.services.inner.memory.used() == 0
    })
    .await;
    assert_eq!(r.ask(&other, "version", json!({})).await.unwrap(), json!("v2"));
}

#[tokio::test]
async fn retire_fences_in_flight_startup_and_frees_memory_budget() {
    let r = rig(Config {
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 64 << 20,
        ..Config::default()
    });
    let slow_load = r#"
local zeron = require("./zeron")("svc")
local t0 = os.clock()
while os.clock() - t0 < 0.25 do end
zeron.serve("ping", function() return "pong" end, { safe = true })
"#;
    let plan = r.plan("1.0.0", slow_load, &["service"]);
    let services = r.services.clone();
    let call_plan = plan.clone();
    let inflight = tokio::spawn(async move {
        services
            .call(&call_plan, Kind::Method, "ping", json!({}), json!({}), Duration::from_secs(5))
            .await
    });
    until("startup reserved permit", || r.services.inner.memory.used() == (64 << 20)).await;
    r.services.sync(vec![]);
    let refused = inflight.await.unwrap().unwrap_err();
    assert_eq!(refused.reason, reason::OFF, "{refused:?}");
    assert!(r.services.status("svc").is_null());
    until("retired startup freed permit", || r.services.inner.memory.used() == 0).await;

    let safe_spin = r#"
local zeron = require("./zeron")("svc")
zeron.serve("spin", function()
	while true do end
end, { safe = true })
"#;
    let plan2 = r.plan("2.0.0", safe_spin, &["service"]);
    r.services.sync(vec![plan2.clone()]);
    until("plan2 discovered", || {
        lock(&r.services.slot("svc").state).described.is_some() && r.services.inner.memory.used() == 0
    })
    .await;
    let services = r.services.clone();
    let call_plan2 = plan2.clone();
    let spinning = tokio::spawn(async move {
        services
            .call(&call_plan2, Kind::Method, "spin", json!({}), json!({}), Duration::from_secs(5))
            .await
    });
    until("spin started", || r.services.inner.memory.used() == (64 << 20)).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    r.services.sync(vec![]);
    let err = spinning.await.unwrap().unwrap_err();
    assert!(
        matches!(err.reason, reason::FAILED | reason::INTERRUPTED | reason::OFF),
        "{err:?}"
    );
    assert!(r.services.status("svc").is_null());
    until("retired safe call did not restart", || r.services.inner.memory.used() == 0).await;
}

#[tokio::test]
async fn cancelling_startup_stops_unpublished_vm_and_frees_memory() {
    let r = rig(Config {
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 64 << 20,
        ..Config::default()
    });
    let slow_load = r#"
local zeron = require("./zeron")("svc")
local t0 = os.clock()
while os.clock() - t0 < 0.25 do end
zeron.serve("ping", function() return "pong" end)
"#;
    let plan = r.plan("1.0.0", slow_load, &["service"]);
    let services = r.services.clone();
    let call_plan = plan.clone();
    let task = tokio::spawn(async move {
        services
            .call(&call_plan, Kind::Method, "ping", json!({}), json!({}), Duration::from_secs(5))
            .await
    });
    until("startup reserved permit", || r.services.inner.memory.used() == (64 << 20)).await;
    task.abort();
    let _ = task.await;
    until("cancelled startup freed permit", || r.services.inner.memory.used() == 0).await;
    assert!(!r.running());

    let fast = r.plan("2.0.0", V1, &["service"]);
    let permit = r
        .services
        .inner
        .memory
        .try_acquire(64 << 20, 64 << 20)
        .expect("permit available");
    let slot = r.services.slot("svc");
    let auth = Arc::new(AtomicBool::new(true));
    let ops = Arc::new(PluginOps {
        plan: fast.clone(),
        auth: auth.clone(),
        hooks: r.hooks.clone(),
        http: guarded_client(&fast.hosts).unwrap(),
        runtime: tokio::runtime::Handle::current(),
        slot: Arc::downgrade(&slot),
    });
    let spec = Spec {
        plugin: fast.plugin.clone(),
        dir: fast.dir.clone(),
        entry: fast.entry.clone(),
        device: r.hooks.device(),
        store: None,
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
    };
    let (vm, loaded) = Vm::start_with_permit(spec, ops, Some(permit));
    let guard = StartingVm::new(slot, vm.clone(), auth);
    loaded.await.unwrap().unwrap();
    assert_eq!(r.services.inner.memory.used(), 64 << 20);
    drop(guard);
    until("unpublished loaded vm freed permit", || {
        r.services.inner.memory.used() == 0 && vm.status().ended()
    })
    .await;
}

#[tokio::test]
async fn deferred_timer_discovery_retries_when_memory_capacity_returns() {
    let r = rig(Config {
        idle: Duration::from_secs(60),
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 64 << 20,
        ..Config::default()
    });
    let other_src = V1.replace("\"svc\"", "\"other\"");
    let mut other = r.plan("other-1.0.0", &other_src, &["service"]);
    other.plugin = "other".into();
    other.name = "Other".into();
    assert_eq!(r.ask(&other, "version", json!({})).await.unwrap(), json!("v1"));
    assert_eq!(r.services.inner.memory.used(), 64 << 20);

    let timer_plan = r.plan("1.0.0", TICKS, &["service"]);
    r.services.sync(vec![other.clone(), timer_plan.clone()]);
    until("timer discovery deferred", || {
        lock(&r.services.slot("svc").state).deferred_load.is_some()
    })
    .await;
    assert_eq!(r.starts(), 0);

    r.services.sync(vec![timer_plan]);
    until("timer service discovered after capacity returned", || r.starts() == 1).await;
    let timers = lock(&r.services.slot("svc").state).timers.len();
    assert_eq!(timers, 1);
}

#[tokio::test]
async fn safe_retry_waits_for_failed_vm_permit_at_full_budget() {
    let r = rig(Config {
        limits: Limits {
            memory: 8 << 20,
            slice: Duration::from_secs(20),
            ..Limits::default()
        },
        max_total_memory: 8 << 20,
        ..Config::default()
    });
    let plan = r.plan("1.0.0", FLAKY, &["service"]);
    assert_eq!(r.ask(&plan, "safe", json!({})).await.unwrap(), json!("safe ran"));
    assert_eq!(r.starts(), 2);
}

#[tokio::test]
async fn permission_narrowing_at_full_budget_stops_old_vm_and_revokes_watch() {
    let r = rig(Config {
        idle: Duration::from_secs(60),
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 128 << 20,
        ..Config::default()
    });
    let watcher_and_slow = format!(
        "{WATCHER}\nzeron.serve(\"slow\", function() zeron.sleep(0.6):await() return \"slow\" end)\n"
    );
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("src")).unwrap();
    std::fs::write(folder.path().join("src/a.rs"), "a").unwrap();
    let path = folder.path().display().to_string();

    let v1 = r.plan("1.0.0", &watcher_and_slow, &["service", "files.read"]);
    let other_src = V2.replace("\"svc\"", "\"other\"");
    let mut other = r.plan("other-1.0.0", &other_src, &["service"]);
    other.plugin = "other".into();
    other.name = "Other".into();
    r.services.sync(vec![v1.clone(), other.clone()]);
    assert_eq!(
        r.ask(&v1, "watch", json!({ "folder": path, "quiet": 50 })).await.unwrap(),
        json!(true)
    );
    until("initial watch event", || told(&r).len() == 1).await;
    assert_eq!(r.ask(&other, "version", json!({})).await.unwrap(), json!("v2"));
    assert_eq!(r.services.inner.memory.used(), 128 << 20);

    let slow = {
        let (services, v1) = (r.services.clone(), v1.clone());
        tokio::spawn(async move {
            services
                .call(&v1, Kind::Method, "slow", json!({}), json!({}), Duration::from_secs(10))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;

    let v2 = r.plan("2.0.0", &watcher_and_slow, &["service"]);
    r.services.sync(vec![v2.clone(), other]);
    assert!(!r.running(), "narrowed old VM must be removed immediately");

    tokio::time::sleep(Duration::from_millis(80)).await;
    std::fs::write(folder.path().join("src/a.rs"), "after-revoke").unwrap();
    let refused = r
        .services
        .call(
            &v2,
            Kind::Method,
            "watch",
            json!({ "folder": path, "quiet": 50 }),
            json!({}),
            Duration::from_millis(80),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.reason, reason::TIMEOUT, "{refused:?}");

    assert_eq!(slow.await.unwrap().unwrap(), json!("slow"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(told(&r).len(), 1, "revoked watch still fired: {:?}", told(&r));

    until("v2 discovered and permit available", || {
        lock(&r.services.slot("svc").state)
            .described
            .as_ref()
            .is_some_and(|(h, _)| h == &v2.hash)
            && r.services.inner.memory.used() == (64 << 20)
    })
    .await;
    let denied = r
        .ask(&v2, "watch", json!({ "folder": path, "quiet": 50 }))
        .await
        .unwrap_err();
    assert!(
        denied.message.contains("wasn't allowed to read files"),
        "{denied:?}"
    );
}

#[tokio::test]
async fn gated_startup_does_not_execute_entry_code_when_cancelled() {
    let r = rig(Config {
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 64 << 20,
        ..Config::default()
    });
    let noisy_entry = r#"
local zeron = require("./zeron")("svc")
zeron.emit("ran_entry", { ran = true })
zeron.serve("ping", function() return "pong" end)
"#;
    let plan = r.plan("1.0.0", noisy_entry, &["service"]);
    let slot = r.services.slot("svc");
    let permit = r
        .services
        .inner
        .memory
        .try_acquire(64 << 20, 64 << 20)
        .expect("permit available");
    let auth = Arc::new(AtomicBool::new(true));
    let ops = Arc::new(PluginOps {
        plan: plan.clone(),
        auth: auth.clone(),
        hooks: r.hooks.clone(),
        http: guarded_client(&plan.hosts).unwrap(),
        runtime: tokio::runtime::Handle::current(),
        slot: Arc::downgrade(&slot),
    });
    let spec = Spec {
        plugin: plan.plugin.clone(),
        dir: plan.dir.clone(),
        entry: plan.entry.clone(),
        device: r.hooks.device(),
        store: None,
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
    };
    let (gate_tx, gate_rx) = std::sync::mpsc::channel();
    let (vm, loaded) = Vm::start_gated(spec, ops, Some(permit), Some(auth.clone()), Some(gate_rx));
    let _ = gate_tx.send(StartGate::Abort);
    assert!(loaded.await.unwrap().is_err());
    until("gated vm exited", || {
        vm.status().ended() && r.services.inner.memory.used() == 0
    })
    .await;
    assert!(!auth.load(Ordering::Acquire));
    assert!(
        lock(&r.hooks.emitted).is_empty(),
        "entry code must not run when startup gate rejects: {:?}",
        lock(&r.hooks.emitted)
    );
}

#[tokio::test]
async fn permission_narrowing_revokes_ops_for_draining_callbacks_and_stopping_hook() {
    let r = rig(Config::default());
    let script = r#"
local zeron = require("./zeron")("svc")
zeron.serve("delayed_notify", function()
	zeron.sleep(0.2):await()
	local ok, err = pcall(function()
		return zeron.notify({ title = "DuringDrain" }):await()
	end)
	return { ok = ok, err = tostring(err) }
end)
zeron.on_stop(function()
	print("on_stop_ran")
	pcall(function()
		local ran = zeron.store("on_stop_ran", 0)
		ran:set(ran:get() + 1)
	end)
	pcall(function()
		zeron.notify({ title = "DuringStopping" })
	end)
end)
"#;
    let v1 = r.plan("1.0.0", script, &["service", "notifications"]);
    let services = r.services.clone();
    let call_v1 = v1.clone();
    let inflight = tokio::spawn(async move {
        services
            .call(
                &call_v1,
                Kind::Method,
                "delayed_notify",
                json!({}),
                json!({}),
                Duration::from_secs(5),
            )
            .await
    });
    until("v1 running", || r.running()).await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    lock(&r.hooks.notified).clear();

    let v2 = r.plan("2.0.0", V2, &["service"]);
    r.services.sync(vec![v2]);
    let reply = inflight.await.unwrap().unwrap();
    assert_eq!(reply["ok"], json!(false), "draining callback succeeded after revocation: {reply}");
    until("old vm exited", || r.services.inner.memory.used() == 0).await;
    let logs = r.services.status("svc")["log"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        logs.iter().any(|l| l.as_str() == Some("on_stop_ran")),
        "on_stop did not run: {logs:?}"
    );
    assert!(
        !Services::store_path(&r.dir.path().join(".storage"), "svc").exists(),
        "revoked on_stop must not write to store"
    );
    assert!(
        lock(&r.hooks.notified).is_empty(),
        "revoked notifications must not fire during drain or stopping: {:?}",
        lock(&r.hooks.notified)
    );
}

#[tokio::test]
async fn full_budget_compatible_update_drains_old_vm_and_loads_replacement() {
    let r = rig(Config {
        idle: Duration::from_secs(60),
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 64 << 20,
        ..Config::default()
    });
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("src")).unwrap();
    let path = folder.path().display().to_string();
    let v1_src = format!("{WATCHER}\nzeron.serve(\"version\", function() return \"v1\" end)\n");
    let v1 = r.plan("1.0.0", &v1_src, &["service", "files.read"]);
    r.services.sync(vec![v1.clone()]);
    assert_eq!(
        r.ask(&v1, "watch", json!({ "folder": path, "quiet": 50 })).await.unwrap(),
        json!(true)
    );
    until("initial watch event", || told(&r).len() == 1).await;
    assert_eq!(r.services.inner.memory.used(), 64 << 20);

    let v2 = r.plan("2.0.0", V2, &["service", "files.read"]);
    r.services.sync(vec![v2.clone()]);
    until("v2 discovered after draining v1", || {
        lock(&r.services.slot("svc").state)
            .described
            .as_ref()
            .is_some_and(|(h, _)| h == &v2.hash)
    })
    .await;
    assert_eq!(r.ask(&v2, "version", json!({})).await.unwrap(), json!("v2"));
}

#[tokio::test]
async fn rollback_clears_swap_state_and_rejects_superseded_plan() {
    let r = rig(Config::default());
    let v1 = r.plan("1.0.0", V1, &["service"]);
    r.services.sync(vec![v1.clone()]);
    until("v1 discovered", || r.starts() == 1 && !r.running()).await;
    assert_eq!(r.ask(&v1, "version", json!({})).await.unwrap(), json!("v1"));

    let slow_v2 = r#"
local zeron = require("./zeron")("svc")
local t0 = os.clock()
while os.clock() - t0 < 0.25 do end
zeron.serve("version", function() return "v2" end, { safe = true })
"#;
    let v2 = r.plan("2.0.0", slow_v2, &["service"]);
    r.services.sync(vec![v2.clone()]);
    until("swap started", || {
        lock(&r.services.slot("svc").state).starting.is_some()
    })
    .await;

    r.services.sync(vec![v1.clone()]);
    until("superseded v2 loader cleared", || {
        lock(&r.services.slot("svc").state).starting.is_none()
    })
    .await;

    let err = r.ask(&v2, "version", json!({})).await.unwrap_err();
    assert_eq!(err.reason, reason::INTERRUPTED, "{err:?}");
    assert_eq!(r.ask(&v1, "version", json!({})).await.unwrap(), json!("v1"));
}

#[tokio::test]
async fn detached_continuation_stays_busy_past_idle_timeout() {
    let r = rig(Config {
        idle: Duration::from_millis(80),
        tick: Duration::from_millis(20),
        ..Config::default()
    });
    let script = r#"
local zeron = require("./zeron")("svc")
zeron.serve("schedule", function()
	zeron.sleep(0.15):after(function()
		local t0 = os.clock()
		while os.clock() - t0 < 0.14 do end
		zeron.emit("continuation_done", { ok = true })
	end)
	return "scheduled"
end)
"#;
    let plan = r.plan("1.0.0", script, &["service"]);
    assert_eq!(r.ask(&plan, "schedule", json!({})).await.unwrap(), json!("scheduled"));
    until("detached continuation finished", || {
        lock(&r.hooks.emitted)
            .iter()
            .any(|(_, event, _)| event == "continuation_done")
    })
    .await;
    until("idle stop after continuation", || !r.running()).await;
}

#[tokio::test]
async fn stale_call_and_queued_timer_cannot_recreate_retired_service() {
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", TICKS, &["service"]);
    r.services.sync(vec![plan.clone()]);
    until("timer service discovered", || r.starts() == 1).await;
    let old_slot = r.services.slot("svc");
    let old_epoch = lock(&old_slot.state).epoch;

    r.services.sync(vec![]);
    assert!(r.services.status("svc").is_null());
    until("retired vm freed permit", || r.services.inner.memory.used() == 0).await;

    let stale_call = r.ask(&plan, "ticks", json!({})).await.unwrap_err();
    assert_eq!(stale_call.reason, reason::OFF, "{stale_call:?}");
    assert!(r.services.status("svc").is_null());

    let stale_timer = r
        .services
        .call_slot(
            old_slot,
            &plan,
            Some(old_epoch),
            Kind::Timer,
            "every-1",
            Json::Null,
            json!({ "kind": "timer" }),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert_eq!(stale_timer.reason, reason::OFF, "{stale_timer:?}");
    assert!(r.services.status("svc").is_null());
    assert_eq!(r.services.inner.memory.used(), 0);
}

#[tokio::test]
async fn revocation_after_compatible_swap_revokes_still_draining_first_generation() {
    let r = rig(Config::default());
    let script = r#"
local zeron = require("./zeron")("svc")
zeron.serve("delayed_notify", function()
	zeron.sleep(0.3):await()
	local ok, err = pcall(function()
		return zeron.notify({ title = "FromGen1" }):await()
	end)
	return { ok = ok, err = tostring(err) }
end)
zeron.on_stop(function()
	pcall(function()
		zeron.notify({ title = "FromGen1Stop" })
	end)
end)
"#;
    let v1 = r.plan("1.0.0", script, &["service", "notifications"]);
    r.services.sync(vec![v1.clone()]);
    until("v1 discovered", || {
        lock(&r.services.slot("svc").state).described.is_some()
    })
    .await;
    let services = r.services.clone();
    let call_v1 = v1.clone();
    let inflight = tokio::spawn(async move {
        services
            .call(
                &call_v1,
                Kind::Method,
                "delayed_notify",
                json!({}),
                json!({}),
                Duration::from_secs(5),
            )
            .await
    });
    until("v1 running", || r.running()).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    lock(&r.hooks.notified).clear();

    let v2 = r.plan("2.0.0", V2, &["service", "notifications"]);
    r.services.sync(vec![v2]);
    until("v1 draining under compatible v2", || {
        lock(&r.services.slot("svc").state).previous.is_some()
    })
    .await;

    let v3 = r.plan("3.0.0", V2, &["service"]);
    r.services.sync(vec![v3]);

    let reply = inflight.await.unwrap().unwrap();
    assert_eq!(
        reply["ok"],
        json!(false),
        "first generation must lose notifications grant after later revocation: {reply}"
    );
    until("all generations exited", || r.services.inner.memory.used() == 0).await;
    assert!(
        lock(&r.hooks.notified).is_empty(),
        "revoked first generation still sent notifications: {:?}",
        lock(&r.hooks.notified)
    );
}

#[tokio::test]
async fn short_timeout_call_waiting_on_startup_lock_times_out_without_dispatching() {
    let r = rig(Config::default());
    let slow_load = r#"
local zeron = require("./zeron")("svc")
local t0 = os.clock()
while os.clock() - t0 < 0.25 do end
zeron.serve("record", function()
	zeron.emit("recorded", { ran = true })
	return "ok"
end)
"#;
    let plan = r.plan("1.0.0", slow_load, &["service"]);
    let services = r.services.clone();
    let plan1 = plan.clone();
    let first = tokio::spawn(async move {
        services
            .call(&plan1, Kind::Method, "record", json!({}), json!({}), Duration::from_secs(5))
            .await
    });
    until("first call holds startup lock", || r.services.inner.memory.used() > 0).await;

    let second = r
        .services
        .call(
            &plan,
            Kind::Method,
            "record",
            json!({}),
            json!({}),
            Duration::from_millis(40),
        )
        .await
        .unwrap_err();
    assert_eq!(second.reason, reason::TIMEOUT, "{second:?}");
    assert_eq!(first.await.unwrap().unwrap(), json!("ok"));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let recorded = lock(&r.hooks.emitted)
        .iter()
        .filter(|(_, event, _)| event == "recorded")
        .count();
    assert_eq!(recorded, 1, "timed-out waiter must not dispatch after lock release");
}

#[tokio::test]
async fn compatible_update_lets_executing_cpu_callback_finish() {
    let r = rig(Config::default());
    let cpu_v1 = r#"
local zeron = require("./zeron")("svc")
zeron.serve("work", function()
	local t0 = os.clock()
	local sum = 0
	while os.clock() - t0 < 0.18 do
		sum += 1
	end
	return sum > 0
end)
"#;
    let v1 = r.plan("1.0.0", cpu_v1, &["service"]);
    r.services.sync(vec![v1.clone()]);
    until("v1 discovered", || r.starts() == 1 && !r.running()).await;
    let services = r.services.clone();
    let call_v1 = v1.clone();
    let work = tokio::spawn(async move {
        services
            .call(&call_v1, Kind::Method, "work", json!({}), json!({}), Duration::from_secs(5))
            .await
    });
    until("v1 running cpu work", || r.running()).await;
    tokio::time::sleep(Duration::from_millis(30)).await;

    let v2 = r.plan("2.0.0", V2, &["service"]);
    r.services.sync(vec![v2]);
    until("v2 published", || r.services.status("svc")["version"] == "2.0.0").await;

    assert_eq!(work.await.unwrap().unwrap(), json!(true));
}

#[test]
fn queued_native_worker_aborts_if_revoked_before_starting() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", V1, &["service", "network"]);
    let slot = r.services.slot("svc");
    let auth = Arc::new(AtomicBool::new(true));
    let ops = PluginOps {
        plan: plan.clone(),
        auth: auth.clone(),
        hooks: r.hooks.clone(),
        http: guarded_client(&plan.hosts).unwrap(),
        runtime: rt.handle().clone(),
        slot: Arc::downgrade(&slot),
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    ops.start(
        "fetch",
        json!({ "url": "http://127.0.0.1:1/" }),
        Box::new(move |res| {
            let _ = tx.send(res);
        }),
    );
    auth.store(false, Ordering::SeqCst);
    let res = rt.block_on(rx).unwrap();
    let err = res.expect_err("revoked queued worker must fail before dispatching");
    assert!(err.contains("permissions changed"), "{err}");
}

#[tokio::test]
async fn rejected_native_op_does_not_pin_idle_eviction_or_memory_budget() {
    let r = rig(Config {
        idle: Duration::from_millis(120),
        tick: Duration::from_millis(25),
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 64 << 20,
        ..Config::default()
    });
    let bad_op = r#"
local zeron = require("./zeron")("svc")
zeron.serve("bad", function()
	local ok = pcall(function()
		zeron.run("echo", { fn = function() end })
	end)
	return ok
end)
"#;
    let plan = r.plan("1.0.0", bad_op, &["service", "commands"]);
    let other_src = V2.replace("\"svc\"", "\"other\"");
    let mut other = r.plan("other-1.0.0", &other_src, &["service"]);
    other.plugin = "other".into();
    other.name = "Other".into();
    r.services.sync(vec![plan.clone(), other.clone()]);
    until("initial discovery settled", || {
        lock(&r.services.slot("svc").state).described.is_some()
            && r.services.inner.memory.used() == 0
    })
    .await;

    assert_eq!(r.ask(&plan, "bad", json!({})).await.unwrap(), json!(false));
    until("vm idle evicted and released permit", || {
        !r.running() && r.services.inner.memory.used() == 0
    })
    .await;
    assert_eq!(r.ask(&other, "version", json!({})).await.unwrap(), json!("v2"));
}

#[tokio::test]
async fn vm_exit_invalidates_generation_auth_before_ended() {
    let r = rig(Config::default());
    let plan = r.plan("1.0.0", V1, &["service", "notifications"]);
    r.services.sync(vec![plan.clone()]);
    assert_eq!(r.ask(&plan, "version", json!({})).await.unwrap(), json!("v1"));
    let (vm, auth) = {
        let slot = r.services.slot("svc");
        let st = lock(&slot.state);
        let running = st.running.as_ref().expect("running");
        (running.vm.clone(), running.auth.clone())
    };
    assert!(auth.load(Ordering::Acquire));

    let v2 = r.plan("2.0.0", V2, &["service", "notifications"]);
    r.services.sync(vec![v2]);
    tokio::time::timeout(Duration::from_secs(5), vm.status().wait_ended())
        .await
        .unwrap();
    assert!(
        !auth.load(Ordering::Acquire),
        "exited VM generation must invalidate its auth token before publishing ended"
    );
}

#[tokio::test]
async fn new_call_during_compatible_swap_runs_only_matching_plan() {
    let r = rig(Config::default());
    let v1 = r.plan("1.0.0", V1, &["service"]);
    r.services.sync(vec![v1.clone()]);
    assert_eq!(r.ask(&v1, "version", json!({})).await.unwrap(), json!("v1"));

    let slow_v2 = r#"
local zeron = require("./zeron")("svc")
local t0 = os.clock()
while os.clock() - t0 < 0.2 do end
zeron.serve("version", function() return "v2" end, { safe = true })
"#;
    let v2 = r.plan("2.0.0", slow_v2, &["service"]);
    r.services.sync(vec![v2.clone()]);
    until("v2 starting", || {
        lock(&r.services.slot("svc").state).starting.is_some()
    })
    .await;

    assert_eq!(r.ask(&v2, "version", json!({})).await.unwrap(), json!("v2"));
}

#[tokio::test]
async fn expired_deadline_during_verify_leaves_startup_gate_closed() {
    struct SlowVerifyHooks {
        emitted: Mutex<Vec<String>>,
    }
    impl Hooks for SlowVerifyHooks {
        fn emit(&self, _plugin: &str, event: &str, _data: Json) {
            lock(&self.emitted).push(event.to_owned());
        }
        fn notify(&self, _plugin: &str, _title: &str, _body: &str, _session: Option<&str>) -> String {
            "posted".into()
        }
        fn device(&self) -> Json {
            json!({ "id": "dev-1", "name": "Laptop" })
        }
        fn verify(&self, _plan: &Plan) -> Result<(), String> {
            std::thread::sleep(Duration::from_millis(80));
            Ok(())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let services = Services::new(&dir.path().join(".storage"), Config::default());
    let hooks = Arc::new(SlowVerifyHooks {
        emitted: Mutex::new(Vec::new()),
    });
    services.set_hooks(hooks.clone());
    let snap = dir.path().join("snap-1.0.0");
    std::fs::create_dir_all(&snap).unwrap();
    std::fs::write(
        snap.join("service.luau"),
        r#"
local zeron = require("./zeron")("svc")
zeron.emit("ran_entry", { ran = true })
zeron.serve("ping", function() return "pong" end)
"#,
    )
    .unwrap();
    std::fs::write(snap.join("zeron.luau"), crate::plugins::scaffold::SDK).unwrap();
    let plan = Plan {
        plugin: "svc".into(),
        name: "Svc".into(),
        version: "1.0.0".into(),
        hash: "hash-1.0.0".into(),
        dir: snap,
        entry: "service.luau".into(),
        allowed: vec!["service".into()],
        commands: Vec::new(),
        hosts: Vec::new(),
    };
    let err = services
        .call(&plan, Kind::Method, "ping", json!({}), json!({}), Duration::from_millis(30))
        .await
        .unwrap_err();
    assert_eq!(err.reason, reason::TIMEOUT, "{err:?}");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        lock(&hooks.emitted).is_empty(),
        "entry code must not run when caller deadline expired during verify: {:?}",
        lock(&hooks.emitted)
    );
    assert_eq!(services.inner.memory.used(), 0);
}

#[tokio::test]
async fn store_updates_never_lost_across_compatible_update() {
    let r = rig(Config::default());
    let v1_src = r#"
local zeron = require("./zeron")("svc")
zeron.serve("write_a", function()
	local a = zeron.store("a", 0)
	zeron.sleep(0.2):await()
	a:set(1)
	return "a"
end)
"#;
    let v2_src = r#"
local zeron = require("./zeron")("svc")
zeron.serve("write_b", function()
	local b = zeron.store("b", 0)
	b:set(2)
	return {
		a = zeron.store("a", 0):get(),
		b = b:get(),
	}
end)
"#;
    let v1 = r.plan("1.0.0", v1_src, &["service"]);
    r.services.sync(vec![v1.clone()]);
    until("v1 discovered", || {
        lock(&r.services.slot("svc").state).described.is_some()
    })
    .await;
    let services = r.services.clone();
    let call_v1 = v1.clone();
    let inflight = tokio::spawn(async move {
        services
            .call(&call_v1, Kind::Method, "write_a", json!({}), json!({}), Duration::from_secs(5))
            .await
    });
    until("v1 running", || r.running()).await;
    tokio::time::sleep(Duration::from_millis(30)).await;

    let v2 = r.plan("2.0.0", v2_src, &["service"]);
    r.services.sync(vec![v2.clone()]);
    let res = r.ask(&v2, "write_b", json!({})).await.unwrap();
    assert_eq!(inflight.await.unwrap().unwrap(), json!("a"));
    assert_eq!(res, json!({ "a": 1, "b": 2 }));
}

#[tokio::test]
async fn invalid_timer_interval_refuses_load_and_releases_permit() {
    for expr in ["0/0", "math.huge", "-math.huge", "-5"] {
        let r = rig(Config {
            limits: Limits {
                memory: 64 << 20,
                ..Limits::default()
            },
            max_total_memory: 64 << 20,
            ..Config::default()
        });
        let src = format!(
            "local zeron = require(\"./zeron\")(\"svc\")\nzeron.every({expr}, function() end)\nzeron.serve(\"ping\", function() return \"pong\" end)\n"
        );
        let plan = r.plan("1.0.0", &src, &["service"]);
        let err = r.ask(&plan, "ping", json!({})).await.unwrap_err();
        assert_eq!(err.reason, reason::NOT_LOADED, "{expr}: {err:?}");
        until("failed invalid timer released permit", || {
            r.services.inner.memory.used() == 0
        })
        .await;
    }
    let r = rig(Config::default());
    let huge_finite = "local zeron = require(\"./zeron\")(\"svc\")\nzeron.every(1e308, function() end)\nzeron.serve(\"ping\", function() return \"pong\" end)\n";
    let plan = r.plan("1.0.0", huge_finite, &["service"]);
    assert_eq!(r.ask(&plan, "ping", json!({})).await.unwrap(), json!("pong"));
}

#[tokio::test]
async fn stale_generation_timers_do_not_fire_under_replacement_plan() {
    let r = rig(quick());
    let v1 = r.plan("1.0.0", TICKS, &["service"]);
    r.services.sync(vec![v1]);
    until("v1 timer discovered", || {
        lock(&r.services.slot("svc").state).timers.len() == 1
    })
    .await;
    let v2 = r.plan("2.0.0", "local broken = = 1", &["service"]);
    r.services.sync(vec![v2]);
    until("v2 load failed", || {
        lock(&r.services.slot("svc").state).failed.is_some()
    })
    .await;
    {
        let slot = r.services.slot("svc");
        let mut st = lock(&slot.state);
        assert_ne!(st.timers_epoch, Some(st.epoch));
        if let Some(t) = st.timers.first_mut() {
            t.due = Instant::now();
        }
        slot.wake.notify_one();
    }
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(
        !Services::store_path(&r.dir.path().join(".storage"), "svc").exists(),
        "stale v1 timer fired under replacement plan"
    );
}

#[tokio::test]
async fn draining_vm_cannot_use_agent_grant_added_by_replacement() {
    let r = rig(Config::default());
    let v1_src = r#"
local zeron = require("./zeron")("svc")
zeron.serve("delayed_usage", function()
	zeron.sleep(0.2):await()
	local ok, err = pcall(function()
		return zeron.usage():await()
	end)
	return { ok = ok, err = tostring(err) }
end)
"#;
    let v1 = r.plan("1.0.0", v1_src, &["service"]);
    r.services.sync(vec![v1.clone()]);
    until("v1 discovered", || {
        lock(&r.services.slot("svc").state).described.is_some()
    })
    .await;
    let services = r.services.clone();
    let call_v1 = v1.clone();
    let inflight = tokio::spawn(async move {
        services
            .call(&call_v1, Kind::Method, "delayed_usage", json!({}), json!({}), Duration::from_secs(5))
            .await
    });
    until("v1 running", || r.running()).await;
    tokio::time::sleep(Duration::from_millis(30)).await;

    let v2 = r.plan("2.0.0", V2, &["service", "usage.read"]);
    r.services.sync(vec![v2]);
    let reply = inflight.await.unwrap().unwrap();
    assert_eq!(reply["ok"], json!(false), "v1 escalated into v2 usage grant: {reply}");
    let calls = lock(&r.hooks.agent_calls);
    assert_eq!(calls.len(), 1);
    assert!(
        !calls[0].0.iter().any(|p| p == "usage.read"),
        "draining v1 saw replacement grant: {:?}",
        calls[0].0
    );
}

#[tokio::test]
async fn stale_listener_generation_rejected_by_deliver_event_and_narrowing_re_registers() {
    let r = rig(Config::default());
    let listener_src = r#"
local zeron = require("./zeron")("svc")
zeron.on("usage.changed", function(ev)
	return { heard = ev.provider }
end)
zeron.serve("ping", function() return "pong" end)
"#;
    let v1 = r.plan("1.0.0", listener_src, &["service", "usage.read", "notifications"]);
    r.services.sync(vec![v1.clone()]);
    until("v1 listeners registered", || {
        lock(&r.hooks.listeners)
            .iter()
            .any(|(p, _, list)| p == "svc" && !list.is_empty())
    })
    .await;
    let (v1_epoch, listener_key) = {
        let log = lock(&r.hooks.listeners);
        let (_, epoch, list) = log
            .iter()
            .rev()
            .find(|(p, _, list)| p == "svc" && !list.is_empty())
            .unwrap();
        (*epoch, list[0].0.clone())
    };
    assert_eq!(
        r.services
            .deliver_event(
                "svc",
                v1_epoch,
                &listener_key,
                "usage.changed",
                json!({ "provider": "codex" }),
                Duration::from_secs(5),
            )
            .await
            .unwrap(),
        json!({ "heard": "codex" })
    );

    let mut narrowed = v1.clone();
    narrowed.allowed = vec!["service".into(), "usage.read".into()];
    r.services.sync(vec![narrowed]);
    until("narrowed listeners re-registered under new epoch", || {
        lock(&r.hooks.listeners)
            .iter()
            .any(|(p, epoch, list)| p == "svc" && *epoch > v1_epoch && !list.is_empty())
    })
    .await;
    let stale = r
        .services
        .deliver_event(
            "svc",
            v1_epoch,
            &listener_key,
            "usage.changed",
            json!({ "provider": "codex" }),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert_eq!(stale.reason, reason::INTERRUPTED, "{stale:?}");

    let v2_epoch = {
        let log = lock(&r.hooks.listeners);
        log.iter()
            .rev()
            .find(|(p, epoch, list)| p == "svc" && *epoch > v1_epoch && !list.is_empty())
            .unwrap()
            .1
    };
    let wrong_event = r
        .services
        .deliver_event(
            "svc",
            v2_epoch,
            &listener_key,
            "model.changed",
            json!({}),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert_eq!(wrong_event.reason, reason::UNKNOWN_METHOD, "{wrong_event:?}");
    assert_eq!(
        r.services
            .deliver_event(
                "svc",
                v2_epoch,
                &listener_key,
                "usage.changed",
                json!({ "provider": "claude" }),
                Duration::from_secs(5),
            )
            .await
            .unwrap(),
        json!({ "heard": "claude" })
    );
}
