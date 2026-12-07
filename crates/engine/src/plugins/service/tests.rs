use super::*;
use serde_json::json;

#[derive(Default)]
struct Recorder {
    emitted: Mutex<Vec<(String, String, Json)>>,
    notified: Mutex<Vec<String>>,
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
async fn aggregate_memory_budget_caps_live_service_heap() {
    let r = rig(Config {
        limits: Limits {
            memory: 48 << 20,
            ..Limits::default()
        },
        max_total_memory: 64 << 20,
        ..Config::default()
    });
    let retainer = r#"
local zeron = require("./zeron")("svc")
local kept = {}
zeron.serve("retain", function(args)
	local chunk = string.rep("x", 1024 * 1024)
	for i = 1, args.mb do
		kept[#kept + 1] = chunk .. ":" .. tostring(#kept + 1)
	end
	return #kept
end)
zeron.serve("ping", function() return "alive" end)
"#;
    let allocator = r#"
local zeron = require("./zeron")("other")
zeron.serve("version", function() return "v2" end)
zeron.serve("alloc", function(args)
	local buf = {}
	local chunk = string.rep("y", 1024 * 1024)
	for i = 1, args.mb do
		buf[i] = chunk .. ":" .. tostring(i)
	end
	return #buf
end)
"#;
    let svc = r.plan("1.0.0", retainer, &["service"]);
    let mut other = r.plan("other-1.0.0", allocator, &["service"]);
    other.plugin = "other".into();
    other.name = "Other".into();

    assert_eq!(r.ask(&svc, "retain", json!({ "mb": 36 })).await.unwrap(), json!(36));
    let held = r.services.inner.memory_pool.used();
    assert!(held > (30 << 20) && held <= (64 << 20), "unexpected pool usage: {held}");

    assert_eq!(r.ask(&other, "version", json!({})).await.unwrap(), json!("v2"));
    let oom = r.ask(&other, "alloc", json!({ "mb": 40 })).await.unwrap_err();
    assert_eq!(oom.reason, reason::INTERRUPTED, "{oom:?}");
    assert_eq!(r.ask(&svc, "ping", json!({})).await.unwrap(), json!("alive"));
    assert!(r.services.inner.memory_pool.used() <= (64 << 20));

    r.services.shutdown();
    until("pool freed after shutdown", || r.services.inner.memory_pool.used() == 0).await;
}

#[tokio::test]
async fn many_timer_services_coexist_under_aggregate_memory_budget() {
    let r = rig(Config {
        idle: Duration::from_secs(300),
        limits: Limits {
            memory: 64 << 20,
            ..Limits::default()
        },
        max_total_memory: 128 << 20,
        ..Config::default()
    });
    let plans: Vec<Plan> = (1..=6)
        .map(|i| {
            let id = format!("t{i}");
            let src = TICKS.replace("\"svc\"", &format!("\"{id}\""));
            let mut p = r.plan(&format!("{id}-1.0.0"), &src, &["service"]);
            p.plugin = id.clone();
            p.name = id;
            p
        })
        .collect();
    r.services.sync(plans.clone());
    until("all six timer services discovered", || {
        plans
            .iter()
            .all(|p| lock(&r.services.slot(&p.plugin).state).timers.len() == 1)
    })
    .await;
    let used = r.services.inner.memory_pool.used();
    assert!(used > 0 && used < (32 << 20), "idle timer services held too much pool memory: {used}");
    for p in &plans {
        assert_eq!(r.ask(p, "ticks", json!({})).await.unwrap(), json!(0));
    }
}

#[tokio::test]
async fn disable_and_reenable_waits_for_retiring_vm_before_touching_store() {
    let r = rig(Config::default());
    let src = r#"
local zeron = require("./zeron")("svc")
local owner = zeron.store("owner", "none")
local armed = false
zeron.on_stop(function()
	if armed then
		local t0 = os.clock()
		while os.clock() - t0 < 0.15 do end
		owner:set("old")
	end
end)
zeron.serve("arm", function()
	armed = true
	return "armed"
end)
zeron.serve("write_new", function()
	owner:set("new")
	return owner:get()
end)
zeron.serve("read_owner", function()
	return owner:get()
end)
"#;
    let plan = r.plan("1.0.0", src, &["service"]);
    r.services.sync(vec![plan.clone()]);
    until("discovered", || lock(&r.services.slot("svc").state).described.is_some()).await;
    assert_eq!(r.ask(&plan, "arm", json!({})).await.unwrap(), json!("armed"));

    r.services.sync(vec![]);
    r.services.sync(vec![plan.clone()]);
    assert_eq!(r.ask(&plan, "write_new", json!({})).await.unwrap(), json!("new"));
    tokio::time::sleep(Duration::from_millis(250)).await;
    let store_path = Services::store_path(&r.dir.path().join(".storage"), "svc");
    let saved: Json = serde_json::from_str(&std::fs::read_to_string(store_path).unwrap()).unwrap();
    assert_eq!(saved["owner"], json!("new"));
    assert_eq!(r.ask(&plan, "read_owner", json!({})).await.unwrap(), json!("new"));
}

#[tokio::test]
async fn transient_budget_full_is_not_cached_and_preserves_running_version() {
    let r = rig(Config {
        limits: Limits {
            memory: 12 << 20,
            ..Limits::default()
        },
        max_total_memory: 12 << 20,
        ..Config::default()
    });
    let retainer = r#"
local zeron = require("./zeron")("other")
local piece = string.rep("r", 256 * 1024)
local kept = {}
zeron.serve("retain_one", function()
	kept[#kept + 1] = piece .. ":" .. tostring(#kept + 1)
	return #kept
end)
"#;
    let mut other = r.plan("other-1.0.0", retainer, &["service"]);
    other.plugin = "other".into();
    other.name = "Other".into();
    let v1 = r.plan("1.0.0", V1, &["service"]);

    r.services.sync(vec![other.clone()]);
    while r.services.inner.memory_pool.used() <= (11 << 20) + (128 << 10) {
        r.ask(&other, "retain_one", json!({})).await.unwrap();
    }

    let err = r.ask(&v1, "version", json!({})).await.unwrap_err();
    assert_eq!(err.reason, reason::NOT_LOADED, "{err:?}");
    assert!(
        lock(&r.services.slot("svc").state).failed.is_none(),
        "transient budget refusal cached as script failure"
    );

    r.services.sync(vec![v1.clone()]);
    until("peer freed pool", || r.services.inner.memory_pool.used() < (2 << 20)).await;
    assert_eq!(r.ask(&v1, "version", json!({})).await.unwrap(), json!("v1"));

    r.services.sync(vec![v1.clone(), other.clone()]);
    while r.services.inner.memory_pool.used() <= (11 << 20) + (128 << 10) {
        r.ask(&other, "retain_one", json!({})).await.unwrap();
    }
    let v2 = r.plan("2.0.0", V2, &["service"]);
    r.services.sync(vec![v2.clone(), other.clone()]);
    until("swap finished", || !lock(&r.services.slot("svc").state).swapping).await;
    let err = r.ask(&v2, "version", json!({})).await.unwrap_err();
    assert_eq!(err.reason, reason::NOT_LOADED, "{err:?}");
    assert_eq!(r.services.status("svc")["version"], "1.0.0");
    assert!(lock(&r.services.slot("svc").state).failed.is_none());

    r.services.sync(vec![v2.clone()]);
    until("peer freed pool for v2", || r.services.inner.memory_pool.used() < (2 << 20)).await;
    assert_eq!(r.ask(&v2, "version", json!({})).await.unwrap(), json!("v2"));
}
