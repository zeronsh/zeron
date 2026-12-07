use super::*;
use serde_json::json;

#[derive(Default)]
struct Echo {
    emitted: Mutex<Vec<(String, Json)>>,
    logged: Mutex<Vec<String>>,
}

impl Ops for Echo {
    fn start(&self, kind: &str, args: Json, done: Done) {
        let kind = kind.to_owned();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            if args["program"] == "refused" {
                done(Err("not allowed".into()));
            } else {
                done(Ok(json!({ "kind": kind, "args": args })));
            }
        });
    }
    fn emit(&self, event: &str, data: Json) {
        self.emitted.lock().unwrap().push((event.to_owned(), data));
    }
    fn log(&self, line: &str) {
        self.logged.lock().unwrap().push(line.to_owned());
    }
}

fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::write(dir.path().join("zeron.luau"), crate::plugins::scaffold::SDK).unwrap();
    dir
}

fn spec(dir: &Path, limits: Limits) -> Spec {
    Spec {
        plugin: "svc".into(),
        dir: dir.to_path_buf(),
        entry: "service.luau".into(),
        device: json!({ "id": "dev-1", "name": "Laptop" }),
        store: Some(dir.join(".store.json")),
        limits,
        memory_pool: None,
    }
}

async fn start(dir: &Path, limits: Limits) -> (Vm, Result<Described, String>, Arc<Echo>) {
    let ops = Arc::new(Echo::default());
    let (vm, loaded) = Vm::start(spec(dir, limits), ops.clone());
    let described = loaded.await.unwrap_or_else(|_| Err("crashed".into()));
    (vm, described, ops)
}

async fn ask(vm: &Vm, name: &str, args: Json) -> Result<Reply, &'static str> {
    tokio::time::timeout(Duration::from_secs(10), vm.call(Kind::Method, name, args, json!({})))
        .await
        .map_err(|_| "timed out")?
        .map_err(|_| "ended")
}

const SERVICE: &str = r#"
local zeron = require("./zeron")("svc")
local util = require("./lib/util")

zeron.serve("add", function(args)
	return { sum = args.a + args.b, device = zeron.device.name }
end, { safe = true })

zeron.serve("run", function(args)
	local ran = zeron.run("echo", { args.word }):await()
	zeron.emit("ran", { word = args.word })
	return ran
end)

zeron.serve("refused", function()
	return zeron.run("refused"):await()
end)

zeron.serve("nap", function()
	zeron.sleep(0.05):await()
	return util.twice("nap")
end)

zeron.serve("keep", function(args)
	local box = zeron.store("n", 0)
	box:set(box:get() + args.by)
	return box:get()
end)

zeron.serve("spin", function()
	while true do end
end)

zeron.serve("hog", function()
	local t = {}
	for i = 1, 1e9 do t[i] = string.rep("x", 1024) .. i end
end)

zeron.serve("boom", function() error("it broke", 0) end)

zeron.tool { name = "count", run = function(args) return #args.text end }
zeron.every(60, function() end)
"#;

const UTIL: &str = r#"
return { twice = function(s) return s .. s end }
"#;

#[tokio::test]
async fn a_service_loads_serves_and_awaits() {
    let dir = folder(&[("service.luau", SERVICE), ("lib/util.luau", UTIL)]);
    let (vm, described, ops) = start(dir.path(), Limits::default()).await;
    let described = described.unwrap();
    assert_eq!(described.methods.get("add"), Some(&true));
    assert_eq!(described.methods.get("run"), Some(&false));
    assert_eq!(described.tools, vec!["count".to_string()]);
    assert_eq!(described.timers, vec![("#1".to_string(), 60.0)]);

    let added = ask(&vm, "add", json!({ "a": 2, "b": 3 })).await.unwrap().unwrap();
    assert_eq!(added, json!({ "sum": 5, "device": "Laptop" }));

    let ran = ask(&vm, "run", json!({ "word": "hi" })).await.unwrap().unwrap();
    assert_eq!(ran["kind"], "run");
    assert_eq!(ran["args"]["program"], "echo");
    assert_eq!(ran["args"]["args"], json!(["hi"]));
    assert_eq!(ops.emitted.lock().unwrap().as_slice(), &[("ran".to_string(), json!({ "word": "hi" }))]);

    match ask(&vm, "refused", json!({})).await.unwrap() {
        Err(Failure::Error(why)) => assert!(why.contains("not allowed"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(ask(&vm, "nap", json!({})).await.unwrap().unwrap(), json!("napnap"));
    assert_eq!(ask(&vm, "missing", json!({})).await.unwrap(), Err(Failure::Unknown));
    assert_eq!(
        ask(&vm, "boom", json!({})).await.unwrap(),
        Err(Failure::Error("it broke".into()))
    );
    let counted = tokio::time::timeout(
        Duration::from_secs(5),
        vm.call(Kind::Tool, "count", json!({ "text": "four" }), json!({})),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(counted, Ok(json!(4)));
    assert!(!vm.status().busy());
}

#[tokio::test]
async fn calls_overlap_while_one_awaits() {
    let dir = folder(&[("service.luau", SERVICE), ("lib/util.luau", UTIL)]);
    let (vm, described, _) = start(dir.path(), Limits::default()).await;
    described.unwrap();
    let slow = vm.call(Kind::Method, "nap", json!({}), json!({}));
    let quick = ask(&vm, "add", json!({ "a": 1, "b": 1 })).await.unwrap().unwrap();
    assert_eq!(quick["sum"], 2);
    assert_eq!(slow.await.unwrap().unwrap(), json!("napnap"));
}

#[tokio::test]
async fn the_store_survives_a_restart() {
    let dir = folder(&[("service.luau", SERVICE), ("lib/util.luau", UTIL)]);
    let (vm, described, _) = start(dir.path(), Limits::default()).await;
    described.unwrap();
    assert_eq!(ask(&vm, "keep", json!({ "by": 2 })).await.unwrap().unwrap(), json!(2));
    vm.stop();
    let (vm, described, _) = start(dir.path(), Limits::default()).await;
    described.unwrap();
    assert_eq!(ask(&vm, "keep", json!({ "by": 3 })).await.unwrap().unwrap(), json!(5));
}

#[tokio::test]
async fn a_runaway_loop_fails_its_call_and_the_vm_goes_on() {
    let dir = folder(&[("service.luau", SERVICE), ("lib/util.luau", UTIL)]);
    let limits = Limits {
        slice: Duration::from_millis(100),
        ..Limits::default()
    };
    let (vm, described, _) = start(dir.path(), limits).await;
    described.unwrap();
    match ask(&vm, "spin", json!({})).await.unwrap() {
        Err(Failure::Error(why)) => assert!(why.contains("time budget"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(ask(&vm, "add", json!({ "a": 1, "b": 2 })).await.unwrap().unwrap()["sum"], 3);
}

#[tokio::test]
async fn running_out_of_memory_ends_the_vm() {
    let dir = folder(&[("service.luau", SERVICE), ("lib/util.luau", UTIL)]);
    let limits = Limits {
        memory: 8 << 20,
        slice: Duration::from_secs(20),
        ..Limits::default()
    };
    let (vm, described, _) = start(dir.path(), limits).await;
    described.unwrap();
    assert_eq!(ask(&vm, "hog", json!({})).await, Err("ended"));
    for _ in 0..100 {
        if vm.status().ended() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(vm.status().ended());
}

#[tokio::test]
async fn default_limits_allow_large_allocations_with_finite_containment() {
    let defaults = Limits::default();
    #[cfg(target_pointer_width = "64")]
    assert!(defaults.memory >= (256 << 20));
    #[cfg(not(target_pointer_width = "64"))]
    assert!(defaults.memory >= (128 << 20));
    assert!(defaults.slice >= Duration::from_secs(10) && defaults.slice < Duration::MAX);
    let script = r#"
local zeron = require("./zeron")("svc")
local kept = {}

zeron.serve("big", function()
	local temp = {}
	local chunk = string.rep("a", 1024)
	for i = 1, 72000 do
		temp[i] = chunk .. tostring(i)
	end
	return #temp
end)

zeron.serve("retain", function()
	local chunk = string.rep("b", 1024)
	for i = 1, 40000 do
		kept[i] = chunk .. tostring(i)
	end
	return #kept
end)

zeron.serve("peek", function(args)
	return #kept[args.i]
end)
"#;
    let dir = folder(&[("service.luau", script)]);
    let (vm, described, _) = start(dir.path(), defaults).await;
    described.unwrap();
    assert_eq!(ask(&vm, "big", json!({})).await.unwrap().unwrap(), json!(72000));
    assert_eq!(ask(&vm, "retain", json!({})).await.unwrap().unwrap(), json!(40000));
    for i in 1..=20 {
        assert_eq!(ask(&vm, "peek", json!({ "i": i })).await.unwrap().unwrap(), json!(1024 + i.to_string().len()));
    }
    assert!(!vm.status().ended());
}

#[tokio::test]
async fn stopping_interrupts_a_stuck_callback_and_ends_the_vm() {
    let script = r#"
local zeron = require("./zeron")("svc")

zeron.serve("spin", function()
	while true do end
end)

zeron.on_stop(function()
	while true do end
end)
"#;
    let dir = folder(&[("service.luau", script)]);
    let limits = Limits {
        slice: Duration::from_secs(30),
        drain: Duration::from_secs(30),
        ..Limits::default()
    };
    let (vm, described, _) = start(dir.path(), limits).await;
    described.unwrap();
    let call = vm.call(Kind::Method, "spin", json!({}), json!({}));
    tokio::time::sleep(Duration::from_millis(20)).await;
    let t0 = Instant::now();
    vm.stop();
    let reply = tokio::time::timeout(Duration::from_secs(2), call).await.unwrap().unwrap();
    match reply {
        Err(Failure::Error(why)) => assert!(why.contains("stopping"), "{why}"),
        other => panic!("{other:?}"),
    }
    for _ in 0..400 {
        if vm.status().ended() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(vm.status().ended(), "stuck VM did not exit after stop");
    assert!(t0.elapsed() < Duration::from_secs(4), "stop took too long: {:?}", t0.elapsed());
}

#[tokio::test]
async fn calls_submitted_during_drain_are_rejected_without_invoking_lua() {
    let dir = folder(&[("service.luau", SERVICE), ("lib/util.luau", UTIL)]);
    let (vm, described, _) = start(dir.path(), Limits::default()).await;
    described.unwrap();
    let slow = vm.call(Kind::Method, "nap", json!({}), json!({}));
    tokio::time::sleep(Duration::from_millis(10)).await;
    vm.drain();
    let rejected = ask(&vm, "spin", json!({})).await;
    assert_eq!(rejected, Ok(Err(Failure::Stopping)));
    assert_eq!(slow.await.unwrap().unwrap(), json!("napnap"));
    for _ in 0..200 {
        if vm.status().ended() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(vm.status().ended());
    assert!(!vm.status().busy());
}

#[tokio::test]
async fn stop_escalates_active_drain_and_cancels_awaiting_calls() {
    let script = r#"
local zeron = require("./zeron")("svc")

zeron.serve("wait_long", function()
	zeron.sleep(30):await()
	return "late"
end)
"#;
    let dir = folder(&[("service.luau", script)]);
    let limits = Limits {
        slice: Duration::from_secs(30),
        drain: Duration::from_secs(30),
        ..Limits::default()
    };
    let (vm, described, _) = start(dir.path(), limits).await;
    described.unwrap();
    let waiting = vm.call(Kind::Method, "wait_long", json!({}), json!({}));
    tokio::time::sleep(Duration::from_millis(20)).await;
    vm.drain();
    assert!(!vm.status().ended());
    let t0 = Instant::now();
    vm.stop();
    let res = tokio::time::timeout(Duration::from_secs(2), waiting).await.unwrap();
    assert!(res.is_err(), "expected cancelled awaiting call to drop reply: {res:?}");
    wait_vm_ended(&vm).await;
    assert!(t0.elapsed() < Duration::from_secs(2), "escalated stop took {:?}", t0.elapsed());
}

#[tokio::test]
async fn idle_gc_reclaims_temporary_heap_while_awaiting_native_op() {
    struct GatedOps {
        started: Mutex<Option<oneshot::Sender<()>>>,
        release: Mutex<Option<oneshot::Receiver<()>>>,
    }
    impl Ops for GatedOps {
        fn start(&self, _kind: &str, _args: Json, done: Done) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let release = self.release.lock().unwrap().take();
            std::thread::spawn(move || {
                if let Some(rx) = release {
                    let _ = rx.blocking_recv();
                }
                done(Ok(json!({ "ok": true })));
            });
        }
        fn emit(&self, _event: &str, _data: Json) {}
        fn log(&self, _line: &str) {}
    }
    let script = r#"
local zeron = require("./zeron")("svc")

zeron.serve("burst_and_wait", function()
	do
		local temp = {}
		local chunk = string.rep("x", 1024)
		for i = 1, 40000 do
			temp[i] = chunk .. tostring(i)
		end
	end
	return zeron.run("gate", {}):await().ok
end)
"#;
    let dir = folder(&[("service.luau", script)]);
    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let ops = Arc::new(GatedOps {
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(Some(release_rx)),
    });
    let limits = Limits {
        memory: 96 << 20,
        ..Limits::default()
    };
    let (vm, loaded) = Vm::start(spec(dir.path(), limits), ops);
    loaded.await.unwrap().unwrap();
    let call = vm.call(Kind::Method, "burst_and_wait", json!({}), json!({}));
    tokio::time::timeout(Duration::from_secs(5), started_rx).await.unwrap().unwrap();
    for _ in 0..200 {
        if vm.status().idle_gc_runs() >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(vm.status().idle_gc_runs() >= 1, "idle GC did not run while parked");
    let peak = vm.status().peak_used_memory();
    let live = vm.status().used_memory();
    assert!(peak > IDLE_GC_THRESHOLD, "expected burst > threshold, peak={peak}");
    assert!(live * 2 < peak, "expected heap drop before resuming callback: peak={peak}, live={live}");
    let _ = release_tx.send(());
    assert_eq!(call.await.unwrap().unwrap(), json!(true));
    assert!(!vm.status().ended());
}

#[tokio::test]
async fn native_completion_is_skipped_when_drain_is_already_finished() {
    struct GatedOps {
        started: Mutex<Option<oneshot::Sender<()>>>,
        release: Mutex<Option<oneshot::Receiver<()>>>,
        emitted: Mutex<Vec<String>>,
    }
    impl Ops for GatedOps {
        fn start(&self, _kind: &str, _args: Json, done: Done) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let release = self.release.lock().unwrap().take();
            std::thread::spawn(move || {
                if let Some(rx) = release {
                    let _ = rx.blocking_recv();
                }
                done(Ok(json!({ "ok": true })));
            });
        }
        fn emit(&self, event: &str, _data: Json) {
            self.emitted.lock().unwrap().push(event.to_owned());
        }
        fn log(&self, _line: &str) {}
    }
    let script = r#"
local zeron = require("./zeron")("svc")

zeron.serve("start_bg", function()
	zeron.run("bg", {}):after(function()
		zeron.emit("after_stop", {})
	end)
	return true
end)
"#;
    let dir = folder(&[("service.luau", script)]);
    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let ops = Arc::new(GatedOps {
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(Some(release_rx)),
        emitted: Mutex::new(Vec::new()),
    });
    let (vm, loaded) = Vm::start(spec(dir.path(), Limits::default()), ops.clone());
    loaded.await.unwrap().unwrap();
    assert_eq!(ask(&vm, "start_bg", json!({})).await.unwrap().unwrap(), json!(true));
    tokio::time::timeout(Duration::from_secs(5), started_rx).await.unwrap().unwrap();
    vm.stop();
    let _ = release_tx.send(());
    for _ in 0..200 {
        if vm.status().ended() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(vm.status().ended());
    assert!(!vm.status().busy());
    assert!(ops.emitted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn watch_registration_during_drain_is_rejected() {
    struct WatchOps;
    impl Ops for WatchOps {
        fn start(&self, _kind: &str, _args: Json, done: Done) {
            done(Ok(json!({})));
        }
        fn emit(&self, _event: &str, _data: Json) {}
        fn log(&self, _line: &str) {}
        fn watch(&self, _folders: Vec<PathBuf>, _heard: Heard) -> Result<Box<dyn Send>, String> {
            Ok(Box::new(()))
        }
    }
    let script = r#"
local zeron = require("./zeron")("svc")

zeron.serve("watch_late", function()
	zeron.sleep(0.05):await()
	local ok, err = pcall(function()
		zeron.watch({ "/tmp" }, function() end, { quiet = 10 })
	end)
	return { ok = ok, err = tostring(err) }
end)
"#;
    let dir = folder(&[("service.luau", script)]);
    let (vm, loaded) = Vm::start(spec(dir.path(), Limits::default()), Arc::new(WatchOps));
    loaded.await.unwrap().unwrap();
    let call = vm.call(Kind::Method, "watch_late", json!({}), json!({}));
    tokio::time::sleep(Duration::from_millis(15)).await;
    vm.drain();
    let res = call.await.unwrap().unwrap();
    assert_eq!(res["ok"], json!(false), "{res}");
    assert!(res["err"].as_str().is_some_and(|s| s.contains("stopping")), "{res}");
    for _ in 0..200 {
        if vm.status().ended() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(vm.status().ended());
    assert!(!vm.status().busy());
}

#[tokio::test]
async fn the_sandbox_reads_only_the_plugins_own_files() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.luau"), "return 'secret'").unwrap();
    let escape = format!(
        r#"
local zeron = require("./zeron")("svc")
zeron.serve("try", function(args)
	local ok, why = pcall(require, args.path)
	return {{ ok = ok, why = tostring(why) }}
end)
zeron.serve("globals", function()
	return {{ io = io == nil, loadstring = loadstring == nil, debug = debug == nil, getfenv_g = pcall(function() _G.x = 1 end) }}
end)
local _ = "{}"
"#,
        outside.path().display()
    );
    let dir = folder(&[("service.luau", escape.as_str())]);
    let (vm, described, _) = start(dir.path(), Limits::default()).await;
    described.unwrap();
    for path in [
        "../secret".to_string(),
        format!("{}/secret", outside.path().display()),
        "@self/x".into(),
        "./.hidden".into(),
    ] {
        let tried = ask(&vm, "try", json!({ "path": path })).await.unwrap().unwrap();
        assert_eq!(tried["ok"], false, "{path}: {tried}");
    }
    let globals = ask(&vm, "globals", json!({})).await.unwrap().unwrap();
    assert_eq!(globals, json!({ "io": true, "loadstring": true, "debug": true, "getfenv_g": false }));
}

#[tokio::test]
async fn a_broken_service_says_why_it_didnt_load() {
    let dir = folder(&[("service.luau", "local x = = 1")]);
    let (_, described, _) = start(dir.path(), Limits::default()).await;
    let why = described.unwrap_err();
    assert!(why.contains("service.luau"), "{why}");
    let dir = folder(&[("service.luau", "error('nope', 0)")]);
    let (_, described, _) = start(dir.path(), Limits::default()).await;
    assert_eq!(described.unwrap_err(), "nope");
    let dir = folder(&[]);
    let (_, described, _) = start(dir.path(), Limits::default()).await;
    assert!(described.unwrap_err().contains("isn't in the plugin"));
}

#[test]
fn paths_resolve_inside_the_plugin() {
    assert_eq!(resolve("service.luau", "./zeron").as_deref(), Some("zeron.luau"));
    assert_eq!(resolve("lib/a.luau", "./b").as_deref(), Some("lib/b.luau"));
    assert_eq!(resolve("lib/a.luau", "../zeron").as_deref(), Some("zeron.luau"));
    assert_eq!(resolve("service.luau", "../x"), None);
    assert_eq!(resolve("service.luau", "x"), None);
    assert_eq!(resolve("service.luau", "/etc/x"), None);
    assert_eq!(resolve("service.luau", "./.git/x"), None);
}

#[test]
fn json_round_trips_through_luau() {
    let lua = Lua::new();
    for value in [
        json!({ "a": [1, 2.5, "x", true], "b": { "c": null }, "d": [] }),
        json!([{ "x": 1 }, { "y": [] }]),
        json!("text"),
        json!(42),
    ] {
        let back = to_json(&to_lua(&lua, &value, 0).unwrap(), 0).unwrap();
        let expected = match value.clone() {
            Json::Object(mut m) => {
                m.insert("b".into(), json!({}));
                m.insert("d".into(), json!({}));
                Json::Object(m)
            }
            Json::Array(_) => json!([{ "x": 1 }, { "y": {} }]),
            other => other,
        };
        assert_eq!(back, expected);
    }
}

async fn wait_vm_ended(vm: &Vm) {
    for _ in 0..200 {
        if vm.status().ended() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("vm never ended");
}

#[tokio::test]
async fn reply_is_published_after_busy_and_lease_release() {
    let dir = folder(&[(
        "service.luau",
        r#"
local zeron = require("./zeron")("svc")
zeron.serve("ping", function() return "pong" end)
"#,
    )]);
    let pool = MemoryPool::new(64 << 20);
    let mut s = spec(
        dir.path(),
        Limits {
            memory: 32 << 20,
            ..Limits::default()
        },
    );
    s.memory_pool = Some(pool.clone());
    let (vm, loaded) = Vm::start(s, Arc::new(Echo::default()));
    loaded.await.unwrap().unwrap();
    assert_eq!(
        vm.call(Kind::Method, "ping", json!({}), json!({})).await.unwrap().unwrap(),
        json!("pong")
    );
    assert!(!vm.status().busy());
    assert!(pool.used() > 0 && pool.used() < (4 << 20), "unexpected pool usage: {}", pool.used());
    vm.stop();
    wait_vm_ended(&vm).await;
    assert_eq!(pool.used(), 0);
}

#[tokio::test]
async fn pool_budget_full_rejects_startup_cleanly_and_preserves_existing_vm() {
    let dir = folder(&[(
        "service.luau",
        r#"
local zeron = require("./zeron")("svc")
local kept = {}
zeron.serve("retain", function()
	for i = 1, 10 do
		kept[i] = string.rep(string.char(64 + i), 512 * 1024)
	end
	return #kept
end)
zeron.serve("ping", function() return "ok" end)
"#,
    )]);
    let pool = MemoryPool::new(6 << 20);
    let make_spec = || {
        let mut s = spec(
            dir.path(),
            Limits {
                memory: 6 << 20,
                ..Limits::default()
            },
        );
        s.memory_pool = Some(pool.clone());
        s
    };
    let (vm1, loaded1) = Vm::start(make_spec(), Arc::new(Echo::default()));
    loaded1.await.unwrap().unwrap();
    assert_eq!(
        vm1.call(Kind::Method, "retain", json!({}), json!({})).await.unwrap().unwrap(),
        json!(10)
    );
    assert!(pool.used() > (5 << 20) && pool.used() <= (6 << 20), "used={}", pool.used());

    let (vm2, loaded2) = Vm::start(make_spec(), Arc::new(Echo::default()));
    let err = loaded2.await.unwrap().unwrap_err();
    assert!(err.contains("memory budget"), "{err}");
    wait_vm_ended(&vm2).await;

    assert_eq!(
        vm1.call(Kind::Method, "ping", json!({}), json!({})).await.unwrap().unwrap(),
        json!("ok")
    );
    vm1.stop();
    wait_vm_ended(&vm1).await;
    assert_eq!(pool.used(), 0);
}

#[tokio::test]
async fn unpublished_startup_discards_staged_store_and_emits() {
    let dir = folder(&[(
        "service.luau",
        r#"
local zeron = require("./zeron")("svc")
local box = zeron.store("k", "default")
box:set("broken")
zeron.emit("early", { ok = true })
error("init failed")
"#,
    )]);
    let store_path = dir.path().join(".store.json");
    std::fs::write(&store_path, r#"{"k":"before"}"#).unwrap();
    let ops = Arc::new(Echo::default());
    let (vm, loaded) = Vm::start_checked(spec(dir.path(), Limits::default()), ops.clone());
    assert!(matches!(loaded.await.unwrap(), Err(StartError::Failed(_))));
    wait_vm_ended(&vm).await;
    assert_eq!(std::fs::read_to_string(&store_path).unwrap(), r#"{"k":"before"}"#);
    assert!(ops.emitted.lock().unwrap().is_empty());

    let ok_dir = folder(&[(
        "service.luau",
        r#"
local zeron = require("./zeron")("svc")
local box = zeron.store("k", "default")
box:set("staged")
zeron.emit("ready", { ok = true })
zeron.serve("get", function() return box:get() end)
"#,
    )]);
    let ok_store = ok_dir.path().join(".store.json");
    std::fs::write(&ok_store, r#"{"k":"before"}"#).unwrap();
    let ops2 = Arc::new(Echo::default());
    let (vm2, loaded2) = Vm::start_checked(spec(ok_dir.path(), Limits::default()), ops2.clone());
    loaded2.await.unwrap().unwrap();
    assert_eq!(std::fs::read_to_string(&ok_store).unwrap(), r#"{"k":"before"}"#);
    assert!(ops2.emitted.lock().unwrap().is_empty());
    vm2.stop();
    wait_vm_ended(&vm2).await;
    assert_eq!(std::fs::read_to_string(&ok_store).unwrap(), r#"{"k":"before"}"#);
    assert!(ops2.emitted.lock().unwrap().is_empty());

    let ops3 = Arc::new(Echo::default());
    let (vm3, loaded3) = Vm::start_checked(spec(ok_dir.path(), Limits::default()), ops3.clone());
    loaded3.await.unwrap().unwrap();
    vm3.publish();
    assert_eq!(
        vm3.call(Kind::Method, "get", json!({}), json!({})).await.unwrap().unwrap(),
        json!("staged")
    );
    assert_eq!(
        serde_json::from_str::<Json>(&std::fs::read_to_string(&ok_store).unwrap()).unwrap(),
        json!({ "k": "staged" })
    );
    assert_eq!(ops3.emitted.lock().unwrap().len(), 1);
    vm3.stop();
    wait_vm_ended(&vm3).await;
}

#[tokio::test]
async fn on_demand_leasing_allows_large_allocation_while_two_small_callbacks_stay_open() {
    use std::sync::Condvar;
    struct HoldOps {
        state: Mutex<(usize, bool)>,
        cv: Condvar,
    }
    impl Ops for HoldOps {
        fn start(&self, _kind: &str, _args: Json, done: Done) {
            done(Ok(Json::Null));
        }
        fn emit(&self, _event: &str, _data: Json) {}
        fn log(&self, line: &str) {
            if line == "hold" {
                let mut st = self.state.lock().unwrap();
                st.0 += 1;
                self.cv.notify_all();
                while !st.1 {
                    st = self.cv.wait(st).unwrap();
                }
            }
        }
    }

    let hold_dir = folder(&[(
        "service.luau",
        r#"
local zeron = require("./zeron")("svc")
zeron.serve("hold", function()
	print("hold")
	return "released"
end)
"#,
    )]);
    let big_dir = folder(&[(
        "service.luau",
        r#"
local zeron = require("./zeron")("svc")
zeron.serve("big", function()
	local rep = string.rep("z", 20 * 1024 * 1024)
	local tbl = table.create(1024 * 1024, 1)
	local chunks = {}
	local piece = string.rep("q", 1024 * 1024)
	for i = 1, 20 do
		chunks[i] = piece .. ":" .. tostring(i)
	end
	return { rep = #rep, tbl = #tbl, chunks = #chunks }
end)
"#,
    )]);
    let pool = MemoryPool::new(96 << 20);
    let hold_ops = Arc::new(HoldOps {
        state: Mutex::new((0, false)),
        cv: Condvar::new(),
    });
    let make_spec = |dir: &Path| {
        let mut s = spec(
            dir,
            Limits {
                memory: 64 << 20,
                ..Limits::default()
            },
        );
        s.memory_pool = Some(pool.clone());
        s
    };
    let (vm_a, load_a) = Vm::start(make_spec(hold_dir.path()), hold_ops.clone());
    let (vm_b, load_b) = Vm::start(make_spec(hold_dir.path()), hold_ops.clone());
    load_a.await.unwrap().unwrap();
    load_b.await.unwrap().unwrap();
    let call_a = vm_a.call(Kind::Method, "hold", json!({}), json!({}));
    let call_b = vm_b.call(Kind::Method, "hold", json!({}), json!({}));
    for _ in 0..200 {
        if hold_ops.state.lock().unwrap().0 == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(hold_ops.state.lock().unwrap().0, 2);
    assert!(
        pool.used() < (24 << 20),
        "two small open callbacks over-reserved pool: {}",
        pool.used()
    );

    let (vm_c, load_c) = Vm::start(make_spec(big_dir.path()), Arc::new(Echo::default()));
    load_c.await.unwrap().unwrap();
    let res = vm_c
        .call(Kind::Method, "big", json!({}), json!({}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(res["rep"], json!(20 * 1024 * 1024));
    assert_eq!(res["tbl"], json!(1024 * 1024));
    assert_eq!(res["chunks"], json!(20));
    assert!(pool.used() <= (96 << 20));

    {
        let mut st = hold_ops.state.lock().unwrap();
        st.1 = true;
        hold_ops.cv.notify_all();
    }
    assert_eq!(call_a.await.unwrap().unwrap(), json!("released"));
    assert_eq!(call_b.await.unwrap().unwrap(), json!("released"));
    vm_a.stop();
    vm_b.stop();
    vm_c.stop();
    wait_vm_ended(&vm_a).await;
    wait_vm_ended(&vm_b).await;
    wait_vm_ended(&vm_c).await;
    assert_eq!(pool.used(), 0);
}

#[tokio::test]
async fn graceful_drain_finishes_accepted_work_before_and_after_resume() {
    use std::sync::Condvar;
    struct GateOps {
        started: Mutex<Option<oneshot::Sender<()>>>,
        release_op: Mutex<Option<oneshot::Receiver<()>>>,
        resume_state: Mutex<(bool, bool)>,
        resume_cv: Condvar,
    }
    impl Ops for GateOps {
        fn start(&self, _kind: &str, _args: Json, done: Done) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let rx = self.release_op.lock().unwrap().take();
            std::thread::spawn(move || {
                if let Some(rx) = rx {
                    let _ = rx.blocking_recv();
                }
                done(Ok(json!({ "ok": true })));
            });
        }
        fn emit(&self, _event: &str, _data: Json) {}
        fn log(&self, line: &str) {
            if line == "resumed" {
                let mut st = self.resume_state.lock().unwrap();
                st.0 = true;
                self.resume_cv.notify_all();
                while !st.1 {
                    st = self.resume_cv.wait(st).unwrap();
                }
            }
        }
    }

    let script = r#"
local zeron = require("./zeron")("svc")
zeron.serve("work", function(args)
	zeron.run("gate", {}):await()
	if args.signal then
		print("resumed")
	end
	local sum = 0
	for i = 1, 20000 do
		sum += i
	end
	return sum
end)
"#;
    let dir = folder(&[("service.luau", script)]);

    let (started_tx, started_rx) = oneshot::channel();
    let (rel_tx, rel_rx) = oneshot::channel();
    let ops_before = Arc::new(GateOps {
        started: Mutex::new(Some(started_tx)),
        release_op: Mutex::new(Some(rel_rx)),
        resume_state: Mutex::new((false, true)),
        resume_cv: Condvar::new(),
    });
    let (vm1, load1) = Vm::start(spec(dir.path(), Limits::default()), ops_before);
    load1.await.unwrap().unwrap();
    let c1 = vm1.call(Kind::Method, "work", json!({ "signal": false }), json!({}));
    started_rx.await.unwrap();
    vm1.drain();
    assert_eq!(
        vm1.call(Kind::Method, "work", json!({}), json!({})).await.unwrap(),
        Err(Failure::Stopping)
    );
    let _ = rel_tx.send(());
    assert_eq!(c1.await.unwrap().unwrap(), json!(200010000));
    wait_vm_ended(&vm1).await;

    let (started_tx2, started_rx2) = oneshot::channel();
    let (rel_tx2, rel_rx2) = oneshot::channel();
    let ops_after = Arc::new(GateOps {
        started: Mutex::new(Some(started_tx2)),
        release_op: Mutex::new(Some(rel_rx2)),
        resume_state: Mutex::new((false, false)),
        resume_cv: Condvar::new(),
    });
    let (vm2, load2) = Vm::start(spec(dir.path(), Limits::default()), ops_after.clone());
    load2.await.unwrap().unwrap();
    let c2 = vm2.call(Kind::Method, "work", json!({ "signal": true }), json!({}));
    started_rx2.await.unwrap();
    let _ = rel_tx2.send(());
    for _ in 0..200 {
        if ops_after.resume_state.lock().unwrap().0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(ops_after.resume_state.lock().unwrap().0);
    vm2.drain();
    assert_eq!(
        vm2.call(Kind::Method, "work", json!({}), json!({})).await.unwrap(),
        Err(Failure::Stopping)
    );
    {
        let mut st = ops_after.resume_state.lock().unwrap();
        st.1 = true;
        ops_after.resume_cv.notify_all();
    }
    assert_eq!(c2.await.unwrap().unwrap(), json!(200010000));
    wait_vm_ended(&vm2).await;
}

#[tokio::test]
async fn expired_replies_are_discarded_without_serializing_or_staging() {
    struct Gated {
        started: Mutex<Option<oneshot::Sender<()>>>,
        release: Mutex<Option<oneshot::Receiver<()>>>,
    }
    impl Ops for Gated {
        fn start(&self, _kind: &str, _args: Json, done: Done) {
            if let Some(tx) = self.started.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let rx = self.release.lock().unwrap().take();
            std::thread::spawn(move || {
                if let Some(rx) = rx {
                    let _ = rx.blocking_recv();
                }
                done(Ok(json!(true)));
            });
        }
        fn emit(&self, _event: &str, _data: Json) {}
        fn log(&self, _line: &str) {}
    }

    let script = r#"
local zeron = require("./zeron")("svc")
local pending = nil
zeron.serve("wait", function(args)
	if not pending then
		pending = zeron.run("gate", {})
	end
	pending:await()
	if args.huge then
		local t = {}
		t.self = t
		return t
	end
	return "live"
end)
"#;
    let dir = folder(&[("service.luau", script)]);
    let (started_tx, started_rx) = oneshot::channel();
    let (rel_tx, rel_rx) = oneshot::channel();
    let ops = Arc::new(Gated {
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(Some(rel_rx)),
    });
    let (vm, loaded) = Vm::start(spec(dir.path(), Limits::default()), ops);
    loaded.await.unwrap().unwrap();

    let dropped1 = vm.call(Kind::Method, "wait", json!({ "huge": true }), json!({}));
    let dropped2 = vm.call(Kind::Method, "wait", json!({ "huge": true }), json!({}));
    let live = vm.call(Kind::Method, "wait", json!({ "huge": false }), json!({}));
    started_rx.await.unwrap();
    drop(dropped1);
    drop(dropped2);
    let _ = rel_tx.send(());

    assert_eq!(live.await.unwrap().unwrap(), json!("live"));
    assert!(!vm.status().busy());
    vm.stop();
    wait_vm_ended(&vm).await;
}
