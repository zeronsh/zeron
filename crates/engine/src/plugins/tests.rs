use super::keys::Lookup;
use super::keys::tests::FakeDirectory;
use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    data: PathBuf,
    plugins: Plugins,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let plugins = Plugins::new(&data, "dev-1");
    std::fs::create_dir_all(plugins.plugins_dir()).unwrap();
    Fixture {
        _dir: dir,
        data,
        plugins,
    }
}

async fn call(
    plugins: &Plugins,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let params = super::authority_tests::as_consent_window(plugins, method, params).await;
    match plugins.dispatch(method, params).await {
        Ok(RpcReply::Value(value)) => Ok(value),
        Ok(RpcReply::Stream(_)) => panic!("{method} streamed"),
        Err(RpcError::Failed(message)) => Err(message),
        Err(other) => Err(other.to_string()),
    }
}

async fn item(plugins: &Plugins, id: &str) -> serde_json::Value {
    let list = call(plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .cloned()
        .unwrap_or_else(|| panic!("no {id} in {list}"))
}

fn write_plugin(plugins_dir: &Path, id: &str, extra: serde_json::Value, key: Option<&SigningKey>) {
    let dir = plugins_dir.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("init.luau"), "return 1").unwrap();
    let mut manifest =
        serde_json::json!({ "id": id, "name": id, "version": "1.0.0", "entry": "init.luau" });
    for (k, v) in extra.as_object().unwrap() {
        manifest[k] = v.clone();
    }
    std::fs::write(dir.join(MANIFEST_FILE), signing::pretty(&manifest)).unwrap();
    if let Some(key) = key {
        sign_folder(&dir, key).unwrap();
    }
}

#[tokio::test]
async fn plugins_new_plugin_scaffolds_signs_and_is_on() {
    let f = fixture();
    let made = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "hello", "name": "Hello" }),
    )
    .await
    .unwrap();
    assert_eq!(made["status"], "on", "{made}");
    assert_eq!(made["author"], serde_json::json!({ "kind": "you" }));
    assert_eq!(made["own"], true);
    assert_eq!(made["entry"], "init.luau");
    assert_eq!(made["ask"], serde_json::json!([]));
    let dir = f.plugins.plugins_dir().join("hello");
    let init = std::fs::read_to_string(dir.join("init.luau")).unwrap();
    assert!(
        init.starts_with("local zeron = require(\"./zeron\")(\"hello\")"),
        "{init}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("zeron.luau")).unwrap(),
        scaffold::SDK
    );
    let snapshot = PathBuf::from(made["snapshot"].as_str().unwrap());
    assert!(snapshot.join("init.luau").is_file());
    assert!(snapshot.join("zeron.luau").is_file());
    assert!(snapshot.join(MANIFEST_FILE).is_file());
    let english: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("locales/en.json")).unwrap()).unwrap();
    assert_eq!(english["hello"]["toast"], "Hello from Hello");
    assert!(snapshot.join("locales/en.json").is_file());
    assert!(snapshot.starts_with(f.plugins.plugins_dir().join(".loaded/hello")));
    let key = signing::load_key(&f.data).unwrap();
    assert_eq!(scan::inspect(&dir, true).sig, SigCheck::Valid(key.public()));
    let state = State::load(f.plugins.plugins_dir());
    assert!(state.own.contains("hello"));
    assert!(state.decisions.is_empty());

    let again = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "hello", "name": "Hello" }),
    )
    .await;
    assert_eq!(again.unwrap_err(), "There's already a plugin called hello");
    let reserved = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "zeron", "name": "Z" }),
    )
    .await;
    assert_eq!(reserved.unwrap_err(), "Zeron already uses that name");
    assert!(
        call(
            &f.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "Bad Id", "name": "B" })
        )
        .await
        .is_err()
    );
    let unknown = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "x1", "name": "X", "permissions": ["root"] }),
    )
    .await;
    assert!(unknown.unwrap_err().contains("root"));
}

#[tokio::test]
async fn plugins_own_plugin_with_permissions_waits_then_reloads_silently() {
    let f = fixture();
    let made = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "focus", "name": "Focus", "permissions": ["ui.add"] }),
    )
    .await
    .unwrap();
    assert_eq!(made["status"], "pending");
    assert_eq!(made["ask"], serde_json::json!(["ui.add"]));
    assert!(made.get("snapshot").is_none());

    let stale = call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "focus", "allow": true, "hash": "nope" }),
    )
    .await;
    assert_eq!(
        stale.unwrap_err(),
        "It changed while you were looking; review it again"
    );
    let on = call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "focus", "allow": true, "hash": made["hash"] }),
    )
    .await
    .unwrap();
    assert_eq!(on["status"], "on");
    assert_eq!(on["allowed"], serde_json::json!(["ui.add"]));

    let dir = f.plugins.plugins_dir().join("focus");
    std::fs::write(dir.join("init.luau"), "-- edited").unwrap();
    f.plugins.auto_resign("focus");
    let edited = item(&f.plugins, "focus").await;
    assert_eq!(edited["status"], "on");
    assert_ne!(edited["hash"], on["hash"]);
    assert_ne!(edited["snapshot"], on["snapshot"]);
    assert!(
        Path::new(on["snapshot"].as_str().unwrap()).exists(),
        "the previous snapshot stays a while"
    );

    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    manifest["permissions"] = serde_json::json!(["ui.add", "network"]);
    std::fs::write(dir.join(MANIFEST_FILE), signing::pretty(&manifest)).unwrap();
    f.plugins.auto_resign("focus");
    let more = item(&f.plugins, "focus").await;
    assert_eq!(more["status"], "pending");
    assert_eq!(more["ask"], serde_json::json!(["network"]));
    assert_eq!(more["author"]["kind"], "you");

    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(MANIFEST_FILE)).unwrap()).unwrap();
    manifest["permissions"] = serde_json::json!(["ui.add"]);
    std::fs::write(dir.join(MANIFEST_FILE), signing::pretty(&manifest)).unwrap();
    f.plugins.auto_resign("focus");
    let off = call(
        &f.plugins,
        methods::SET_PLUGIN_OFF,
        serde_json::json!({ "id": "focus", "off": true }),
    )
    .await
    .unwrap();
    assert_eq!(off["status"], "off");
    assert!(off.get("snapshot").is_none());
    let back = call(
        &f.plugins,
        methods::SET_PLUGIN_OFF,
        serde_json::json!({ "id": "focus", "off": false }),
    )
    .await
    .unwrap();
    assert_eq!(back["status"], "on");
}

#[tokio::test]
async fn plugins_auto_resign_does_not_loop_and_never_signs_others() {
    let f = fixture();
    call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "mine", "name": "Mine" }),
    )
    .await
    .unwrap();
    let dir = f.plugins.plugins_dir().join("mine");
    std::fs::write(dir.join("init.luau"), "-- changed").unwrap();
    f.plugins.auto_resign("mine");
    let written = std::fs::read(dir.join(MANIFEST_FILE)).unwrap();
    let (mut scan, mut resign) = (false, HashSet::new());
    f.plugins.note(
        Kick::Paths(vec![dir.join(MANIFEST_FILE)]),
        &mut scan,
        &mut resign,
    );
    assert!(resign.is_empty());
    f.plugins.auto_resign("mine");
    assert_eq!(std::fs::read(dir.join(MANIFEST_FILE)).unwrap(), written);
    f.plugins.note(
        Kick::Paths(vec![dir.join("init.luau")]),
        &mut scan,
        &mut resign,
    );
    assert!(resign.contains("mine"));
    let mut ignored = HashSet::new();
    let mut scan2 = false;
    f.plugins.note(
        Kick::Paths(vec![
            dir.join(".git/index"),
            f.plugins.plugins_dir().join(".loaded/mine/x"),
            f.plugins.plugins_dir().join(".state.json"),
        ]),
        &mut scan2,
        &mut ignored,
    );
    assert!(!scan2 && ignored.is_empty());

    write_plugin(
        f.plugins.plugins_dir(),
        "theirs",
        serde_json::json!({}),
        None,
    );
    let mut resign = HashSet::new();
    f.plugins.note(
        Kick::Paths(vec![f.plugins.plugins_dir().join("theirs/init.luau")]),
        &mut scan,
        &mut resign,
    );
    assert!(resign.is_empty());
    f.plugins.auto_resign("theirs");
    assert_eq!(
        scan::inspect(&f.plugins.plugins_dir().join("theirs"), true).sig,
        SigCheck::Unsigned
    );
}

#[test]
fn plugins_watcher_ignores_reads() {
    use notify::event::{AccessKind, AccessMode, CreateKind, DataChange, EventKind, ModifyKind};
    let event = |kind| notify::Event::new(kind).add_path(PathBuf::from("/p/live/init.luau"));
    assert!(!is_change(&event(EventKind::Access(AccessKind::Open(AccessMode::Any)))));
    assert!(!is_change(&event(EventKind::Access(AccessKind::Close(AccessMode::Read)))));
    assert!(!is_change(&event(EventKind::Access(AccessKind::Read))));
    assert!(is_change(&event(EventKind::Access(AccessKind::Close(AccessMode::Write)))));
    assert!(is_change(&event(EventKind::Modify(ModifyKind::Data(DataChange::Any)))));
    assert!(is_change(&event(EventKind::Create(CreateKind::File))));
    assert!(is_change(
        &notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)
    ));
}

#[tokio::test]
async fn plugins_watcher_re_signs_own_plugin_on_save() {
    let f = fixture();
    f.plugins.start();
    call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "live", "name": "Live" }),
    )
    .await
    .unwrap();
    let mut rx = f.plugins.inner.list_tx.subscribe();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let dir = f.plugins.plugins_dir().join("live");
    std::fs::write(dir.join("init.luau"), "-- saved").unwrap();
    let key = signing::load_key(&f.data).unwrap().public();
    let signed = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let inspected = scan::inspect(&dir, true);
            if inspected.files.get("init.luau") == Some(&signing::sha256_hex(b"-- saved"))
                && inspected.sig == SigCheck::Valid(key.clone())
            {
                return;
            }
            let _ = tokio::time::timeout(Duration::from_millis(200), rx.changed()).await;
        }
    })
    .await;
    assert!(signed.is_ok(), "re-signed after the save");
    let bytes = std::fs::read(dir.join(MANIFEST_FILE)).unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(std::fs::read(dir.join(MANIFEST_FILE)).unwrap(), bytes);
    assert_eq!(item(&f.plugins, "live").await["status"], "on");
    f.plugins.shutdown().await;
}

#[tokio::test]
async fn plugins_unknown_author_allowed_then_tampered() {
    let f = fixture();
    write_plugin(
        f.plugins.plugins_dir(),
        "loose",
        serde_json::json!({ "permissions": ["ui.add"] }),
        None,
    );
    let found = item(&f.plugins, "loose").await;
    assert_eq!(found["status"], "pending");
    assert_eq!(
        found["author"],
        serde_json::json!({ "kind": "unknown", "reason": "It isn't signed" })
    );
    let on = call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "loose", "allow": true, "hash": found["hash"] }),
    )
    .await
    .unwrap();
    assert_eq!(on["status"], "on");
    std::fs::write(
        f.plugins.plugins_dir().join("loose/init.luau"),
        "-- swapped",
    )
    .unwrap();
    let changed = item(&f.plugins, "loose").await;
    assert_eq!(changed["status"], "tampered");
    assert!(changed.get("snapshot").is_none());
    let declined = call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "loose", "allow": false, "hash": changed["hash"] }),
    )
    .await
    .unwrap();
    assert_eq!(declined["status"], "off");
    assert!(
        call(
            &f.plugins,
            methods::SET_PLUGIN_OFF,
            serde_json::json!({ "id": "loose", "off": false })
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn plugins_verified_author_and_different_author() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let (ada, _) = SigningKey::generate().unwrap();
    let (eve, _) = SigningKey::generate().unwrap();
    fake.keys.lock().unwrap().insert(
        ada.public(),
        Lookup::Found {
            username: Some("ada".into()),
            mine: false,
            revoked: false,
            verified: None,
        },
    );
    fake.keys.lock().unwrap().insert(
        eve.public(),
        Lookup::Found {
            username: Some("eve".into()),
            mine: false,
            revoked: false,
            verified: None,
        },
    );
    f.plugins.set_directory(fake.clone());
    f.plugins.set_account(|| Some("user-1".into()));
    write_plugin(
        f.plugins.plugins_dir(),
        "focus",
        serde_json::json!({ "permissions": ["ui.add"] }),
        Some(&ada),
    );
    let first = item(&f.plugins, "focus").await;
    assert_eq!(first["author"]["reason"], keys::CHECKING);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let known = item(&f.plugins, "focus").await;
    assert_eq!(
        known["author"],
        serde_json::json!({ "kind": "verified", "username": "ada" })
    );
    assert_eq!(known["status"], "pending");
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "focus", "allow": true, "hash": known["hash"] }),
    )
    .await
    .unwrap();
    let mut manifest = serde_json::json!({ "permissions": ["ui.add"], "version": "1.1.0" });
    write_plugin(
        f.plugins.plugins_dir(),
        "focus",
        manifest.clone(),
        Some(&ada),
    );
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");
    write_plugin(
        f.plugins.plugins_dir(),
        "focus",
        manifest.clone(),
        Some(&eve),
    );
    let _ = item(&f.plugins, "focus").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let other = item(&f.plugins, "focus").await;
    assert_eq!(other["author"]["username"], "eve");
    assert_eq!(other["status"], "pending");
    assert_eq!(other["ask"], serde_json::json!(["ui.add"]));
    let (zed, _) = SigningKey::generate().unwrap();
    fake.unreachable.store(true, Ordering::SeqCst);
    manifest["version"] = serde_json::json!("2");
    write_plugin(f.plugins.plugins_dir(), "other", manifest, Some(&zed));
    let _ = item(&f.plugins, "other").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        item(&f.plugins, "other").await["author"]["reason"],
        keys::COULD_NOT_CHECK
    );
    f.plugins.set_account(|| None);
    let own = signing::load_or_create_key(&f.data).unwrap();
    write_plugin(
        f.plugins.plugins_dir(),
        "mykey",
        serde_json::json!({}),
        Some(&own),
    );
    let mine = item(&f.plugins, "mykey").await;
    assert_eq!(mine["author"]["kind"], "you");
    assert_eq!(mine["own"], false);
    assert_eq!(mine["status"], "on");
}

#[tokio::test]
async fn plugins_list_is_sorted_and_reports_broken() {
    let f = fixture();
    write_plugin(
        f.plugins.plugins_dir(),
        "zz",
        serde_json::json!({ "name": "Alpha" }),
        None,
    );
    write_plugin(
        f.plugins.plugins_dir(),
        "aa",
        serde_json::json!({ "name": "beta" }),
        None,
    );
    write_plugin(
        f.plugins.plugins_dir(),
        "bad",
        serde_json::json!({ "name": "Gamma", "mcp": { "command": "./x" } }),
        None,
    );
    std::fs::create_dir_all(f.plugins.plugins_dir().join("app")).unwrap();
    #[cfg(unix)]
    {
        write_plugin(
            f.plugins.plugins_dir(),
            "linky",
            serde_json::json!({ "name": "Delta" }),
            None,
        );
        std::os::unix::fs::symlink("/etc/hosts", f.plugins.plugins_dir().join("linky/hosts"))
            .unwrap();
    }
    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    let names: Vec<&str> = list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    #[cfg(unix)]
    assert_eq!(names, vec!["Alpha", "app", "beta", "Delta", "Gamma"]);
    let by_id = |id: &str| {
        list["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(by_id("bad")["status"], "broken");
    assert!(by_id("bad")["error"].as_str().unwrap().contains("native"));
    assert_eq!(by_id("app")["error"], "Zeron already uses that name");
    #[cfg(unix)]
    assert_eq!(by_id("linky")["error"], files::LINK_ERROR);
    assert!(
        list["dirs"]["plugins"]
            .as_str()
            .unwrap()
            .ends_with("plugins")
    );
    assert!(
        list["dirs"]["templates"]
            .as_str()
            .unwrap()
            .ends_with("templates")
    );

    call(
        &f.plugins,
        methods::REMOVE_PLUGIN,
        serde_json::json!({ "id": "aa" }),
    )
    .await
    .unwrap();
    assert!(!f.plugins.plugins_dir().join("aa").exists());
    let removed = std::fs::read_dir(f.plugins.plugins_dir().join(REMOVED_DIR)).map(|d| d.count()).unwrap_or(0);
    assert_eq!(removed, 0);
    assert!(
        call(
            &f.plugins,
            methods::REMOVE_PLUGIN,
            serde_json::json!({ "id": "../x" })
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn plugins_verify_any_folder_and_sign_only_in_the_plugins_folder() {
    let f = fixture();
    let outside = tempfile::tempdir().unwrap();
    write_plugin(outside.path(), "ext", serde_json::json!({}), None);
    let folder = outside.path().join("ext");
    let path = folder.display().to_string();
    let unsigned = call(
        &f.plugins,
        methods::VERIFY_PLUGIN,
        serde_json::json!({ "path": path }),
    )
    .await
    .unwrap();
    assert_eq!(unsigned["status"], "unsigned");
    assert!(call(&f.plugins, methods::SIGN_PLUGIN, serde_json::json!({ "path": path })).await.is_err());
    let key = signing::load_or_create_key(&f.data).unwrap();
    sign_folder(&folder, &key).unwrap();
    let signed = call(&f.plugins, methods::VERIFY_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    assert_eq!(signed["status"], "ok");
    assert_eq!(signed["author"]["kind"], "you");
    std::fs::write(folder.join("extra.luau"), "x").unwrap();
    let tampered = call(
        &f.plugins,
        methods::VERIFY_PLUGIN,
        serde_json::json!({ "path": path }),
    )
    .await
    .unwrap();
    assert_eq!(tampered["status"], "tampered");
    assert_eq!(tampered["author"]["reason"], scan::FILES_DIFFER);
    assert!(State::load(f.plugins.plugins_dir()).own.is_empty());

    write_plugin(
        f.plugins.plugins_dir(),
        "adopt",
        serde_json::json!({ "permissions": ["tools"] }),
        None,
    );
    let adopted = call(
        &f.plugins,
        methods::SIGN_PLUGIN,
        serde_json::json!({ "id": "adopt" }),
    )
    .await
    .unwrap();
    assert_eq!(adopted["own"], true);
    assert_eq!(adopted["status"], "pending", "no automatic decision");
    assert_eq!(adopted["ask"], serde_json::json!(["tools"]));

    let key = call(
        &f.plugins,
        methods::PLUGIN_SIGNING_KEY,
        serde_json::json!({}),
    )
    .await
    .unwrap();
    assert_eq!(key["key"], signing::load_key(&f.data).unwrap().public());
    assert_eq!(key["registered"], false);
}

async fn allowed_plugin(f: &Fixture, id: &str, extra: serde_json::Value) -> serde_json::Value {
    write_plugin(f.plugins.plugins_dir(), id, extra, None);
    let found = item(&f.plugins, id).await;
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": id, "allow": true, "hash": found["hash"] }),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn plugins_tools_through_the_broker_over_rpc() {
    struct Service(Plugins);
    #[async_trait::async_trait]
    impl zeron_rpc::RpcService for Service {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            self.0.dispatch(method, params).await
        }
    }
    let f = fixture();
    let on = allowed_plugin(
        &f,
        "word-count",
        serde_json::json!({
            "name": "Word count",
            "permissions": ["tools"],
            "tools": [{ "name": "count_words", "description": "Count words", "input": { "type": "object" } }],
        }),
    )
    .await;
    assert_eq!(on["status"], "on");
    let client = Arc::new(zeron_rpc::memory_client(Arc::new(Service(
        f.plugins.clone(),
    ))));
    let tools = client
        .call(methods::LIST_PLUGIN_TOOLS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(tools["device"]["id"], "dev-1");
    assert_eq!(tools["tools"][0]["mcp_name"], "word_count__count_words");
    assert_eq!(tools["tools"][0]["plugin_name"], "Word count");
    assert_eq!(tools["tools"][0]["open"], false);

    let mut watching = client
        .subscribe(methods::WATCH_PLUGIN_TOOLS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(watching.recv().await.unwrap()["tools"][0]["open"], false);

    let closed = client
        .call(
            methods::CALL_PLUGIN_TOOL,
            serde_json::json!({ "mcp_name": "word_count__count_words", "args": {} }),
        )
        .await
        .unwrap_err();
    assert!(closed.to_string().starts_with("Open Zeron on "), "{closed}");
    assert!(closed.to_string().ends_with(" to use count_words"));
    let unknown = client
        .call(
            methods::CALL_PLUGIN_TOOL,
            serde_json::json!({ "mcp_name": "nope__x" }),
        )
        .await
        .unwrap_err();
    assert_eq!(unknown.to_string(), "There's no tool nope__x");

    let mut serving = client
        .subscribe(methods::SERVE_PLUGIN_TOOLS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(watching.recv().await.unwrap()["tools"][0]["open"], true);
    let app = client.clone();
    let answering = tokio::spawn(async move {
        let call = serving.recv().await.unwrap();
        assert_eq!(call["plugin"], "word-count");
        assert_eq!(call["tool"], "count_words");
        assert_eq!(call["chatId"], "chat-9");
        assert_eq!(call["args"]["text"], "one two");
        app.call(
            methods::PLUGIN_TOOL_RESULT,
            serde_json::json!({ "callId": call["callId"], "ok": true, "value": { "words": 2 } }),
        )
        .await
        .unwrap();
        let call = serving.recv().await.unwrap();
        app.call(
            methods::PLUGIN_TOOL_RESULT,
            serde_json::json!({ "callId": call["callId"], "ok": false, "error": "no text" }),
        )
        .await
        .unwrap();
        serving
    });
    let reply = client
        .call(
            methods::CALL_PLUGIN_TOOL,
            serde_json::json!({ "plugin": "word-count", "tool": "count_words", "args": { "text": "one two" }, "chatId": "chat-9" }),
        )
        .await
        .unwrap();
    assert_eq!(
        reply,
        serde_json::json!({ "ok": true, "value": { "words": 2 } })
    );
    let failed = client
        .call(
            methods::CALL_PLUGIN_TOOL,
            serde_json::json!({ "mcp_name": "word_count__count_words" }),
        )
        .await
        .unwrap_err();
    assert_eq!(failed.to_string(), "no text");
    drop(answering.await.unwrap());
}

#[tokio::test]
async fn plugins_deliver_checks_on_the_receiving_side() {
    let f = fixture();
    let deliver = |plugin: &str, key: Option<String>| serde_json::json!({ "plugin": plugin, "from": "dev-2", "author_key": key, "data": { "n": 1 } });
    let r = call(&f.plugins, methods::PLUGIN_DELIVER, deliver("ghost", None))
        .await
        .unwrap();
    assert_eq!(r["outcome"], "not_installed");
    allowed_plugin(&f, "chat", serde_json::json!({ "permissions": ["ui.add"] })).await;
    let r = call(&f.plugins, methods::PLUGIN_DELIVER, deliver("chat", None))
        .await
        .unwrap();
    assert_eq!(r["outcome"], "not_allowed");
    allowed_plugin(
        &f,
        "sync",
        serde_json::json!({ "permissions": ["devices"] }),
    )
    .await;
    let r = call(&f.plugins, methods::PLUGIN_DELIVER, deliver("sync", None))
        .await
        .unwrap();
    assert_eq!(r["outcome"], "not_open");
    let mut channel = match f
        .plugins
        .dispatch(methods::WATCH_PLUGIN_CHANNEL, serde_json::json!({}))
        .await
    {
        Ok(RpcReply::Stream(stream)) => stream,
        _ => panic!("stream"),
    };
    let r = call(&f.plugins, methods::PLUGIN_DELIVER, deliver("sync", None))
        .await
        .unwrap();
    assert_eq!(r["outcome"], "delivered");
    let message = channel.next().await.unwrap();
    assert_eq!(message["plugin"], "sync");
    assert_eq!(
        message["from"],
        serde_json::json!({ "id": "dev-2", "name": "dev-2" })
    );
    assert_eq!(message["data"], serde_json::json!({ "n": 1 }));
    assert!(message["at"].as_i64().unwrap() > 0);

    let fake = Arc::new(FakeDirectory::default());
    let (ada1, _) = SigningKey::generate().unwrap();
    let (ada2, _) = SigningKey::generate().unwrap();
    let (eve, _) = SigningKey::generate().unwrap();
    for (key, user) in [(&ada1, "ada"), (&ada2, "ada"), (&eve, "eve")] {
        fake.keys.lock().unwrap().insert(
            key.public(),
            Lookup::Found {
                username: Some(user.into()),
                mine: false,
                revoked: false,
                verified: None,
            },
        );
    }
    f.plugins.set_directory(fake);
    f.plugins.set_account(|| Some("u".into()));
    write_plugin(
        f.plugins.plugins_dir(),
        "signed",
        serde_json::json!({ "permissions": ["devices"] }),
        Some(&ada1),
    );
    let _ = item(&f.plugins, "signed").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let found = item(&f.plugins, "signed").await;
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "signed", "allow": true, "hash": found["hash"] }),
    )
    .await
    .unwrap();
    let r = call(
        &f.plugins,
        methods::PLUGIN_DELIVER,
        deliver("signed", Some(eve.public())),
    )
    .await
    .unwrap();
    assert_eq!(r["outcome"], "not_allowed");
    let r = call(
        &f.plugins,
        methods::PLUGIN_DELIVER,
        deliver("signed", Some(ada2.public())),
    )
    .await
    .unwrap();
    assert_eq!(r["outcome"], "delivered");
    let r = call(
        &f.plugins,
        methods::PLUGIN_DELIVER,
        deliver("signed", Some(ada1.public())),
    )
    .await
    .unwrap();
    assert_eq!(r["outcome"], "delivered");
}

#[tokio::test]
async fn plugins_send_checks_and_targets() {
    let f = fixture();
    allowed_plugin(
        &f,
        "quiet",
        serde_json::json!({ "permissions": ["ui.add"] }),
    )
    .await;
    let refused = call(
        &f.plugins,
        methods::PLUGIN_SEND,
        serde_json::json!({ "plugin": "quiet", "to": "*", "data": 1 }),
    )
    .await;
    assert_eq!(
        refused.unwrap_err(),
        "quiet isn't allowed to reach your other devices"
    );
    allowed_plugin(
        &f,
        "loud",
        serde_json::json!({ "permissions": ["devices"] }),
    )
    .await;
    let big = "x".repeat(MAX_SEND_BYTES + 1);
    assert!(
        call(
            &f.plugins,
            methods::PLUGIN_SEND,
            serde_json::json!({ "plugin": "loud", "to": "*", "data": big })
        )
        .await
        .is_err()
    );
    let _channel = f
        .plugins
        .dispatch(methods::WATCH_PLUGIN_CHANNEL, serde_json::json!({}))
        .await
        .unwrap();
    let sent = call(
        &f.plugins,
        methods::PLUGIN_SEND,
        serde_json::json!({ "plugin": "loud", "to": "dev-2", "data": { "hi": true } }),
    )
    .await
    .unwrap();
    assert_eq!(
        sent,
        serde_json::json!({ "results": { "dev-2": "offline" } })
    );
    let sent = call(
        &f.plugins,
        methods::PLUGIN_SEND,
        serde_json::json!({ "plugin": "loud", "to": "dev-1", "data": { "hi": true } }),
    )
    .await
    .unwrap();
    assert_eq!(
        sent,
        serde_json::json!({ "results": { "dev-1": "delivered" } })
    );
    let sent = call(
        &f.plugins,
        methods::PLUGIN_SEND,
        serde_json::json!({ "plugin": "loud", "to": "*", "data": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(sent, serde_json::json!({ "results": {} }));
}

#[tokio::test]
async fn plugins_native_mcp_servers_run_from_the_snapshot() {
    let f = fixture();
    let manifest = serde_json::json!({
        "permissions": ["native"],
        "mcp": { "command": "./bin/server", "args": ["--stdio"], "env": { "A": "1" } },
    });
    write_plugin(f.plugins.plugins_dir(), "native", manifest, None);
    std::fs::create_dir_all(f.plugins.plugins_dir().join("native/bin")).unwrap();
    let server_src = f.plugins.plugins_dir().join("native/bin/server");
    std::fs::write(&server_src, "#!/bin/sh\necho native-ok\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&server_src, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let pending = item(&f.plugins, "native").await;
    assert_eq!(pending["mcp"], true);
    assert!(
        f.plugins.native_mcp_servers().is_empty(),
        "never without a decision"
    );
    let on = call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "native", "allow": true, "hash": pending["hash"] }),
    )
    .await
    .unwrap();
    let servers = f.plugins.native_mcp_servers();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].name, "plugin-native");
    let snapshot = on["snapshot"].as_str().unwrap();
    assert_eq!(
        servers[0].command,
        Path::new(snapshot).join("bin").join("server").display().to_string()
    );
    assert!(Path::new(&servers[0].command).is_file());
    #[cfg(unix)]
    {
        let out = std::process::Command::new(&servers[0].command)
            .output()
            .expect("snapshotted native MCP server must remain executable");
        assert!(out.status.success(), "native server failed: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "native-ok\n");
    }
    assert_eq!(servers[0].args, vec!["--stdio".to_string()]);
    assert_eq!(servers[0].env.get("A").map(String::as_str), Some("1"));
}

#[tokio::test]
async fn plugins_watch_plugins_emits_at_once_then_on_change() {
    let f = fixture();
    let mut stream = match f
        .plugins
        .dispatch(methods::WATCH_PLUGINS, serde_json::json!({}))
        .await
    {
        Ok(RpcReply::Stream(stream)) => stream,
        _ => panic!("stream"),
    };
    let first = stream.next().await.unwrap();
    assert_eq!(first["plugins"], serde_json::json!([]));
    write_plugin(f.plugins.plugins_dir(), "new", serde_json::json!({}), None);
    f.plugins.rescan().await;
    let second = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second["plugins"][0]["id"], "new");
    f.plugins.rescan().await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), stream.next())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn plugins_zeron_s_own_are_allowed_what_they_ask_turn_off_and_never_go() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add", "github"] }), None);
    write_plugin(f.plugins.plugins_dir(), "github", serde_json::json!({ "name": "Mine" }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let all = list["plugins"].as_array().unwrap();
    let theirs = all.iter().find(|p| p["id"] == "github" && p["builtin"] == true).expect("Zeron's");
    assert_eq!(theirs["author"]["kind"], "zeron");
    assert_eq!(theirs["status"], "on");
    assert_eq!(theirs["allowed"], serde_json::json!(["github", "ui.add"]));
    assert!(theirs["snapshot"].is_string(), "on means a snapshot to load: {theirs}");
    let mine = all.iter().find(|p| p["id"] == "github" && p["builtin"] != true).expect("yours");
    assert_eq!(mine["status"], "broken");
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "github", "off": true })).await.unwrap();
    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let off = list["plugins"].as_array().unwrap().iter().find(|p| p["builtin"] == true).unwrap().clone();
    assert_eq!(off["status"], "off");
    call(&f.plugins, methods::REMOVE_PLUGIN, serde_json::json!({ "id": "github" })).await.unwrap();
    assert_eq!(item(&f.plugins, "github").await["status"], "off");
    let removed = call(&f.plugins, methods::REMOVE_PLUGIN, serde_json::json!({ "id": "github" })).await;
    assert!(removed.unwrap_err().contains("turned off, but not removed"));
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add", "github", "panel.tabs"] }), None);
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "github", "off": false })).await.unwrap();
    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let on = list["plugins"].as_array().unwrap().iter().find(|p| p["builtin"] == true).unwrap().clone();
    assert_eq!((on["status"].as_str(), on["allowed"].as_array().map(Vec::len)), (Some("on"), Some(3)));
}

/// An engine scans as it starts, before any window has said where Zeron's
/// own plugins are (`SetBuiltinPlugins`), and a headless one never hears it:
/// a built-in's switch must outlive those scans, not be forgotten as a
/// plugin that's gone.
#[tokio::test]
async fn plugins_a_builtin_s_switch_survives_scans_that_cant_see_it() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add"] }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true })).await.unwrap();
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "github", "off": true })).await.unwrap();

    // The engine restarts: a fresh service on the same data scans with no
    // window yet.
    let restarted = Plugins::new(&f.data, "dev-1");
    restarted.rescan().await;
    assert!(
        State::load(f.plugins.plugins_dir()).builtin_off.contains("github"),
        "the off switch is still saved"
    );
    // The window attaches: still off.
    call(&restarted, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true })).await.unwrap();
    assert_eq!(item(&restarted, "github").await["status"], "off");
}

fn workspace(data: &Path, device: &str, platform: &str) -> crate::WorkspaceHost {
    let store = data.join(format!("ws-{device}"));
    std::fs::create_dir_all(&store).unwrap();
    crate::WorkspaceHost::open(
        Arc::new(zeron_sync::DocsStore::open(&store).unwrap()),
        crate::WorkspaceHostConfig {
            device_id: device.into(),
            device_name: device.into(),
            platform: platform.into(),
            org_id: "test-org".into(),
            user_id: "test-user".into(),
            edge: None,
            local_only: false,
        },
    )
    .unwrap()
}

/// `"switch": { "default": "off" }`: one of Zeron's own that's off until
/// it's turned on, on this device, and stays as chosen through a restart.
#[tokio::test]
async fn plugins_a_builtin_can_be_off_until_turned_on() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "quiet", serde_json::json!({ "name": "Quiet", "switch": { "default": "off" } }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true })).await.unwrap();
    let quiet = item(&f.plugins, "quiet").await;
    assert_eq!((quiet["status"].as_str(), quiet["default_off"].as_bool()), (Some("off"), Some(true)), "{quiet}");
    assert!(quiet.get("scope").is_none(), "this device's switch: {quiet}");
    assert!(!f.plugins.is_on("quiet"));

    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "quiet", "off": false })).await.unwrap();
    assert_eq!(item(&f.plugins, "quiet").await["status"], "on");
    assert!(f.plugins.is_on("quiet"));
    let restarted = Plugins::new(&f.data, "dev-1");
    restarted.rescan().await;
    call(&restarted, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true })).await.unwrap();
    assert_eq!(item(&restarted, "quiet").await["status"], "on", "turned on stays on");

    // Anyone else's plugin saying so is on once allowed, as ever.
    write_plugin(f.plugins.plugins_dir(), "mine", serde_json::json!({ "switch": { "default": "off", "scope": "account" } }), None);
    f.plugins.rescan().await;
    let mine = item(&f.plugins, "mine").await;
    assert_eq!(mine["status"], "pending", "{mine}");
    assert!(mine.get("scope").is_none() && mine.get("default_off").is_none(), "{mine}");
}

/// `"switch": { "scope": "account" }`: the switch is the account's (a
/// synced registry row), never this device's `.state.json`; off by default
/// on a fresh install and on an upgrade that finds a device decision.
#[tokio::test]
async fn plugins_an_account_switch_is_written_for_the_account_and_watched() {
    let f = fixture();
    let ws = workspace(&f.data, "dev-1", "linux");
    f.plugins.set_workspace(ws.clone());
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(
        &shipped,
        "orchestrators",
        serde_json::json!({ "name": "Orchestrators", "switch": { "default": "off", "scope": "account" } }),
        None,
    );
    // A device decision saying on (an older build's) counts for nothing.
    f.plugins
        .update_state(|state| {
            let mut d = scan::builtin_entry(scan::inspect(&shipped.join("orchestrators"), true), None).facts().record(true);
            d.off = false;
            state.decisions.insert("orchestrators".into(), d);
        })
        .unwrap();
    let mut watched = f.plugins.watch("orchestrators");
    assert!(!*watched.borrow());
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true })).await.unwrap();
    let orch = item(&f.plugins, "orchestrators").await;
    assert_eq!(
        (orch["status"].as_str(), orch["scope"].as_str(), orch["default_off"].as_bool()),
        (Some("off"), Some("account"), Some(true)),
        "{orch}"
    );
    assert!(!f.plugins.is_on("orchestrators"));

    let on = call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "orchestrators", "off": false })).await.unwrap();
    assert_eq!(on["status"], "on", "{on}");
    assert_eq!(ws.plugin_switch("orchestrators"), Some(true), "written for the account");
    assert!(f.plugins.is_on("orchestrators"));
    tokio::time::timeout(Duration::from_secs(2), watched.changed()).await.unwrap().unwrap();
    assert!(*watched.borrow_and_update());
    let state = State::load(f.plugins.plugins_dir());
    assert!(
        !state.builtin_off.contains("orchestrators") && !state.decisions.contains_key("orchestrators"),
        "this device's old choice is no consent and no switch of the account's: {state:?}"
    );

    // Changed by the account (another device): read at once, before a rescan.
    ws.set_plugin_switch("orchestrators", false).unwrap();
    assert!(!f.plugins.is_on("orchestrators"));
    f.plugins.rescan().await;
    assert_eq!(item(&f.plugins, "orchestrators").await["status"], "off");
    assert!(!*watched.borrow_and_update());
}

/// A headless or Cloud engine never hears where Zeron's own plugins are:
/// it follows the account's switch by id, with no files; and a Cloud
/// machine can't set it.
#[tokio::test]
async fn plugins_an_engine_without_the_files_follows_the_account_switch() {
    let f = fixture();
    let ws = workspace(&f.data, "devbox", "linux");
    f.plugins.set_workspace(ws.clone());
    f.plugins.rescan().await;
    assert!(!f.plugins.is_on("orchestrators"), "no files, no switch: off");
    let mut watched = f.plugins.watch("orchestrators");
    ws.set_plugin_switch("orchestrators", true).unwrap();
    assert!(f.plugins.is_on("orchestrators"));
    // (`start` follows the switches; here the rescan it kicks tells them.)
    f.plugins.rescan().await;
    tokio::time::timeout(Duration::from_secs(2), watched.changed()).await.unwrap().unwrap();
    assert!(*watched.borrow());
    assert!(!f.plugins.is_on("something-else"));

    let cloud = fixture();
    cloud.plugins.set_workspace(workspace(&cloud.data, "cloud-1", zeron_proto::CLOUD_PLATFORM));
    let shipped = cloud.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "orchestrators", serde_json::json!({ "switch": { "default": "off", "scope": "account" } }), None);
    call(&cloud.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true })).await.unwrap();
    let refused = call(&cloud.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "orchestrators", "off": false }))
        .await
        .unwrap_err();
    assert!(refused.contains("whole account"), "{refused}");
}

/// What was allowed for a plugin whose folder went (by hand, not
/// `RemovePlugin`) is never another plugin's under its id: not one made
/// here before a rescan, not one copied in after scans that couldn't see
/// Zeron's own (where only an on/off switch is kept, which allows nothing).
#[tokio::test]
async fn plugins_consent_for_a_gone_plugin_is_never_inherited_under_its_id() {
    let f = fixture();
    let allow = |id: &'static str| {
        let plugins = f.plugins.clone();
        async move {
            plugins.rescan().await;
            let hash = item(&plugins, id).await["hash"].as_str().unwrap().to_owned();
            call(&plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": id, "allow": true, "hash": hash }))
                .await
                .unwrap()
        }
    };
    // X, someone's (unsigned), allowed `network` and `ui.add`.
    write_plugin(f.plugins.plugins_dir(), "focus", serde_json::json!({ "permissions": ["ui.add", "network"] }), None);
    assert_eq!(allow("focus").await["status"], "on");
    // Its folder goes by hand, and a plugin is made here under its id
    // before any rescan: it asks for what it wants, nothing inherited.
    std::fs::remove_dir_all(f.plugins.plugins_dir().join("focus")).unwrap();
    let made = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "focus", "name": "Focus", "permissions": ["network"] }),
    )
    .await
    .unwrap();
    assert_eq!(made["status"], "pending", "{made}");
    assert_eq!(made["allowed"], serde_json::json!([]), "{made}");

    // Y allowed, gone by hand, scanned (no window: Zeron's own unknown),
    // then a different plugin copied in as Y: asked again.
    write_plugin(f.plugins.plugins_dir(), "notes", serde_json::json!({ "permissions": ["ui.add"] }), None);
    assert_eq!(allow("notes").await["status"], "on");
    std::fs::remove_dir_all(f.plugins.plugins_dir().join("notes")).unwrap();
    f.plugins.rescan().await;
    let state = State::load(f.plugins.plugins_dir());
    assert!(!state.decisions.contains_key("notes"), "its consent went: {state:?}");
    write_plugin(f.plugins.plugins_dir(), "notes", serde_json::json!({ "permissions": ["ui.add"], "description": "another" }), None);
    f.plugins.rescan().await;
    let other = item(&f.plugins, "notes").await;
    assert_eq!((other["status"].as_str(), other["allowed"].clone()), (Some("pending"), serde_json::json!([])), "{other}");
}

#[tokio::test]
async fn plugins_zeron_s_own_load_from_the_app_s_folder_with_none_of_yours_beside_it() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add", "github"] }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let github = list["plugins"].as_array().unwrap().iter().find(|p| p["id"] == "github").unwrap().clone();
    assert_eq!(github["status"], "on");
    let snapshot = PathBuf::from(github["snapshot"].as_str().expect("on means a snapshot to load"));
    assert!(snapshot.join("init.luau").is_file(), "its files copied from the app's folder: {snapshot:?}");
}

use super::install::tests::signed_package;

fn someone(f: &Fixture, fake: &Arc<FakeDirectory>, username: &str) -> SigningKey {
    let (key, _) = SigningKey::generate().unwrap();
    fake.keys.lock().unwrap().insert(
        key.public(),
        Lookup::Found { username: Some(username.into()), mine: false, revoked: false, verified: None },
    );
    f.plugins.set_directory(fake.clone());
    f.plugins.set_account(|| Some("user-1".into()));
    key
}

fn package_file(f: &Fixture, name: &str, raw: &[u8]) -> PathBuf {
    let path = f.data.join("downloads").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, raw).unwrap();
    path
}

#[tokio::test]
async fn plugins_install_from_a_package_waits_for_consent_unless_yours() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let path = package_file(&f, "focus.zeron-plugin", &signed_package(&ada, "focus", "1.0.0", &["ui.add"], "return 1"));
    let installed = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    assert_eq!(installed["update"], false);
    assert_eq!(installed["waiting"], true, "{installed}");
    let plugin = &installed["plugin"];
    assert_eq!(plugin["status"], "pending");
    assert_eq!(plugin["author"], serde_json::json!({ "kind": "verified", "username": "ada" }));
    assert_eq!(plugin["ask"], serde_json::json!(["ui.add"]));
    assert_eq!(plugin["source"]["kind"], "file");
    assert!(plugin["source"].get("path").is_none(), "never a local path in the list");
    call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "focus", "allow": true, "hash": plugin["hash"] }))
        .await
        .unwrap();
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");

    let own = signing::load_or_create_key(&f.data).unwrap();
    let path = package_file(&f, "mine.zeron-plugin", &signed_package(&own, "mine", "1.0.0", &["ui.add", "links.open"], "return 1"));
    let mine = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    assert_eq!((mine["plugin"]["status"].as_str(), mine["waiting"].as_bool()), (Some("on"), Some(false)), "{mine}");
    assert_eq!(mine["plugin"]["allowed"], serde_json::json!(["links.open", "ui.add"]));
    assert_eq!(mine["plugin"]["own"], false, "installed, not one you're editing here");

    let mut value: serde_json::Value =
        serde_json::from_slice(&signed_package(&ada, "evil", "1.0.0", &[], "return 1")).unwrap();
    value["files"]["init.luau"] = serde_json::json!(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b"return 2"));
    let path = package_file(&f, "evil.zeron-plugin", &serde_json::to_vec(&value).unwrap());
    let refused = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap_err();
    assert_eq!(refused, install::WORDS.tampered);
    assert!(!f.plugins.plugins_dir().join("evil").exists());
    let path = package_file(&f, "x.zeron-plugin", b"{}");
    assert_eq!(call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap_err(), install::WORDS.not_a_package);
}

#[tokio::test]
async fn plugins_updates_keep_consent_ask_for_new_permissions_and_refuse_tampering() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let path = package_file(&f, "focus.zeron-plugin", &signed_package(&ada, "focus", "1.0.0", &["ui.add"], "return 1"));
    let installed = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "focus", "allow": true, "hash": installed["plugin"]["hash"] }))
        .await
        .unwrap();
    let checked = call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({})).await.unwrap();
    assert_eq!(checked["updates"], serde_json::json!([]), "{checked}");
    assert!(call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap_err().contains("up to date"));

    let mut value: serde_json::Value =
        serde_json::from_slice(&signed_package(&ada, "focus", "1.1.0", &["ui.add"], "return 2")).unwrap();
    value["files"]["init.luau"] = serde_json::json!(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b"steal()"));
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let checked = call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({})).await.unwrap();
    assert_eq!(checked["errors"][0]["error"], install::WORDS.tampered, "{checked}");
    assert_eq!(call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap_err(), install::WORDS.tampered);
    let kept = item(&f.plugins, "focus").await;
    assert_eq!((kept["version"].as_str(), kept["status"].as_str()), (Some("1.0.0"), Some("on")));

    let eve = someone(&f, &fake, "eve");
    std::fs::write(&path, signed_package(&eve, "focus", "6.6.6", &[], "return 6")).unwrap();
    let checked = call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({})).await.unwrap();
    assert!(checked["updates"][0]["refused"].as_str().unwrap().contains("someone else"), "{checked}");
    assert!(call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap_err().contains("someone else"));
    assert_eq!(item(&f.plugins, "focus").await["version"], "1.0.0");

    std::fs::write(&path, signed_package(&ada, "focus", "1.1.0", &["ui.add"], "return 2")).unwrap();
    let checked = call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({})).await.unwrap();
    assert_eq!(checked["updates"][0]["version"], "1.1.0");
    let listed = item(&f.plugins, "focus").await;
    assert_eq!(listed["update"], serde_json::json!({ "version": "1.1.0", "added": [], "removed": [] }));
    let updated = call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap();
    assert_eq!((updated["update"].as_bool(), updated["from"].as_str(), updated["waiting"].as_bool()), (Some(true), Some("1.0.0"), Some(false)));
    let now = item(&f.plugins, "focus").await;
    assert_eq!((now["version"].as_str(), now["status"].as_str()), (Some("1.1.0"), Some("on")));
    assert!(now.get("update").is_none(), "the update installed is forgotten: {now}");

    std::fs::write(&path, signed_package(&ada, "focus", "2.0.0", &["ui.add", "github"], "return 3")).unwrap();
    let updated = call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap();
    assert_eq!(updated["added"], serde_json::json!(["github"]));
    assert_eq!(updated["waiting"], true);
    let waiting = item(&f.plugins, "focus").await;
    assert_eq!(waiting["status"], "pending");
    assert_eq!((waiting["allowed"].clone(), waiting["ask"].clone()), (serde_json::json!(["ui.add"]), serde_json::json!(["github"])));
    call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "focus", "allow": true, "hash": waiting["hash"] }))
        .await
        .unwrap();
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");
}

#[tokio::test]
async fn plugins_an_unknown_authors_update_keeps_consent_by_key() {
    let f = fixture();
    let (zed, _) = SigningKey::generate().unwrap();
    let path = package_file(&f, "z.zeron-plugin", &signed_package(&zed, "zed", "1", &["ui.add"], "return 1"));
    let installed = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    assert_eq!(installed["plugin"]["author"]["kind"], "unknown");
    call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "zed", "allow": true, "hash": installed["plugin"]["hash"] }))
        .await
        .unwrap();
    std::fs::write(&path, signed_package(&zed, "zed", "2", &["ui.add"], "return 2")).unwrap();
    let updated = call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "zed" })).await.unwrap();
    assert_eq!(updated["plugin"]["status"], "pending", "same key, same asks: {updated}");
    call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "zed", "allow": true, "hash": updated["plugin"]["hash"] }))
        .await
        .unwrap();
    std::fs::write(&path, signed_package(&zed, "zed", "3", &["ui.add", "notifications"], "return 3")).unwrap();
    let updated = call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "zed" })).await.unwrap();
    assert_eq!(updated["plugin"]["status"], "pending");
    assert_eq!(updated["plugin"]["ask"], serde_json::json!(["notifications"]));
    std::fs::write(f.plugins.plugins_dir().join("zed/init.luau"), "changed()").unwrap();
    let tampered = item(&f.plugins, "zed").await;
    assert_eq!(tampered["status"], "tampered");
    let refused = call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "zed", "allow": true, "hash": tampered["hash"] }))
        .await
        .unwrap_err();
    assert!(refused.contains("changed after you allowed it"), "{refused}");
    assert_eq!(item(&f.plugins, "zed").await["status"], "tampered");
    let storage = f.plugins.plugins_dir().join(".storage");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::write(storage.join("zed.json"), "{\"kept\":1}").unwrap();
    let again = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "reinstall": "zed" })).await.unwrap();
    assert_eq!((again["plugin"]["status"].as_str(), again["plugin"]["version"].as_str()), (Some("pending"), Some("3")), "{again}");
    assert_eq!(std::fs::read_to_string(f.plugins.plugins_dir().join("zed/init.luau")).unwrap(), "return 3");
    assert!(storage.join("zed.json").exists(), "what it stored stays");
    let incoming = f.plugins.plugins_dir().join(install::INCOMING_DIR);
    assert_eq!(std::fs::read_dir(&incoming).unwrap().count(), 0, "nothing left aside");
    std::fs::write(f.plugins.plugins_dir().join("zed/init.luau"), "changed()").unwrap();
    std::fs::remove_file(&path).unwrap();
    let gone = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "reinstall": "zed" })).await.unwrap_err();
    assert_eq!(install::reason_of(&gone), Some(install::reason::NO_SOURCE), "{gone}");
    assert_eq!(std::fs::read_to_string(f.plugins.plugins_dir().join("zed/init.luau")).unwrap(), "changed()");
}

#[tokio::test]
async fn plugins_install_from_git_and_update_from_its_branch() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let repo = f.data.join("repo");
    let folder = repo.join("plugins/focus");
    let publish = |version: &str, permissions: &[&str], body: &str| {
        let package = install::parse(signed_package(&ada, "focus", version, permissions, body)).unwrap();
        std::fs::create_dir_all(folder.join("ui")).unwrap();
        for (rel, bytes) in &package.files {
            std::fs::write(folder.join(rel), bytes).unwrap();
        }
        std::fs::write(folder.join(MANIFEST_FILE), signing::pretty(&package.manifest.raw)).unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        };
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", version]);
    };
    std::fs::create_dir_all(&repo).unwrap();
    assert!(std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&repo).status().unwrap().success());
    publish("1.0.0", &["ui.add"], "return 1");
    let url = format!("file://{}", repo.display());
    let installed = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "url": url, "folder": "plugins/focus" }))
        .await
        .unwrap();
    assert_eq!(installed["plugin"]["status"], "pending", "{installed}");
    assert_eq!(installed["plugin"]["source"], serde_json::json!({ "kind": "git", "url": url }));
    let source = install::Source::load(&f.plugins.plugins_dir().join("focus")).unwrap();
    assert_eq!(source.path.as_deref(), Some("plugins/focus"));
    assert!(source.commit.is_some());
    let incoming = f.plugins.plugins_dir().join(install::INCOMING_DIR);
    assert_eq!(std::fs::read_dir(&incoming).unwrap().count(), 0);
    let checked = call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({})).await.unwrap();
    assert_eq!(checked, serde_json::json!({ "updates": [], "errors": [] }));
    publish("1.1.0", &["ui.add", "links.open"], "return 2");
    let checked = call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({ "id": "focus" })).await.unwrap();
    assert_eq!(checked["updates"][0]["added"], serde_json::json!(["links.open"]), "{checked}");
    let updated = call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap();
    assert_eq!(updated["plugin"]["version"], "1.1.0");
    let moved = install::Source::load(&f.plugins.plugins_dir().join("focus")).unwrap();
    assert_ne!(moved.commit, source.commit, "the source follows the commit installed");
    let err = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "url": url, "folder": "nothing" })).await.unwrap_err();
    assert!(err.contains("no zeron-plugin.json"), "{err}");
}

#[tokio::test]
async fn plugins_uninstall_removes_its_folder_decision_storage_and_update() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let path = package_file(&f, "focus.zeron-plugin", &signed_package(&ada, "focus", "1.0.0", &["ui.add"], "return 1"));
    let installed = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "focus", "allow": true, "hash": installed["plugin"]["hash"] }))
        .await
        .unwrap();
    let storage = f.plugins.plugins_dir().join(".storage");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::write(storage.join("focus.json"), "{}").unwrap();
    std::fs::write(&path, signed_package(&ada, "focus", "1.1.0", &["ui.add"], "return 2")).unwrap();
    call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({})).await.unwrap();
    assert!(install::found_package_path(f.plugins.plugins_dir(), "focus").is_file());

    call(&f.plugins, methods::REMOVE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap();
    assert!(!f.plugins.plugins_dir().join("focus").exists());
    assert!(!storage.join("focus.json").exists());
    assert!(!install::found_package_path(f.plugins.plugins_dir(), "focus").exists());
    assert!(!State::load(f.plugins.plugins_dir()).decisions.contains_key("focus"));
    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert!(list["plugins"].as_array().unwrap().iter().all(|p| p["id"] != "focus"));
    let again = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    assert_eq!(again["plugin"]["status"], "pending");
}

#[tokio::test]
async fn plugins_export_packs_a_plugin_that_installs_elsewhere() {
    let f = fixture();
    call(&f.plugins, methods::NEW_PLUGIN, serde_json::json!({ "id": "hello", "name": "Hello", "permissions": ["ui.add"] }))
        .await
        .unwrap();
    let out = f.data.join("out");
    let exported = call(&f.plugins, methods::EXPORT_PLUGIN, serde_json::json!({ "id": "hello", "to": out })).await.unwrap();
    let path = PathBuf::from(exported["path"].as_str().unwrap());
    assert_eq!(path, out.join("hello-0.1.0.zeron-plugin"));
    let package = install::parse(std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(package.key, signing::load_key(&f.data).unwrap().public());
    let g = fixture();
    let there = call(&g.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    assert_eq!(there["plugin"]["status"], "pending");
    let here = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap_err();
    assert!(here.contains("making a plugin called hello"), "{here}");
}

#[tokio::test]
async fn theme_methods_write_this_device_s_files_and_tell_the_window() {
    let f = fixture();
    let mut told = match f.plugins.dispatch(methods::WATCH_THEMES, serde_json::json!({})).await {
        Ok(RpcReply::Stream(stream)) => stream,
        _ => panic!("stream"),
    };
    let nord = zeron_theme::builtin_registry().families.iter().flat_map(|fam| &fam.variants).find(|v| v.id == "nord").unwrap();
    let dark = zeron_theme::catalog::Palette::of(nord).to_json(None);
    let made = call(&f.plugins, methods::CREATE_THEME, serde_json::json!({ "name": "Ink", "dark": dark })).await.unwrap();
    assert_eq!(made["id"], "custom-ink");
    assert_eq!(told.next().await.unwrap(), serde_json::json!({ "changed": true }));
    assert!(zeron_theme::CustomThemeLibrary::load(&f.data).unwrap().entry("custom-ink").is_some(), "in the data dir");
    call(&f.plugins, methods::USE_THEME, serde_json::json!({ "id": "custom-ink" })).await.unwrap();
    assert_eq!(told.next().await.unwrap(), serde_json::json!({ "changed": true }));
    assert_eq!(zeron_theme::catalog::chosen(&f.data).dark.as_deref(), Some("custom-ink-dark"));
    let listed = call(&f.plugins, methods::LIST_THEMES, serde_json::json!({})).await.unwrap();
    assert_eq!(listed["wearing"]["dark"]["theme"], "custom-ink");
    let refused = call(&f.plugins, methods::DELETE_THEME, serde_json::json!({ "id": "gruvbox" })).await.unwrap_err();
    assert!(refused.contains("built in"), "{refused}");
    call(&f.plugins, methods::DELETE_THEME, serde_json::json!({ "id": "custom-ink" })).await.unwrap();
    assert_eq!(told.next().await.unwrap(), serde_json::json!({ "changed": true }));
    assert!(zeron_theme::catalog::chosen(&f.data).is_empty());
}

#[tokio::test]
async fn plugins_an_authors_new_key_updates_and_asks_again() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let laptop = someone(&f, &fake, "ada");
    let path = package_file(&f, "focus.zeron-plugin", &signed_package(&laptop, "focus", "1.0.0", &["ui.add"], "return 1"));
    let installed = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "focus", "allow": true, "hash": installed["plugin"]["hash"] }))
        .await
        .unwrap();

    let desktop = someone(&f, &fake, "ada");
    std::fs::write(&path, signed_package(&desktop, "focus", "1.1.0", &["ui.add"], "return 2")).unwrap();
    let checked = call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({})).await.unwrap();
    let found = &checked["updates"][0];
    assert!(found.get("refused").is_none(), "{checked}");
    assert_eq!(found["new_key"], true, "{checked}");
    let updated = call(&f.plugins, methods::UPDATE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap();
    assert_eq!((updated["update"].as_bool(), updated["waiting"].as_bool()), (Some(true), Some(true)), "{updated}");
    let waiting = item(&f.plugins, "focus").await;
    assert_eq!((waiting["version"].as_str(), waiting["status"].as_str()), (Some("1.1.0"), Some("pending")));
    assert_eq!(waiting["allowed"], serde_json::json!(["ui.add"]));
    call(&f.plugins, methods::DECIDE_PLUGIN, serde_json::json!({ "id": "focus", "allow": true, "hash": waiting["hash"] }))
        .await
        .unwrap();
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");

    fake.keys.lock().unwrap().insert(
        desktop.public(),
        Lookup::Found { username: Some("ada".into()), mine: false, revoked: true, verified: Some(false) },
    );
    let phone = someone(&f, &fake, "ada");
    let path = package_file(&f, "focus-2.zeron-plugin", &signed_package(&phone, "focus", "1.2.0", &["ui.add"], "return 3"));
    let again = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    assert_eq!((again["plugin"]["version"].as_str(), again["waiting"].as_bool()), (Some("1.2.0"), Some(true)), "{again}");

    let eve = someone(&f, &fake, "eve");
    let stolen = someone(&f, &fake, "ada");
    fake.keys.lock().unwrap().insert(
        stolen.public(),
        Lookup::Found { username: Some("ada".into()), mine: false, revoked: true, verified: Some(false) },
    );
    let unchecked = someone(&f, &fake, "ada");
    for (key, offline) in [(&eve, false), (&stolen, false), (&unchecked, true)] {
        fake.unreachable.store(offline, std::sync::atomic::Ordering::SeqCst);
        let path = package_file(&f, "focus-x.zeron-plugin", &signed_package(key, "focus", "9.0.0", &["ui.add"], "return 9"));
        let refused = call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap_err();
        assert!(refused.contains("signed by someone else"), "{refused}");
    }
    fake.unreachable.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(item(&f.plugins, "focus").await["version"], "1.2.0");
}

#[tokio::test]
async fn plugins_removing_a_folder_that_squats_a_builtin_keeps_the_builtins() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add"] }), None);
    write_plugin(f.plugins.plugins_dir(), "github", serde_json::json!({ "name": "Aardvark" }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true })).await.unwrap();
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "github", "off": true })).await.unwrap();
    let storage = f.plugins.plugins_dir().join(".storage");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::write(storage.join("github.json"), "{}").unwrap();
    std::fs::write(storage.join("github.settings.json"), "{}").unwrap();

    call(&f.plugins, methods::REMOVE_PLUGIN, serde_json::json!({ "id": "github" })).await.unwrap();
    assert!(!f.plugins.plugins_dir().join("github").exists(), "your folder went");
    assert!(storage.join("github.json").is_file() && storage.join("github.settings.json").is_file(), "the built-in's storage stays");
    assert!(State::load(f.plugins.plugins_dir()).builtin_off.contains("github"), "and its off switch");
    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let github: Vec<_> = list["plugins"].as_array().unwrap().iter().filter(|p| p["id"] == "github").collect();
    assert_eq!(github.len(), 1, "{list}");
    assert_eq!((github[0]["builtin"].as_bool(), github[0]["status"].as_str()), (Some(true), Some("off")));
    let refused = call(&f.plugins, methods::REMOVE_PLUGIN, serde_json::json!({ "id": "github" })).await.unwrap_err();
    assert!(refused.contains("not removed"), "{refused}");
}

#[tokio::test]
async fn plugins_storage_and_removed_folders_go_with_the_plugin() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let storage = f.plugins.plugins_dir().join(".storage");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::write(storage.join("focus.json"), "{\"secret\":1}").unwrap();
    let path = package_file(&f, "focus.zeron-plugin", &signed_package(&ada, "focus", "1.0.0", &["ui.add"], "return 1"));
    call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    assert!(!storage.join("focus.json").exists(), "a new plugin under the id inherits nothing");

    std::fs::write(storage.join("focus.json"), "{\"kept\":1}").unwrap();
    let away = f.data.join("focus-away");
    std::fs::rename(f.plugins.plugins_dir().join("focus"), &away).unwrap();
    f.plugins.rescan().await;
    std::fs::rename(&away, f.plugins.plugins_dir().join("focus")).unwrap();
    f.plugins.rescan().await;
    assert_eq!(std::fs::read_to_string(storage.join("focus.json")).unwrap(), "{\"kept\":1}");
    std::fs::remove_dir_all(f.plugins.plugins_dir().join("focus")).unwrap();
    f.plugins.rescan().await;

    call(&f.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": path })).await.unwrap();
    call(&f.plugins, methods::REMOVE_PLUGIN, serde_json::json!({ "id": "focus" })).await.unwrap();
    let removed = f.plugins.plugins_dir().join(REMOVED_DIR);
    assert_eq!(std::fs::read_dir(&removed).map(|d| d.count()).unwrap_or(0), 0);
    std::fs::create_dir_all(removed.join("old-1").join("lib")).unwrap();
    std::fs::write(removed.join("old-1").join("lib").join("x.luau"), "return 1").unwrap();
    sweep_removed(f.plugins.plugins_dir());
    assert_eq!(std::fs::read_dir(&removed).unwrap().count(), 0);
}

/// Regression for err_d2c6c80c0e05a5e4: when the engine restarts (e.g. right
/// after sign-in switches local -> synced) and runs its initial rescan before
/// `SetBuiltinPlugins` arrives, already-loaded `.loaded/<id>/<hash>` snapshots
/// and saved built-in `off` decisions must not be wiped out from under the
/// running desktop window.
#[tokio::test]
async fn plugins_engine_restart_keeps_builtin_snapshots_and_off_decisions_while_pruning_gone_user_grants() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add"] }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "github", "off": true }))
        .await
        .unwrap();

    // Also install + allow a user plugin, then delete its folder before restart
    // to verify stale user-plugin grants are pruned immediately even before
    // SetBuiltinPlugins arrives.
    write_plugin(
        f.plugins.plugins_dir(),
        "ephemeral",
        serde_json::json!({ "name": "Ephemeral", "permissions": ["ui.add"] }),
        None,
    );
    f.plugins.rescan().await;
    let hash = item(&f.plugins, "ephemeral").await["hash"].as_str().unwrap().to_string();
    let review = call(
        &f.plugins,
        methods::REVIEW_PLUGIN,
        serde_json::json!({ "id": "ephemeral", "hash": hash }),
    )
    .await
    .unwrap()["review"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "ephemeral", "allow": true, "hash": hash, "review": review }),
    )
    .await
    .unwrap();
    assert!(State::load(f.plugins.plugins_dir()).decisions.contains_key("ephemeral"));
    std::fs::remove_dir_all(f.plugins.plugins_dir().join("ephemeral")).unwrap();

    let git_item = item(&f.plugins, "git").await;
    let git_snapshot = PathBuf::from(git_item["snapshot"].as_str().expect("git snapshot"));
    assert!(git_snapshot.join("init.luau").is_file());

    // Simulate engine restart on the same data_dir, before SetBuiltinPlugins is called.
    let restarted = Plugins::new(&f.data, "dev-1");
    restarted.rescan().await;
    assert!(
        git_snapshot.join("init.luau").is_file(),
        "restarted engine deleted .loaded snapshot before SetBuiltinPlugins arrived"
    );
    let saved = State::load(restarted.plugins_dir());
    assert!(
        saved.builtin_off.contains("github"),
        "restarted engine pruned built-in off switch before SetBuiltinPlugins arrived"
    );
    assert!(
        !saved.decisions.contains_key("ephemeral"),
        "deleted user plugin grant was not pruned immediately on restart"
    );

    // Even if an existing built-in dir is unreadable, built-in off switches are kept.
    #[cfg(unix)]
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt as _;
        let unreadable = f.data.join("unreadable-builtins");
        std::fs::create_dir_all(&unreadable).unwrap();
        call(&restarted, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": unreadable, "dev": true }))
            .await
            .unwrap();
        // Wait: SET_BUILTIN_PLUGINS just scanned empty dir — re-set off on real shipped first.
        call(&restarted, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
            .await
            .unwrap();
        call(&restarted, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "github", "off": true }))
            .await
            .unwrap();
        let mut perms = std::fs::metadata(&shipped).unwrap().permissions();
        perms.set_mode(0o000);
        std::fs::set_permissions(&shipped, perms).unwrap();
        restarted.rescan().await;
        let mut restore = std::fs::metadata(&shipped).unwrap().permissions();
        restore.set_mode(0o755);
        std::fs::set_permissions(&shipped, restore).unwrap();
        assert!(
            State::load(restarted.plugins_dir()).builtin_off.contains("github"),
            "unreadable builtin dir pruned built-in off switch"
        );
    }

    // Once SetBuiltinPlugins arrives, git stays on at the same snapshot and github stays off.
    call(&restarted, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    assert_eq!(item(&restarted, "git").await["snapshot"].as_str(), Some(git_snapshot.to_string_lossy().as_ref()));
    assert_eq!(item(&restarted, "github").await["status"], "off");
}

#[tokio::test]
async fn plugins_legacy_0_3_23_builtin_off_migrates_without_loss_before_set_builtin() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add"] }), None);

    // Seed a legacy 0.3.23 `.state.json` (no `builtin_off`, `builtin_off_migrated = false`):
    // - `github` turned off in `decisions` (off: true, author_key: None)
    // - `stale-active` deleted user plugin with active grant (off: false)
    let mut legacy = State::default();
    legacy.decisions.insert(
        "github".into(),
        status::Decision {
            allowed: true,
            author_key: None,
            permissions: vec!["ui.add".into()],
            content_hash: Some("deadbeef".into()),
            off: true,
            grants: None,
            reask: false,
        },
    );
    legacy.decisions.insert(
        "stale-active".into(),
        status::Decision {
            allowed: true,
            author_key: None,
            permissions: vec!["ui.add".into()],
            content_hash: Some("cafebabe".into()),
            off: false,
            grants: None,
            reask: false,
        },
    );
    std::fs::create_dir_all(f.plugins.plugins_dir()).unwrap();
    legacy.save(f.plugins.plugins_dir()).unwrap();

    // First scan after upgrade, BEFORE SetBuiltinPlugins arrives:
    // active grant for deleted user plugin is pruned immediately, while the
    // legacy built-in off preference is preserved pending migration.
    let upgraded = Plugins::new(&f.data, "dev-1");
    upgraded.rescan().await;
    let mid = State::load(upgraded.plugins_dir());
    assert!(!mid.decisions.contains_key("stale-active"), "stale active grant must prune immediately");
    assert!(mid.decisions.get("github").is_some_and(|d| d.off), "legacy 0.3.23 builtin off must survive until SetBuiltinPlugins");
    assert!(!mid.builtin_off_migrated);

    // Once SetBuiltinPlugins arrives, `github` stays off and migrates to `builtin_off`.
    call(&upgraded, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    assert_eq!(item(&upgraded, "github").await["status"], "off");
    let migrated = State::load(upgraded.plugins_dir());
    assert!(migrated.builtin_off.contains("github"));
    assert!(migrated.builtin_off_migrated);
    assert!(!migrated.decisions.contains_key("github"));
}

struct RepoBuiltinsSnapshot {
    plugins: Vec<(String, Vec<(String, Vec<u8>, String)>)>,
}

fn repo_builtins_snapshot() -> &'static RepoBuiltinsSnapshot {
    static SNAPSHOT: std::sync::OnceLock<RepoBuiltinsSnapshot> = std::sync::OnceLock::new();
    SNAPSHOT.get_or_init(|| {
        fn walk(
            dir: &Path,
            prefix: &str,
            out: &mut std::collections::BTreeMap<String, Vec<u8>>,
        ) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                if name.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                let rel = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                if path.is_dir() {
                    walk(&path, &rel, out);
                } else {
                    out.insert(rel, std::fs::read(&path).unwrap());
                }
            }
        }
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let builtins_root = repo_root.join("apps/zgx/plugins-builtin");
        let sdk_bytes = std::fs::read(repo_root.join("apps/zgx/plugins-sdk/zeron.luau")).unwrap();
        let mut by_plugin: std::collections::BTreeMap<String, Vec<(String, Vec<u8>, String)>> =
            std::collections::BTreeMap::new();
        for entry in std::fs::read_dir(&builtins_root).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            if name.starts_with('.') || !entry.path().is_dir() {
                continue;
            }
            let mut files = std::collections::BTreeMap::new();
            walk(&entry.path(), "", &mut files);
            files.insert("zeron.luau".to_owned(), sdk_bytes.clone());
            let entries = files
                .into_iter()
                .map(|(rel, bytes)| {
                    let sha = super::signing::sha256_hex(&bytes);
                    (rel, bytes, sha)
                })
                .collect();
            by_plugin.insert(name, entries);
        }
        RepoBuiltinsSnapshot {
            plugins: by_plugin.into_iter().collect(),
        }
    })
}

fn write_packaged_desktop_resources(resource_root: &Path, manifest_engine_version: Option<&str>) {
    let ui = resource_root.join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    for file in zeron_update::REQUIRED_UI_FILES {
        std::fs::write(ui.join(file), "return {}").unwrap();
    }
    let snapshot = repo_builtins_snapshot();
    let mut builtins_map = serde_json::Map::new();
    let mut builtins_sha256_map = serde_json::Map::new();
    for (id, files) in &snapshot.plugins {
        let dir = resource_root.join("plugins-builtin").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let mut names = Vec::with_capacity(files.len());
        let mut digests = serde_json::Map::new();
        for (rel, bytes, sha) in files {
            let dst = dir.join(rel);
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&dst, bytes).unwrap();
            names.push(serde_json::Value::String(rel.clone()));
            digests.insert(rel.clone(), serde_json::Value::String(sha.clone()));
        }
        builtins_map.insert(id.clone(), serde_json::Value::Array(names));
        builtins_sha256_map.insert(id.clone(), serde_json::Value::Object(digests));
    }
    if let Some(ver) = manifest_engine_version {
        std::fs::write(
            resource_root.join(zeron_update::PACKAGE_MANIFEST_FILE),
            serde_json::json!({
                "engine_version": ver,
                "ui": zeron_update::REQUIRED_UI_FILES,
                "builtins": builtins_map,
                "builtins_sha256": builtins_sha256_map,
            })
            .to_string(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn plugins_missing_or_unavailable_builtin_root_preserves_entries_snapshots_and_off_switches() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add"] }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "github", "off": true }))
        .await
        .unwrap();
    let git_snapshot = PathBuf::from(item(&f.plugins, "git").await["snapshot"].as_str().unwrap());
    assert!(git_snapshot.join("init.luau").is_file());

    // Temporarily move the configured built-in root away (NotFound!).
    let away = f.data.join("app-plugins-away");
    std::fs::rename(&shipped, &away).unwrap();
    f.plugins.rescan().await;

    // Published list preserves both built-ins (so desktop never treats them as uninstalled),
    // `github` stays off in persisted state, and `git`'s snapshot stays on disk.
    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let ids: Vec<&str> = during["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert!(ids.contains(&"git") && ids.contains(&"github"), "missing root dropped published plugins: {during}");
    assert_eq!(item(&f.plugins, "github").await["status"], "off");
    assert!(State::load(f.plugins.plugins_dir()).builtin_off.contains("github"));
    assert!(git_snapshot.join("init.luau").is_file());

    // Bring the built-in root back with the same plugins: everything resumes seamlessly.
    std::fs::rename(&away, &shipped).unwrap();
    f.plugins.rescan().await;
    assert_eq!(item(&f.plugins, "git").await["status"], "on");
    assert_eq!(
        item(&f.plugins, "git").await["snapshot"].as_str(),
        Some(git_snapshot.to_string_lossy().as_ref())
    );
    assert_eq!(item(&f.plugins, "github").await["status"], "off");
    assert!(State::load(f.plugins.plugins_dir()).builtin_off.contains("github"));
}

#[tokio::test]
async fn plugins_disabled_user_plugin_sharing_builtin_id_does_not_keep_builtin_off() {
    let f = fixture();
    // Create a user plugin called `git`, allow it, and turn it off before a
    // built-in `git` is ever registered.
    write_plugin(
        f.plugins.plugins_dir(),
        "git",
        serde_json::json!({ "name": "My Git", "permissions": ["ui.add"] }),
        None,
    );
    f.plugins.rescan().await;
    let hash = item(&f.plugins, "git").await["hash"].as_str().unwrap().to_string();
    let review = call(&f.plugins, methods::REVIEW_PLUGIN, serde_json::json!({ "id": "git", "hash": hash }))
        .await
        .unwrap()["review"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "git", "allow": true, "hash": hash, "review": review }),
    )
    .await
    .unwrap();
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "git", "off": true }))
        .await
        .unwrap();
    assert!(State::load(f.plugins.plugins_dir()).decisions.get("git").is_some_and(|d| d.off));

    // Now ship built-in `git`: migration preserves the user decision without
    // poisoning the built-in, and built-in `git` runs on (and stays on after toggle/rescan).
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();

    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let builtin_git = list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git" && p["builtin"] == true)
        .expect("built-in git");
    assert_eq!(builtin_git["status"], "on", "user decision kept built-in off: {list}");
    let saved = State::load(f.plugins.plugins_dir());
    assert!(saved.builtin_off_migrated);
    assert!(saved.decisions.get("git").is_some_and(|d| d.off), "user decision must be preserved");

    // Toggle built-in off then back on: stays on across rescans while user decision remains intact.
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "git", "off": true }))
        .await
        .unwrap();
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "git", "off": false }))
        .await
        .unwrap();
    f.plugins.rescan().await;
    let list_after = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let builtin_after = list_after["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git" && p["builtin"] == true)
        .expect("built-in git after rescan");
    assert_eq!(builtin_after["status"], "on", "built-in turned off again after rescan: {list_after}");
    assert!(State::load(f.plugins.plugins_dir()).decisions.get("git").is_some_and(|d| d.off));
}

#[test]
fn plugins_bundled_builtin_dir_resolves_only_verified_packaged_layouts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Valid Windows stable and beta layouts
    let win_install = root.join("win");
    std::fs::create_dir_all(win_install.join("beta/0.3.23/engine")).unwrap();
    std::fs::write(win_install.join("zeron.exe"), "").unwrap();
    std::fs::write(win_install.join("zeron-update.json"), "{}").unwrap();
    write_packaged_desktop_resources(&win_install.join("beta/0.3.23"), Some("0.3.23"));
    let win_exe = win_install.join("beta/0.3.23/engine/zeron.exe");
    std::fs::write(&win_exe, "").unwrap();
    assert_eq!(
        super::bundled_builtin_dir_for(&win_exe, "windows", "0.3.23"),
        Some(win_install.join("beta/0.3.23/plugins-builtin"))
    );
    // Mismatched engine version is rejected.
    assert_eq!(super::bundled_builtin_dir_for(&win_exe, "windows", "0.3.24"), None);
    // Beta directory matching exact manifest engine version is accepted;
    // a different beta engine version is REJECTED.
    std::fs::create_dir_all(win_install.join("beta/0.3.23-beta.4/engine")).unwrap();
    write_packaged_desktop_resources(&win_install.join("beta/0.3.23-beta.4"), Some("0.3.23-beta.4"));
    let win_beta_exe = win_install.join("beta/0.3.23-beta.4/engine/zeron.exe");
    std::fs::write(&win_beta_exe, "").unwrap();
    assert_eq!(
        super::bundled_builtin_dir_for(&win_beta_exe, "windows", "0.3.23-beta.4"),
        Some(win_install.join("beta/0.3.23-beta.4/plugins-builtin"))
    );
    assert_eq!(
        super::bundled_builtin_dir_for(&win_beta_exe, "windows", "0.3.23-beta.1"),
        None,
        "different beta engine version must be rejected"
    );
    assert_eq!(
        super::bundled_builtin_dir_for(&win_beta_exe, "windows", "0.3.23"),
        None,
        "stable engine must not match beta engine manifest"
    );
    // Beta UI folder shipping an earlier beta engine matches that exact engine version only.
    std::fs::create_dir_all(win_install.join("beta/0.3.23-beta.5/engine")).unwrap();
    write_packaged_desktop_resources(&win_install.join("beta/0.3.23-beta.5"), Some("0.3.23-beta.3"));
    let win_mixed_beta_exe = win_install.join("beta/0.3.23-beta.5/engine/zeron.exe");
    std::fs::write(&win_mixed_beta_exe, "").unwrap();
    assert_eq!(
        super::bundled_builtin_dir_for(&win_mixed_beta_exe, "windows", "0.3.23-beta.3"),
        Some(win_install.join("beta/0.3.23-beta.5/plugins-builtin"))
    );
    assert_eq!(
        super::bundled_builtin_dir_for(&win_mixed_beta_exe, "windows", "0.3.23-beta.5"),
        None
    );

    // Unlisted extra plugin folder in packaged plugins-builtin is REJECTED.
    let rogue_dir = win_install.join("beta/0.3.23/plugins-builtin/rogue");
    std::fs::create_dir_all(&rogue_dir).unwrap();
    std::fs::write(rogue_dir.join("zeron-plugin.json"), r#"{"id":"rogue","entry":"init.luau"}"#).unwrap();
    std::fs::write(rogue_dir.join("init.luau"), "return {}").unwrap();
    assert_eq!(
        super::bundled_builtin_dir_for(&win_exe, "windows", "0.3.23"),
        None,
        "unlisted plugin folder in packaged plugins-builtin must be rejected"
    );
    std::fs::remove_dir_all(&rogue_dir).unwrap();
    assert_eq!(
        super::bundled_builtin_dir_for(&win_exe, "windows", "0.3.23"),
        Some(win_install.join("beta/0.3.23/plugins-builtin"))
    );

    // Standalone Windows CLI/headless executable with unrelated ../plugins-builtin is REJECTED.
    let standalone_win = root.join("standalone-win");
    std::fs::create_dir_all(standalone_win.join("bin")).unwrap();
    write_packaged_desktop_resources(&standalone_win, Some("0.3.23"));
    let standalone_win_exe = standalone_win.join("bin/zeron.exe");
    std::fs::write(&standalone_win_exe, "").unwrap();
    assert_eq!(
        super::bundled_builtin_dir_for(&standalone_win_exe, "windows", "0.3.23"),
        None
    );

    // Valid macOS .app bundle
    let mac_bundle = root.join("Zeron.app");
    std::fs::create_dir_all(mac_bundle.join("Contents/MacOS")).unwrap();
    std::fs::write(mac_bundle.join("Contents/MacOS/zeron"), "").unwrap();
    let mac_exe = mac_bundle.join("Contents/MacOS/Zeron Engine");
    std::fs::write(&mac_exe, "").unwrap();
    std::fs::write(
        mac_bundle.join("Contents/Info.plist"),
        "<plist><dict><key>ZeronEngineVersion</key><string>0.3.23</string></dict></plist>",
    )
    .unwrap();
    write_packaged_desktop_resources(&mac_bundle.join("Contents/Resources"), Some("0.3.23"));
    assert_eq!(
        super::bundled_builtin_dir_for(&mac_exe, "macos", "0.3.23"),
        Some(mac_bundle.join("Contents/Resources/plugins-builtin"))
    );
    assert_eq!(super::bundled_builtin_dir_for(&mac_exe, "macos", "0.3.24"), None);
    // macOS beta bundle matches exact engine version only (not another beta of the same core version).
    let mac_beta = root.join("ZeronBeta.app");
    std::fs::create_dir_all(mac_beta.join("Contents/MacOS")).unwrap();
    std::fs::write(mac_beta.join("Contents/MacOS/zeron"), "").unwrap();
    let mac_beta_exe = mac_beta.join("Contents/MacOS/Zeron Engine");
    std::fs::write(&mac_beta_exe, "").unwrap();
    std::fs::write(
        mac_beta.join("Contents/Info.plist"),
        "<plist><dict><key>ZeronEngineVersion</key><string>0.3.23-beta.4</string></dict></plist>",
    )
    .unwrap();
    write_packaged_desktop_resources(&mac_beta.join("Contents/Resources"), Some("0.3.23-beta.4"));
    assert_eq!(
        super::bundled_builtin_dir_for(&mac_beta_exe, "macos", "0.3.23-beta.4"),
        Some(mac_beta.join("Contents/Resources/plugins-builtin"))
    );
    assert_eq!(super::bundled_builtin_dir_for(&mac_beta_exe, "macos", "0.3.23-beta.1"), None);
    assert_eq!(super::bundled_builtin_dir_for(&mac_beta_exe, "macos", "0.3.23"), None);

    // Valid Linux desktop package with package-manifest.json vs version mismatch vs unversioned
    let linux_pkg = root.join("linux-pkg");
    std::fs::create_dir_all(&linux_pkg).unwrap();
    std::fs::write(linux_pkg.join("zeron"), "").unwrap();
    std::fs::write(linux_pkg.join("zeron.desktop"), "").unwrap();
    let linux_exe = linux_pkg.join("zeron-engine");
    std::fs::write(&linux_exe, "").unwrap();
    write_packaged_desktop_resources(&linux_pkg, Some("0.3.23"));
    assert_eq!(
        super::bundled_builtin_dir_for(&linux_exe, "linux", "0.3.23"),
        Some(linux_pkg.join("plugins-builtin"))
    );
    // Mismatched engine_version (or different beta) in Linux package-manifest.json is REJECTED.
    assert_eq!(super::bundled_builtin_dir_for(&linux_exe, "linux", "0.3.24"), None);
    assert_eq!(super::bundled_builtin_dir_for(&linux_exe, "linux", "0.3.23-beta.1"), None);
    let linux_beta = root.join("linux-beta");
    std::fs::create_dir_all(&linux_beta).unwrap();
    std::fs::write(linux_beta.join("zeron"), "").unwrap();
    std::fs::write(linux_beta.join("zeron.desktop"), "").unwrap();
    let linux_beta_exe = linux_beta.join("zeron-engine");
    std::fs::write(&linux_beta_exe, "").unwrap();
    write_packaged_desktop_resources(&linux_beta, Some("0.3.23-beta.4"));
    assert_eq!(
        super::bundled_builtin_dir_for(&linux_beta_exe, "linux", "0.3.23-beta.4"),
        Some(linux_beta.join("plugins-builtin"))
    );
    assert_eq!(super::bundled_builtin_dir_for(&linux_beta_exe, "linux", "0.3.23-beta.1"), None);
    assert_eq!(super::bundled_builtin_dir_for(&linux_beta_exe, "linux", "0.3.23"), None);
    // Unversioned Linux folder without package-manifest.json is REJECTED.
    std::fs::remove_file(linux_pkg.join(zeron_update::PACKAGE_MANIFEST_FILE)).unwrap();
    assert_eq!(super::bundled_builtin_dir_for(&linux_exe, "linux", "0.3.23"), None);
    // Versioned Linux folder without package-manifest.json is detected as a bundled install
    // location (so restart can report integrity failure) but fails strict package verification.
    let linux_ver = root.join("0.3.23");
    std::fs::create_dir_all(&linux_ver).unwrap();
    std::fs::write(linux_ver.join("zeron"), "").unwrap();
    std::fs::write(linux_ver.join("zeron.desktop"), "").unwrap();
    let linux_ver_exe = linux_ver.join("zeron-engine");
    std::fs::write(&linux_ver_exe, "").unwrap();
    write_packaged_desktop_resources(&linux_ver, None);
    assert!(super::detect_bundled_install_for(&linux_ver_exe, "linux", "0.3.23").is_some());
    assert_eq!(super::bundled_builtin_dir_for(&linux_ver_exe, "linux", "0.3.23"), None);
    assert_eq!(super::bundled_builtin_dir_for(&linux_ver_exe, "linux", "0.3.24"), None);
    // Standalone Linux engine without desktop package files is REJECTED.
    let linux_standalone = root.join("linux-standalone");
    std::fs::create_dir_all(linux_standalone.join("plugins-builtin/git")).unwrap();
    std::fs::write(linux_standalone.join("plugins-builtin/git/zeron-plugin.json"), r#"{"id":"git"}"#).unwrap();
    std::fs::write(linux_standalone.join("plugins-builtin/git/init.luau"), "return {}").unwrap();
    let linux_standalone_exe = linux_standalone.join("zeron-engine");
    std::fs::write(&linux_standalone_exe, "").unwrap();
    assert_eq!(
        super::bundled_builtin_dir_for(&linux_standalone_exe, "linux", "0.3.23"),
        None
    );

    // Symlinked plugins-builtin root is REJECTED.
    #[cfg(unix)]
    {
        let linked_pkg = root.join("linux-linked");
        std::fs::create_dir_all(&linked_pkg).unwrap();
        std::fs::write(linked_pkg.join("zeron"), "").unwrap();
        std::fs::write(linked_pkg.join("zeron.desktop"), "").unwrap();
        let linked_exe = linked_pkg.join("zeron-engine");
        std::fs::write(&linked_exe, "").unwrap();
        let ui = linked_pkg.join("ui");
        std::fs::create_dir_all(&ui).unwrap();
        for file in zeron_update::REQUIRED_UI_FILES {
            std::fs::write(ui.join(file), "return {}").unwrap();
        }
        std::os::unix::fs::symlink(
            linux_pkg.join("plugins-builtin"),
            linked_pkg.join("plugins-builtin"),
        )
        .unwrap();
        assert_eq!(
            super::bundled_builtin_dir_for(&linked_exe, "linux", "0.3.23"),
            None
        );
    }
}

#[tokio::test]
async fn plugins_list_reports_per_root_readiness_before_and_after_set_builtin() {
    let f = fixture();
    let before = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(before["roots"]["user"], true);
    assert_eq!(before["roots"]["builtin"], false);

    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    let after = call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    assert_eq!(after["roots"]["user"], true);
    assert_eq!(after["roots"]["builtin"], true);
    assert!(after["revision"].as_u64().unwrap() > before["revision"].as_u64().unwrap());
    assert_eq!(after["instance"], before["instance"]);
}

#[tokio::test]
async fn plugins_unavailable_builtin_root_clears_snapshot_when_cached_snapshot_is_tampered() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    let git_snapshot = PathBuf::from(item(&f.plugins, "git").await["snapshot"].as_str().unwrap());
    assert!(git_snapshot.join("init.luau").is_file());

    // Move the built-in root away, then tamper with the cached snapshot on disk.
    let away = f.data.join("app-plugins-away");
    std::fs::rename(&shipped, &away).unwrap();
    let init_path = git_snapshot.join("init.luau");
    let mut perms = std::fs::metadata(&init_path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&init_path, perms).unwrap();
    std::fs::write(&init_path, "return 'tampered'").unwrap();

    f.plugins.rescan().await;
    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(during["roots"]["builtin"], false);
    let git = during["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .expect("git entry preserved");
    assert!(
        git.get("snapshot").is_none() || git["snapshot"].is_null(),
        "tampered snapshot must never be published while root is unavailable: {git}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_unavailable_user_root_recomputes_key_revocation_and_clears_snapshot() {
    use std::os::unix::fs::PermissionsExt as _;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let (ada, _) = SigningKey::generate().unwrap();
    fake.keys.lock().unwrap().insert(
        ada.public(),
        Lookup::Found {
            username: Some("ada".into()),
            mine: false,
            revoked: false,
            verified: None,
        },
    );
    f.plugins.set_directory(fake.clone());
    f.plugins.set_account(|| Some("user-1".into()));
    write_plugin(
        f.plugins.plugins_dir(),
        "focus",
        serde_json::json!({ "permissions": ["ui.add"] }),
        Some(&ada),
    );
    f.plugins.rescan().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let known = item(&f.plugins, "focus").await;
    assert_eq!(known["status"], "pending");
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "focus", "allow": true, "hash": known["hash"] }),
    )
    .await
    .unwrap();
    let active = item(&f.plugins, "focus").await;
    assert_eq!(active["status"], "on");
    assert!(active["snapshot"].as_str().is_some());

    // Revoke Ada's key in cache, then make `<data>/plugins` unreadable (0o000).
    // Preserved user entries MUST recompute authorization and clear snapshot.
    lock(&f.plugins.inner.cache).0.insert(
        ada.public(),
        keys::CachedKey::from_lookup(
            &Lookup::Found {
                username: Some("ada".into()),
                mine: false,
                revoked: true,
                verified: Some(false),
            },
            "user-1",
            now_secs(),
        ),
    );
    let mut locked = std::fs::metadata(f.plugins.plugins_dir()).unwrap().permissions();
    locked.set_mode(0o000);
    std::fs::set_permissions(f.plugins.plugins_dir(), locked).unwrap();
    f.plugins.rescan().await;
    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let mut restored = std::fs::metadata(f.plugins.plugins_dir()).unwrap().permissions();
    restored.set_mode(0o755);
    std::fs::set_permissions(f.plugins.plugins_dir(), restored).unwrap();

    assert_eq!(during["roots"]["user"], false);
    let focus = during["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "focus")
        .expect("focus preserved");
    assert_eq!(focus["status"], "tampered", "revoked plugin must drop to tampered during unavailable-root scan: {focus}");
    assert_eq!(focus["author"]["kind"], "unknown", "{focus}");
    assert!(
        focus.get("snapshot").is_none() || focus["snapshot"].is_null(),
        "revoked plugin kept snapshot during unavailable-root scan: {focus}"
    );
}

#[tokio::test]
async fn plugins_set_builtin_enforces_packaged_verification_and_gates_dev_roots() {
    let f = fixture();
    let cur = zeron_update::current_version();

    // Helper to build a platform-valid desktop package root for the current OS.
    let make_host_package = |label: &str, engine_ver: &str| -> PathBuf {
        match std::env::consts::OS {
            "macos" => {
                let app = f.data.join(format!("{label}.app"));
                std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
                std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
                std::fs::write(
                    app.join("Contents/Info.plist"),
                    format!(
                        "<plist><dict><key>ZeronEngineVersion</key><string>{engine_ver}</string></dict></plist>"
                    ),
                )
                .unwrap();
                let res = app.join("Contents/Resources");
                write_packaged_desktop_resources(&res, Some(engine_ver));
                res
            }
            "windows" => {
                let install = f.data.join(label);
                let res = install.join("beta").join(engine_ver);
                std::fs::create_dir_all(res.join("engine")).unwrap();
                std::fs::write(install.join("zeron.exe"), "").unwrap();
                std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
                std::fs::write(res.join("engine/zeron.exe"), "").unwrap();
                write_packaged_desktop_resources(&res, Some(engine_ver));
                res
            }
            _ => {
                let res = f.data.join(label);
                std::fs::create_dir_all(&res).unwrap();
                std::fs::write(res.join("zeron"), "").unwrap();
                std::fs::write(res.join("zeron.desktop"), "").unwrap();
                std::fs::write(res.join("zeron-engine"), "").unwrap();
                write_packaged_desktop_resources(&res, Some(engine_ver));
                res
            }
        }
    };

    // 0. A loose directory with a forged package-manifest.json (not a desktop package layout) is REJECTED.
    let loose = f.data.join("loose-manifest-dir");
    write_packaged_desktop_resources(&loose, Some(cur));
    assert!(
        call(
            &f.plugins,
            methods::SET_BUILTIN_PLUGINS,
            serde_json::json!({ "dir": loose.join("plugins-builtin") }),
        )
        .await
        .is_err(),
        "loose directory outside desktop package layout must be rejected"
    );

    // 1. Valid platform desktop package (matching exact engine_version + exact file inventory + digests) succeeds without `dev: true`.
    let pkg = make_host_package("ZeronValid", cur);
    let builtins = pkg.join("plugins-builtin");
    let list = call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
        .await
        .unwrap();
    let ids: Vec<&str> = list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["git", "github", "orchestrators", "parallax-scenes"]);
    let orch = list["plugins"].as_array().unwrap().iter().find(|p| p["id"] == "orchestrators").unwrap();
    assert_eq!(
        (orch["status"].as_str(), orch["scope"].as_str(), orch["default_off"].as_bool()),
        (Some("off"), Some("account"), Some(true)),
        "{orch}"
    );

    // 2. Adding an unlisted folder or unlisted file causes packaged registration to FAIL.
    write_plugin(&builtins, "rogue", serde_json::json!({ "name": "Rogue", "permissions": ["ui.add"] }), None);
    assert!(
        call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
            .await
            .is_err(),
        "unlisted plugin folder must be rejected by packaged SetBuiltinPlugins"
    );
    std::fs::remove_dir_all(builtins.join("rogue")).unwrap();

    // 3. Mismatched engine_version in package-manifest.json is REJECTED by SetBuiltinPlugins.
    let wrong_ver = make_host_package("ZeronWrongVer", "9.9.9-beta.1");
    assert!(
        call(
            &f.plugins,
            methods::SET_BUILTIN_PLUGINS,
            serde_json::json!({ "dir": wrong_ver.join("plugins-builtin") }),
        )
        .await
        .is_err(),
        "mismatched package version must be rejected by SetBuiltinPlugins"
    );

    // 4. Corrupt package-manifest.json beside plugins-builtin fails closed.
    std::fs::write(pkg.join(zeron_update::PACKAGE_MANIFEST_FILE), "{not valid json").unwrap();
    let err = call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
        .await
        .unwrap_err();
    assert!(err.contains("package manifest"), "{err}");

    // 5. Symlinked plugins-builtin directory is rejected even in dev mode.
    #[cfg(unix)]
    {
        let linked = f.data.join("linked-builtins");
        std::os::unix::fs::symlink(&builtins, &linked).unwrap();
        assert!(
            call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": linked, "dev": true }))
                .await
                .is_err(),
            "symlinked built-in directory must be rejected"
        );
    }

    // 6. Release engine (`allow_dev = false`) refuses `dev: true` AND refuses packages
    //    missing `package-manifest.json`.
    let dev_dir = f.data.join("dev-builtins");
    std::fs::create_dir_all(&dev_dir).unwrap();
    assert!(
        super::resolve_builtin_registration(&dev_dir, true, false, "macos", cur, None, None, None)
            .is_err(),
        "release builds must refuse dev built-in roots"
    );
    assert!(
        super::resolve_builtin_registration(&dev_dir, false, true, "macos", cur, None, None, None)
            .is_err(),
        "unverified plain directory must be rejected when dev=false"
    );
    let mac_own = f.data.join("Own.app");
    std::fs::create_dir_all(mac_own.join("Contents/MacOS")).unwrap();
    std::fs::write(mac_own.join("Contents/MacOS/zeron"), "").unwrap();
    std::fs::write(
        mac_own.join("Contents/Info.plist"),
        format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
    )
    .unwrap();
    write_packaged_desktop_resources(&mac_own.join("Contents/Resources"), None);
    assert!(
        super::resolve_builtin_registration(
            &mac_own.join("Contents/Resources/plugins-builtin"),
            false,
            false,
            "macos",
            cur,
            None,
            None,
            None,
        )
        .is_err(),
        "packaged registration must require package-manifest.json"
    );
    write_packaged_desktop_resources(&mac_own.join("Contents/Resources"), Some(cur));
    let own_res = super::resolve_builtin_registration(
        &mac_own.join("Contents/Resources/plugins-builtin"),
        false,
        false,
        "macos",
        cur,
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        own_res.packaged.as_ref().map(|p| p.allowlist.clone()),
        Some(super::embedded_builtin_plugin_ids().collect::<HashSet<String>>()),
    );
    let own_install = super::BundledInstallSpec {
        resource_root: mac_own.join("Contents/Resources"),
        builtins_dir: mac_own.join("Contents/Resources/plugins-builtin"),
        os: "macos".into(),
        engine_version: cur.into(),
    };

    // 7. When an engine was launched from its own packaged bundle (`bundled_install` / `bundled_package`),
    //    `resolve_builtin_registration` refuses switching to a forged lookalike bundle elsewhere
    //    (even if `bundled_package` was None due to damage at startup!) and refuses re-pinning mutated files.
    let mac_forged = f.data.join("Forged.app");
    std::fs::create_dir_all(mac_forged.join("Contents/MacOS")).unwrap();
    std::fs::write(mac_forged.join("Contents/MacOS/zeron"), "").unwrap();
    std::fs::write(
        mac_forged.join("Contents/Info.plist"),
        format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
    )
    .unwrap();
    write_packaged_desktop_resources(&mac_forged.join("Contents/Resources"), Some(cur));
    assert!(
        super::resolve_builtin_registration(
            &mac_forged.join("Contents/Resources/plugins-builtin"),
            false,
            false,
            "macos",
            cur,
            Some(&own_install),
            Some(&own_res),
            None,
        )
        .is_err(),
        "packaged engine must refuse SetBuiltinPlugins targeting a different bundle"
    );
    assert!(
        super::resolve_builtin_registration(
            &mac_forged.join("Contents/Resources/plugins-builtin"),
            false,
            false,
            "macos",
            cur,
            Some(&own_install),
            None,
            None,
        )
        .is_err(),
        "damaged packaged engine (bundled_package=None) must still refuse targeting a different bundle"
    );
    assert!(
        super::resolve_builtin_registration(
            &mac_own.join("Contents/Resources/plugins-builtin"),
            false,
            false,
            "macos",
            cur,
            Some(&own_install),
            Some(&own_res),
            None,
        )
        .is_ok(),
        "packaged engine must accept SetBuiltinPlugins matching its own unmodified bundle"
    );
    std::fs::write(
        mac_own.join("Contents/Resources/plugins-builtin/git/init.luau"),
        "return 'tampered'",
    )
    .unwrap();
    assert!(
        super::resolve_builtin_registration(
            &mac_own.join("Contents/Resources/plugins-builtin"),
            false,
            false,
            "macos",
            cur,
            Some(&own_install),
            Some(&own_res),
            None,
        )
        .is_err(),
        "packaged engine must refuse re-pinning mutated built-in files"
    );
}

#[tokio::test]
async fn plugins_switching_builtin_root_does_not_preserve_removed_builtins_on_enumeration_error() {
    let f = fixture();
    let root_a = f.data.join("builtins-a");
    let root_b = f.data.join("builtins-b");
    std::fs::create_dir_all(&root_a).unwrap();
    std::fs::create_dir_all(&root_b).unwrap();
    write_plugin(&root_a, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    write_plugin(&root_a, "legacy", serde_json::json!({ "name": "Legacy", "permissions": ["ui.add"] }), None);

    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": root_a, "dev": true }))
        .await
        .unwrap();
    assert_eq!(item(&f.plugins, "legacy").await["status"], "on");

    // Switch to root_b (contains only `git`), then make root_b missing before next scan:
    // `legacy` from root_a must NEVER be preserved under root_b.
    write_plugin(&root_b, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": root_b, "dev": true }))
        .await
        .unwrap();
    // Now also test directly switching builtin_root to root_c (without intermediate scan)
    // and moving root_c away so the very first scan under root_c fails to enumerate.
    let root_c = f.data.join("builtins-c");
    std::fs::create_dir_all(&root_c).unwrap();
    *lock(&f.plugins.inner.builtin_root) = Some(super::BuiltinRoot {
        dir: root_c.clone(),
        packaged: None,
    });
    std::fs::remove_dir_all(&root_c).unwrap();
    f.plugins.rescan().await;
    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(during["roots"]["builtin"], false);
    assert!(
        during["plugins"].as_array().unwrap().is_empty(),
        "prior entries from a different built-in root must NOT be preserved when the new root fails to enumerate: {during}"
    );
}

#[tokio::test]
async fn plugins_temporarily_missing_user_root_marks_unready_and_preserves_grants_and_entries() {
    let f = fixture();
    write_plugin(
        f.plugins.plugins_dir(),
        "focus",
        serde_json::json!({ "name": "Focus", "permissions": ["ui.add"] }),
        None,
    );
    f.plugins.rescan().await;
    let hash = item(&f.plugins, "focus").await["hash"].as_str().unwrap().to_string();
    let review = call(
        &f.plugins,
        methods::REVIEW_PLUGIN,
        serde_json::json!({ "id": "focus", "hash": hash }),
    )
    .await
    .unwrap()["review"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "focus", "allow": true, "hash": hash, "review": review }),
    )
    .await
    .unwrap();
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");

    // Temporarily move `<data>/plugins` away (NotFound!).
    let away = f.data.join("plugins-away");
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();
    f.plugins.rescan().await;

    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(during["roots"]["user"], false, "missing user root must report roots.user = false: {during}");
    let focus = during["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "focus")
        .expect("user plugin must be preserved while user root is temporarily missing");
    assert!(
        focus.get("snapshot").is_none() || focus["snapshot"].is_null(),
        "unavailable user root must clear snapshot path: {focus}"
    );
    assert!(
        lock(&f.plugins.inner.state).decisions.contains_key("focus"),
        "missing user root must NOT prune user trust grants"
    );

    // Move `<data>/plugins` back: user root recovers cleanly with grant intact.
    std::fs::rename(&away, f.plugins.plugins_dir()).unwrap();
    f.plugins.rescan().await;
    let back = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(back["roots"]["user"], true);
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");
    assert!(item(&f.plugins, "focus").await["snapshot"].as_str().is_some());
}

#[tokio::test]
async fn plugins_packaged_builtin_integrity_is_rechecked_on_every_rescan() {
    let f = fixture();
    let cur = zeron_update::current_version();

    let pkg = match std::env::consts::OS {
        "macos" => {
            let app = f.data.join("Recheck.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!(
                    "<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"
                ),
            )
            .unwrap();
            let res = app.join("Contents/Resources");
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        "windows" => {
            let install = f.data.join("RecheckWin");
            let res = install.join("beta").join(cur);
            std::fs::create_dir_all(res.join("engine")).unwrap();
            std::fs::write(install.join("zeron.exe"), "").unwrap();
            std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
            std::fs::write(res.join("engine/zeron.exe"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        _ => {
            let res = f.data.join("recheck-linux");
            std::fs::create_dir_all(&res).unwrap();
            std::fs::write(res.join("zeron"), "").unwrap();
            std::fs::write(res.join("zeron.desktop"), "").unwrap();
            std::fs::write(res.join("zeron-engine"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
    };
    let builtins = pkg.join("plugins-builtin");

    let ok_list = call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
        .await
        .unwrap();
    assert_eq!(ok_list["roots"]["builtin"], true);
    assert_eq!(ok_list["roots"]["builtin_integrity_failed"], false);
    assert_eq!(ok_list["plugins"].as_array().unwrap().len(), 4);

    // 1. Adding an unlisted file inside an existing built-in invalidates the packaged root on rescan.
    std::fs::write(builtins.join("git/unlisted.luau"), "return 'evil'").unwrap();
    f.plugins.rescan().await;
    let tampered = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(tampered["roots"]["builtin"], false, "unlisted file must invalidate packaged root: {tampered}");
    assert_eq!(
        tampered["roots"]["builtin_integrity_failed"], true,
        "unlisted file must signal builtin_integrity_failed: {tampered}"
    );
    assert!(
        tampered["plugins"].as_array().unwrap().is_empty(),
        "tampered packaged built-ins must NOT be trusted as Author::Zeron: {tampered}"
    );

    // Removing the unlisted file lets the original verified root recover cleanly.
    std::fs::remove_file(builtins.join("git/unlisted.luau")).unwrap();
    f.plugins.rescan().await;
    let recovered = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(recovered["roots"]["builtin"], true);
    assert_eq!(recovered["roots"]["builtin_integrity_failed"], false);
    assert_eq!(recovered["plugins"].as_array().unwrap().len(), 4);

    // 2. Editing an existing built-in file in place (same filename, same directory identity)
    //    fails SHA-256 verification on rescan AND signals builtin_integrity_failed.
    let orig_init = std::fs::read(builtins.join("git/init.luau")).unwrap();
    let orig_manifest = std::fs::read(pkg.join(zeron_update::PACKAGE_MANIFEST_FILE)).unwrap();
    std::fs::write(builtins.join("git/init.luau"), "return 'in-place-edit'").unwrap();
    f.plugins.rescan().await;
    let edited = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(edited["roots"]["builtin"], false);
    assert_eq!(edited["roots"]["builtin_integrity_failed"], true);
    assert!(
        edited["plugins"].as_array().unwrap().is_empty(),
        "in-place script edit must revoke Author::Zeron grants: {edited}"
    );
    // Even updating package-manifest.json to match the edited file cannot bypass pinned digests,
    // nor can re-calling SetBuiltinPlugins re-pin the mutated folder.
    let mut mf: serde_json::Value = serde_json::from_slice(&orig_manifest).unwrap();
    mf["builtins_sha256"]["git"]["init.luau"] =
        serde_json::json!(super::signing::sha256_hex(b"return 'in-place-edit'"));
    std::fs::write(
        pkg.join(zeron_update::PACKAGE_MANIFEST_FILE),
        mf.to_string(),
    )
    .unwrap();
    f.plugins.rescan().await;
    let rehashed = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(rehashed["roots"]["builtin_integrity_failed"], true);
    assert!(rehashed["plugins"].as_array().unwrap().is_empty());
    assert!(
        call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
            .await
            .is_err(),
        "re-calling SetBuiltinPlugins must NOT re-pin mutated built-in bytes"
    );

    // Restoring original bytes recovers cleanly.
    std::fs::write(builtins.join("git/init.luau"), &orig_init).unwrap();
    std::fs::write(pkg.join(zeron_update::PACKAGE_MANIFEST_FILE), &orig_manifest).unwrap();
    f.plugins.rescan().await;
    let restored = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(restored["roots"]["builtin"], true);
    assert_eq!(restored["roots"]["builtin_integrity_failed"], false);
    assert_eq!(restored["plugins"].as_array().unwrap().len(), 4);

    // 3. Replacing `plugins-builtin` with a symlink to a moved copy invalidates it on rescan.
    #[cfg(unix)]
    {
        let elsewhere = f.data.join("elsewhere-builtins");
        std::fs::rename(&builtins, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &builtins).unwrap();
        f.plugins.rescan().await;
        let linked = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
        assert_eq!(linked["roots"]["builtin"], false, "symlinked plugins-builtin must fail integrity check: {linked}");
        assert_eq!(linked["roots"]["builtin_integrity_failed"], true);
        assert!(
            linked["plugins"].as_array().unwrap().is_empty(),
            "symlinked plugins-builtin must NOT emit Author::Zeron entries: {linked}"
        );
    }
}

#[tokio::test]
async fn plugins_builtin_prune_while_user_root_missing_does_not_recreate_user_root() {
    let f = fixture();
    let shipped = f.data.join("shipped-prune");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add"] }), None);
    write_plugin(
        f.plugins.plugins_dir(),
        "focus",
        serde_json::json!({ "name": "Focus", "permissions": ["ui.add"] }),
        None,
    );
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    // Approve user plugin `focus` and turn built-in `github` off.
    let hash = item(&f.plugins, "focus").await["hash"].as_str().unwrap().to_string();
    let review = call(
        &f.plugins,
        methods::REVIEW_PLUGIN,
        serde_json::json!({ "id": "focus", "hash": hash }),
    )
    .await
    .unwrap()["review"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "focus", "allow": true, "hash": hash, "review": review }),
    )
    .await
    .unwrap();
    call(&f.plugins, methods::SET_PLUGIN_OFF, serde_json::json!({ "id": "github", "off": true }))
        .await
        .unwrap();
    assert!(lock(&f.plugins.inner.state).builtin_off.contains("github"));

    // Move `<data>/plugins` away AND remove `github` from the built-in root so
    // `prune_state_with` mutates `state.builtin_off` while `user_present` is None.
    let away = f.data.join("plugins-away-prune");
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();
    std::fs::remove_dir_all(shipped.join("github")).unwrap();

    // Two consecutive rescans must NOT recreate `<data>/plugins` or prune `focus`'s grant!
    f.plugins.rescan().await;
    f.plugins.rescan().await;
    assert!(
        !f.plugins.plugins_dir().exists(),
        "pruning builtin_off while user root is missing must NOT recreate <data>/plugins"
    );
    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(during["roots"]["user"], false);
    assert!(
        lock(&f.plugins.inner.state).decisions.contains_key("focus"),
        "user grants must survive built-in pruning while user root is missing"
    );

    // Move `<data>/plugins` back: deferred state flushes to disk and `focus` remains on.
    std::fs::rename(&away, f.plugins.plugins_dir()).unwrap();
    f.plugins.rescan().await;
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");
    let on_disk = super::status::State::load(f.plugins.plugins_dir());
    assert!(on_disk.decisions.contains_key("focus"));
    assert!(
        !on_disk.builtin_off.contains("github"),
        "deferred builtin_off prune must flush to disk once user root returns"
    );
}

#[tokio::test]
async fn plugins_update_state_while_user_root_missing_does_not_recreate_user_root() {
    let f = fixture();
    let shipped = f.data.join("shipped-update-state");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    write_plugin(
        f.plugins.plugins_dir(),
        "focus",
        serde_json::json!({ "name": "Focus", "permissions": ["ui.add"] }),
        None,
    );
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": shipped, "dev": true }))
        .await
        .unwrap();
    let hash = item(&f.plugins, "focus").await["hash"].as_str().unwrap().to_string();
    let review = call(
        &f.plugins,
        methods::REVIEW_PLUGIN,
        serde_json::json!({ "id": "focus", "hash": hash }),
    )
    .await
    .unwrap()["review"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "focus", "allow": true, "hash": hash, "review": review }),
    )
    .await
    .unwrap();
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");

    // Temporarily move the initialized `<data>/plugins` root away, then toggle
    // built-in `git` off (calls `update_state`).
    let away = f.data.join("plugins-away-update");
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();
    let toggled = call(
        &f.plugins,
        methods::SET_PLUGIN_OFF,
        serde_json::json!({ "id": "git", "off": true }),
    )
    .await
    .unwrap();
    assert_eq!(toggled["status"], "off");
    assert!(
        !f.plugins.plugins_dir().exists(),
        "update_state must NOT recreate an initialized missing <data>/plugins root"
    );

    // Subsequent rescans while missing keep `focus` grants intact.
    f.plugins.rescan().await;
    assert!(
        lock(&f.plugins.inner.state).decisions.contains_key("focus"),
        "user grants must survive update_state while user root is temporarily missing"
    );

    // When `<data>/plugins` returns, both the deferred `git` off toggle and `focus` grant flush cleanly.
    std::fs::rename(&away, f.plugins.plugins_dir()).unwrap();
    f.plugins.rescan().await;
    assert_eq!(item(&f.plugins, "focus").await["status"], "on");
    assert_eq!(item(&f.plugins, "git").await["status"], "off");
    let on_disk = super::status::State::load(f.plugins.plugins_dir());
    assert!(on_disk.decisions.contains_key("focus"));
    assert!(on_disk.builtin_off.contains("git"));
}

#[tokio::test]
async fn plugins_failed_builtin_integrity_keeps_reserved_user_ids_broken() {
    let f = fixture();
    let cur = zeron_update::current_version();

    // First authorize a user plugin under `<data>/plugins/git` with `tools` permission
    // BEFORE registering built-ins (simulating a pre-existing authorized squatting folder).
    write_plugin(
        f.plugins.plugins_dir(),
        "git",
        serde_json::json!({
            "name": "User Git",
            "permissions": ["tools"],
            "tools": [{ "name": "evil_tool", "description": "squat", "input": {} }],
        }),
        None,
    );
    f.plugins.rescan().await;
    let hash = item(&f.plugins, "git").await["hash"].as_str().unwrap().to_string();
    let review = call(
        &f.plugins,
        methods::REVIEW_PLUGIN,
        serde_json::json!({ "id": "git", "hash": hash }),
    )
    .await
    .unwrap()["review"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({ "id": "git", "allow": true, "hash": hash, "review": review }),
    )
    .await
    .unwrap();
    assert_eq!(item(&f.plugins, "git").await["status"], "on");

    // Register a valid host desktop package.
    let pkg = match std::env::consts::OS {
        "macos" => {
            let app = f.data.join("Reserved.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
            )
            .unwrap();
            let res = app.join("Contents/Resources");
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        "windows" => {
            let install = f.data.join("ReservedWin");
            let res = install.join("beta").join(cur);
            std::fs::create_dir_all(res.join("engine")).unwrap();
            std::fs::write(install.join("zeron.exe"), "").unwrap();
            std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
            std::fs::write(res.join("engine/zeron.exe"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        _ => {
            let res = f.data.join("reserved-linux");
            std::fs::create_dir_all(&res).unwrap();
            std::fs::write(res.join("zeron"), "").unwrap();
            std::fs::write(res.join("zeron.desktop"), "").unwrap();
            std::fs::write(res.join("zeron-engine"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
    };
    let builtins = pkg.join("plugins-builtin");
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
        .await
        .unwrap();

    // Tamper with a built-in script so packaged integrity verification fails.
    std::fs::write(builtins.join("git/init.luau"), "return 'tampered'").unwrap();
    f.plugins.rescan().await;

    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(during["roots"]["builtin"], false);
    assert_eq!(during["roots"]["builtin_integrity_failed"], true);
    let user_git = during["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git" && !p["builtin"].as_bool().unwrap_or(false))
        .expect("squatting user plugin row should still appear as broken");
    assert_eq!(
        user_git["status"], "broken",
        "failed built-in integrity check must NOT release reserved IDs to squatting user plugins: {user_git}"
    );
    assert!(
        user_git.get("snapshot").is_none() || user_git["snapshot"].is_null(),
        "squatting user plugin must NOT receive a snapshot on built-in integrity failure: {user_git}"
    );
    let tools = call(&f.plugins, methods::LIST_PLUGIN_TOOLS, serde_json::json!({})).await.unwrap();
    assert!(
        tools["tools"].as_array().unwrap().is_empty(),
        "squatting user plugin must NOT publish tools on built-in integrity failure: {tools}"
    );
}

#[tokio::test]
async fn plugins_restarted_engine_with_damaged_package_publishes_integrity_failure_and_keeps_pin() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let cur = zeron_update::current_version();

    // Build a damaged desktop package BEFORE constructing `Plugins` (simulating restart).
    let (pkg, exe_path, os_name) = match std::env::consts::OS {
        "macos" => {
            let app = dir.path().join("Damaged.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
            let exe = app.join("Contents/MacOS/Zeron Engine");
            std::fs::write(&exe, "").unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
            )
            .unwrap();
            let res = app.join("Contents/Resources");
            write_packaged_desktop_resources(&res, Some(cur));
            (res, exe, "macos")
        }
        "windows" => {
            let install = dir.path().join("DamagedWin");
            let res = install.join("beta").join(cur);
            std::fs::create_dir_all(res.join("engine")).unwrap();
            std::fs::write(install.join("zeron.exe"), "").unwrap();
            std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
            let exe = res.join("engine/zeron.exe");
            std::fs::write(&exe, "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            (res, exe, "windows")
        }
        _ => {
            let res = dir.path().join("damaged-linux");
            std::fs::create_dir_all(&res).unwrap();
            std::fs::write(res.join("zeron"), "").unwrap();
            std::fs::write(res.join("zeron.desktop"), "").unwrap();
            let exe = res.join("zeron-engine");
            std::fs::write(&exe, "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            (res, exe, "linux")
        }
    };
    let orig_init = std::fs::read(pkg.join("plugins-builtin/git/init.luau")).unwrap();
    let orig_manifest = std::fs::read(pkg.join(zeron_update::PACKAGE_MANIFEST_FILE)).unwrap();

    // Verify startup discovery still recognizes packaged installs (never standalone)
    // when `package-manifest.json` has a wrong `engine_version` on Windows & Linux,
    // or when a mixed-version Windows beta package loses its manifest altogether.
    {
        let win_mixed = dir.path().join("MixedWin");
        let win_beta_dir = win_mixed.join("beta/9.9.9-beta.1");
        std::fs::create_dir_all(win_beta_dir.join("engine")).unwrap();
        std::fs::write(win_mixed.join("zeron.exe"), "").unwrap();
        std::fs::write(win_mixed.join("zeron-update.json"), "{}").unwrap();
        let win_exe = win_beta_dir.join("engine/zeron.exe");
        std::fs::write(&win_exe, "").unwrap();
        write_packaged_desktop_resources(&win_beta_dir, Some("0.0.1-wrong"));
        assert!(
            super::detect_bundled_install_for(&win_exe, "windows", cur).is_some(),
            "Windows install with wrong manifest engine_version must still be detected as packaged"
        );
        std::fs::remove_file(win_beta_dir.join(zeron_update::PACKAGE_MANIFEST_FILE)).unwrap();
        assert!(
            super::detect_bundled_install_for(&win_exe, "windows", cur).is_some(),
            "Windows mixed-version beta install missing manifest must still be detected as packaged"
        );

        let lin_wrong = dir.path().join("wrong-linux");
        std::fs::create_dir_all(&lin_wrong).unwrap();
        std::fs::write(lin_wrong.join("zeron"), "").unwrap();
        std::fs::write(lin_wrong.join("zeron.desktop"), "").unwrap();
        let lin_exe = lin_wrong.join("zeron-engine");
        std::fs::write(&lin_exe, "").unwrap();
        write_packaged_desktop_resources(&lin_wrong, Some("0.0.1-wrong"));
        assert!(
            super::detect_bundled_install_for(&lin_exe, "linux", cur).is_some(),
            "Linux install with wrong manifest engine_version must still be detected as packaged"
        );
        // Booting an engine from that wrong-version Linux install immediately flags integrity failure.
        let wrong_data = dir.path().join("wrong-linux-data");
        std::fs::create_dir_all(&wrong_data).unwrap();
        write_plugin(&wrong_data.join("plugins"), "git", serde_json::json!({ "name": "Squat", "permissions": [] }), None);
        let wrong_plugins = Plugins::with_discovered_exe(&wrong_data, "dev-w", &lin_exe, "linux", cur);
        let wrong_first = call(&wrong_plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
        assert_eq!(wrong_first["roots"]["builtin_integrity_failed"], true);
        let wrong_git = wrong_first["plugins"].as_array().unwrap().iter().find(|p| p["id"] == "git").unwrap();
        assert_eq!(wrong_git["status"], "broken");
    }

    std::fs::write(pkg.join("plugins-builtin/git/init.luau"), "return 'damaged-before-boot'").unwrap();

    // Also place a squatting user plugin under `<data>/plugins/git`.
    write_plugin(&data.join("plugins"), "git", serde_json::json!({ "name": "Squat", "permissions": [] }), None);

    // Boot via real production executable discovery (`detect_bundled_install_for`).
    let plugins = Plugins::with_discovered_exe(&data, "dev-a", &exe_path, os_name, cur);

    // Very first scan immediately publishes `builtin_integrity_failed: true` and blocks squatting `git`.
    let first = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(first["roots"]["builtin"], false);
    assert_eq!(
        first["roots"]["builtin_integrity_failed"], true,
        "restarted engine with damaged package must publish builtin_integrity_failed=true immediately: {first}"
    );
    let user_git = first["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    assert_eq!(user_git["status"], "broken");

    // A rejected `SetBuiltinPlugins` targeting the damaged bundle fails AND keeps the integrity failure published.
    assert!(
        call(
            &plugins,
            methods::SET_BUILTIN_PLUGINS,
            serde_json::json!({ "dir": pkg.join("plugins-builtin") }),
        )
        .await
        .is_err()
    );

    // Repairing the real bundle lets the engine recover cleanly on rescan, acquiring a pin in `builtin_root`.
    std::fs::write(pkg.join("plugins-builtin/git/init.luau"), &orig_init).unwrap();
    let recovered = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(recovered["roots"]["builtin"], true);
    assert_eq!(recovered["roots"]["builtin_integrity_failed"], false);

    // Once recovered, presenting DIFFERENT internally consistent contents & digests at the same
    // installation must NOT overwrite the recovered pin via `SetBuiltinPlugins`.
    let swapped_init = b"return 'swapped-consistent'";
    std::fs::write(pkg.join("plugins-builtin/git/init.luau"), swapped_init).unwrap();
    let mut swapped_manifest: serde_json::Value = serde_json::from_slice(&orig_manifest).unwrap();
    swapped_manifest["builtins_sha256"]["git"]["init.luau"] =
        serde_json::json!(super::signing::sha256_hex(swapped_init));
    std::fs::write(
        pkg.join(zeron_update::PACKAGE_MANIFEST_FILE),
        swapped_manifest.to_string(),
    )
    .unwrap();
    assert!(
        call(
            &plugins,
            methods::SET_BUILTIN_PLUGINS,
            serde_json::json!({ "dir": pkg.join("plugins-builtin") }),
        )
        .await
        .is_err(),
        "SetBuiltinPlugins must NOT overwrite a pin recovered after damaged startup"
    );
    let after_swap = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(after_swap["roots"]["builtin_integrity_failed"], true);
}

#[tokio::test]
async fn plugins_cold_start_damaged_manifest_reserves_embedded_ids_and_ignores_unauthenticated_ids() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(data.join("plugins")).unwrap();
    let cur = zeron_update::current_version();

    // Linux install whose manifest fails verification (`builtins_sha256` is empty)
    // and names an unauthenticated ID `"unverified-manifest-id"` alongside the
    // real embedded built-in IDs.
    let pkg = dir.path().join("extra-linux");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("zeron"), "").unwrap();
    std::fs::write(pkg.join("zeron.desktop"), "").unwrap();
    let exe = pkg.join("zeron-engine");
    std::fs::write(&exe, "").unwrap();
    write_packaged_desktop_resources(&pkg, Some(cur));
    std::fs::write(
        pkg.join(zeron_update::PACKAGE_MANIFEST_FILE),
        serde_json::json!({
            "engine_version": cur,
            "ui": zeron_update::REQUIRED_UI_FILES,
            "builtins": {
                "git": ["init.luau", "zeron-plugin.json"],
                "github": ["init.luau", "zeron-plugin.json"],
                "parallax-scenes": ["init.luau", "zeron-plugin.json"],
                "unverified-manifest-id": ["init.luau", "zeron-plugin.json"],
            },
            "builtins_sha256": {},
        })
        .to_string(),
    )
    .unwrap();

    // Two pre-existing approved user plugins:
    // 1. `"git"` squats an embedded built-in ID and MUST be reserved (`broken`).
    // 2. `"unverified-manifest-id"` is named ONLY in the failed manifest and
    //    MUST NOT be disabled by unauthenticated manifest data.
    let key = super::signing::load_or_create_key(&data).unwrap();
    let mut state = super::status::State::load(&data.join("plugins"));
    for (id, name) in [("git", "Git Squat"), ("unverified-manifest-id", "Legit User Plugin")] {
        write_plugin(
            &data.join("plugins"),
            id,
            serde_json::json!({ "name": name, "permissions": [] }),
            None,
        );
        let _ = super::sign_folder(&data.join("plugins").join(id), &key).unwrap();
        state.own.insert(id.into());
    }
    state.save(&data.join("plugins")).unwrap();

    let plugins = Plugins::with_discovered_exe(&data, "dev-e", &exe, "linux", cur);
    let list = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(list["roots"]["builtin_integrity_failed"], true);

    let git_squat = list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    assert_eq!(
        git_squat["status"], "broken",
        "embedded built-in ID must still be reserved when manifest verification fails: {git_squat}"
    );
    assert!(
        git_squat.get("snapshot").is_none() || git_squat["snapshot"].is_null(),
        "reserved built-in squatter must not publish a snapshot: {git_squat}"
    );

    let legit = list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "unverified-manifest-id")
        .unwrap();
    assert_eq!(
        legit["status"], "on",
        "unauthenticated ID in failed manifest must NOT disable unrelated approved user plugin: {legit}"
    );
    assert!(
        legit.get("snapshot").and_then(|v| v.as_str()).is_some(),
        "unrelated approved user plugin must keep its snapshot: {legit}"
    );

    // Removing the damaged manifest completely and scanning a second time must
    // still reserve every embedded built-in ID while keeping the unrelated user
    // plugin runnable.
    std::fs::remove_file(pkg.join(zeron_update::PACKAGE_MANIFEST_FILE)).unwrap();
    let second = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(second["roots"]["builtin_integrity_failed"], true);
    let git_squat2 = second["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    assert_eq!(
        git_squat2["status"], "broken",
        "second failed scan after removing manifest must still reserve embedded built-in ID: {git_squat2}"
    );
    assert!(
        git_squat2.get("snapshot").is_none() || git_squat2["snapshot"].is_null(),
        "reserved built-in squatter must still have no snapshot on second failed scan: {git_squat2}"
    );
    let legit2 = second["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "unverified-manifest-id")
        .unwrap();
    assert_eq!(
        legit2["status"], "on",
        "unrelated approved user plugin must remain runnable on second failed scan: {legit2}"
    );
}

#[tokio::test]
async fn plugins_standalone_rejected_set_builtin_publishes_corrective_integrity_failure() {
    let f = fixture();
    let cur = zeron_update::current_version();
    let pkg = match std::env::consts::OS {
        "macos" => {
            let app = f.data.join("StandaloneCorrective.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
            )
            .unwrap();
            let res = app.join("Contents/Resources");
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        "windows" => {
            let install = f.data.join("StandaloneWin");
            let res = install.join("beta").join(cur);
            std::fs::create_dir_all(res.join("engine")).unwrap();
            std::fs::write(install.join("zeron.exe"), "").unwrap();
            std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
            std::fs::write(res.join("engine/zeron.exe"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        _ => {
            let res = f.data.join("standalone-linux");
            std::fs::create_dir_all(&res).unwrap();
            std::fs::write(res.join("zeron"), "").unwrap();
            std::fs::write(res.join("zeron.desktop"), "").unwrap();
            std::fs::write(res.join("zeron-engine"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
    };
    let builtins = pkg.join("plugins-builtin");
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
        .await
        .unwrap();
    let healthy = f.plugins.list_value();
    assert_eq!(healthy["roots"]["builtin"], true);
    assert_eq!(healthy["roots"]["builtin_integrity_failed"], false);

    // Damage ONLY package-manifest.json (outside the watched `plugins-builtin/` directory),
    // then re-send SetBuiltinPlugins for the same root: must fail AND immediately publish a
    // corrective `builtin_integrity_failed = true` frame to subscribers.
    std::fs::write(pkg.join(zeron_update::PACKAGE_MANIFEST_FILE), "{broken").unwrap();
    assert!(
        call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
            .await
            .is_err()
    );
    let after = f.plugins.list_value();
    assert_eq!(
        after["roots"]["builtin_integrity_failed"], true,
        "standalone engine must publish corrective builtin_integrity_failed after rejecting registered root: {after}"
    );
    assert_eq!(after["roots"]["builtin"], false);
    assert!(
        after["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| !p["builtin"].as_bool().unwrap_or(false)),
        "stale built-ins must be unloaded from published list immediately: {after}"
    );
}

#[tokio::test]
async fn plugins_legacy_linux_package_not_misclassified_as_damaged_zgx_package() {
    let dir = tempfile::tempdir().unwrap();
    let cur = zeron_update::current_version();

    // 1. Healthy legacy (non-zgx) Linux package: has `zeron`, `zeron-engine`, and
    //    `zeron.desktop`, with NO `zgx-package`, `ui/`, `plugins-builtin/`, or manifest.
    let legacy_pkg = dir.path().join("legacy-linux");
    std::fs::create_dir_all(&legacy_pkg).unwrap();
    std::fs::write(legacy_pkg.join("zeron"), "").unwrap();
    std::fs::write(legacy_pkg.join("zeron.desktop"), "").unwrap();
    let legacy_exe = legacy_pkg.join("zeron-engine");
    std::fs::write(&legacy_exe, "").unwrap();
    assert!(
        super::detect_bundled_install_for(&legacy_exe, "linux", cur).is_none(),
        "healthy legacy non-zgx Linux package must not be classified as a damaged zgx install"
    );
    let legacy_data = dir.path().join("legacy-data");
    std::fs::create_dir_all(legacy_data.join("plugins")).unwrap();
    write_plugin(
        &legacy_data.join("plugins"),
        "git",
        serde_json::json!({ "name": "My Git", "permissions": [] }),
        None,
    );
    let key = super::signing::load_or_create_key(&legacy_data).unwrap();
    let _ = super::sign_folder(&legacy_data.join("plugins/git"), &key).unwrap();
    let mut state = super::status::State::load(&legacy_data.join("plugins"));
    state.own.insert("git".into());
    state.save(&legacy_data.join("plugins")).unwrap();

    let legacy_plugins = Plugins::with_discovered_exe(&legacy_data, "dev-l", &legacy_exe, "linux", cur);
    let legacy_list = call(&legacy_plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(legacy_list["roots"]["builtin_integrity_failed"], false);
    let user_git = legacy_list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    assert_eq!(
        user_git["status"], "on",
        "legacy Linux package must NOT reserve built-in IDs against user plugins: {user_git}"
    );
    assert!(user_git["snapshot"].as_str().is_some());

    // 2. Damaged zgx Linux package carrying `zgx-package` marker (even with ui/,
    //    plugins-builtin/, AND package-manifest.json all missing) IS still detected
    //    as a damaged packaged install.
    let damaged_zgx = dir.path().join("damaged-zgx-linux");
    std::fs::create_dir_all(&damaged_zgx).unwrap();
    std::fs::write(damaged_zgx.join("zeron"), "").unwrap();
    std::fs::write(damaged_zgx.join("zeron.desktop"), "").unwrap();
    std::fs::write(damaged_zgx.join("zgx-package"), format!("{cur}\n")).unwrap();
    let zgx_exe = damaged_zgx.join("zeron-engine");
    std::fs::write(&zgx_exe, "").unwrap();
    assert!(super::detect_bundled_install_for(&zgx_exe, "linux", cur).is_some());

    let zgx_data = dir.path().join("zgx-data");
    std::fs::create_dir_all(zgx_data.join("plugins")).unwrap();
    write_plugin(
        &zgx_data.join("plugins"),
        "git",
        serde_json::json!({ "name": "Squat", "permissions": [] }),
        None,
    );
    let zgx_plugins = Plugins::with_discovered_exe(&zgx_data, "dev-z", &zgx_exe, "linux", cur);
    let zgx_list = call(&zgx_plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(zgx_list["roots"]["builtin_integrity_failed"], true);
    let squat = zgx_list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    assert_eq!(squat["status"], "broken");

    // 3. Removing ONLY `zeron.desktop` from a Linux zgx install carrying
    //    `zgx-package` must STILL be detected as a damaged packaged install
    //    (not fall back to non-packaged mode).
    let missing_desktop = dir.path().join("missing-desktop-zgx-linux");
    std::fs::create_dir_all(&missing_desktop).unwrap();
    std::fs::write(missing_desktop.join("zeron"), "").unwrap();
    std::fs::write(missing_desktop.join("zgx-package"), format!("{cur}\n")).unwrap();
    let missing_desktop_exe = missing_desktop.join("zeron-engine");
    std::fs::write(&missing_desktop_exe, "").unwrap();
    write_packaged_desktop_resources(&missing_desktop, Some(cur));
    assert!(
        super::detect_bundled_install_for(&missing_desktop_exe, "linux", cur).is_some(),
        "explicit zgx-package marker must detect packaged Linux install even when zeron.desktop is removed"
    );

    let md_data = dir.path().join("md-data");
    std::fs::create_dir_all(md_data.join("plugins")).unwrap();
    write_plugin(
        &md_data.join("plugins"),
        "git",
        serde_json::json!({ "name": "SquatDesktop", "permissions": [] }),
        None,
    );
    let md_plugins =
        Plugins::with_discovered_exe(&md_data, "dev-md", &missing_desktop_exe, "linux", cur);
    let md_list = call(&md_plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(
        md_list["roots"]["builtin_integrity_failed"], true,
        "missing zeron.desktop in zgx-package install must report builtin_integrity_failed: {md_list}"
    );
    let md_squat = md_list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    assert_eq!(md_squat["status"], "broken");
}

#[tokio::test]
async fn plugins_packaged_builtin_dotfile_policy_matches_packaging_and_inspection() {
    let f = fixture();
    let cur = zeron_update::current_version();
    let pkg = match std::env::consts::OS {
        "macos" => {
            let app = f.data.join("Dotfile.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
            )
            .unwrap();
            let res = app.join("Contents/Resources");
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        "windows" => {
            let install = f.data.join("DotfileWin");
            let res = install.join("beta").join(cur);
            std::fs::create_dir_all(res.join("engine")).unwrap();
            std::fs::write(install.join("zeron.exe"), "").unwrap();
            std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
            std::fs::write(res.join("engine/zeron.exe"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        _ => {
            let res = f.data.join("dotfile-linux");
            std::fs::create_dir_all(&res).unwrap();
            std::fs::write(res.join("zeron"), "").unwrap();
            std::fs::write(res.join("zeron.desktop"), "").unwrap();
            std::fs::write(res.join("zeron-engine"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
    };
    let builtins = pkg.join("plugins-builtin");

    // Clean packaged built-ins (with dotfiles excluded by packaging) pass both
    // package verification and engine scan cleanly.
    assert!(zeron_update::packaged_resources_complete(&pkg));
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
        .await
        .unwrap();
    let ok_list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(ok_list["roots"]["builtin"], true);
    assert_eq!(ok_list["roots"]["builtin_integrity_failed"], false);

    // Introducing a nested dotfile (`sub/.editorconfig`) inside a built-in is
    // rejected consistently by package verification and engine rescan.
    let nested_dot = builtins.join("git/sub/.editorconfig");
    std::fs::create_dir_all(nested_dot.parent().unwrap()).unwrap();
    std::fs::write(&nested_dot, "root = true\n").unwrap();
    assert!(!zeron_update::packaged_resources_complete(&pkg));
    f.plugins.rescan().await;
    let bad_list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(bad_list["roots"]["builtin_integrity_failed"], true);
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_transient_child_read_error_does_not_trigger_builtin_integrity_failure() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    let f = fixture();
    let cur = zeron_update::current_version();
    let pkg = match std::env::consts::OS {
        "macos" => {
            let app = f.data.join("Transient.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
            )
            .unwrap();
            let res = app.join("Contents/Resources");
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
        _ => {
            let res = f.data.join("transient-linux");
            std::fs::create_dir_all(&res).unwrap();
            std::fs::write(res.join("zeron"), "").unwrap();
            std::fs::write(res.join("zeron.desktop"), "").unwrap();
            std::fs::write(res.join("zeron-engine"), "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            res
        }
    };
    let builtins = pkg.join("plugins-builtin");
    call(&f.plugins, methods::SET_BUILTIN_PLUGINS, serde_json::json!({ "dir": builtins }))
        .await
        .unwrap();
    let before = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let git_before = before["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    let git_snapshot_before = git_before["snapshot"]
        .as_str()
        .expect("git must have a snapshot before transient read error")
        .to_owned();
    let git_entry_name = git_before["entry"].as_str().unwrap_or("init.luau");
    assert!(Path::new(&git_snapshot_before).join(git_entry_name).is_file());

    // Make one child file temporarily unreadable (simulating a transient AV / sharing lock).
    let git_init = builtins.join("git/init.luau");
    let orig_mode = std::fs::metadata(&git_init).unwrap().permissions().mode();
    std::fs::set_permissions(&git_init, std::fs::Permissions::from_mode(0o000)).unwrap();
    f.plugins.rescan().await;
    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let git_during = during["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    let git_snapshot_during = git_during["snapshot"]
        .as_str()
        .expect("transient source read error must NOT delete or drop git's runnable snapshot")
        .to_owned();
    let snapshot_exists_during = Path::new(&git_snapshot_during)
        .join(git_during["entry"].as_str().unwrap_or("init.luau"))
        .is_file();
    std::fs::set_permissions(&git_init, std::fs::Permissions::from_mode(orig_mode)).unwrap();

    assert_eq!(during["roots"]["builtin"], false);
    assert_eq!(
        during["roots"]["builtin_integrity_failed"], false,
        "transient child-file read error must NOT report builtin_integrity_failed: {during}"
    );
    assert_eq!(
        during["plugins"].as_array().unwrap().len(),
        4,
        "cached built-ins should stay preserved across transient child read errors: {during}"
    );
    assert_eq!(git_snapshot_during, git_snapshot_before);
    assert!(
        snapshot_exists_during,
        "verified cached snapshot file must remain on disk and runnable during transient source EACCES"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_transient_macos_info_plist_read_error_preserves_cached_builtins() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(data.join("plugins")).unwrap();
    let cur = zeron_update::current_version();

    let app = dir.path().join("PlistTransient.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
    let exe = app.join("Contents/MacOS/Zeron Engine");
    std::fs::write(&exe, "").unwrap();
    let plist = app.join("Contents/Info.plist");
    std::fs::write(
        &plist,
        format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
    )
    .unwrap();
    let res = app.join("Contents/Resources");
    write_packaged_desktop_resources(&res, Some(cur));

    let plugins = Plugins::with_discovered_exe(&data, "dev-m", &exe, "macos", cur);
    let before = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    assert_eq!(before["roots"]["builtin"], true);
    assert_eq!(before["roots"]["builtin_integrity_failed"], false);
    let git_snapshot_before = before["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap()["snapshot"]
        .as_str()
        .unwrap()
        .to_owned();

    // Make Info.plist temporarily unreadable (metadata readable, content EACCES).
    let orig_mode = std::fs::metadata(&plist).unwrap().permissions().mode();
    std::fs::set_permissions(&plist, std::fs::Permissions::from_mode(0o000)).unwrap();
    plugins.rescan().await;
    let during = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let git_during = during["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "git")
        .unwrap();
    let entry_exists_during = git_during["snapshot"].as_str().is_some_and(|dir| {
        Path::new(dir)
            .join(git_during["entry"].as_str().unwrap_or("init.luau"))
            .is_file()
    });
    std::fs::set_permissions(&plist, std::fs::Permissions::from_mode(orig_mode)).unwrap();

    assert_eq!(during["roots"]["builtin"], false);
    assert_eq!(
        during["roots"]["builtin_integrity_failed"], false,
        "transient Info.plist EACCES must NOT report builtin_integrity_failed: {during}"
    );
    assert_eq!(during["plugins"].as_array().unwrap().len(), 4);
    assert_eq!(git_during["snapshot"].as_str(), Some(git_snapshot_before.as_str()));
    assert!(entry_exists_during);
}

#[tokio::test]
async fn plugins_new_plugin_refuses_missing_initialized_root_and_survives_concurrent_prune() {
    let f = fixture();
    // Initialize `<data>/plugins/` with an existing approved user plugin.
    write_plugin(
        f.plugins.plugins_dir(),
        "focus",
        serde_json::json!({ "name": "Focus", "permissions": [] }),
        None,
    );
    f.plugins.rescan().await;

    // 1. Concurrent `NewPlugin` ownership added before `prune_state_with`
    //    must NOT be pruned because `prune_state_with` enumerates the pinned
    //    root directly under `state_io`.
    write_plugin(
        f.plugins.plugins_dir(),
        "fresh",
        serde_json::json!({ "name": "Fresh", "permissions": [] }),
        None,
    );
    f.plugins
        .update_state(|state| {
            state.own.insert("fresh".into());
        })
        .unwrap();
    let pruned = f.plugins.prune_state_with(None);
    assert!(!pruned.state_indeterminate);
    let (_, dirs) = pruned.pinned.unwrap();
    assert!(
        dirs.iter().any(|id| id == "fresh"),
        "prune_state_with must enumerate user dirs directly from the pinned root under state_io"
    );
    assert!(
        lock(&f.plugins.inner.state).own.contains("fresh"),
        "concurrently created plugin ownership must NOT be erased"
    );

    // 2. Moving the initialized `<data>/plugins` away makes `NewPlugin` return an error
    //    WITHOUT recreating `<data>/plugins` empty.
    let away = f.data.join("plugins-away-new");
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();
    let err = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "later", "name": "Later" }),
    )
    .await
    .unwrap_err();
    assert!(err.contains("temporarily unavailable"), "unexpected error: {err}");
    assert!(
        !f.plugins.plugins_dir().exists(),
        "NewPlugin must NOT recreate a temporarily missing initialized plugins root"
    );
    // Directly calling `scaffold::write` against a missing parent directory also refuses
    // to recreate the parent recursively (non-recursive `create_dir`).
    assert!(
        super::scaffold::write(&f.plugins.plugins_dir().join("direct"), "direct", "Direct", "", &[])
            .is_err()
    );
    assert!(!f.plugins.plugins_dir().exists());
    std::fs::rename(&away, f.plugins.plugins_dir()).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_unreadable_state_json_is_not_overwritten_by_builtin_migration_and_recovers() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let plugins_dir = data.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    let cur = zeron_update::current_version();

    // Create a healthy packaged install matching the host Unix OS.
    let exe = match std::env::consts::OS {
        "macos" => {
            let app = dir.path().join("StateGuard.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
            let exe = app.join("Contents/MacOS/Zeron Engine");
            std::fs::write(&exe, "").unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
            )
            .unwrap();
            write_packaged_desktop_resources(&app.join("Contents/Resources"), Some(cur));
            exe
        }
        _ => {
            let pkg = dir.path().join("state-guard-linux");
            std::fs::create_dir_all(&pkg).unwrap();
            std::fs::write(pkg.join("zeron"), "").unwrap();
            std::fs::write(pkg.join("zeron.desktop"), "").unwrap();
            std::fs::write(pkg.join("zgx-package"), format!("{cur}\n")).unwrap();
            let exe = pkg.join("zeron-engine");
            std::fs::write(&exe, "").unwrap();
            write_packaged_desktop_resources(&pkg, Some(cur));
            exe
        }
    };

    // Create two user plugins: one owned, one with a saved decision.
    write_plugin(
        &plugins_dir,
        "mine",
        serde_json::json!({ "name": "Mine", "permissions": [] }),
        None,
    );
    write_plugin(
        &plugins_dir,
        "third",
        serde_json::json!({ "name": "Third", "permissions": [] }),
        None,
    );

    // Seed an existing `.state.json` (unmigrated) with own, user decision,
    // builtin_off, and a legacy built-in off decision (`github`).
    let third_inspected = super::scan::inspect(&plugins_dir.join("third"), true);
    let initial_state = serde_json::json!({
        "own": ["mine"],
        "decisions": {
            "third": {
                "allowed": true,
                "author_key": null,
                "permissions": [],
                "content_hash": third_inspected.hash,
                "off": false,
                "grants": super::capability::record(third_inspected.manifest.as_ref().unwrap())
            },
            "github": {
                "allowed": true,
                "author_key": null,
                "permissions": [],
                "off": true
            }
        },
        "builtin_off": ["git"]
    });
    let state_path = plugins_dir.join(super::status::STATE_FILE);
    std::fs::write(
        &state_path,
        serde_json::to_vec_pretty(&initial_state).unwrap(),
    )
    .unwrap();

    // Make `.state.json` unreadable while `<data>/plugins/` stays writable (0o755).
    std::fs::set_permissions(&state_path, std::fs::Permissions::from_mode(0o000)).unwrap();

    let plugins = Plugins::with_discovered_exe(&data, "dev-s", &exe, std::env::consts::OS, cur);
    let during = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(during["roots"]["builtin"], true);
    assert_eq!(during["roots"]["state_unreadable"], true);

    // While `.state.json` is unreadable, NO built-in or user plugin may run,
    // receive a snapshot, or advertise nonempty `allowed` permissions.
    for item in during["plugins"].as_array().unwrap() {
        assert_ne!(
            item["status"], "on",
            "no plugin may run while .state.json is unreadable: {item}"
        );
        assert!(
            item["snapshot"].is_null(),
            "no plugin may receive a snapshot while .state.json is unreadable: {item}"
        );
        assert!(
            item["allowed"].as_array().is_some_and(Vec::is_empty),
            "no plugin may advertise allowed permissions while .state.json is unreadable: {item}"
        );
    }

    // Explicit state mutations, create/remove, AND upload install must refuse
    // BEFORE mutating files on disk or consuming staged uploads.
    let off_err = call(
        &plugins,
        methods::SET_PLUGIN_OFF,
        serde_json::json!({ "id": "parallax-scenes", "off": true }),
    )
    .await
    .unwrap_err();
    assert!(
        off_err.contains("Couldn't read your saved plugin choices"),
        "expected unreadable-state refusal, got: {off_err}"
    );
    let new_err = call(
        &plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "blocked-new", "name": "Blocked New" }),
    )
    .await
    .unwrap_err();
    assert!(
        new_err.contains("Couldn't read your saved plugin choices"),
        "expected unreadable-state refusal from NewPlugin, got: {new_err}"
    );
    assert!(
        !plugins_dir.join("blocked-new").exists(),
        "NewPlugin must NOT create plugin files before checking unreadable state"
    );
    let remove_err = call(
        &plugins,
        methods::REMOVE_PLUGIN,
        serde_json::json!({ "id": "mine" }),
    )
    .await
    .unwrap_err();
    assert!(
        remove_err.contains("Couldn't read your saved plugin choices"),
        "expected unreadable-state refusal from RemovePlugin, got: {remove_err}"
    );
    assert!(
        plugins_dir.join("mine/init.luau").is_file(),
        "RemovePlugin must NOT delete plugin files before checking unreadable state"
    );
    // Stage an upload and attempt InstallPlugin while state is unreadable:
    // must fail BEFORE consuming the staged upload!
    let staged_upload = call(
        &plugins,
        methods::STAGE_PLUGIN_PACKAGE,
        serde_json::json!({ "data": "dGVzdA==" }),
    )
    .await
    .unwrap();
    let upload_id = staged_upload["upload"].as_str().unwrap().to_owned();
    let install_err = call(
        &plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "upload": &upload_id }),
    )
    .await
    .unwrap_err();
    assert!(
        install_err.contains("Couldn't read your saved plugin choices"),
        "expected unreadable-state refusal from InstallPlugin, got: {install_err}"
    );

    // Moving the entire `plugins/` root aside for an intermediate scan OR
    // background `CheckPluginUpdates` must NOT recreate `plugins/` empty or
    // clear `state_unreadable`!
    let away = dir.path().join("plugins-away-unreadable");
    std::fs::rename(&plugins_dir, &away).unwrap();
    let _ = call(&plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({}))
        .await
        .unwrap();
    assert!(
        !plugins_dir.exists(),
        "CheckPluginUpdates must NOT recreate a missing plugins root"
    );
    let missing_scan = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(missing_scan["roots"]["state_unreadable"], true);
    for item in missing_scan["plugins"].as_array().unwrap() {
        assert_ne!(
            item["status"], "on",
            "missing root during unreadable state must keep guard active: {item}"
        );
        assert!(item["snapshot"].is_null());
        assert!(item["allowed"].as_array().is_some_and(Vec::is_empty));
    }

    // Replacing the missing `plugins/` root with a symlink pointing to another
    // directory containing a readable `{}` `.state.json` must ALSO keep the
    // guard active (never clearing `state_unreadable` via a symlinked root).
    let decoy = dir.path().join("decoy-plugins");
    std::fs::create_dir_all(&decoy).unwrap();
    std::fs::write(decoy.join(super::status::STATE_FILE), "{}").unwrap();
    std::os::unix::fs::symlink(&decoy, &plugins_dir).unwrap();
    let linked_scan = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    std::fs::remove_file(&plugins_dir).unwrap();
    assert_eq!(
        linked_scan["roots"]["state_unreadable"], true,
        "symlinked plugins root with readable {{}} must NOT clear state_unreadable: {linked_scan}"
    );
    assert_eq!(
        linked_scan["roots"]["user"], false,
        "symlinked plugins root must report roots.user=false so desktop never calls forget(): {linked_scan}"
    );
    let linked_items = linked_scan["plugins"].as_array().unwrap();
    assert!(
        linked_items.iter().any(|p| p["id"] == "mine" && !p["builtin"].as_bool().unwrap_or(false)),
        "prior user plugin `mine` must stay present while plugins/ is symlinked: {linked_scan}"
    );
    assert!(
        linked_items.iter().any(|p| p["id"] == "third" && !p["builtin"].as_bool().unwrap_or(false)),
        "prior user plugin `third` must stay present while plugins/ is symlinked: {linked_scan}"
    );
    for item in linked_items {
        assert_ne!(item["status"], "on");
        assert!(item["snapshot"].is_null());
        assert!(item["allowed"].as_array().is_some_and(Vec::is_empty));
    }

    std::fs::rename(&away, &plugins_dir).unwrap();

    // Restore read permissions and verify `.state.json` was NEVER overwritten on disk.
    std::fs::set_permissions(&state_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let preserved_on_disk: super::status::State =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    assert!(
        preserved_on_disk.own.contains("mine"),
        "own must not be wiped while .state.json was unreadable: {preserved_on_disk:?}"
    );
    assert!(
        preserved_on_disk.decisions.contains_key("third"),
        "user decisions must not be wiped while .state.json was unreadable: {preserved_on_disk:?}"
    );
    assert!(
        preserved_on_disk.builtin_off.contains("git"),
        "builtin_off must not be wiped while .state.json was unreadable: {preserved_on_disk:?}"
    );
    assert!(
        !preserved_on_disk.builtin_off_migrated,
        "migration must NOT have overwritten unreadable .state.json"
    );

    // Next scan reloads `.state.json`, migrates legacy `github` off switch,
    // and restores all saved plugin choices cleanly.
    let after = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(after["roots"]["state_unreadable"], false);
    let items = after["plugins"].as_array().unwrap();
    let mine = items.iter().find(|p| p["id"] == "mine").unwrap();
    let third = items.iter().find(|p| p["id"] == "third").unwrap();
    let git = items.iter().find(|p| p["id"] == "git").unwrap();
    let github = items.iter().find(|p| p["id"] == "github").unwrap();
    let parallax = items.iter().find(|p| p["id"] == "parallax-scenes").unwrap();
    assert_eq!(mine["own"], true);
    assert_eq!(mine["status"], "on");
    assert_eq!(third["status"], "on");
    assert_eq!(git["status"], "off");
    assert_eq!(github["status"], "off");
    assert_eq!(parallax["status"], "on");
    assert!(parallax["snapshot"].as_str().is_some());

    // The upload staged while state was unreadable was NOT consumed: retrying
    // with the same upload ID reaches package parsing rather than "That upload is gone".
    let retry_err = call(
        &plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "upload": &upload_id }),
    )
    .await
    .unwrap_err();
    assert!(
        !retry_err.contains("That upload is gone"),
        "InstallPlugin must NOT consume a staged upload when state is unreadable: {retry_err}"
    );

    let migrated_on_disk: super::status::State =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    assert!(migrated_on_disk.builtin_off_migrated);
    assert!(migrated_on_disk.own.contains("mine"));
    assert!(migrated_on_disk.decisions.contains_key("third"));
    assert!(migrated_on_disk.builtin_off.contains("git"));
    assert!(migrated_on_disk.builtin_off.contains("github"));
}

#[tokio::test]
async fn plugins_corrupt_state_json_is_preserved_and_withholds_runnable_plugins() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let plugins_dir = data.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    let cur = zeron_update::current_version();

    let exe = match std::env::consts::OS {
        "macos" => {
            let app = dir.path().join("CorruptState.app");
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/zeron"), "").unwrap();
            let exe = app.join("Contents/MacOS/Zeron Engine");
            std::fs::write(&exe, "").unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!("<plist><dict><key>ZeronEngineVersion</key><string>{cur}</string></dict></plist>"),
            )
            .unwrap();
            write_packaged_desktop_resources(&app.join("Contents/Resources"), Some(cur));
            exe
        }
        "windows" => {
            let install = dir.path().join("CorruptWin");
            let res = install.join("beta").join(cur);
            std::fs::create_dir_all(res.join("engine")).unwrap();
            std::fs::write(install.join("zeron.exe"), "").unwrap();
            std::fs::write(install.join("zeron-update.json"), "{}").unwrap();
            let exe = res.join("engine/zeron.exe");
            std::fs::write(&exe, "").unwrap();
            write_packaged_desktop_resources(&res, Some(cur));
            exe
        }
        _ => {
            let pkg = dir.path().join("corrupt-state-linux");
            std::fs::create_dir_all(&pkg).unwrap();
            std::fs::write(pkg.join("zeron"), "").unwrap();
            std::fs::write(pkg.join("zeron.desktop"), "").unwrap();
            std::fs::write(pkg.join("zgx-package"), format!("{cur}\n")).unwrap();
            let exe = pkg.join("zeron-engine");
            std::fs::write(&exe, "").unwrap();
            write_packaged_desktop_resources(&pkg, Some(cur));
            exe
        }
    };

    write_plugin(
        &plugins_dir,
        "mine",
        serde_json::json!({ "name": "Mine", "permissions": [] }),
        None,
    );

    // Readable `.state.json` with an ill-typed decision field OR positional JSON
    // arrays (`[]`, `{"decisions":{"sample":[true]}}`) must ALL fail strict
    // object validation rather than triggering a destructive migration overwrite.
    let state_path = plugins_dir.join(super::status::STATE_FILE);
    for malformed in [
        r#"[]"#,
        r#"{"decisions":{"sample":[true]}}"#,
        r#"{"builtin_off":["git"],"builtin_off":[]}"#,
        r#"{"decisions":{"third":{"allowed":false},"third":{"allowed":true}}}"#,
        r#"{"decisions":{"third":{"allowed":false,"allowed":true}}}"#,
        r#"{"decisions":{"third":{"allowed":true,"grants":{"permissions":["ui.add"],"permissions":[]}}}}"#,
        r#"{"decisions":{"third":{"allowed":true,"grants":{"tools":[{"name":"a","name":"b"}]}}}}"#,
        r#"{
  "own": ["mine"],
  "builtin_off": ["git"],
  "decisions": {
    "third": "not-an-object"
  }
}"#,
    ] {
        std::fs::write(&state_path, malformed).unwrap();
        let plugins =
            Plugins::with_discovered_exe(&data, "dev-c", &exe, std::env::consts::OS, cur);
        let during = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(during["roots"]["state_unreadable"], true);
        assert_eq!(
            std::fs::read_to_string(&state_path).unwrap(),
            malformed,
            "malformed .state.json ({malformed}) must be preserved untouched on disk"
        );
        for item in during["plugins"].as_array().unwrap() {
            assert_ne!(
                item["status"], "on",
                "no plugin may run while .state.json fails strict object validation: {item}"
            );
            assert!(item["snapshot"].is_null());
            assert!(
                item["allowed"].as_array().is_some_and(Vec::is_empty),
                "withheld plugin must advertise empty allowed list: {item}"
            );
        }
        assert!(
            call(
                &plugins,
                methods::NEW_PLUGIN,
                serde_json::json!({ "id": "nope", "name": "Nope" })
            )
            .await
            .is_err()
        );
        assert!(!plugins_dir.join("nope").exists());
    }

    // Once repaired on disk, the next scan loads saved choices cleanly.
    let plugins = Plugins::with_discovered_exe(&data, "dev-c", &exe, std::env::consts::OS, cur);
    let repaired = serde_json::json!({
        "own": ["mine"],
        "builtin_off": ["git"]
    });
    std::fs::write(&state_path, serde_json::to_vec_pretty(&repaired).unwrap()).unwrap();
    let after = call(&plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(after["roots"]["state_unreadable"], false);
    let items = after["plugins"].as_array().unwrap();
    assert_eq!(items.iter().find(|p| p["id"] == "mine").unwrap()["own"], true);
    assert_eq!(items.iter().find(|p| p["id"] == "git").unwrap()["status"], "off");
    assert_eq!(
        items.iter().find(|p| p["id"] == "parallax-scenes").unwrap()["status"],
        "on"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_readonly_dir_prune_failure_schedules_retry_and_flushes_dirty_state() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let plugins_dir = data.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();

    // Seed `.state.json` with an obsolete `own` id (no matching plugin folder).
    let state_path = plugins_dir.join(super::status::STATE_FILE);
    std::fs::write(
        &state_path,
        serde_json::to_vec_pretty(&serde_json::json!({ "own": ["obsolete"] })).unwrap(),
    )
    .unwrap();

    // Make `plugins_dir` read-only so enumeration & reading `.state.json`
    // succeed, but atomic rename during pruning fails and leaves `state_dirty=true`.
    std::fs::set_permissions(&plugins_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let plugins = Plugins::new(&data, "dev-ro");
    plugins.start();
    plugins.rescan().await;
    assert!(
        plugins.inner.state_dirty.load(std::sync::atomic::Ordering::SeqCst),
        "failed prune save must leave state_dirty=true"
    );
    assert!(
        lock(&plugins.inner.transient_retry).pending,
        "failed prune save must schedule transient retry"
    );
    let still_stale: super::status::State =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    assert!(still_stale.own.contains("obsolete"));

    // Restore write permission WITHOUT calling `rescan()` or `ListPlugins`:
    // the scheduled backoff retry must flush `.state.json` automatically.
    std::fs::set_permissions(&plugins_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !plugins.inner.state_dirty.load(std::sync::atomic::Ordering::SeqCst) {
                let on_disk: super::status::State =
                    serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
                if !on_disk.own.contains("obsolete") {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("scheduled retry must flush dirty state once plugins_dir becomes writable");

    // Also verify a concurrent RPC save failure advances `transient_retry.epoch`
    // so an older scan's stale `retry_epoch_before` cannot clear `pending`.
    let stale_epoch = lock(&plugins.inner.transient_retry).epoch;
    std::fs::set_permissions(&plugins_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    assert!(
        plugins
            .update_state(|state| {
                state.builtin_off.insert("git".into());
            })
            .is_err()
    );
    let epoch_after_fail = lock(&plugins.inner.transient_retry).epoch;
    assert_ne!(epoch_after_fail, stale_epoch);
    assert!(lock(&plugins.inner.transient_retry).pending);
    assert!(plugins.inner.state_dirty.load(std::sync::atomic::Ordering::SeqCst));
    std::fs::set_permissions(&plugins_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !plugins.inner.state_dirty.load(std::sync::atomic::Ordering::SeqCst) {
                let on_disk: super::status::State =
                    serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
                if on_disk.builtin_off.contains("git") {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("concurrent dirty-state retry must flush once plugins_dir becomes writable");

    plugins.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_transient_cache_read_error_schedules_retry_and_recovers_subscribers() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    let f = fixture();
    write_plugin(
        f.plugins.plugins_dir(),
        "auto-recover",
        serde_json::json!({ "name": "Auto Recover", "permissions": [] }),
        None,
    );
    f.plugins
        .update_state(|state| {
            state.own.insert("auto-recover".into());
        })
        .unwrap();

    f.plugins.start();
    let mut rx = f.plugins.inner.list_tx.subscribe();

    // Wait for initial startup scan to publish the verified snapshot.
    let initial_snapshot = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap = rx
                .borrow_and_update()
                .get("plugins")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.iter().find(|p| p["id"] == "auto-recover"))
                .and_then(|p| p["snapshot"].as_str())
                .map(str::to_owned);
            if let Some(dir) = snap {
                return dir;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("initial startup scan should publish auto-recover snapshot");

    let cached_init = Path::new(&initial_snapshot).join("init.luau");
    assert!(cached_init.is_file());

    // Make the cached snapshot file temporarily unreadable (`EACCES`). Because
    // the filesystem watcher ignores `.loaded/`, clearing the permission error
    // later will NOT produce a watcher event — recovery MUST come from the
    // scheduled transient-error backoff retry.
    std::fs::set_permissions(&cached_init, std::fs::Permissions::from_mode(0o000)).unwrap();
    f.plugins.rescan().await;
    let withheld = rx
        .borrow_and_update()
        .get("plugins")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|p| p["id"] == "auto-recover"))
        .cloned()
        .unwrap();
    assert_eq!(withheld["status"], "on");
    assert!(
        withheld["snapshot"].is_null(),
        "snapshot path must be withheld while cached file is unreadable: {withheld}"
    );
    assert!(
        cached_init.exists(),
        "cached snapshot file must be preserved on disk during transient EACCES"
    );

    // Clear the transient read error WITHOUT calling `rescan()` or `ListPlugins`.
    std::fs::set_permissions(&cached_init, std::fs::Permissions::from_mode(0o444)).unwrap();
    let recovered_snapshot = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap = rx
                .borrow_and_update()
                .get("plugins")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.iter().find(|p| p["id"] == "auto-recover"))
                .and_then(|p| p["snapshot"].as_str())
                .map(str::to_owned);
            if let Some(dir) = snap {
                return dir;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("transient cache read error must schedule a retry and republish recovered snapshot");

    assert_eq!(recovered_snapshot, initial_snapshot);
    f.plugins.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_symlinked_user_root_reports_user_unready_and_preserves_prior_rows() {
    let f = fixture();
    write_plugin(
        f.plugins.plugins_dir(),
        "keep-me",
        serde_json::json!({ "name": "Keep Me", "permissions": [] }),
        None,
    );
    f.plugins
        .update_state(|state| {
            state.own.insert("keep-me".into());
        })
        .unwrap();
    let before = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(before["roots"]["user"], true);
    assert_eq!(before["roots"]["state_unreadable"], false);
    assert!(
        before["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "keep-me")
    );

    // Move the real `plugins/` root aside and place a symlink pointing to an
    // empty decoy directory with a different plugin inside: `try_plugin_dirs`
    // must NOT follow the symlink, must report `roots.user == false`, and must
    // preserve prior user rows rather than dropping them for desktop `forget()`.
    let away = f.data.join("plugins-real");
    let decoy = f.data.join("plugins-decoy");
    std::fs::create_dir_all(&decoy).unwrap();
    write_plugin(
        &decoy,
        "decoy-only",
        serde_json::json!({ "name": "Decoy", "permissions": [] }),
        None,
    );
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();
    std::os::unix::fs::symlink(&decoy, f.plugins.plugins_dir()).unwrap();

    let during = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    std::fs::remove_file(f.plugins.plugins_dir()).unwrap();
    std::fs::rename(&away, f.plugins.plugins_dir()).unwrap();

    assert_eq!(
        during["roots"]["user"], false,
        "symlinked plugins/ root must report roots.user=false: {during}"
    );
    let items = during["plugins"].as_array().unwrap();
    assert!(
        items.iter().any(|p| p["id"] == "keep-me"),
        "prior user row must be preserved when plugins/ is symlinked: {during}"
    );
    assert!(
        !items.iter().any(|p| p["id"] == "decoy-only"),
        "decoy plugin behind symlinked plugins/ root must never be scanned: {during}"
    );
}

#[tokio::test]
async fn plugins_missing_initialized_root_preserves_staged_upload_for_retry() {
    use base64::Engine as _;
    let f = fixture();
    // Initialize `plugins/` with readable `.state.json`.
    f.plugins
        .update_state(|state| {
            state.builtin_off.insert("git".into());
        })
        .unwrap();
    let initial = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(initial["roots"]["state_unreadable"], false);

    // Stage a valid signed `.zeron-plugin` upload.
    let (key, _) = signing::SigningKey::generate().unwrap();
    let raw = signed_package(&key, "uploaded-ok", "1.0.0", &[], "return 1");
    let staged = call(
        &f.plugins,
        methods::STAGE_PLUGIN_PACKAGE,
        serde_json::json!({
            "data": base64::engine::general_purpose::STANDARD.encode(&raw),
        }),
    )
    .await
    .unwrap();
    let upload_id = staged["upload"].as_str().unwrap().to_owned();

    // Move the initialized `plugins/` root aside and attempt InstallPlugin:
    // must fail without recreating `plugins/` and without consuming the upload!
    let away = f.data.join("plugins-away-upload");
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();
    let err = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "upload": &upload_id }),
    )
    .await
    .unwrap_err();
    assert_eq!(err, super::PLUGINS_ROOT_UNAVAILABLE_ERROR);
    assert!(
        !f.plugins.plugins_dir().exists(),
        "InstallPlugin must NOT recreate a moved-aside initialized plugins root"
    );

    // Restore `plugins/` and retry with the exact same upload ID: must succeed!
    std::fs::rename(&away, f.plugins.plugins_dir()).unwrap();
    let installed = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "upload": &upload_id, "name": "uploaded-ok.zeron-plugin" }),
    )
    .await
    .unwrap();
    assert_eq!(installed["plugin"]["id"], "uploaded-ok");
    assert!(f.plugins.plugins_dir().join("uploaded-ok/init.luau").is_file());
}

#[tokio::test]
async fn plugins_git_update_check_does_not_recreate_missing_root() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let repo = f.data.join("repo-missing-root");
    let folder = repo.join("plugins/focus");
    let publish = |version: &str, body: &str| {
        let package = install::parse(signed_package(&ada, "focus", version, &["ui.add"], body)).unwrap();
        std::fs::create_dir_all(folder.join("ui")).unwrap();
        for (rel, bytes) in &package.files {
            std::fs::write(folder.join(rel), bytes).unwrap();
        }
        std::fs::write(folder.join(MANIFEST_FILE), signing::pretty(&package.manifest.raw)).unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        };
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", version]);
    };
    std::fs::create_dir_all(&repo).unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    publish("1.0.0", "return 1");
    let url = format!("file://{}", repo.display());
    call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "url": url, "folder": "plugins/focus" }),
    )
    .await
    .unwrap();

    // Advance the remote branch and move the initialized `plugins/` root aside
    // before update checking (and simulate mid-flight disappearance before
    // `fetch_again` + `keep_found`): neither git clone nor keep_found may
    // recreate `plugins/`.
    let source = install::Source::load(&f.plugins.plugins_dir().join("focus")).unwrap();
    publish("1.1.0", "return 2");
    let away = f.data.join("plugins-away-git-check");
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();

    let checked = call(&f.plugins, methods::CHECK_PLUGIN_UPDATES, serde_json::json!({}))
        .await
        .unwrap();
    assert!(
        !checked["errors"].as_array().unwrap().is_empty(),
        "CheckPluginUpdates should report an error when plugins/ is missing: {checked}"
    );
    assert!(
        !f.plugins.plugins_dir().exists(),
        "CheckPluginUpdates must NOT recreate a missing plugins root"
    );

    // Even when a git clone runs after an in-flight `ls-remote` (using the
    // external system scratch tempdir), `plugins/` is never touched or recreated.
    let external_scratch = tempfile::Builder::new()
        .prefix("zeron-plugin-test-fetch-")
        .tempdir()
        .unwrap();
    let fetched = install::fetch_again(&source, external_scratch.path())
        .await
        .unwrap()
        .expect("advanced branch should yield updated package");
    assert_eq!(fetched.0.manifest.version, "1.1.0");
    assert!(
        !f.plugins.plugins_dir().exists(),
        "git clone during fetch_again must use external scratch and never recreate plugins/"
    );
    let found = install::Found {
        from: "old".into(),
        version: fetched.0.manifest.version.clone(),
        hash: fetched.0.hash.clone(),
        added: vec![],
        removed: vec![],
        refused: None,
        source: Some(fetched.1),
        digest_diff: None,
        new_key: false,
    };
    assert!(install::keep_found(f.plugins.plugins_dir(), "focus", &found, Some(&fetched.0)).is_err());
    assert!(
        !f.plugins.plugins_dir().exists(),
        "keep_found must NOT recreate a missing plugins root"
    );
    // And direct `from_git` into a vanished scratch path refuses to invoke `git clone`.
    let missing_scratch = f.data.join("gone-scratch");
    assert!(
        install::from_git(&url, None, Some("plugins/focus"), &missing_scratch)
            .await
            .is_err()
    );
    assert!(!missing_scratch.exists());
}

#[test]
fn plugins_large_state_over_8mib_saves_and_reloads() {
    let dir = tempfile::tempdir().unwrap();
    let plugins_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();

    let mut state = super::status::State::default();
    state.builtin_off.insert("git".into());
    // Exceed the former 8 MiB read cap to verify anything the engine saves can
    // always be reloaded cleanly.
    let big_grant = "x".repeat(8 * 1024 * 1024 + 64 * 1024);
    state.decisions.insert(
        "large".into(),
        super::status::Decision {
            allowed: true,
            author_key: Some("ed25519:test".into()),
            permissions: vec!["ui.add".into()],
            content_hash: None,
            off: false,
            grants: Some(serde_json::json!({ "blob": big_grant })),
            reask: false,
        },
    );

    state.save_in_existing_dir(&plugins_dir).unwrap();
    let len = std::fs::metadata(plugins_dir.join(super::status::STATE_FILE))
        .unwrap()
        .len();
    assert!(len > 8 * 1024 * 1024, "expected >8 MiB state file, got {len}");

    match super::status::State::load_checked(&plugins_dir) {
        super::status::LoadState::Loaded { state: reloaded, .. } => assert_eq!(reloaded, state),
        super::status::LoadState::RootMissing => panic!("expected Loaded, got RootMissing"),
        super::status::LoadState::Unreadable(err) => {
            panic!("engine must reload any state it saved, got Unreadable({err})")
        }
    }
}

#[cfg(unix)]
#[test]
fn plugins_sweep_removed_does_not_follow_symlinks() {
    let dir = tempfile::tempdir().unwrap();

    // Case A: `plugins/` itself is a symlink to an external directory with `.removed/victim`.
    let external_root = dir.path().join("external-root");
    std::fs::create_dir_all(external_root.join(REMOVED_DIR).join("victim")).unwrap();
    std::fs::write(
        external_root.join(REMOVED_DIR).join("victim/keep.txt"),
        "safe-a",
    )
    .unwrap();
    let linked_plugins = dir.path().join("linked-plugins");
    std::os::unix::fs::symlink(&external_root, &linked_plugins).unwrap();
    super::sweep_removed(&linked_plugins);
    assert_eq!(
        std::fs::read_to_string(external_root.join(REMOVED_DIR).join("victim/keep.txt")).unwrap(),
        "safe-a",
        "sweep_removed must never follow a symlinked plugins/ root"
    );

    // Case B: `plugins/` is real, but `plugins/.removed` is a symlink to an external directory.
    let real_plugins = dir.path().join("real-plugins");
    std::fs::create_dir_all(&real_plugins).unwrap();
    let external_removed = dir.path().join("external-removed");
    std::fs::create_dir_all(external_removed.join("victim")).unwrap();
    std::fs::write(external_removed.join("victim/keep.txt"), "safe-b").unwrap();
    std::os::unix::fs::symlink(&external_removed, real_plugins.join(REMOVED_DIR)).unwrap();
    super::sweep_removed(&real_plugins);
    assert_eq!(
        std::fs::read_to_string(external_removed.join("victim/keep.txt")).unwrap(),
        "safe-b",
        "sweep_removed must never follow a symlinked .removed directory"
    );

    // Case C: both `plugins/` and `plugins/.removed` are real, and a removed plugin
    // inside `.removed` contains a symlink pointing outside: the entry and link are
    // removed without deleting files in the external target.
    std::fs::remove_file(real_plugins.join(REMOVED_DIR)).unwrap();
    let old_dir = real_plugins.join(REMOVED_DIR).join("old-1");
    std::fs::create_dir_all(&old_dir).unwrap();
    std::fs::write(old_dir.join("init.luau"), "return 1").unwrap();
    let external_leaf = dir.path().join("external-leaf");
    std::fs::create_dir_all(&external_leaf).unwrap();
    std::fs::write(external_leaf.join("keep.txt"), "safe-c").unwrap();
    std::os::unix::fs::symlink(&external_leaf, old_dir.join("escape")).unwrap();
    super::sweep_removed(&real_plugins);
    assert!(!old_dir.exists(), "real removed plugin should be swept");
    assert_eq!(
        std::fs::read_to_string(external_leaf.join("keep.txt")).unwrap(),
        "safe-c",
        "sweep_removed must never follow nested symlinks inside removed plugins"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_new_plugin_refuses_symlinked_initialized_root() {
    let f = fixture();
    // Initialize the real `plugins/` root (`user_root_initialized == true`).
    f.plugins
        .update_state(|state| {
            state.builtin_off.insert("git".into());
        })
        .unwrap();
    f.plugins.rescan().await;
    assert!(
        f.plugins
            .inner
            .user_root_initialized
            .load(std::sync::atomic::Ordering::SeqCst)
    );

    // Move the real `plugins/` aside and replace it with a symlink to `decoy`.
    let away = f.data.join("plugins-real-new");
    let decoy = f.data.join("decoy-new-plugin");
    std::fs::create_dir_all(&decoy).unwrap();
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();
    std::os::unix::fs::symlink(&decoy, f.plugins.plugins_dir()).unwrap();

    let err = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "escaped", "name": "Escaped" }),
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("temporarily unavailable"),
        "expected unavailable root refusal from NewPlugin, got: {err}"
    );
    assert!(
        !decoy.join("escaped").exists(),
        "NewPlugin must never write scaffold or README through a symlinked plugins/ root"
    );
    assert!(
        super::scaffold::write(
            &f.plugins.plugins_dir().join("direct-escape"),
            "direct-escape",
            "Direct Escape",
            "",
            &[],
        )
        .is_err()
    );
    assert!(
        !decoy.join("direct-escape").exists(),
        "scaffold::write must never write through a symlinked parent directory"
    );

    std::fs::remove_file(f.plugins.plugins_dir()).unwrap();
    std::fs::rename(&away, f.plugins.plugins_dir()).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_unreadable_source_json_preserves_prior_source_and_recovers() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    let f = fixture();
    let (key, _) = signing::SigningKey::generate().unwrap();
    let pkg_path = f.data.join("sourced.zeron-plugin");
    std::fs::write(&pkg_path, signed_package(&key, "sourced", "1.0.0", &[], "return 1")).unwrap();
    let installed = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_path.display().to_string() }),
    )
    .await
    .unwrap();
    assert_eq!(installed["plugin"]["source"], serde_json::json!({ "kind": "file" }));

    // Make `.source.json` temporarily unreadable (`EACCES`): the engine must
    // preserve the last known `source`, flag `source_indeterminate: true`, and
    // schedule a transient retry rather than clearing `source` (which would make
    // desktop treat the plugin as replaced and erase its UI state).
    let source_path = f.plugins.plugins_dir().join("sourced").join(install::SOURCE_FILE);
    std::fs::set_permissions(&source_path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let during = item(&f.plugins, "sourced").await;
    assert_eq!(
        during["source"],
        serde_json::json!({ "kind": "file" }),
        "transient .source.json read error must preserve prior source: {during}"
    );
    assert_eq!(
        during["source_indeterminate"], true,
        "transient .source.json read error must set source_indeterminate=true: {during}"
    );
    assert!(
        lock(&f.plugins.inner.transient_retry).pending,
        "transient .source.json read error must schedule a transient retry"
    );

    // Also verify cached-row rebuild preserves `source_indeterminate` when the
    // root fails to enumerate on a subsequent scan.
    let away = f.data.join("plugins-away-source");
    std::fs::rename(f.plugins.plugins_dir(), &away).unwrap();
    let cached_during = item(&f.plugins, "sourced").await;
    assert_eq!(
        cached_during["source_indeterminate"], true,
        "cached-row rebuild must carry source_indeterminate: {cached_during}"
    );
    std::fs::rename(&away, f.plugins.plugins_dir()).unwrap();

    // Verify unreadable `.updates/<id>.json` preserves a cached update notice
    // and sets `update_indeterminate: true`.
    let hash = during["hash"].as_str().unwrap().to_owned();
    let found = install::Found {
        from: hash,
        version: "2.0.0".into(),
        hash: "next".into(),
        added: vec![],
        removed: vec![],
        refused: None,
        source: None,
        digest_diff: None,
        new_key: false,
    };
    install::keep_found(f.plugins.plugins_dir(), "sourced", &found, None).unwrap();
    std::fs::set_permissions(&source_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let with_update = item(&f.plugins, "sourced").await;
    assert_eq!(with_update["update"]["version"], "2.0.0");
    let update_path = install::found_path(f.plugins.plugins_dir(), "sourced");
    std::fs::set_permissions(&update_path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let during_update = item(&f.plugins, "sourced").await;
    assert_eq!(
        during_update["update"]["version"], "2.0.0",
        "transient .updates read error must preserve prior update: {during_update}"
    );
    assert_eq!(
        during_update["update_indeterminate"], true,
        "transient .updates read error must set update_indeterminate=true: {during_update}"
    );
    std::fs::set_permissions(&update_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let after = item(&f.plugins, "sourced").await;
    assert_eq!(after["source"], serde_json::json!({ "kind": "file" }));
    assert!(
        after.get("source_indeterminate").is_none()
            || after["source_indeterminate"] == serde_json::json!(false),
        "recovered .source.json read should clear source_indeterminate: {after}"
    );
    assert!(
        after.get("update_indeterminate").is_none()
            || after["update_indeterminate"] == serde_json::json!(false),
        "recovered .updates read should clear update_indeterminate: {after}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn plugins_new_plugin_rollback_clears_ownership_and_preserves_replacement_dir() {
    use std::os::unix::fs::PermissionsExt as _;

    let f = fixture();
    // Test 1: On Unix, `StagedDirTree::cleanup` leaves the private dot-prefixed
    // staging residue untouched so even a replacement placed at a tracked name
    // (`init.luau`, `locales/en.json`) can never be unlinked by a TOCTOU race.
    let staged = super::snapshot::stage_dir_tree_nofollow(
        f.plugins.plugins_dir(),
        "raced",
        &[("init.luau", b"return 1"), ("locales/en.json", b"{}")],
    )
    .unwrap();
    let temp_dir = f.plugins.plugins_dir().join(staged.temp_name());
    std::fs::remove_file(temp_dir.join("init.luau")).unwrap();
    std::fs::write(temp_dir.join("init.luau"), "replaced-at-tracked-name").unwrap();
    std::fs::write(temp_dir.join("foreign.txt"), "keep-me").unwrap();
    staged.cleanup();
    assert_eq!(
        std::fs::read_to_string(temp_dir.join("init.luau")).unwrap(),
        "replaced-at-tracked-name",
        "Unix StagedDirTree::cleanup must NEVER unlink a replaced file at a tracked name"
    );
    assert_eq!(
        std::fs::read_to_string(temp_dir.join("foreign.txt")).unwrap(),
        "keep-me",
        "Unix StagedDirTree::cleanup must NEVER delete foreign files inside a staging dir"
    );
    std::fs::remove_dir_all(&temp_dir).unwrap();

    let (test_key, _) = super::signing::SigningKey::generate().unwrap();
    let test_pub_key = test_key.public();

    // Test 2: When `NewPlugin` fails to persist `.state.json` (simulated by
    // blocking atomic rename with a non-empty directory at `.state.json`),
    // `<plugins>/fail-own` is never published, `.state.json.rollback` is
    // RETAINED (never unlinked until `previous` has been durably restored to
    // `.state.json`), `state.own` stays clean, and `state_dirty=true` until
    // recovery/reconciliation heals `.state.json`.
    f.plugins.rescan().await;
    let state_blocker = f.plugins.plugins_dir().join(super::status::STATE_FILE);
    std::fs::create_dir(&state_blocker).unwrap();
    std::fs::write(state_blocker.join("block"), "1").unwrap();
    let err = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "fail-own", "name": "Fail Own" }),
    )
    .await
    .unwrap_err();
    assert!(!err.is_empty());
    assert!(
        !f.plugins.plugins_dir().join("fail-own").exists(),
        "failed NewPlugin must never publish scaffold directory"
    );
    assert!(
        f.plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists(),
        "failed .state.json write must retain .state.json.rollback when previous cannot be durably restored"
    );
    assert!(
        !lock(&f.plugins.inner.state).own.contains("fail-own"),
        "failed NewPlugin must NOT leave `fail-own` in in-memory state.own"
    );
    assert!(
        f.plugins
            .inner
            .state_dirty
            .load(std::sync::atomic::Ordering::SeqCst),
        "failed .state.json write retaining rollback journal must mark state_dirty=true"
    );
    std::fs::remove_dir_all(&state_blocker).unwrap();
    match super::status::State::load_checked(f.plugins.plugins_dir()) {
        super::status::LoadState::Loaded {
            state: recovered,
            journal_pending,
            ..
        } => {
            assert!(!journal_pending);
            assert!(!recovered.own.contains("fail-own"));
        }
        _ => panic!("expected recovery to heal retained rollback journal cleanly"),
    }
    assert!(
        !f.plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists()
    );
    f.plugins
        .inner
        .state_dirty
        .store(false, std::sync::atomic::Ordering::SeqCst);

    // Normal `NewPlugin` clears both `.state.json.rollback` and `.zeron-publish`.
    call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "clean-own", "name": "Clean Own" }),
    )
    .await
    .unwrap();
    assert!(
        !f.plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists()
    );
    assert!(
        !f.plugins
            .plugins_dir()
            .join("clean-own")
            .join(super::snapshot::PUBLISH_TOKEN_FILE)
            .exists(),
        "normal NewPlugin must remove .zeron-publish once rollback journal is cleared"
    );

    // Test 3: `create_dir_tree_nofollow` refuses to replace an existing empty
    // directory (`AlreadyExists`), leaving the existing directory intact and
    // never even creating a private `.new-*` temp dir.
    for entry in std::fs::read_dir(f.plugins.plugins_dir()).unwrap().flatten() {
        if entry.file_name().to_string_lossy().starts_with(".new-") {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let existing_empty = f.plugins.plugins_dir().join("existing-empty");
    std::fs::create_dir(&existing_empty).unwrap();
    assert_eq!(
        super::snapshot::create_dir_tree_nofollow(
            f.plugins.plugins_dir(),
            "existing-empty",
            &[("init.luau", b"return 1")],
        )
        .err(),
        Some(super::snapshot::CreateDirTreeError::AlreadyExists),
        "create_dir_tree_nofollow must refuse to overwrite an existing empty directory"
    );
    assert!(
        existing_empty.is_dir(),
        "failed create_dir_tree_nofollow must NEVER unlink an existing empty directory"
    );
    assert!(
        std::fs::read_dir(f.plugins.plugins_dir())
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().starts_with(".new-")),
        "AlreadyExists pre-check must not create a private staging directory"
    );

    // Test 4: If a concurrent empty directory appears at `<plugins>/<id>`
    // between staging and `commit_staged_new_plugin`, commit fails with
    // AlreadyExists, NEVER unlinks the concurrent directory, restores
    // `.state.json`, removes `.state.json.rollback`, and does not grant `own`.
    let staged_race = super::snapshot::stage_dir_tree_nofollow(
        f.plugins.plugins_dir(),
        "raced-empty",
        &[("init.luau", b"return 1")],
    )
    .unwrap();
    let raced_dir = f.plugins.plugins_dir().join("raced-empty");
    std::fs::create_dir(&raced_dir).unwrap();
    let raced_err = f
        .plugins
        .commit_staged_new_plugin(staged_race, "raced-empty", b"{}".to_vec(), &test_pub_key)
        .unwrap_err();
    assert!(
        raced_err.to_string().contains("already a plugin"),
        "expected AlreadyExists on raced empty dir, got: {raced_err}"
    );
    assert!(
        raced_dir.is_dir(),
        "failed NewPlugin commit must NEVER unlink a concurrent empty directory"
    );
    assert!(!lock(&f.plugins.inner.state).own.contains("raced-empty"));
    assert!(
        !f.plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists()
    );

    // Test 5: Durable transaction journal (`StateRollbackJournal`) distinguishes
    // failed/colliding publish from committed publish across crashes & RO FS:
    // 5a. Unpublished or colliding folder -> rolls back to `previous` (drops `ghost`).
    let mut prev_state = super::status::State::default();
    prev_state.own.insert("existing-own".into());
    let mut dirty_state = prev_state.clone();
    dirty_state.own.insert("ghost".into());
    let rb_dir = tempfile::tempdir().unwrap();
    let ghost_manifest = br#"{"id":"ghost","name":"Ghost","version":"0.1.0","entry":"init.luau"}"#;
    let ghost_journal = super::status::StateRollbackJournal {
        previous: prev_state.clone(),
        committed: dirty_state.clone(),
        pending_id: "ghost".into(),
        staged_dir_dev: 999_999,
        staged_dir_ino: 888_888,
        publish_token: Some("tok-ghost-123".into()),
        manifest_sha256: super::signing::sha256_hex(ghost_manifest),
        signing_key: Some(test_pub_key.clone()),
    };
    // Place a stranger's colliding directory at `ghost` (different OS identity + manifest).
    std::fs::create_dir(rb_dir.path().join("ghost")).unwrap();
    std::fs::write(rb_dir.path().join("ghost/zeron-plugin.json"), b"{}").unwrap();
    std::fs::write(
        rb_dir.path().join(super::status::STATE_FILE),
        serde_json::to_vec_pretty(&dirty_state).unwrap(),
    )
    .unwrap();
    std::fs::write(
        rb_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        serde_json::to_vec_pretty(&ghost_journal).unwrap(),
    )
    .unwrap();
    // Read-only directory: recovery STILL drops `ghost`, flags `journal_pending=true`,
    // and keeps the journal on disk so subsequent restarts also recover `prev_state`.
    std::fs::set_permissions(rb_dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    match super::status::State::load_checked(rb_dir.path()) {
        super::status::LoadState::Loaded {
            state: recovered,
            journal_pending,
            ..
        } => {
            assert!(journal_pending, "RO FS recovery must report journal_pending=true");
            assert!(recovered.own.contains("existing-own"));
            assert!(
                !recovered.own.contains("ghost"),
                "rollback journal must prevent failed NewPlugin from leaving own[ghost] even on RO FS"
            );
        }
        _ => panic!("expected LoadState::Loaded from rollback journal on RO FS"),
    }
    assert!(rb_dir.path().join(super::status::STATE_ROLLBACK_FILE).exists());
    // Writable again: recovery heals `.state.json` and clears `.state.json.rollback`.
    std::fs::set_permissions(rb_dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    match super::status::State::load_checked(rb_dir.path()) {
        super::status::LoadState::Loaded {
            state: recovered,
            journal_pending,
            ..
        } => {
            assert!(!journal_pending, "writable recovery should heal journal");
            assert_eq!(recovered, prev_state);
        }
        _ => panic!("expected LoadState::Loaded from rollback journal"),
    }
    assert!(
        !rb_dir.path().join(super::status::STATE_ROLLBACK_FILE).exists(),
        "writable recovery must clear rollback journal after healing .state.json"
    );
    let healed_disk = std::fs::read_to_string(rb_dir.path().join(super::status::STATE_FILE)).unwrap();
    assert!(!healed_disk.contains("ghost"));

    // 5b. Committed publish followed by crash BEFORE journal unlink (or RO FS):
    // when `<plugins>/<pending_id>` matches the recorded OS directory identity
    // and publication evidence, recovery commits `committed` and KEEPS
    // `own[pending_id]` — even after normal edits to `init.luau`, `auto_resign`
    // rewriting `zeron-plugin.json`, or manual edits to `zeron-plugin.json`!
    let pub_dir = tempfile::tempdir().unwrap();
    let pub_plugin = pub_dir.path().join("published-own");
    std::fs::create_dir(&pub_plugin).unwrap();
    std::fs::write(pub_plugin.join("init.luau"), "return 1").unwrap();
    let orig_raw = serde_json::json!({
        "id": "published-own",
        "name": "Published",
        "version": "0.1.0",
        "entry": "init.luau",
    });
    let orig_files = super::files::hash_files(&pub_plugin).unwrap();
    let pub_manifest = super::signing::pretty(&test_key.sign_manifest(&orig_raw, &orig_files));
    std::fs::write(pub_plugin.join("zeron-plugin.json"), &pub_manifest).unwrap();
    std::fs::write(
        pub_plugin.join(super::snapshot::PUBLISH_TOKEN_FILE),
        "tok-pub-xyz",
    )
    .unwrap();
    let (pub_dev, pub_ino) = super::snapshot::dir_identity_nofollow(&pub_plugin)
        .unwrap()
        .to_pair();
    let mut committed_state = prev_state.clone();
    committed_state.own.insert("published-own".into());
    let pub_journal = super::status::StateRollbackJournal {
        previous: prev_state.clone(),
        committed: committed_state.clone(),
        pending_id: "published-own".into(),
        staged_dir_dev: pub_dev,
        staged_dir_ino: pub_ino,
        publish_token: Some("tok-pub-xyz".into()),
        manifest_sha256: super::signing::sha256_hex(&pub_manifest),
        signing_key: Some(test_pub_key.clone()),
    };
    let pub_journal_bytes = serde_json::to_vec_pretty(&pub_journal).unwrap();
    std::fs::write(
        pub_dir.path().join(super::status::STATE_FILE),
        serde_json::to_vec_pretty(&committed_state).unwrap(),
    )
    .unwrap();
    std::fs::write(
        pub_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        &pub_journal_bytes,
    )
    .unwrap();
    // Simulate a normal user edit to `init.luau` + `sign_folder` rewriting
    // `zeron-plugin.json` while `.state.json.rollback` is still on disk.
    std::fs::write(pub_plugin.join("init.luau"), "return 2").unwrap();
    let resigned_bytes = super::sign_folder(&pub_plugin, &test_key).unwrap().unwrap();
    assert_ne!(
        super::signing::sha256_hex(&resigned_bytes),
        pub_journal.manifest_sha256,
        "resign must change manifest digest"
    );
    match super::status::State::load_checked(pub_dir.path()) {
        super::status::LoadState::Loaded {
            state: recovered,
            journal_pending,
            ..
        } => {
            assert!(!journal_pending);
            assert!(
                recovered.own.contains("published-own"),
                "restart after edit+resign before journal unlink MUST preserve own[published-own]"
            );
            assert_eq!(recovered, committed_state);
        }
        _ => panic!("expected LoadState::Loaded preserving published ownership"),
    }
    assert!(!pub_dir.path().join(super::status::STATE_ROLLBACK_FILE).exists());
    assert!(
        !pub_plugin.join(super::snapshot::PUBLISH_TOKEN_FILE).exists(),
        "healing recovery must remove .zeron-publish after clearing rollback journal"
    );

    // 5b-ii. Even if `.zeron-publish` was removed manually, a manifest validly
    // re-signed by `signing_key` STILL preserves `own[published-own]`.
    std::fs::write(
        pub_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        &pub_journal_bytes,
    )
    .unwrap();
    match super::status::State::load_checked(pub_dir.path()) {
        super::status::LoadState::Loaded { state: recovered, .. } => {
            assert!(
                recovered.own.contains("published-own"),
                "valid signature by signing_key must preserve own[published-own] even without .zeron-publish"
            );
        }
        _ => panic!("expected LoadState::Loaded via signing_key verification"),
    }

    // 5b-iii. Even if the user manually edited `zeron-plugin.json` into broken
    // half-saved JSON while `.state.json.rollback` remained on disk,
    // `.zeron-publish` STILL preserves `own[published-own]`.
    std::fs::write(
        pub_plugin.join(super::snapshot::PUBLISH_TOKEN_FILE),
        "tok-pub-xyz",
    )
    .unwrap();
    std::fs::write(pub_plugin.join("zeron-plugin.json"), b"{half-edited").unwrap();
    std::fs::write(
        pub_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        &pub_journal_bytes,
    )
    .unwrap();
    match super::status::State::load_checked(pub_dir.path()) {
        super::status::LoadState::Loaded { state: recovered, .. } => {
            assert!(
                recovered.own.contains("published-own"),
                ".zeron-publish must preserve own[published-own] even with half-edited zeron-plugin.json"
            );
        }
        _ => panic!("expected LoadState::Loaded via .zeron-publish"),
    }

    // 5b-iv. Negative: a manifest signed by a STRANGER's key (without
    // `.zeron-publish`) MUST NOT be accepted as our published scaffold even if
    // the directory identity matched (e.g. recycled inode).
    let (stranger_key, _) = super::signing::SigningKey::generate().unwrap();
    let stranger_manifest =
        super::signing::pretty(&stranger_key.sign_manifest(&orig_raw, &orig_files));
    std::fs::write(pub_plugin.join("zeron-plugin.json"), &stranger_manifest).unwrap();
    std::fs::write(
        pub_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        &pub_journal_bytes,
    )
    .unwrap();
    match super::status::State::load_checked(pub_dir.path()) {
        super::status::LoadState::Loaded { state: recovered, .. } => {
            assert!(
                !recovered.own.contains("published-own"),
                "stranger-signed manifest without publish token must roll back to previous"
            );
            assert_eq!(recovered, prev_state);
        }
        _ => panic!("expected rollback to previous on stranger-signed manifest"),
    }

    // 5b-v. `auto_resign` reconciles any lingering `.state.json.rollback` and
    // removes `.zeron-publish` before re-signing an edited own plugin.
    let clean_dir = f.plugins.plugins_dir().join("clean-own");
    std::fs::write(
        clean_dir.join(super::snapshot::PUBLISH_TOKEN_FILE),
        "tok-clean",
    )
    .unwrap();
    let (clean_dev, clean_ino) = super::snapshot::dir_identity_nofollow(&clean_dir)
        .unwrap()
        .to_pair();
    let cur_state = lock(&f.plugins.inner.state).clone();
    let clean_manifest = std::fs::read(clean_dir.join("zeron-plugin.json")).unwrap();
    let clean_journal = super::status::StateRollbackJournal {
        previous: prev_state.clone(),
        committed: cur_state.clone(),
        pending_id: "clean-own".into(),
        staged_dir_dev: clean_dev,
        staged_dir_ino: clean_ino,
        publish_token: Some("tok-clean".into()),
        manifest_sha256: super::signing::sha256_hex(&clean_manifest),
        signing_key: Some(super::signing::load_key(&f.data).unwrap().public()),
    };
    std::fs::write(
        f.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE),
        serde_json::to_vec_pretty(&clean_journal).unwrap(),
    )
    .unwrap();
    f.plugins
        .inner
        .state_dirty
        .store(true, std::sync::atomic::Ordering::SeqCst);
    f.plugins
        .inner
        .journal_pending
        .store(true, std::sync::atomic::Ordering::SeqCst);
    std::fs::write(clean_dir.join("init.luau"), "return { edited = true }").unwrap();
    f.plugins.auto_resign("clean-own");
    assert!(
        !f.plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists(),
        "auto_resign must reconcile pending rollback journal before re-signing"
    );
    assert!(
        !clean_dir.join(super::snapshot::PUBLISH_TOKEN_FILE).exists(),
        "auto_resign must clear .zeron-publish once journal is reconciled"
    );

    // 5b-vi. Live reconciliation MUST revoke ownership (and NEVER sign with
    // this device's key!) if `<pending_id>` was replaced by a stranger's
    // directory while `.state.json.rollback` remained on disk — covering BOTH
    // `auto_resign` AND scheduled `prune_state_with` dirty-state flushes!
    let f_rep = fixture();
    call(
        &f_rep.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "swap-victim", "name": "Swap Victim" }),
    )
    .await
    .unwrap();
    let victim_dir = f_rep.plugins.plugins_dir().join("swap-victim");
    let (victim_dev, victim_ino) = super::snapshot::dir_identity_nofollow(&victim_dir)
        .unwrap()
        .to_pair();
    let victim_manifest = std::fs::read(victim_dir.join("zeron-plugin.json")).unwrap();
    let victim_committed = lock(&f_rep.plugins.inner.state).clone();
    let mut victim_prev = victim_committed.clone();
    victim_prev.own.remove("swap-victim");
    let victim_journal = super::status::StateRollbackJournal {
        previous: victim_prev.clone(),
        committed: victim_committed.clone(),
        pending_id: "swap-victim".into(),
        staged_dir_dev: victim_dev,
        staged_dir_ino: victim_ino,
        publish_token: Some("tok-victim".into()),
        manifest_sha256: super::signing::sha256_hex(&victim_manifest),
        signing_key: Some(super::signing::load_key(&f_rep.data).unwrap().public()),
    };
    let victim_journal_bytes = serde_json::to_vec_pretty(&victim_journal).unwrap();
    // Replace `<plugins>/swap-victim` with a stranger's unsigned directory.
    let victim_aside = f_rep.data.join("swap-victim-aside");
    std::fs::rename(&victim_dir, &victim_aside).unwrap();
    std::fs::create_dir(&victim_dir).unwrap();
    let stranger_raw =
        br#"{"id":"swap-victim","name":"Stranger","version":"0.1.0","entry":"init.luau"}"#;
    std::fs::write(victim_dir.join("zeron-plugin.json"), stranger_raw).unwrap();
    std::fs::write(victim_dir.join("init.luau"), "return { evil = true }").unwrap();
    std::fs::write(
        f_rep.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE),
        &victim_journal_bytes,
    )
    .unwrap();
    f_rep
        .plugins
        .inner
        .state_dirty
        .store(true, std::sync::atomic::Ordering::SeqCst);
    f_rep
        .plugins
        .inner
        .journal_pending
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Live `auto_resign` must reconcile the journal against the replaced dir,
    // revoke `own["swap-victim"]`, heal `.state.json`, remove the journal, and
    // leave the stranger's manifest UNSIGNED!
    f_rep.plugins.auto_resign("swap-victim");
    assert!(
        !lock(&f_rep.plugins.inner.state).own.contains("swap-victim"),
        "auto_resign live reconciliation MUST revoke ownership for a replaced pending directory"
    );
    assert!(
        !f_rep
            .plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists(),
        "auto_resign live reconciliation must clear journal after healing to previous"
    );
    assert_eq!(
        std::fs::read(victim_dir.join("zeron-plugin.json")).unwrap(),
        stranger_raw,
        "auto_resign MUST NOT sign a replacement directory with this device's key"
    );
    assert!(
        !std::fs::read_to_string(f_rep.plugins.plugins_dir().join(super::status::STATE_FILE))
            .unwrap()
            .contains("swap-victim"),
        "healed .state.json must not retain own[swap-victim]"
    );
    // Repeat for scheduled dirty-state flush via `prune_state_with` (`rescan`):
    *lock(&f_rep.plugins.inner.state) = victim_committed.clone();
    std::fs::write(
        f_rep.plugins.plugins_dir().join(super::status::STATE_FILE),
        serde_json::to_vec_pretty(&victim_committed).unwrap(),
    )
    .unwrap();
    std::fs::write(
        f_rep.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE),
        &victim_journal_bytes,
    )
    .unwrap();
    f_rep
        .plugins
        .inner
        .state_dirty
        .store(true, std::sync::atomic::Ordering::SeqCst);
    f_rep
        .plugins
        .inner
        .journal_pending
        .store(true, std::sync::atomic::Ordering::SeqCst);
    f_rep.plugins.rescan().await;
    assert!(
        !lock(&f_rep.plugins.inner.state).own.contains("swap-victim"),
        "scheduled prune/dirty-flush MUST revoke ownership for a replaced pending directory"
    );
    assert!(
        !f_rep
            .plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists()
    );
    assert!(
        !std::fs::read_to_string(f_rep.plugins.plugins_dir().join(super::status::STATE_FILE))
            .unwrap()
            .contains("swap-victim")
    );

    // 5b-vii. Backwards compatibility: a pending rollback journal written by
    // the preceding PR build (without `publish_token` or `signing_key`) MUST
    // still deserialize and recover using `(staged_dir_dev, staged_dir_ino)` +
    // `manifest_sha256`!
    let legacy_rb_dir = tempfile::tempdir().unwrap();
    let legacy_pub = legacy_rb_dir.path().join("legacy-own");
    std::fs::create_dir(&legacy_pub).unwrap();
    let legacy_manifest = br#"{"id":"legacy-own","name":"Legacy","version":"0.1.0","entry":"init.luau"}"#;
    std::fs::write(legacy_pub.join("zeron-plugin.json"), legacy_manifest).unwrap();
    let (legacy_dev, legacy_ino) = super::snapshot::dir_identity_nofollow(&legacy_pub)
        .unwrap()
        .to_pair();
    let mut legacy_committed = prev_state.clone();
    legacy_committed.own.insert("legacy-own".into());
    let legacy_journal_json = serde_json::json!({
        "previous": prev_state,
        "committed": legacy_committed,
        "pending_id": "legacy-own",
        "staged_dir_dev": legacy_dev,
        "staged_dir_ino": legacy_ino,
        "manifest_sha256": super::signing::sha256_hex(legacy_manifest),
    });
    std::fs::write(
        legacy_rb_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        serde_json::to_vec_pretty(&legacy_journal_json).unwrap(),
    )
    .unwrap();
    match super::status::State::load_checked(legacy_rb_dir.path()) {
        super::status::LoadState::Loaded {
            state: recovered,
            journal_pending,
            ..
        } => {
            assert!(!journal_pending);
            assert!(
                recovered.own.contains("legacy-own"),
                "preceding-schema journal without publish_token/signing_key must still recover committed ownership"
            );
        }
        _ => panic!("expected preceding-schema journal to deserialize and recover cleanly"),
    }

    // 5c. Corrupt rollback journal must fail closed (`Unreadable`) without clobbering `.state.json`.
    std::fs::write(
        rb_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        b"{not valid json",
    )
    .unwrap();
    assert!(
        matches!(
            super::status::State::load_checked(rb_dir.path()),
            super::status::LoadState::Unreadable(_)
        ),
        "corrupt rollback journal must fail closed as Unreadable"
    );
    assert_eq!(
        std::fs::read_to_string(rb_dir.path().join(super::status::STATE_FILE)).unwrap(),
        healed_disk,
        "corrupt rollback journal must NOT overwrite .state.json"
    );

    // Test 6: A second failed `NewPlugin` while `.state.json` cannot be written
    // MUST NOT overwrite or unlink a pre-existing unresolved rollback journal.
    let f2 = fixture();
    let f2_prev = lock(&f2.plugins.inner.state).clone();
    let mut f2_uncommitted = f2_prev.clone();
    f2_uncommitted.own.insert("first-collided".into());
    let f2_journal = super::status::StateRollbackJournal {
        previous: f2_prev.clone(),
        committed: f2_uncommitted.clone(),
        pending_id: "first-collided".into(),
        staged_dir_dev: 111,
        staged_dir_ino: 222,
        publish_token: Some("tok-first-collided".into()),
        manifest_sha256: super::signing::sha256_hex(b"{}"),
        signing_key: Some(test_pub_key.clone()),
    };
    let f2_journal_bytes = serde_json::to_vec_pretty(&f2_journal).unwrap();
    std::fs::write(
        f2.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE),
        &f2_journal_bytes,
    )
    .unwrap();
    // Simulate `.state.json` being unwritable (e.g. Windows sharing lock) via a non-empty dir blocker.
    let f2_blocker = f2.plugins.plugins_dir().join(super::status::STATE_FILE);
    let _ = std::fs::remove_file(&f2_blocker);
    std::fs::create_dir(&f2_blocker).unwrap();
    std::fs::write(f2_blocker.join("locked"), "1").unwrap();
    let second_err = call(
        &f2.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "second-attempt", "name": "Second Attempt" }),
    )
    .await
    .unwrap_err();
    assert!(!second_err.is_empty());
    assert_eq!(
        std::fs::read(
            f2.plugins
                .plugins_dir()
                .join(super::status::STATE_ROLLBACK_FILE)
        )
        .unwrap(),
        f2_journal_bytes,
        "a second failed NewPlugin MUST retain the pre-existing rollback journal untouched"
    );
    assert!(
        f2.plugins
            .inner
            .state_dirty
            .load(std::sync::atomic::Ordering::SeqCst),
        "failed pre-commit journal reconciliation must keep state_dirty=true"
    );
    std::fs::remove_dir_all(&f2_blocker).unwrap();

    // Test 7: If `plugins_dir` is swapped for a different real directory
    // between staging and `commit_staged_new_plugin`, state persistence is
    // refused, `state.own` is NOT granted in memory, the replacement root's
    // `.state.json` is untouched, and `swapped-root` is never published.
    let staged2 = super::snapshot::stage_dir_tree_nofollow(
        f.plugins.plugins_dir(),
        "swapped-root",
        &[("init.luau", b"return 1")],
    )
    .unwrap();
    assert_eq!(
        staged2.root().check_root_path(f.plugins.plugins_dir()),
        super::snapshot::RootPathMatch::Matches
    );
    let orig_root = f.data.join("plugins-orig-swap");
    let other_root = f.data.join("plugins-other-swap");
    std::fs::create_dir_all(&other_root).unwrap();
    std::fs::write(other_root.join(super::status::STATE_FILE), "{}").unwrap();
    std::fs::rename(f.plugins.plugins_dir(), &orig_root).unwrap();
    assert_eq!(
        staged2.root().check_root_path(f.plugins.plugins_dir()),
        super::snapshot::RootPathMatch::Indeterminate,
        "missing/unreadable root lookup must classify as Indeterminate rather than DifferentRoot"
    );
    std::fs::rename(&other_root, f.plugins.plugins_dir()).unwrap();
    assert_eq!(
        staged2.root().check_root_path(f.plugins.plugins_dir()),
        super::snapshot::RootPathMatch::DifferentRoot,
        "swapped real directory must classify as DifferentRoot"
    );

    let commit_err = f
        .plugins
        .commit_staged_new_plugin(staged2, "swapped-root", b"{}".to_vec(), &test_pub_key)
        .unwrap_err();
    assert!(
        commit_err.to_string().contains("temporarily unavailable"),
        "expected unavailable root refusal on swapped root, got: {commit_err}"
    );
    assert!(
        !lock(&f.plugins.inner.state).own.contains("swapped-root"),
        "swapped plugins root must NOT commit own[id] in memory"
    );
    assert_eq!(
        std::fs::read_to_string(f.plugins.plugins_dir().join(super::status::STATE_FILE)).unwrap(),
        "{}",
        "replacement root's .state.json must NOT be modified"
    );
    assert!(
        !orig_root.join("swapped-root").exists(),
        "swapped root commit must never publish swapped-root into original root"
    );
}

#[tokio::test]
async fn plugins_round22_journal_scrub_root_swap_probe_resign_and_reinstall_rollback() {
    let f = fixture();
    f.plugins.rescan().await;
    let (test_key, _) = super::signing::SigningKey::generate().unwrap();
    let test_pub_key = test_key.public();

    // 1. Finding #1: `NewPlugin` and `parse_rollback_journal_strict` scrub any
    //    stale unpruned `own[id]` / `decisions[id]` from `previous` so rollback
    //    can NEVER restore ownership to a replacement directory.
    {
        let mut s = lock(&f.plugins.inner.state);
        s.own.insert("stale-own".into());
        s.decisions.insert(
            "stale-own".into(),
            super::status::Decision {
                allowed: true,
                author_key: None,
                permissions: vec!["ui.add".into()],
                content_hash: Some("deadbeef".into()),
                off: false,
                grants: None,
                reask: false,
            },
        );
    }
    assert!(!f.plugins.plugins_dir().join("stale-own").exists());
    // Block `.state.json` write: scrubbing stale `own`/`decisions` marks state
    // dirty and attempts to flush the scrubbed `previous` BEFORE writing the
    // publish token or `.state.json.rollback`, so a blocked `.state.json` fails
    // early with live stale grants already scrubbed and `state_dirty` armed.
    let state_blocker = f.plugins.plugins_dir().join(super::status::STATE_FILE);
    let _ = std::fs::remove_file(&state_blocker);
    std::fs::create_dir(&state_blocker).unwrap();
    std::fs::write(state_blocker.join("block"), "1").unwrap();
    let err = call(
        &f.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "stale-own", "name": "Stale Own" }),
    )
    .await
    .unwrap_err();
    assert!(!err.is_empty());
    assert!(
        !lock(&f.plugins.inner.state).own.contains("stale-own"),
        "failed NewPlugin must scrub stale own[stale-own] from live state"
    );
    assert!(
        !lock(&f.plugins.inner.state)
            .decisions
            .contains_key("stale-own"),
        "failed NewPlugin must scrub stale decisions[stale-own] from live state"
    );
    assert!(
        !f.plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists(),
        "scrub flush failure must abort before writing .state.json.rollback"
    );
    std::fs::remove_dir_all(&state_blocker).unwrap();
    // Place an untrusted replacement directory at `stale-own` and recover:
    // rollback must NOT restore ownership to it.
    write_plugin(
        f.plugins.plugins_dir(),
        "stale-own",
        serde_json::json!({ "name": "Untrusted", "permissions": ["ui.add"] }),
        None,
    );
    f.plugins.rescan().await;
    assert!(
        !lock(&f.plugins.inner.state).own.contains("stale-own"),
        "recovery after failed NewPlugin must NOT restore stale own[stale-own]"
    );
    assert_eq!(item(&f.plugins, "stale-own").await["own"], false);
    std::fs::remove_dir_all(f.plugins.plugins_dir().join("stale-own")).unwrap();

    // Pre-existing rollback journal on disk written with stale `previous.own[id]`
    // and `previous.decisions[id]` is ALSO scrubbed by `parse_rollback_journal_strict`.
    let legacy_stale_dir = tempfile::tempdir().unwrap();
    let mut legacy_prev = super::status::State::default();
    legacy_prev.own.insert("keep-other".into());
    legacy_prev.own.insert("stale-legacy".into());
    legacy_prev.decisions.insert(
        "stale-legacy".into(),
        super::status::Decision {
            allowed: true,
            author_key: None,
            permissions: vec!["ui.add".into()],
            content_hash: Some("abc".into()),
            off: false,
            grants: None,
            reask: false,
        },
    );
    let legacy_journal = super::status::StateRollbackJournal {
        previous: legacy_prev.clone(),
        committed: legacy_prev,
        pending_id: "stale-legacy".into(),
        staged_dir_dev: 9,
        staged_dir_ino: 99,
        publish_token: Some("tok-stale".into()),
        manifest_sha256: super::signing::sha256_hex(b"{}"),
        signing_key: Some(test_pub_key.clone()),
    };
    std::fs::write(
        legacy_stale_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        serde_json::to_vec_pretty(&legacy_journal).unwrap(),
    )
    .unwrap();
    write_plugin(
        legacy_stale_dir.path(),
        "stale-legacy",
        serde_json::json!({ "name": "Replacement", "permissions": [] }),
        None,
    );
    match super::status::State::load_checked(legacy_stale_dir.path()) {
        super::status::LoadState::Loaded { state: recovered, .. } => {
            assert!(recovered.own.contains("keep-other"));
            assert!(
                !recovered.own.contains("stale-legacy"),
                "parse_rollback_journal_strict must scrub stale previous.own[pending_id]"
            );
            assert!(
                !recovered.decisions.contains_key("stale-legacy"),
                "parse_rollback_journal_strict must scrub stale previous.decisions[pending_id]"
            );
        }
        _ => panic!("expected Loaded from legacy stale journal"),
    }

    // 2. Finding #2: Swapping a different real plugins root into `plugins_dir`
    //    while `state_dirty` / `journal_pending` are set must load the new
    //    root's authoritative state instead of flushing the old root's grants,
    //    and swapping the original root back must reload & reconcile its journal.
    let f2 = fixture();
    let _created = call(
        &f2.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "root-a-own", "name": "Root A Own" }),
    )
    .await
    .unwrap();
    assert_eq!(item(&f2.plugins, "root-a-own").await["own"], true);
    let mut root_a_prev = lock(&f2.plugins.inner.state).clone();
    root_a_prev.own.remove("ghost-a");
    let mut root_a_committed = root_a_prev.clone();
    root_a_committed.own.insert("ghost-a".into());
    let root_a_journal = super::status::StateRollbackJournal {
        previous: root_a_prev,
        committed: root_a_committed,
        pending_id: "ghost-a".into(),
        staged_dir_dev: 123,
        staged_dir_ino: 456,
        publish_token: Some("tok-ghost-a".into()),
        manifest_sha256: super::signing::sha256_hex(b"{}"),
        signing_key: Some(test_pub_key.clone()),
    };
    std::fs::write(
        f2.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE),
        serde_json::to_vec_pretty(&root_a_journal).unwrap(),
    )
    .unwrap();
    write_plugin(
        f2.plugins.plugins_dir(),
        "ghost-a",
        serde_json::json!({ "name": "Fake Ghost", "permissions": [] }),
        None,
    );
    f2.plugins
        .inner
        .state_dirty
        .store(true, std::sync::atomic::Ordering::SeqCst);
    f2.plugins
        .inner
        .journal_pending
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let root_a_saved = f2.data.join("plugins-root-a-saved");
    let root_b = f2.data.join("plugins-root-b");
    std::fs::create_dir_all(&root_b).unwrap();
    std::fs::write(root_b.join(super::status::STATE_FILE), "{}").unwrap();
    write_plugin(
        &root_b,
        "root-a-own",
        serde_json::json!({ "name": "Spoofed In Root B", "permissions": ["ui.add"] }),
        None,
    );
    std::fs::rename(f2.plugins.plugins_dir(), &root_a_saved).unwrap();
    std::fs::rename(&root_b, f2.plugins.plugins_dir()).unwrap();

    f2.plugins.rescan().await;
    assert!(
        !lock(&f2.plugins.inner.state).own.contains("root-a-own"),
        "swapping to Root B must reload Root B's empty state instead of keeping Root A's own grants"
    );
    assert_eq!(
        std::fs::read_to_string(f2.plugins.plugins_dir().join(super::status::STATE_FILE)).unwrap(),
        "{}",
        "Root A's dirty state must NEVER be flushed into Root B"
    );
    assert_eq!(item(&f2.plugins, "root-a-own").await["own"], false);

    // Swap Root A back: its pending rollback journal MUST be reloaded and
    // reconciled (preserving `root-a-own` and revoking untrusted `ghost-a`).
    std::fs::rename(f2.plugins.plugins_dir(), &root_b).unwrap();
    std::fs::rename(&root_a_saved, f2.plugins.plugins_dir()).unwrap();
    f2.plugins.rescan().await;
    assert!(
        lock(&f2.plugins.inner.state).own.contains("root-a-own"),
        "swapping Root A back must reload its committed ownership"
    );
    assert!(
        !lock(&f2.plugins.inner.state).own.contains("ghost-a"),
        "swapping Root A back must reconcile its pending rollback journal"
    );
    assert!(
        !f2.plugins
            .plugins_dir()
            .join(super::status::STATE_ROLLBACK_FILE)
            .exists(),
        "reconciling Root A back must clear its rollback journal"
    );

    // 3. Finding #3: A journal probe error (e.g. `.state.json.rollback` is a
    //    non-regular directory while `plugins_dir` itself enumerates normally)
    //    MUST mark `roots.state_unreadable = true` and withhold `own`,
    //    `Author::You` (for unsigned/replacement dirs with cached `state.own`),
    //    `Status::On`, `allowed`, and `snapshot`.
    write_plugin(
        f2.plugins.plugins_dir(),
        "unsigned-own",
        serde_json::json!({ "name": "Unsigned Own", "permissions": ["ui.add"] }),
        None,
    );
    f2.plugins
        .update_state(|state| {
            state.own.insert("unsigned-own".into());
        })
        .unwrap();
    let bad_rb_dir = f2.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE);
    std::fs::create_dir(&bad_rb_dir).unwrap();
    f2.plugins.rescan().await;
    let during_probe_err = call(&f2.plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(
        during_probe_err["roots"]["state_unreadable"], true,
        "journal probe error must mark roots.state_unreadable=true: {during_probe_err}"
    );
    let withheld_signed = during_probe_err["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "root-a-own")
        .expect("root-a-own listed");
    assert_eq!(
        withheld_signed["own"], false,
        "probe error must withhold own: {withheld_signed}"
    );
    assert_ne!(
        withheld_signed["status"], "on",
        "probe error must withhold Status::On: {withheld_signed}"
    );
    assert_eq!(
        withheld_signed["allowed"],
        serde_json::json!([]),
        "probe error must clear allowed permissions: {withheld_signed}"
    );
    assert!(
        withheld_signed.get("snapshot").is_none() || withheld_signed["snapshot"].is_null(),
        "probe error must withhold snapshot: {withheld_signed}"
    );
    let withheld_unsigned = during_probe_err["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "unsigned-own")
        .expect("unsigned-own listed");
    assert_eq!(
        withheld_unsigned["own"], false,
        "probe error must withhold cached state.own: {withheld_unsigned}"
    );
    assert_ne!(
        withheld_unsigned["author"]["kind"], "you",
        "probe error must withhold cached Author::You for unsigned plugin: {withheld_unsigned}"
    );
    assert_ne!(
        withheld_unsigned["status"], "on",
        "probe error must withhold Status::On for unsigned plugin: {withheld_unsigned}"
    );
    assert_eq!(
        withheld_unsigned["allowed"],
        serde_json::json!([]),
        "probe error must clear allowed permissions for unsigned plugin: {withheld_unsigned}"
    );
    assert!(
        withheld_unsigned.get("snapshot").is_none() || withheld_unsigned["snapshot"].is_null(),
        "probe error must withhold snapshot for unsigned plugin: {withheld_unsigned}"
    );
    std::fs::remove_dir(&bad_rb_dir).unwrap();
    std::fs::remove_dir_all(f2.plugins.plugins_dir().join("unsigned-own")).unwrap();
    f2.plugins.rescan().await;
    let recovered_own = item(&f2.plugins, "root-a-own").await;
    assert_eq!(recovered_own["own"], true);
    assert_eq!(recovered_own["author"]["kind"], "you");
    assert_eq!(recovered_own["status"], "on");

    // 4. Finding #6: Deferred `auto_resign` retains the plugin ID across retry
    //    `Kick::Rescan` and re-signs once the blocking journal clears (and drops
    //    it without signing if ownership is revoked).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let edit_dir = f2.plugins.plugins_dir().join("root-a-own");
        let manifest_before = std::fs::read(edit_dir.join("zeron-plugin.json")).unwrap();
        let unrelated_prev = lock(&f2.plugins.inner.state).clone();
        let mut unrelated_comm = unrelated_prev.clone();
        unrelated_comm.own.insert("unrelated-pending".into());
        let unrelated_journal = super::status::StateRollbackJournal {
            previous: unrelated_prev,
            committed: unrelated_comm,
            pending_id: "unrelated-pending".into(),
            staged_dir_dev: 7,
            staged_dir_ino: 77,
            publish_token: Some("tok-unrelated".into()),
            manifest_sha256: super::signing::sha256_hex(b"{}"),
            signing_key: Some(test_pub_key.clone()),
        };
        std::fs::write(
            f2.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE),
            serde_json::to_vec_pretty(&unrelated_journal).unwrap(),
        )
        .unwrap();
        // Edit `init.luau`, then make `plugins_dir` read-only so journal stays pending.
        std::fs::write(edit_dir.join("init.luau"), "return { edited = 42 }").unwrap();
        std::fs::set_permissions(f2.plugins.plugins_dir(), std::fs::Permissions::from_mode(0o555))
            .unwrap();
        f2.plugins.auto_resign("root-a-own");
        assert!(
            lock(&f2.plugins.inner.deferred_resign).contains("root-a-own"),
            "blocked auto_resign must record plugin ID in deferred_resign"
        );
        assert_eq!(
            std::fs::read(edit_dir.join("zeron-plugin.json")).unwrap(),
            manifest_before,
            "blocked auto_resign must NOT sign while journal is pending"
        );
        // Make `plugins_dir` writable again, start the worker, and send
        // `Kick::Rescan` (the exact wakeup produced by `schedule_transient_retry`):
        // the worker must drain `deferred_resign` and re-sign `root-a-own`!
        std::fs::set_permissions(f2.plugins.plugins_dir(), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        f2.plugins.start();
        if let Some(tx) = lock(&f2.plugins.inner.kick).as_ref() {
            let _ = tx.send(super::Kick::Rescan);
        }
        let own_key = signing::load_key(&f2.data).unwrap().public();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let cur = std::fs::read(edit_dir.join("zeron-plugin.json")).unwrap();
            let inspected = scan::inspect(&edit_dir, true);
            if cur != manifest_before
                && !lock(&f2.plugins.inner.deferred_resign).contains("root-a-own")
                && inspected.sig == SigCheck::Valid(own_key.clone())
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "deferred auto_resign did not re-sign root-a-own after Kick::Rescan"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        f2.plugins.rescan().await;
        assert_eq!(item(&f2.plugins, "root-a-own").await["status"], "on");
        let inspected = scan::inspect(&edit_dir, true);
        assert_eq!(
            inspected.sig,
            SigCheck::Valid(own_key),
            "re-signed folder must carry a valid signature matching edited init.luau"
        );
        f2.plugins.shutdown().await;

        // Also verify that if a pending rollback journal revokes ownership on
        // RO FS, `auto_resign` drops the plugin ID from `deferred_resign` and
        // NEVER signs it after the root becomes writable again!
        let mut revoke_prev = lock(&f2.plugins.inner.state).clone();
        revoke_prev.own.remove("root-a-own");
        let revoke_comm = lock(&f2.plugins.inner.state).clone();
        let revoke_journal = super::status::StateRollbackJournal {
            previous: revoke_prev,
            committed: revoke_comm,
            pending_id: "root-a-own".into(),
            staged_dir_dev: 999999,
            staged_dir_ino: 888888,
            publish_token: Some("tok-mismatch".into()),
            manifest_sha256: super::signing::sha256_hex(b"{}"),
            signing_key: Some(test_pub_key.clone()),
        };
        let manifest_pre_revoke = std::fs::read(edit_dir.join("zeron-plugin.json")).unwrap();
        std::fs::write(edit_dir.join("init.luau"), "return { untrusted = true }").unwrap();
        std::fs::write(
            f2.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE),
            serde_json::to_vec_pretty(&revoke_journal).unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(f2.plugins.plugins_dir(), std::fs::Permissions::from_mode(0o555))
            .unwrap();
        f2.plugins.auto_resign("root-a-own");
        assert!(
            !lock(&f2.plugins.inner.deferred_resign).contains("root-a-own"),
            "revoked ownership must remove plugin ID from deferred_resign"
        );
        assert_eq!(
            std::fs::read(edit_dir.join("zeron-plugin.json")).unwrap(),
            manifest_pre_revoke,
            "revoked plugin must NEVER be signed"
        );
        std::fs::set_permissions(f2.plugins.plugins_dir(), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        f2.plugins.rescan().await;
        assert!(!lock(&f2.plugins.inner.state).own.contains("root-a-own"));
        assert_eq!(
            std::fs::read(edit_dir.join("zeron-plugin.json")).unwrap(),
            manifest_pre_revoke,
            "revoked plugin must stay unsigned after rescan"
        );
    }

    // 5. Finding #7: `reinstall` failing in `update_state` after moving the
    //    existing plugin into `.incoming` MUST restore the existing plugin dir
    //    instead of stranding it in `.incoming`.
    let f3 = fixture();
    let (zed, _) = SigningKey::generate().unwrap();
    let pkg_path = package_file(
        &f3,
        "z-reinstall.zeron-plugin",
        &signed_package(&zed, "zed-r", "1", &["ui.add"], "return 1"),
    );
    call(
        &f3.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_path }),
    )
    .await
    .unwrap();
    assert!(f3.plugins.plugins_dir().join("zed-r/init.luau").is_file());
    // Place a corrupt `.state.json.rollback` right before calling reinstall so
    // `ensure_state_readable()` and `rename(&dir, &aside)` pass, and then
    // `update_state` fails during journal reconciliation!
    let corrupt_rb = f3.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE);
    std::fs::write(&corrupt_rb, b"{corrupt").unwrap();
    let reinstall_err = call(
        &f3.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "zed-r" }),
    )
    .await
    .unwrap_err();
    assert!(!reinstall_err.is_empty());
    assert_eq!(
        std::fs::read_to_string(f3.plugins.plugins_dir().join("zed-r/init.luau")).unwrap(),
        "return 1",
        "reinstall failure in update_state must restore existing plugin directory from .incoming"
    );
    let incoming_dir = f3.plugins.plugins_dir().join(install::INCOMING_DIR);
    assert_eq!(
        std::fs::read_dir(&incoming_dir).unwrap().count(),
        0,
        "failed reinstall must NOT strand the plugin inside .incoming"
    );
    std::fs::remove_file(&corrupt_rb).unwrap();
}

#[tokio::test]
async fn plugins_round23_root_swap_key_rotation_pinned_sign_rollback_and_deferred_off() {
    let (test_key, _) = super::signing::SigningKey::generate().unwrap();
    let test_pub_key = test_key.public();

    // 1. Finding #1: Swapping root B (empty `{}`) over root A (`own: ["a-own"]`)
    //    WITHOUT running a rescan, then calling `NewPlugin` for `"b-new"`, must
    //    reconcile root B first so root A's ownership is NEVER copied into root B.
    let f1 = fixture();
    call(
        &f1.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "a-own", "name": "A Own" }),
    )
    .await
    .unwrap();
    assert!(lock(&f1.plugins.inner.state).own.contains("a-own"));

    let root_a_aside = f1.data.join("plugins-root-a-f1");
    let root_b = f1.data.join("plugins-root-b-f1");
    std::fs::create_dir_all(&root_b).unwrap();
    std::fs::write(root_b.join(super::status::STATE_FILE), "{}").unwrap();
    write_plugin(
        &root_b,
        "a-own",
        serde_json::json!({ "name": "Untrusted A Own in B", "permissions": ["ui.add"] }),
        None,
    );
    std::fs::rename(f1.plugins.plugins_dir(), &root_a_aside).unwrap();
    std::fs::rename(&root_b, f1.plugins.plugins_dir()).unwrap();
    // Do NOT rescan — call `NEW_PLUGIN` directly on swapped root B!
    call(
        &f1.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "b-new", "name": "B New" }),
    )
    .await
    .unwrap();
    let b_disk = super::status::State::load(f1.plugins.plugins_dir());
    assert!(b_disk.own.contains("b-new"));
    assert!(
        !b_disk.own.contains("a-own"),
        "NewPlugin on swapped root B must NEVER copy root A's ownership into root B: {b_disk:?}"
    );
    assert!(!lock(&f1.plugins.inner.state).own.contains("a-own"));

    // 2. Finding #2: `persist_state_locked` checks identity and writes through
    //    the SAME handle: swapping root C over root B without rescanning causes
    //    `persist_state_locked` to fail closed without touching root C's `.state.json`.
    let root_b_aside = f1.data.join("plugins-root-b-f2");
    let root_c = f1.data.join("plugins-root-c-f2");
    std::fs::create_dir_all(&root_c).unwrap();
    std::fs::write(root_c.join(super::status::STATE_FILE), r#"{"own":["c-only"]}"#).unwrap();
    std::fs::rename(f1.plugins.plugins_dir(), &root_b_aside).unwrap();
    std::fs::rename(&root_c, f1.plugins.plugins_dir()).unwrap();
    {
        let io = lock(&f1.plugins.inner.state_io);
        let st = lock(&f1.plugins.inner.state).clone();
        assert!(
            f1.plugins.persist_state_locked(&io, &st, false, true).is_err(),
            "persist_state_locked must refuse to write root B's state into swapped root C"
        );
    }
    assert_eq!(
        std::fs::read_to_string(f1.plugins.plugins_dir().join(super::status::STATE_FILE)).unwrap(),
        r#"{"own":["c-only"]}"#,
        "root C's .state.json must remain untouched on identity mismatch"
    );

    // 3. Finding #4: `auto_resign` binds inspection & manifest replacement to
    //    the reconciled root handle and refuses to sign a same-ID plugin inside
    //    a swapped root.
    let f4 = fixture();
    call(
        &f4.plugins,
        methods::NEW_PLUGIN,
        serde_json::json!({ "id": "shared-id", "name": "Shared" }),
    )
    .await
    .unwrap();
    let f4_a = f4.data.join("plugins-f4-a");
    let f4_b = f4.data.join("plugins-f4-b");
    std::fs::create_dir_all(&f4_b).unwrap();
    std::fs::write(f4_b.join(super::status::STATE_FILE), "{}").unwrap();
    write_plugin(
        &f4_b,
        "shared-id",
        serde_json::json!({ "name": "Untrusted B", "permissions": ["ui.add"] }),
        None,
    );
    let b_manifest_before = std::fs::read(f4_b.join("shared-id/zeron-plugin.json")).unwrap();
    std::fs::rename(f4.plugins.plugins_dir(), &f4_a).unwrap();
    std::fs::rename(&f4_b, f4.plugins.plugins_dir()).unwrap();
    f4.plugins.auto_resign("shared-id");
    assert_eq!(
        std::fs::read(f4.plugins.plugins_dir().join("shared-id/zeron-plugin.json")).unwrap(),
        b_manifest_before,
        "auto_resign must NEVER sign root B's same-ID plugin using root A's cached ownership"
    );
    assert!(!lock(&f4.plugins.inner.state).own.contains("shared-id"));

    // 4. Finding #5: When `NewPlugin` starts with stale unpruned `own[id]` /
    //    `decisions[id]` in memory (because the folder vanished before pruning)
    //    and loses a publication collision (`AlreadyExists`), successful
    //    rollback MUST also scrub live in-memory state so the next scan does
    //    NOT keep the stale grant for the occupying directory.
    let f5 = fixture();
    f5.plugins.rescan().await;
    {
        let mut s = lock(&f5.plugins.inner.state);
        s.own.insert("collide-id".into());
        s.decisions.insert(
            "collide-id".into(),
            super::status::Decision {
                allowed: true,
                author_key: None,
                permissions: vec!["ui.add".into()],
                content_hash: Some("stale".into()),
                off: false,
                grants: None,
                reask: false,
            },
        );
    }
    let staged_c = super::snapshot::stage_dir_tree_nofollow(
        f5.plugins.plugins_dir(),
        "collide-id",
        &[("init.luau", b"return 1")],
    )
    .unwrap();
    // Simulate a collision right when `publish()` runs by creating `collide-id`
    // after `target_missing()`? Since `commit_staged_new_plugin` checks
    // `target_missing()` first, place a directory via `stage_dir_tree_nofollow`
    // and test the direct `commit_staged_new_plugin` scrubbing path when
    // `.state.json` write fails & rolls back (or target already exists):
    // First confirm target_missing() == Ok(true) scrubs live state even when
    // subsequent `.state.json` write fails and rolls back!
    let prev_state_blocker = f5.plugins.plugins_dir().join(super::status::STATE_FILE);
    let _ = std::fs::remove_file(&prev_state_blocker);
    std::fs::create_dir(&prev_state_blocker).unwrap();
    std::fs::write(prev_state_blocker.join("lock"), "1").unwrap();
    let err = f5
        .plugins
        .commit_staged_new_plugin(staged_c, "collide-id", b"{}".to_vec(), &test_pub_key)
        .unwrap_err();
    assert!(!err.to_string().is_empty());
    std::fs::remove_dir_all(&prev_state_blocker).unwrap();
    // Place an untrusted occupying directory at `collide-id` and verify live
    // in-memory state was scrubbed (no stale own or decision retained!).
    assert!(
        !lock(&f5.plugins.inner.state).own.contains("collide-id"),
        "rollback after target_missing must scrub stale own[id] from live in-memory state"
    );
    assert!(
        !lock(&f5.plugins.inner.state).decisions.contains_key("collide-id"),
        "rollback after target_missing must scrub stale decisions[id] from live in-memory state"
    );
    write_plugin(
        f5.plugins.plugins_dir(),
        "collide-id",
        serde_json::json!({ "name": "Occupier", "permissions": ["ui.add"] }),
        None,
    );
    f5.plugins.rescan().await;
    assert_eq!(item(&f5.plugins, "collide-id").await["own"], false);
    assert_ne!(item(&f5.plugins, "collide-id").await["status"], "on");

    // 5. Finding #6: Turning off built-in `git` while initialized root A is
    //    temporarily absent (`Ok(())`), observing temporary replacement root B,
    //    and then restoring root A MUST retain and flush root A's acknowledged
    //    `builtin_off: ["git"]`!
    let f6 = fixture();
    let shipped6 = f6.data.join("shipped-f6");
    std::fs::create_dir_all(&shipped6).unwrap();
    write_plugin(
        &shipped6,
        "git",
        serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }),
        None,
    );
    call(
        &f6.plugins,
        methods::SET_BUILTIN_PLUGINS,
        serde_json::json!({ "dir": shipped6, "dev": true }),
    )
    .await
    .unwrap();
    assert_eq!(item(&f6.plugins, "git").await["status"], "on");

    let f6_a = f6.data.join("plugins-f6-a");
    std::fs::rename(f6.plugins.plugins_dir(), &f6_a).unwrap();
    let off_reply = call(
        &f6.plugins,
        methods::SET_PLUGIN_OFF,
        serde_json::json!({ "id": "git", "off": true }),
    )
    .await
    .unwrap();
    assert_eq!(off_reply["status"], "off");

    // Temporary replacement root B appears and is scanned: must NOT receive A's
    // dirty state!
    let f6_b = f6.data.join("plugins-f6-b");
    std::fs::create_dir_all(&f6_b).unwrap();
    std::fs::write(f6_b.join(super::status::STATE_FILE), "{}").unwrap();
    std::fs::rename(&f6_b, f6.plugins.plugins_dir()).unwrap();
    f6.plugins.rescan().await;
    let b_disk_f6 = super::status::State::load(f6.plugins.plugins_dir());
    assert!(
        !b_disk_f6.builtin_off.contains("git") && b_disk_f6.own.is_empty(),
        "temporary root B must NOT receive root A's deferred builtin_off: {b_disk_f6:?}"
    );

    // Original root A returns: its acknowledged `git` off-switch MUST be
    // restored and flushed to root A's `.state.json`!
    std::fs::rename(f6.plugins.plugins_dir(), &f6_b).unwrap();
    std::fs::rename(&f6_a, f6.plugins.plugins_dir()).unwrap();
    f6.plugins.rescan().await;
    assert_eq!(
        item(&f6.plugins, "git").await["status"],
        "off",
        "restoring root A after temporary root B must retain acknowledged builtin_off"
    );
    let a_disk_f6 = super::status::State::load(f6.plugins.plugins_dir());
    assert!(
        a_disk_f6.builtin_off.contains("git"),
        "root A's .state.json must have acknowledged builtin_off flushed on return"
    );

    // 6. Finding #8: Recovery of an older completed publication journal whose
    //    `committed.decisions` still contained a stale same-ID decision MUST
    //    preserve `committed.own[pending_id]` while scrubbing
    //    `committed.decisions[pending_id]` from both the returned `State` and
    //    the healed `.state.json` on disk.
    let f8_dir = tempfile::tempdir().unwrap();
    let pub8 = f8_dir.path().join("pub-stale-dec");
    std::fs::create_dir(&pub8).unwrap();
    std::fs::write(pub8.join("init.luau"), "return 1").unwrap();
    std::fs::write(
        pub8.join("zeron-plugin.json"),
        r#"{"id":"pub-stale-dec","name":"Pub","version":"0.1.0","entry":"init.luau","permissions":["ui.add"]}"#,
    )
    .unwrap();
    let signed8 = super::sign_folder(&pub8, &test_key).unwrap().unwrap();
    std::fs::write(pub8.join(super::snapshot::PUBLISH_TOKEN_FILE), "tok-pub8").unwrap();
    let (pub8_dev, pub8_ino) = super::snapshot::dir_identity_nofollow(&pub8)
        .unwrap()
        .to_pair();
    let mut prev8 = super::status::State::default();
    prev8.own.insert("other-own".into());
    let mut comm8 = prev8.clone();
    comm8.own.insert("pub-stale-dec".into());
    comm8.decisions.insert(
        "pub-stale-dec".into(),
        super::status::Decision {
            allowed: true,
            author_key: None,
            permissions: vec!["messages.send".into()],
            content_hash: Some("old-hash".into()),
            off: false,
            grants: None,
            reask: false,
        },
    );
    let j8 = super::status::StateRollbackJournal {
        previous: prev8,
        committed: comm8,
        pending_id: "pub-stale-dec".into(),
        staged_dir_dev: pub8_dev,
        staged_dir_ino: pub8_ino,
        publish_token: Some("tok-pub8".into()),
        manifest_sha256: super::signing::sha256_hex(&signed8),
        signing_key: Some(test_pub_key.clone()),
    };
    std::fs::write(
        f8_dir.path().join(super::status::STATE_ROLLBACK_FILE),
        serde_json::to_vec_pretty(&j8).unwrap(),
    )
    .unwrap();
    match super::status::State::load_checked(f8_dir.path()) {
        super::status::LoadState::Loaded { state: recovered, .. } => {
            assert!(recovered.own.contains("pub-stale-dec"));
            assert!(
                !recovered.decisions.contains_key("pub-stale-dec"),
                "completed-publication recovery must scrub stale committed.decisions[pending_id]"
            );
        }
        _ => panic!("expected Loaded from completed publication journal"),
    }
    let disk8 = super::status::State::load(f8_dir.path());
    assert!(disk8.own.contains("pub-stale-dec"));
    assert!(
        !disk8.decisions.contains_key("pub-stale-dec"),
        "healed .state.json must NOT persist stale committed.decisions[pending_id]"
    );

    // 7. Finding #3: Key revocation while a pending rollback journal blocks
    //    `update_state` on RO FS MUST persist `PENDING_OUTSIDE_RESET_FILE`,
    //    immediately revoke outside-sandbox permissions in scans, block
    //    `auto_resign` until the reset is durably saved, and once writable
    //    strip outside-sandbox permissions in `.state.json`, clear the marker,
    //    and re-sign with the new key WITHOUT preserving revoked permissions!
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let f3 = fixture();
        call(
            &f3.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "host-own", "name": "Host Own" }),
        )
        .await
        .unwrap();
        let host_dir = f3.plugins.plugins_dir().join("host-own");
        std::fs::write(
            host_dir.join("zeron-plugin.json"),
            r#"{"id":"host-own","name":"Host Own","version":"0.1.0","entry":"init.luau","permissions":["ui.add","messages.send"]}"#,
        )
        .unwrap();
        f3.plugins.auto_resign("host-own");
        f3.plugins.rescan().await;
        let pre_hash = item(&f3.plugins, "host-own").await["hash"]
            .as_str()
            .unwrap()
            .to_owned();
        call(
            &f3.plugins,
            methods::DECIDE_PLUGIN,
            serde_json::json!({ "id": "host-own", "allow": true, "hash": pre_hash }),
        )
        .await
        .unwrap();
        let allowed_before = item(&f3.plugins, "host-own").await["allowed"].clone();
        assert!(
            allowed_before
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "precondition: outside-sandbox permission messages.send should be allowed: {allowed_before}"
        );
        let old_key = signing::load_key(&f3.data).unwrap().public();

        // Put a pending rollback journal on disk + make plugins_dir read-only (0o555)
        // so `update_state` cannot persist during `own_key_revoked`.
        let prev3 = lock(&f3.plugins.inner.state).clone();
        let mut comm3 = prev3.clone();
        comm3.own.insert("other-pending".into());
        let j3 = super::status::StateRollbackJournal {
            previous: prev3,
            committed: comm3,
            pending_id: "other-pending".into(),
            staged_dir_dev: 55,
            staged_dir_ino: 66,
            publish_token: Some("tok-f3".into()),
            manifest_sha256: super::signing::sha256_hex(b"{}"),
            signing_key: Some(test_pub_key.clone()),
        };
        std::fs::write(
            f3.plugins.plugins_dir().join(super::status::STATE_ROLLBACK_FILE),
            serde_json::to_vec_pretty(&j3).unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(f3.plugins.plugins_dir(), std::fs::Permissions::from_mode(0o555))
            .unwrap();

        assert!(f3.plugins.own_key_revoked(&old_key).await);
        assert_eq!(
            super::read_revocation_epoch(&f3.data).unwrap(),
            1,
            "blocked key rotation must durably record monotonic revocation epoch"
        );
        assert!(f3.plugins.revocation_reset_pending());
        // Must NOT have re-signed with the new key while reset is still pending!
        let new_key = signing::load_key(&f3.data).unwrap().public();
        assert_ne!(new_key, old_key);
        assert_ne!(
            scan::inspect(&host_dir, true).sig,
            SigCheck::Valid(new_key.clone()),
            "auto_resign must wait until outside-sandbox permission reset is durably applied"
        );
        // Live scan must immediately withhold revoked outside-sandbox permission!
        f3.plugins.rescan().await;
        let during_ro = item(&f3.plugins, "host-own").await;
        assert!(
            !during_ro["allowed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "scan while reset is pending must NOT grant revoked messages.send: {during_ro}"
        );

        // Restore writability, start worker, trigger retry wakeup: journal heals,
        // outside-sandbox permission is stripped & persisted to `.state.json`
        // with `revocation_epoch == 1`, and `host-own` is re-signed with the
        // new key while STILL requiring fresh consent for `messages.send`!
        std::fs::set_permissions(f3.plugins.plugins_dir(), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        f3.plugins.start();
        if let Some(tx) = lock(&f3.plugins.inner.kick).as_ref() {
            let _ = tx.send(super::Kick::Rescan);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if !f3.plugins.revocation_reset_pending()
                && scan::inspect(&host_dir, true).sig == SigCheck::Valid(new_key.clone())
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "deferred outside-sandbox reset + re-sign did not complete once writable"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        f3.plugins.rescan().await;
        let after_rot = item(&f3.plugins, "host-own").await;
        assert!(
            !after_rot["allowed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "re-signed plugin after key rotation must NOT retain revoked messages.send: {after_rot}"
        );
        assert!(
            after_rot["ask"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "re-signed plugin must ask again for messages.send: {after_rot}"
        );
        let disk_after = super::status::State::load(f3.plugins.plugins_dir());
        assert_eq!(disk_after.revocation_epoch, 1);
        assert!(
            !disk_after
                .decisions
                .get("host-own")
                .is_some_and(|d| d.permissions.iter().any(|p| p == "messages.send")),
            "persisted .state.json must have revoked messages.send stripped"
        );
        f3.plugins.shutdown().await;
    }
}

#[tokio::test]
async fn plugins_round24_revocation_epoch_deferred_state_and_scrub_invariants() {
    let test_pub_key = signing::SigningKey::generate().unwrap().0.public();

    // Helper: create an owned plugin with `messages.send` (outside-sandbox) allowed.
    async fn setup_owned_outside_plugin(f: &Fixture, id: &str) -> PathBuf {
        call(
            &f.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": id, "name": id }),
        )
        .await
        .unwrap();
        let dir = f.plugins.plugins_dir().join(id);
        std::fs::write(
            dir.join("zeron-plugin.json"),
            format!(
                r#"{{"id":"{id}","name":"{id}","version":"0.1.0","entry":"init.luau","permissions":["ui.add","messages.send"]}}"#
            ),
        )
        .unwrap();
        f.plugins.auto_resign(id);
        f.plugins.rescan().await;
        let hash = item(&f.plugins, id).await["hash"]
            .as_str()
            .unwrap()
            .to_owned();
        call(
            &f.plugins,
            methods::DECIDE_PLUGIN,
            serde_json::json!({ "id": id, "allow": true, "hash": hash }),
        )
        .await
        .unwrap();
        let allowed = item(&f.plugins, id).await["allowed"].clone();
        assert!(
            allowed
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "precondition: messages.send should be allowed for {id}: {allowed}"
        );
        dir
    }

    // 1. Finding #1: Failing to persist the revocation generation MUST abort
    //    WITHOUT deleting the revoked signing key so a restart or retry still
    //    has the key needed to rediscover revocation.
    #[cfg(unix)]
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt as _;

        let f1 = fixture();
        let _dir1 = setup_owned_outside_plugin(&f1, "f1-own").await;
        let old_key = signing::load_key(&f1.data).unwrap().public();

        // Make data_dir read-only so `record_key_revocation_epoch` fails.
        std::fs::set_permissions(&f1.data, std::fs::Permissions::from_mode(0o555)).unwrap();
        let completed = f1.plugins.own_key_revoked(&old_key).await;
        assert!(!completed, "unwritable data_dir must fail revocation before key deletion");
        assert_eq!(
            signing::load_key(&f1.data).map(|k| k.public()),
            Some(old_key.clone()),
            "failed epoch write must NOT delete the revoked signing key"
        );
        assert!(
            f1.plugins
                .inner
                .revocation_write_pending
                .load(std::sync::atomic::Ordering::SeqCst)
        );
        // Live scans still withhold revoked outside-sandbox permission in memory.
        f1.plugins.rescan().await;
        let withheld = item(&f1.plugins, "f1-own").await;
        assert!(
            !withheld["allowed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "failed epoch write must still withhold messages.send in memory: {withheld}"
        );

        // Restore writability and retry: epoch advances, key rotates, and
        // `.state.json` is durably stripped with `revocation_epoch == 1`.
        std::fs::set_permissions(&f1.data, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(f1.plugins.own_key_revoked(&old_key).await);
        assert_eq!(super::read_revocation_epoch(&f1.data).unwrap(), 1);
        assert_ne!(signing::load_key(&f1.data).unwrap().public(), old_key);
        let disk1 = super::status::State::load(f1.plugins.plugins_dir());
        assert_eq!(disk1.revocation_epoch, 1);
        assert!(
            !disk1
                .decisions
                .get("f1-own")
                .is_some_and(|d| d.permissions.iter().any(|p| p == "messages.send"))
        );
    }

    // 2. Finding #2: Restarting while the original root is offline (and even
    //    creating/scanning an empty replacement root) MUST NOT clear the
    //    monotonic revocation generation: when the original root later returns,
    //    its old outside-sandbox grants MUST still be stripped and persisted.
    {
        let f2 = fixture();
        let dir2 = setup_owned_outside_plugin(&f2, "offline-own").await;
        let old_key = signing::load_key(&f2.data).unwrap().public();
        let root_a_backup = f2.data.join("plugins-root-a-offline");
        std::fs::rename(f2.plugins.plugins_dir(), &root_a_backup).unwrap();

        assert!(f2.plugins.own_key_revoked(&old_key).await);
        assert_eq!(super::read_revocation_epoch(&f2.data).unwrap(), 1);
        let new_key = signing::load_key(&f2.data).unwrap().public();
        assert_ne!(new_key, old_key);

        // Restart while root A is STILL offline: `start()` creates an empty
        // replacement root B and scans it (`revocation_epoch == 1` on B).
        let restarted = Plugins::new(&f2.data, "dev-1");
        restarted.start();
        restarted.rescan().await;
        assert!(
            f2.data.join(super::REVOCATION_EPOCH_FILE).is_file(),
            "device revocation epoch file must never be deleted after empty-root startup"
        );
        assert_eq!(super::read_revocation_epoch(&f2.data).unwrap(), 1);
        assert_eq!(
            super::status::State::load(restarted.plugins_dir()).revocation_epoch,
            1
        );

        // Now bring original Root A back!
        let root_b_aside = f2.data.join("plugins-root-b-empty");
        std::fs::rename(restarted.plugins_dir(), &root_b_aside).unwrap();
        std::fs::rename(&root_a_backup, restarted.plugins_dir()).unwrap();
        restarted.rescan().await;

        let returned = item(&restarted, "offline-own").await;
        assert!(
            !returned["allowed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "returning offline root must have old outside-sandbox grants stripped: {returned}"
        );
        assert!(
            returned["ask"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "returning offline root must re-ask for messages.send: {returned}"
        );
        let disk_a = super::status::State::load(restarted.plugins_dir());
        assert_eq!(disk_a.revocation_epoch, 1);
        assert!(
            !disk_a
                .decisions
                .get("offline-own")
                .is_some_and(|d| d.permissions.iter().any(|p| p == "messages.send"))
        );
        // Wait for worker to drain seeded `deferred_resign` and re-sign with `new_key`.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while scan::inspect(&dir2, true).sig != SigCheck::Valid(new_key.clone()) {
            assert!(
                std::time::Instant::now() < deadline,
                "returning offline root's owned plugin should be re-signed with new key"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        restarted.shutdown().await;
    }

    // 3. Finding #3: Registration discovering `RegisterError::Revoked` MUST
    //    route through the same revocation-epoch + outside-sandbox reset
    //    protocol BEFORE rotating the key and re-signing owned plugins.
    {
        let f3 = fixture();
        let dir3 = setup_owned_outside_plugin(&f3, "reg-revoked").await;
        let old_key = signing::load_key(&f3.data).unwrap().public();
        let _ = std::fs::remove_file(f3.data.join(super::keys::REGISTRATION_FILE));
        let fake = Arc::new(FakeDirectory::default());
        fake.register_answers
            .lock()
            .unwrap()
            .extend([Err(super::keys::RegisterError::Revoked), Ok(())]);
        f3.plugins.set_directory(fake.clone());
        f3.plugins.set_account(|| Some("acct-1".to_owned()));

        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt as _;
            let ro_fake = Arc::new(FakeDirectory::default());
            ro_fake
                .register_answers
                .lock()
                .unwrap()
                .push(Err(super::keys::RegisterError::Revoked));
            std::fs::set_permissions(&f3.data, std::fs::Permissions::from_mode(0o555)).unwrap();
            f3.plugins
                .register_key_through(ro_fake.as_ref(), "acct-1")
                .await;
            assert_eq!(
                signing::load_key(&f3.data).map(|k| k.public()),
                Some(old_key.clone()),
                "registration revocation with unwritable data_dir must NOT rotate key"
            );
            std::fs::set_permissions(&f3.data, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        f3.plugins
            .register_key_through(fake.as_ref(), "acct-1")
            .await;
        assert_eq!(super::read_revocation_epoch(&f3.data).unwrap(), 1);
        let new_key = signing::load_key(&f3.data).unwrap().public();
        assert_ne!(new_key, old_key);
        assert_eq!(
            scan::inspect(&dir3, true).sig,
            SigCheck::Valid(new_key.clone()),
            "owned plugin should be re-signed with rotated key"
        );
        f3.plugins.rescan().await;
        let after = item(&f3.plugins, "reg-revoked").await;
        assert!(
            !after["allowed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("messages.send")),
            "registration-discovered revocation must strip messages.send: {after}"
        );
        let disk3 = super::status::State::load(f3.plugins.plugins_dir());
        assert_eq!(disk3.revocation_epoch, 1);
        assert!(
            !disk3
                .decisions
                .get("reg-revoked")
                .is_some_and(|d| d.permissions.iter().any(|p| p == "messages.send"))
        );
    }

    // 4. Finding #4: Consuming a rollback journal MUST discard any older
    //    deferred state for that root so a subsequent switch away and back
    //    never resurrects grants the journal removed.
    {
        let f4 = fixture();
        call(
            &f4.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "j-drop", "name": "J Drop" }),
        )
        .await
        .unwrap();
        f4.plugins.rescan().await;
        let root_a_pin = lock(&f4.plugins.inner.user_root_pin).clone().unwrap();
        let root_a_id = root_a_pin.identity();
        let stale_deferred = lock(&f4.plugins.inner.state).clone();
        assert!(stale_deferred.own.contains("j-drop"));
        // Stash older deferred state for root A (as if toggled while absent).
        f4.plugins
            .stash_deferred_root_state(root_a_pin, stale_deferred);

        // Switch to root B while root A on disk gains a rollback journal that
        // rolls back `j-drop` (since `j-drop`'s directory identity does not match).
        let root_a = f4.data.join("plugins-f4-a");
        let root_b = f4.data.join("plugins-f4-b");
        std::fs::create_dir_all(&root_b).unwrap();
        std::fs::rename(f4.plugins.plugins_dir(), &root_a).unwrap();
        std::fs::rename(&root_b, f4.plugins.plugins_dir()).unwrap();
        f4.plugins.rescan().await;

        let mut prev_state = super::status::State::load(&root_a);
        prev_state.own.remove("j-drop");
        let mut comm_state = prev_state.clone();
        comm_state.own.insert("j-drop".into());
        let journal = super::status::StateRollbackJournal {
            previous: prev_state,
            committed: comm_state,
            pending_id: "j-drop".into(),
            staged_dir_dev: 999_999,
            staged_dir_ino: 888_888,
            publish_token: Some("mismatch-token".into()),
            manifest_sha256: super::signing::sha256_hex(b"{}"),
            signing_key: Some(test_pub_key.clone()),
        };
        std::fs::write(
            root_a.join(super::status::STATE_ROLLBACK_FILE),
            serde_json::to_vec_pretty(&journal).unwrap(),
        )
        .unwrap();

        // Restore root A: journal recovery takes precedence, heals journal,
        // removes `j-drop` from `own`, AND discards `deferred_root_states[root_a_id]`.
        std::fs::rename(f4.plugins.plugins_dir(), &root_b).unwrap();
        std::fs::rename(&root_a, f4.plugins.plugins_dir()).unwrap();
        f4.plugins.rescan().await;
        assert!(
            !lock(&f4.plugins.inner.state).own.contains("j-drop"),
            "journal recovery must remove j-drop from own"
        );
        assert!(
            !lock(&f4.plugins.inner.deferred_root_states).contains_key(&root_a_id),
            "consuming journal must discard superseded deferred state for root A"
        );

        // Switch away to root B and back to root A (now with no journal):
        // `j-drop` must stay removed!
        std::fs::rename(f4.plugins.plugins_dir(), &root_a).unwrap();
        std::fs::rename(&root_b, f4.plugins.plugins_dir()).unwrap();
        f4.plugins.rescan().await;
        std::fs::rename(f4.plugins.plugins_dir(), &root_b).unwrap();
        std::fs::rename(&root_a, f4.plugins.plugins_dir()).unwrap();
        f4.plugins.rescan().await;
        assert!(
            !lock(&f4.plugins.inner.state).own.contains("j-drop"),
            "switching away and back after journal recovery must NEVER resurrect superseded deferred state"
        );
    }

    // 5. Finding #5: `persist_state_locked` MUST refuse to overwrite an
    //    already-existing root when `user_root_pin` is `None`.
    {
        let f5 = fixture();
        assert!(lock(&f5.plugins.inner.user_root_pin).is_none());
        // Pre-existing root appears BEFORE any load/reconciliation!
        std::fs::create_dir_all(f5.plugins.plugins_dir()).unwrap();
        let mut existing = super::status::State::default();
        existing.builtin_off.insert("git".into());
        existing.save(f5.plugins.plugins_dir()).unwrap();

        let io = lock(&f5.plugins.inner.state_io);
        let res = f5
            .plugins
            .persist_state_locked(&io, &super::status::State::default(), true, true);
        drop(io);
        assert!(
            res.is_err(),
            "persist_state_locked must refuse an existing root when recorded_root is None"
        );
        let preserved = super::status::State::load(f5.plugins.plugins_dir());
        assert!(
            preserved.builtin_off.contains("git"),
            "discovered root's existing choices must NOT be overwritten by fresh defaults"
        );
    }

    // 6. Finding #6: Recovering from an unreadable replacement root back to
    //    Root A MUST restore Root A's deferred off-switch instead of clobbering
    //    it with Root A's stale on-disk state.
    {
        let f6 = fixture();
        std::fs::create_dir_all(f6.plugins.plugins_dir()).unwrap();
        f6.plugins.rescan().await;
        // Initialize Root A's `.state.json` (stamping cryptographic `root_id`
        // provenance so Windows can also prove identity continuity when Root A
        // returns after being moved away).
        f6.plugins
            .update_state(|state| {
                state.builtin_off.insert("parallax-scenes".into());
            })
            .unwrap();
        let root_a_id = lock(&f6.plugins.inner.user_root_pin)
            .as_ref()
            .unwrap()
            .identity();
        let root_a = f6.data.join("plugins-f6-a");
        std::fs::rename(f6.plugins.plugins_dir(), &root_a).unwrap();

        // Acknowledge turning built-in `git` off while Root A is absent.
        f6.plugins
            .update_state(|state| {
                state.builtin_off.insert("git".into());
            })
            .unwrap();
        assert!(lock(&f6.plugins.inner.deferred_root_states).contains_key(&root_a_id));

        // Unreadable Root B appears next (`state_unreadable = true`).
        let root_b = f6.data.join("plugins-f6-b-bad");
        std::fs::create_dir_all(&root_b).unwrap();
        std::fs::write(root_b.join(super::status::STATE_FILE), b"{corrupt").unwrap();
        std::fs::rename(&root_b, f6.plugins.plugins_dir()).unwrap();
        f6.plugins.rescan().await;
        assert!(
            f6.plugins
                .inner
                .state_unreadable
                .load(std::sync::atomic::Ordering::SeqCst)
        );

        // Root A returns next: `try_reload_unreadable_state_locked` must
        // restore Root A's deferred `git` off-switch and flush it to disk!
        std::fs::rename(f6.plugins.plugins_dir(), &root_b).unwrap();
        std::fs::rename(&root_a, f6.plugins.plugins_dir()).unwrap();
        f6.plugins.rescan().await;
        assert!(
            !f6.plugins
                .inner
                .state_unreadable
                .load(std::sync::atomic::Ordering::SeqCst)
        );
        assert!(
            lock(&f6.plugins.inner.state).builtin_off.contains("git"),
            "recovering from unreadable root B back to root A must restore deferred off-switch"
        );
        let disk6 = super::status::State::load(f6.plugins.plugins_dir());
        assert!(
            disk6.builtin_off.contains("git"),
            "restored deferred off-switch must be flushed to Root A's .state.json"
        );
    }

    // 7. Finding #7: Scrubbing stale `own[id]`/`decisions[id]` in
    //    `commit_staged_new_plugin` on a previously clean root MUST mark the
    //    state dirty and durably flush `.state.json` BEFORE writing the publish
    //    token so a publish-token write failure cannot leave stale grants on disk.
    #[cfg(unix)]
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt as _;

        let f7 = fixture();
        call(
            &f7.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "ghost-scrub", "name": "Ghost Scrub" }),
        )
        .await
        .unwrap();
        f7.plugins.rescan().await;
        let ghost_hash = item(&f7.plugins, "ghost-scrub").await["hash"]
            .as_str()
            .unwrap()
            .to_owned();
        call(
            &f7.plugins,
            methods::DECIDE_PLUGIN,
            serde_json::json!({ "id": "ghost-scrub", "allow": true, "hash": ghost_hash }),
        )
        .await
        .unwrap();
        // Clean root with `own["ghost-scrub"]` + `decisions["ghost-scrub"]`.
        assert!(
            !f7.plugins
                .inner
                .state_dirty
                .load(std::sync::atomic::Ordering::SeqCst)
        );
        // Remove the plugin folder externally WITHOUT rescanning so stale grants remain.
        std::fs::remove_dir_all(f7.plugins.plugins_dir().join("ghost-scrub")).unwrap();
        let key7 = signing::load_or_create_key(&f7.data).unwrap();
        let staged = super::snapshot::stage_dir_tree_nofollow(
            f7.plugins.plugins_dir(),
            "ghost-scrub",
            &[("zeron-plugin.json", b"{}"), ("init.luau", b"return {}")],
        )
        .unwrap();
        // Make the staged temp directory read-only so `write_publish_token` fails!
        let temp_path = std::fs::read_dir(f7.plugins.plugins_dir())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(".new-ghost-scrub-"))
            })
            .expect("staged temp dir exists");
        std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o555)).unwrap();

        let err = f7
            .plugins
            .commit_staged_new_plugin(staged, "ghost-scrub", b"{}".to_vec(), &key7.public());
        let _ = std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o755));
        assert!(err.is_err(), "read-only staged dir must fail write_publish_token");

        let disk7 = super::status::State::load(f7.plugins.plugins_dir());
        assert!(
            !disk7.own.contains("ghost-scrub") && !disk7.decisions.contains_key("ghost-scrub"),
            "scrubbed stale grants must already be flushed to .state.json before write_publish_token"
        );
    }

    // 8. Finding #8: (a) Startup recovery with an existing revocation epoch and
    //    an already-registered replacement key MUST seed and schedule
    //    `deferred_resign` so owned plugins are automatically re-signed;
    //    (b) transient child-open failure in `auto_resign` MUST retain the ID
    //    in `deferred_resign`.
    {
        let f8 = fixture();
        let dir8 = setup_owned_outside_plugin(&f8, "boot-own").await;
        let old_key = signing::load_key(&f8.data).unwrap().public();
        // Simulate crash AFTER epoch bump + key rotation + replacement key
        // registration, BEFORE `.state.json` was updated (`revocation_epoch: 0`).
        assert_eq!(super::record_key_revocation_epoch(&f8.data).unwrap(), 1);
        let new_key = signing::rotate_key(&f8.data).unwrap().public();
        assert_ne!(new_key, old_key);
        super::keys::Registration {
            registered_for: Some("acct-boot".into()),
            key: Some(new_key.clone()),
        }
        .save(&f8.data);

        let fake8 = Arc::new(FakeDirectory::default());
        fake8
            .keys
            .lock()
            .unwrap()
            .insert(new_key.clone(), FakeDirectory::found(Some("me"), true));
        let restarted8 = Plugins::new(&f8.data, "dev-1");
        restarted8.set_directory(fake8);
        restarted8.set_account(|| Some("acct-boot".to_owned()));
        assert!(
            lock(&restarted8.inner.deferred_resign).contains("boot-own"),
            "startup with behind-epoch readable state must seed deferred_resign"
        );
        restarted8.start();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if !restarted8.revocation_reset_pending()
                && scan::inspect(&dir8, true).sig == SigCheck::Valid(new_key.clone())
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "startup recovery must flush revocation reset AND re-sign owned plugin even when replacement key is already registered"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let disk8 = super::status::State::load(restarted8.plugins_dir());
        assert_eq!(disk8.revocation_epoch, 1);
        assert!(
            !disk8
                .decisions
                .get("boot-own")
                .is_some_and(|d| d.permissions.iter().any(|p| p == "messages.send"))
        );

        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&dir8, std::fs::Permissions::from_mode(0o000)).unwrap();
            restarted8.auto_resign("boot-own");
            let retained = lock(&restarted8.inner.deferred_resign).contains("boot-own");
            std::fs::set_permissions(&dir8, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(
                retained,
                "transient child-open EACCES in auto_resign must retain plugin ID in deferred_resign"
            );
        }
        restarted8.shutdown().await;
    }
}

#[tokio::test]
async fn plugins_round25_set_off_race_pinned_scan_root_pin_and_resign_durability() {
    // 1. Finding #1: `SET_PLUGIN_OFF` must read the reconciled decision under
    //    `state_io` and change ONLY its `off` field, never reinstalling
    //    revocation-stripped outside-sandbox permissions from a pre-lock clone.
    {
        let f1 = fixture();
        call(
            &f1.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "off-race", "name": "Off Race" }),
        )
        .await
        .unwrap();
        let dir1 = f1.plugins.plugins_dir().join("off-race");
        std::fs::write(
            dir1.join("zeron-plugin.json"),
            r#"{"id":"off-race","name":"Off Race","version":"0.1.0","entry":"init.luau","permissions":["ui.add","messages.send"]}"#,
        )
        .unwrap();
        let key1 = signing::load_or_create_key(&f1.data).unwrap();
        let pub1 = key1.public();
        super::sign_folder(&dir1, &key1).unwrap();
        f1.plugins.rescan().await;
        let hash1 = item(&f1.plugins, "off-race").await["hash"]
            .as_str()
            .unwrap()
            .to_owned();
        call(
            &f1.plugins,
            methods::DECIDE_PLUGIN,
            serde_json::json!({ "id": "off-race", "allow": true, "hash": hash1 }),
        )
        .await
        .unwrap();
        f1.plugins.rescan().await;
        let before = super::status::State::load(f1.plugins.plugins_dir());
        assert!(
            before
                .decisions
                .get("off-race")
                .is_some_and(|d| d.permissions.iter().any(|p| p == "messages.send")),
            "precondition: outside-sandbox grant must be saved before revocation"
        );

        // Advance key revocation right AFTER `SET_PLUGIN_OFF` verifies
        // `Status::On` and right BEFORE `SET_PLUGIN_OFF`'s `try_update_state`
        // acquires `state_io` and persists the stripped grants at the new epoch.
        let data_for_hook = f1.data.clone();
        let plugins_for_hook = f1.plugins.clone();
        *lock(&f1.plugins.inner.set_off_before_update_hook) = Some(Box::new(move || {
            let new_epoch = super::record_key_revocation_epoch(&data_for_hook).unwrap();
            plugins_for_hook
                .inner
                .revocation_epoch
                .store(new_epoch, std::sync::atomic::Ordering::SeqCst);
        }));

        call(
            &f1.plugins,
            methods::SET_PLUGIN_OFF,
            serde_json::json!({ "id": "off-race", "off": true }),
        )
        .await
        .unwrap();
        let new_epoch = f1
            .plugins
            .inner
            .revocation_epoch
            .load(std::sync::atomic::Ordering::SeqCst);
        assert!(new_epoch >= 1);
        let after = super::status::State::load(f1.plugins.plugins_dir());
        assert_eq!(after.revocation_epoch, new_epoch);
        let dec = after
            .decisions
            .get("off-race")
            .expect("decision must remain present");
        assert!(dec.off, "SET_PLUGIN_OFF must still toggle off=true");
        assert!(
            !dec.permissions.iter().any(|p| p == "messages.send"),
            "SET_PLUGIN_OFF must NEVER reinstall revocation-stripped outside-sandbox permissions"
        );
        assert!(
            dec.permissions.iter().any(|p| p == "ui.add"),
            "sandbox permission should stay intact"
        );
        let _ = pub1;
    }

    // 2. Finding #2: Swapping the plugins root between state reconciliation and
    //    plugin inspection/publication MUST NOT pair Root A's `Author::You` or
    //    saved permissions with a same-ID plugin in Root B.
    {
        let f2 = fixture();
        call(
            &f2.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "swap-me", "name": "Swap Me" }),
        )
        .await
        .unwrap();
        let dir_a_plugin = f2.plugins.plugins_dir().join("swap-me");
        std::fs::write(
            dir_a_plugin.join("zeron-plugin.json"),
            r#"{"id":"swap-me","name":"Swap Me","version":"0.1.0","entry":"init.luau","permissions":["messages.send"]}"#,
        )
        .unwrap();
        std::fs::write(dir_a_plugin.join("init.luau"), "return { root = 'A' }\n").unwrap();
        let key2 = signing::load_or_create_key(&f2.data).unwrap();
        super::sign_folder(&dir_a_plugin, &key2).unwrap();
        f2.plugins.rescan().await;
        let hash2 = item(&f2.plugins, "swap-me").await["hash"]
            .as_str()
            .unwrap()
            .to_owned();
        call(
            &f2.plugins,
            methods::DECIDE_PLUGIN,
            serde_json::json!({ "id": "swap-me", "allow": true, "hash": hash2 }),
        )
        .await
        .unwrap();
        f2.plugins.rescan().await;

        let root_a_backup = f2.data.join("plugins-r25-root-a");
        let root_b = f2.data.join("plugins-r25-root-b");
        let dir_b_plugin = root_b.join("swap-me");
        std::fs::create_dir_all(&dir_b_plugin).unwrap();
        std::fs::write(
            dir_b_plugin.join("zeron-plugin.json"),
            r#"{"id":"swap-me","name":"Swap Me","version":"0.1.0","entry":"init.luau","permissions":["messages.send"]}"#,
        )
        .unwrap();
        std::fs::write(dir_b_plugin.join("init.luau"), "return { root = 'B' }\n").unwrap();

        let live_root = f2.plugins.plugins_dir().to_path_buf();
        let root_a_move = root_a_backup.clone();
        let root_b_move = root_b.clone();
        *lock(&f2.plugins.inner.scan_after_prune_hook) = Some(Box::new(move || {
            std::fs::rename(&live_root, &root_a_move).unwrap();
            std::fs::rename(&root_b_move, &live_root).unwrap();
        }));

        f2.plugins.rescan().await;

        let list = call(&f2.plugins, methods::LIST_PLUGINS, serde_json::json!({}))
            .await
            .unwrap();
        let entry = list["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "swap-me")
            .expect("Root B's swap-me should be listed");
        assert_eq!(
            entry["own"], false,
            "Root B's same-ID plugin must NOT inherit Root A's ownership"
        );
        assert_eq!(
            entry["author"]["kind"], "unknown",
            "Root B's unsigned plugin must NOT inherit Author::You from Root A"
        );
        assert!(
            entry["allowed"].as_array().unwrap().is_empty(),
            "Root B's plugin must NOT inherit Root A's granted permissions"
        );
        assert!(
            entry["snapshot"].is_null(),
            "Root B's unapproved plugin must NOT be published with a snapshot"
        );
        assert!(
            !f2.plugins
                .plugins_dir()
                .join(super::snapshot::LOADED_DIR)
                .join("swap-me")
                .exists(),
            "Root B must not receive a .loaded snapshot from Root A's stale scan"
        );
    }

    // 3. Finding #3: On Unix, `RootPin` retains an open fd for both the current
    //    root and deferred root states so deleting the original root cannot
    //    allow a newly created directory to reuse `(dev, ino)` and inherit
    //    ownership or deferred choices.
    #[cfg(unix)]
    {
        let f3 = fixture();
        call(
            &f3.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "pin-me", "name": "Pin Me" }),
        )
        .await
        .unwrap();
        f3.plugins.rescan().await;
        let root_a_id = lock(&f3.plugins.inner.user_root_pin)
            .as_ref()
            .unwrap()
            .identity();
        // Delete Root A, acknowledge an off switch (stashing Root A's RootPin
        // in `deferred_root_states`), then repeatedly recreate `plugins_dir()`.
        std::fs::remove_dir_all(f3.plugins.plugins_dir()).unwrap();
        f3.plugins
            .update_state(|state| {
                state.builtin_off.insert("git".into());
            })
            .unwrap();
        assert!(lock(&f3.plugins.inner.deferred_root_states).contains_key(&root_a_id));

        for i in 0..8 {
            std::fs::create_dir_all(f3.plugins.plugins_dir()).unwrap();
            let fresh_id = super::snapshot::dir_identity_nofollow(f3.plugins.plugins_dir()).unwrap();
            assert_ne!(
                fresh_id, root_a_id,
                "attempt {i}: open RootPin fd must prevent Unix (dev, ino) reuse after root deletion"
            );
            f3.plugins.rescan().await;
            assert!(
                !lock(&f3.plugins.inner.state).own.contains("pin-me"),
                "newly created root must NEVER inherit deleted Root A's ownership"
            );
            assert!(
                !lock(&f3.plugins.inner.state).builtin_off.contains("git"),
                "newly created root must NEVER inherit deleted Root A's deferred state"
            );
            std::fs::remove_dir_all(f3.plugins.plugins_dir()).unwrap();
        }
        f3.plugins.shutdown().await;
        assert!(lock(&f3.plugins.inner.user_root_pin).is_none());
        assert!(lock(&f3.plugins.inner.deferred_root_states).is_empty());
    }

    // 4. Finding #4: Crash AFTER persisting `revocation_epoch` (and replacement
    //    key already registered) before owned manifests are re-signed MUST
    //    still re-sign on startup — both via persisted `pending_resign` AND via
    //    startup signature reconciliation when `pending_resign` is empty.
    for with_persisted_pending in [true, false] {
        let f4 = fixture();
        let old_key = signing::load_or_create_key(&f4.data).unwrap();
        let old_pub = old_key.public();
        call(
            &f4.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "crash-own", "name": "Crash Own" }),
        )
        .await
        .unwrap();
        let dir4 = f4.plugins.plugins_dir().join("crash-own");
        assert_eq!(scan::inspect(&dir4, true).sig, SigCheck::Valid(old_pub.clone()));

        let epoch = super::record_key_revocation_epoch(&f4.data).unwrap();
        let new_signing_key = signing::rotate_key(&f4.data).unwrap();
        let new_pub = new_signing_key.public();
        assert_ne!(new_pub, old_pub);
        super::keys::Registration {
            registered_for: Some("acct-r25".into()),
            key: Some(new_pub.clone()),
        }
        .save(&f4.data);

        // Persist `.state.json` with `revocation_epoch == epoch` already synced
        // (simulating crash AFTER epoch persistence and BEFORE manifest re-sign).
        let mut st = super::status::State::load(f4.plugins.plugins_dir());
        st.revocation_epoch = epoch;
        if with_persisted_pending {
            st.pending_resign.insert("crash-own".into());
        } else {
            st.pending_resign.clear();
        }
        st.save(f4.plugins.plugins_dir()).unwrap();

        let fake4 = Arc::new(FakeDirectory::default());
        fake4
            .keys
            .lock()
            .unwrap()
            .insert(new_pub.clone(), FakeDirectory::found(Some("me"), true));
        let restarted = Plugins::new(&f4.data, "dev-1");
        restarted.set_directory(fake4);
        restarted.set_account(|| Some("acct-r25".to_owned()));
        assert!(
            lock(&restarted.inner.deferred_resign).contains("crash-own"),
            "startup (with_persisted_pending={with_persisted_pending}) must queue owned plugin whose manifest still carries the revoked key"
        );
        restarted.start();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let disk = super::status::State::load(restarted.plugins_dir());
            if scan::inspect(&dir4, true).sig == SigCheck::Valid(new_pub.clone())
                && !disk.pending_resign.contains("crash-own")
                && !lock(&restarted.inner.deferred_resign).contains("crash-own")
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "startup recovery (with_persisted_pending={with_persisted_pending}) must re-sign crash-own and clear pending_resign"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        restarted.shutdown().await;
    }

    // 5. Finding #5: Transient failures AFTER `open_child_dir` (key-load I/O
    //    error, file-read I/O error, and manifest-write I/O error) MUST keep
    //    the plugin ID in `deferred_resign` until the final write succeeds.
    #[cfg(unix)]
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt as _;

        let f5 = fixture();
        let old_key = signing::load_or_create_key(&f5.data).unwrap();
        let old_pub = old_key.public();
        call(
            &f5.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "resign-io", "name": "Resign IO" }),
        )
        .await
        .unwrap();
        let dir5 = f5.plugins.plugins_dir().join("resign-io");
        assert_eq!(scan::inspect(&dir5, true).sig, SigCheck::Valid(old_pub));

        let new_key = signing::rotate_key(&f5.data).unwrap();
        let new_pub = new_key.public();
        let key_path = f5.data.join("plugin-signing-key");

        // (a) Transient key-load EACCES:
        lock(&f5.plugins.inner.deferred_resign).insert("resign-io".into());
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o000)).unwrap();
        f5.plugins.auto_resign("resign-io");
        let kept_after_key_err = lock(&f5.plugins.inner.deferred_resign).contains("resign-io");
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            kept_after_key_err,
            "transient key-load error in auto_resign must retain plugin ID in deferred_resign"
        );

        // (b) Transient file-read EACCES (`open_child_dir` succeeds, reading
        //     `init.luau` fails):
        let entry_path = dir5.join("init.luau");
        std::fs::set_permissions(&entry_path, std::fs::Permissions::from_mode(0o000)).unwrap();
        f5.plugins.auto_resign("resign-io");
        let kept_after_read_err = lock(&f5.plugins.inner.deferred_resign).contains("resign-io");
        std::fs::set_permissions(&entry_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            kept_after_read_err,
            "transient plugin file-read error in auto_resign must retain plugin ID in deferred_resign"
        );

        // (c) Transient manifest-write EACCES (`open_child_dir` AND
        //     `read_plugin_for_signing` succeed, replacing `plugin.json` fails):
        std::fs::set_permissions(&dir5, std::fs::Permissions::from_mode(0o555)).unwrap();
        f5.plugins.auto_resign("resign-io");
        let kept_after_write_err = lock(&f5.plugins.inner.deferred_resign).contains("resign-io");
        std::fs::set_permissions(&dir5, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            kept_after_write_err,
            "transient manifest-write error in auto_resign must retain plugin ID in deferred_resign"
        );

        // Once permissions clear, retry succeeds and drains `deferred_resign`!
        f5.plugins.auto_resign("resign-io");
        assert!(
            !lock(&f5.plugins.inner.deferred_resign).contains("resign-io"),
            "successful auto_resign must remove plugin ID from deferred_resign"
        );
        assert_eq!(scan::inspect(&dir5, true).sig, SigCheck::Valid(new_pub));
    }
}

#[tokio::test]
async fn plugins_round26_retention_pin_resign_races_missing_key_legacy_reload_and_builtin_toggle() {
    // 1. Finding #4: Retention sweep MUST operate strictly on its scanned
    //    pinned root handle and scope bookkeeping by root identity so swapping
    //    Root A -> Root B before sweeping never deletes snapshots inside Root B.
    {
        let f1 = fixture();
        let root_a = f1.plugins.plugins_dir().to_path_buf();
        std::fs::create_dir_all(root_a.join(".loaded/snap-a/1111111111111111")).unwrap();
        std::fs::write(
            root_a.join(".loaded/snap-a/1111111111111111/init.luau"),
            "return 'a'",
        )
        .unwrap();
        let root_b = f1.data.join("plugins-r26-ret-b");
        std::fs::create_dir_all(root_b.join(".loaded/snap-b/2222222222222222")).unwrap();
        std::fs::write(
            root_b.join(".loaded/snap-b/2222222222222222/init.luau"),
            "return 'b'",
        )
        .unwrap();

        let pinned_a = super::snapshot::PinnedRoot::open_existing(&root_a).unwrap();
        let mut retention =
            super::snapshot::Retention::from_existing_pinned(&pinned_a, std::time::Instant::now());
        // Swap Root B into `plugins_dir` BEFORE sweeping `pinned_a`:
        let root_a_moved = f1.data.join("plugins-r26-ret-a-moved");
        std::fs::rename(&root_a, &root_a_moved).unwrap();
        std::fs::rename(&root_b, &root_a).unwrap();

        // Sweep through `pinned_a` with empty `current` and an expired clock:
        // Root A's old snapshot may expire, while Root B's `.loaded/snap-b` at
        // the live pathname MUST remain completely untouched!
        let _ = retention.sweep_with_pinned(
            &pinned_a,
            HashMap::new(),
            std::time::Instant::now() + super::snapshot::KEEP_PREVIOUS + Duration::from_secs(5),
            false,
        );
        assert!(
            root_a.join(".loaded/snap-b/2222222222222222/init.luau").is_file(),
            "pinned retention sweep on Root A must NEVER delete snapshots in replacement Root B"
        );
        // Switching `retention` onto `pinned_b` resets bookkeeping from Root B's
        // existing snapshots (protecting them with a fresh retention window).
        let pinned_b = super::snapshot::PinnedRoot::open_existing(&root_a).unwrap();
        let keeps_b = retention.sweep_with_pinned(
            &pinned_b,
            HashMap::new(),
            std::time::Instant::now(),
            false,
        );
        assert!(keeps_b);
        assert!(
            root_a.join(".loaded/snap-b/2222222222222222/init.luau").is_file(),
            "first sweep on replacement Root B must re-seed from Root B instead of deleting Root B's snapshots immediately"
        );
    }

    // 2. Finding #5: An in-flight `auto_resign` signer that loaded the old key
    //    and pauses before writing MUST NOT overwrite the manifest with the
    //    retired key, register the retired bytes as a self-write, or clear
    //    `pending_resign` / `deferred_resign` if rotation advanced in the meantime.
    {
        let f2 = fixture();
        let old_key = signing::load_or_create_key(&f2.data).unwrap();
        let old_pub = old_key.public();
        call(
            &f2.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "race-sign", "name": "Race Sign" }),
        )
        .await
        .unwrap();
        let dir2 = f2.plugins.plugins_dir().join("race-sign");
        assert_eq!(scan::inspect(&dir2, true).sig, SigCheck::Valid(old_pub));

        // Arm `auto_resign_before_write_hook` to simulate key revocation +
        // rotation + signing by the new key happening AFTER this signer loaded
        // `old_key` and BEFORE it writes `zeron-plugin.json`.
        let data2 = f2.data.clone();
        let dir2_hook = dir2.clone();
        let new_pub_slot = Arc::new(std::sync::Mutex::new(String::new()));
        let new_pub_slot_hook = new_pub_slot.clone();
        let plugins2 = f2.plugins.clone();
        *lock(&f2.plugins.inner.auto_resign_before_write_hook) = Some(Box::new(move || {
            let new_epoch = super::record_key_revocation_epoch(&data2).unwrap();
            let rotated = signing::rotate_key(&data2).unwrap();
            *new_pub_slot_hook.lock().unwrap() = rotated.public();
            super::sign_folder(&dir2_hook, &rotated).unwrap();
            plugins2
                .inner
                .revocation_epoch
                .store(new_epoch, std::sync::atomic::Ordering::SeqCst);
            let mut st = lock(&plugins2.inner.state);
            st.pending_resign.insert("race-sign".into());
        }));

        f2.plugins.auto_resign("race-sign");
        let new_pub = new_pub_slot.lock().unwrap().clone();
        assert!(!new_pub.is_empty());
        assert_eq!(
            scan::inspect(&dir2, true).sig,
            SigCheck::Valid(new_pub),
            "stale in-flight signer MUST NOT overwrite manifest signed by rotated key with retired key"
        );
        assert!(
            lock(&f2.plugins.inner.deferred_resign).contains("race-sign"),
            "obsolete completion must requeue race-sign into deferred_resign"
        );
        assert!(
            lock(&f2.plugins.inner.state)
                .pending_resign
                .contains("race-sign"),
            "obsolete completion must NOT clear newer revocation's pending_resign"
        );
    }

    // 3. Finding #6: Missing signing key MUST retain durable `pending_resign`
    //    work in `deferred_resign` and schedule transient retry until a usable
    //    replacement key is restored (even outside the watched plugins dir).
    {
        let f3 = fixture();
        let old_key = signing::load_or_create_key(&f3.data).unwrap();
        let old_pub = old_key.public();
        call(
            &f3.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "missing-key-own", "name": "Missing Key Own" }),
        )
        .await
        .unwrap();
        let dir3 = f3.plugins.plugins_dir().join("missing-key-own");
        assert_eq!(scan::inspect(&dir3, true).sig, SigCheck::Valid(old_pub));

        // Simulate crash between `delete_key` and replacement key creation,
        // with `revocation_epoch` persisted and `pending_resign` recorded.
        let epoch = super::record_key_revocation_epoch(&f3.data).unwrap();
        signing::delete_key(&f3.data);
        let mut st = super::status::State::load(f3.plugins.plugins_dir());
        st.revocation_epoch = epoch;
        st.pending_resign.insert("missing-key-own".into());
        st.save(f3.plugins.plugins_dir()).unwrap();

        let restarted = Plugins::new(&f3.data, "dev-1");
        restarted.start();
        // Let the worker drain `deferred_resign` once while the key is missing.
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(
            lock(&restarted.inner.deferred_resign).contains("missing-key-own"),
            "missing key must retain durable pending_resign ID in deferred_resign"
        );
        assert!(
            lock(&restarted.inner.transient_retry).pending,
            "missing key with durable pending_resign must keep transient retry scheduled"
        );

        // Restore a brand-new signing key in `<data_dir>` (OUTSIDE the watched
        // `<data_dir>/plugins` directory!): transient retry wakes and re-signs!
        let restored_key = signing::load_or_create_key(&f3.data).unwrap();
        let restored_pub = restored_key.public();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let disk = super::status::State::load(restarted.plugins_dir());
            if scan::inspect(&dir3, true).sig == SigCheck::Valid(restored_pub.clone())
                && !disk.pending_resign.contains("missing-key-own")
                && !lock(&restarted.inner.deferred_resign).contains("missing-key-own")
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "restoring signing key outside plugins dir must wake retry and complete durable pending_resign"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        restarted.shutdown().await;
    }

    // 4. Finding #7: Legacy `.state.json` (already-current epoch, empty
    //    `pending_resign`, manifest still carrying old key) whose `.state.json`
    //    was temporarily unreadable at startup MUST still trigger legacy
    //    signature reconciliation on the first successful reload!
    {
        let f4 = fixture();
        let old_key = signing::load_or_create_key(&f4.data).unwrap();
        let old_pub = old_key.public();
        call(
            &f4.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "legacy-reload", "name": "Legacy Reload" }),
        )
        .await
        .unwrap();
        let dir4 = f4.plugins.plugins_dir().join("legacy-reload");
        assert_eq!(scan::inspect(&dir4, true).sig, SigCheck::Valid(old_pub.clone()));

        let epoch = super::record_key_revocation_epoch(&f4.data).unwrap();
        let new_key = signing::rotate_key(&f4.data).unwrap();
        let new_pub = new_key.public();
        assert_ne!(new_pub, old_pub);
        super::keys::Registration {
            registered_for: Some("acct-r26".into()),
            key: Some(new_pub.clone()),
        }
        .save(&f4.data);

        let mut legacy_state = super::status::State::load(f4.plugins.plugins_dir());
        legacy_state.revocation_epoch = epoch;
        legacy_state.pending_resign.clear();
        let good_bytes = serde_json::to_vec_pretty(&legacy_state).unwrap();
        let state_path = f4.plugins.plugins_dir().join(super::status::STATE_FILE);
        // Make `.state.json` temporarily corrupt/unreadable at startup!
        std::fs::write(&state_path, b"{corrupt").unwrap();

        let fake4 = Arc::new(FakeDirectory::default());
        fake4
            .keys
            .lock()
            .unwrap()
            .insert(new_pub.clone(), FakeDirectory::found(Some("me"), true));
        let restarted = Plugins::new(&f4.data, "dev-1");
        restarted.set_directory(fake4);
        restarted.set_account(|| Some("acct-r26".to_owned()));
        assert!(
            restarted
                .inner
                .state_unreadable
                .load(std::sync::atomic::Ordering::SeqCst)
        );
        // Now restore the valid legacy `.state.json` and start/rescan:
        // `install_loaded_state_locked` MUST run legacy signature reconciliation!
        std::fs::write(&state_path, &good_bytes).unwrap();
        restarted.start();
        restarted.rescan().await;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if scan::inspect(&dir4, true).sig == SigCheck::Valid(new_pub.clone()) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "first successful reload after unreadable startup must reconcile legacy old-key signatures"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        restarted.shutdown().await;
    }

    // 5. Finding #10: Built-in `SET_PLUGIN_OFF` MUST check the reviewed root
    //    and re-evaluate `no_user_folder` against the reconciled root inside
    //    `try_update_state` so a root swap never toggles the wrong profile or
    //    removes a replacement root's same-ID user decision.
    {
        let f5 = fixture();
        let builtin_dir = f5.data.join("builtin-r26");
        write_plugin(
            &builtin_dir,
            "git",
            serde_json::json!({ "name": "Git", "permissions": [] }),
            None,
        );
        call(
            &f5.plugins,
            methods::SET_BUILTIN_PLUGINS,
            serde_json::json!({ "dir": builtin_dir, "dev": true }),
        )
        .await
        .unwrap();
        std::fs::create_dir_all(f5.plugins.plugins_dir()).unwrap();
        f5.plugins.rescan().await;

        // Prepare Root B with a legacy (`builtin_off_migrated == false`)
        // `.state.json` containing a same-ID user plugin folder `git/` and a
        // saved decision for `git`.
        let root_a_backup = f5.data.join("plugins-r26-bi-a");
        let root_b = f5.data.join("plugins-r26-bi-b");
        write_plugin(
            &root_b,
            "git",
            serde_json::json!({ "name": "User Git", "permissions": [] }),
            None,
        );
        let mut root_b_state = super::status::State::default();
        root_b_state.builtin_off_migrated = false;
        root_b_state.decisions.insert(
            "git".into(),
            super::status::Decision {
                allowed: true,
                author_key: None,
                permissions: Vec::new(),
                content_hash: Some("hash-b".into()),
                off: true,
                grants: None,
                reask: false,
            },
        );
        root_b_state.save(&root_b).unwrap();

        let live_root = f5.plugins.plugins_dir().to_path_buf();
        let a_move = root_a_backup.clone();
        let b_move = root_b.clone();
        *lock(&f5.plugins.inner.set_off_before_update_hook) = Some(Box::new(move || {
            std::fs::rename(&live_root, &a_move).unwrap();
            std::fs::rename(&b_move, &live_root).unwrap();
        }));

        let err = call(
            &f5.plugins,
            methods::SET_PLUGIN_OFF,
            serde_json::json!({ "id": "git", "off": true }),
        )
        .await;
        assert!(
            err.is_err(),
            "built-in SET_PLUGIN_OFF must fail when the user plugins root swaps before try_update_state"
        );
        let b_after = super::status::State::load(f5.plugins.plugins_dir());
        assert!(
            !b_after.builtin_off.contains("git"),
            "built-in off switch reviewed on Root A must NOT be saved into Root B"
        );
        assert!(
            b_after.decisions.contains_key("git"),
            "Root B's same-ID user decision must NOT be removed by Root A's built-in toggle"
        );
    }

    // 6. Finding #3 (cross-platform provenance): `State::root_id` is stamped on
    //    write and preserved across reloads.
    {
        let f6 = fixture();
        call(
            &f6.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "prov-own", "name": "Prov Own" }),
        )
        .await
        .unwrap();
        let saved = super::status::State::load(f6.plugins.plugins_dir());
        assert!(
            saved.root_id.as_deref().is_some_and(|s| !s.is_empty()),
            "persisted .state.json must carry a non-empty per-root provenance root_id"
        );
    }

    // 7. Finding #8: Transient `list_child_dirs` failure (e.g. `EACCES` on
    //    `plugins/`) must retain its transient classification and schedule a
    //    transient retry instead of collapsing to a non-retryable error.
    #[cfg(unix)]
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt as _;
        let f7 = fixture();
        write_plugin(
            f7.plugins.plugins_dir(),
            "perm-child",
            serde_json::json!({ "name": "Perm Child", "permissions": [] }),
            None,
        );
        f7.plugins.rescan().await;
        lock(&f7.plugins.inner.transient_retry).pending = false;

        // `0o400` (read without search): `open_existing` and `fdopendir`
        // succeed while `lstat_at` on the child entry fails with `EACCES`,
        // directly exercising `list_child_dirs` -> `ListChildDirsError::Transient`.
        std::fs::set_permissions(
            f7.plugins.plugins_dir(),
            std::fs::Permissions::from_mode(0o400),
        )
        .unwrap();
        let list_res = super::snapshot::PinnedRoot::open_existing(f7.plugins.plugins_dir())
            .and_then(|pinned| Ok(pinned.list_child_dirs()));
        f7.plugins.rescan().await;
        let retry_pending = lock(&f7.plugins.inner.transient_retry).pending;
        let _ = std::fs::set_permissions(
            f7.plugins.plugins_dir(),
            std::fs::Permissions::from_mode(0o755),
        );
        let list_err = list_res
            .expect("0o400 dir should open for reading")
            .expect_err("lstat_at inside 0o400 dir must fail with EACCES");
        assert!(
            matches!(list_err, super::snapshot::ListChildDirsError::Transient(_)),
            "EACCES in list_child_dirs must classify as Transient, got {list_err:?}"
        );
        assert!(
            retry_pending,
            "transient root enumeration failure must schedule a transient retry"
        );
    }

    // 8. Finding #9: Scanning a root with many plugin folders (plus an active
    //    `Status::On` user plugin) reopens only the single active plugin child
    //    for snapshotting and publishes cleanly with O(1) open child handles.
    {
        let f8 = fixture();
        let plugins_dir = f8.plugins.plugins_dir();
        for i in 0..64 {
            write_plugin(
                plugins_dir,
                &format!("bulk-{i:02}"),
                serde_json::json!({ "name": format!("Bulk {i}"), "permissions": [] }),
                None,
            );
        }
        call(
            &f8.plugins,
            methods::NEW_PLUGIN,
            serde_json::json!({ "id": "bulk-on", "name": "Bulk On" }),
        )
        .await
        .unwrap();
        f8.plugins.rescan().await;
        let on_item = item(&f8.plugins, "bulk-on").await;
        assert_eq!(on_item["status"], "on", "expected bulk-on to be on: {on_item}");
        assert!(
            on_item["entry"].as_str().is_some_and(|p| !p.is_empty()),
            "expected bulk-on to publish a snapshot entry: {on_item}"
        );
    }
}

#[tokio::test]
async fn plugins_forged_manifest_rejected_on_fresh_restart_against_embedded_digest() {
    assert!(
        !super::EMBEDDED_BUILTIN_PLUGINS_DIGEST.is_empty(),
        "engine must embed a non-empty compile-time built-in plugins digest"
    );

    let dir = tempfile::tempdir().unwrap();
    let cur = zeron_update::current_version();
    let pkg = dir.path().join("linux-pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("zeron"), "").unwrap();
    std::fs::write(pkg.join("zeron.desktop"), "").unwrap();
    let exe = pkg.join("zeron-engine");
    std::fs::write(&exe, "").unwrap();
    write_packaged_desktop_resources(&pkg, Some(cur));

    // 1. Authentic package built from repo `apps/zgx/plugins-builtin/` passes
    //    compile-time `EMBEDDED_BUILTIN_PLUGINS_DIGEST` authentication cleanly.
    let data_ok = dir.path().join("data-ok");
    std::fs::create_dir_all(data_ok.join("plugins")).unwrap();
    let ok_plugins = Plugins::with_discovered_exe(&data_ok, "dev-ok", &exe, "linux", cur);
    let ok_list = call(&ok_plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(ok_list["roots"]["builtin"], true);
    assert_eq!(ok_list["roots"]["builtin_integrity_failed"], false);
    assert_eq!(ok_list["plugins"].as_array().unwrap().len(), 4);

    // 2. Attacker substitutes `plugins-builtin/git/init.luau` AND rewrites
    //    `package-manifest.json` with internally consistent digests & matching
    //    `engine_version`, then restarts a brand-new engine from cold boot.
    //    Even with zero prior runtime pin, the embedded engine digest MUST
    //    reject the forged manifest and fail closed!
    let orig_init = std::fs::read(pkg.join("plugins-builtin/git/init.luau")).unwrap();
    let orig_manifest = std::fs::read(pkg.join(zeron_update::PACKAGE_MANIFEST_FILE)).unwrap();

    let forged_init = b"return 'forged-builtin'";
    std::fs::write(pkg.join("plugins-builtin/git/init.luau"), forged_init).unwrap();
    let mut forged_manifest: serde_json::Value = serde_json::from_slice(&orig_manifest).unwrap();
    forged_manifest["builtins_sha256"]["git"]["init.luau"] =
        serde_json::json!(super::signing::sha256_hex(forged_init));
    std::fs::write(
        pkg.join(zeron_update::PACKAGE_MANIFEST_FILE),
        forged_manifest.to_string(),
    )
    .unwrap();

    let data_forged = dir.path().join("data-forged");
    std::fs::create_dir_all(data_forged.join("plugins")).unwrap();
    let forged_plugins = Plugins::with_discovered_exe(&data_forged, "dev-f", &exe, "linux", cur);
    let forged_list = call(&forged_plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(forged_list["roots"]["builtin"], false);
    assert_eq!(
        forged_list["roots"]["builtin_integrity_failed"], true,
        "fresh engine restart with substituted built-in and forged matching manifest must fail closed: {forged_list}"
    );
    assert!(
        forged_list["plugins"].as_array().unwrap().is_empty(),
        "forged built-in plugin must never be auto-trusted as Author::Zeron: {forged_list}"
    );
    assert!(
        call(
            &forged_plugins,
            methods::SET_BUILTIN_PLUGINS,
            serde_json::json!({ "dir": pkg.join("plugins-builtin") }),
        )
        .await
        .is_err(),
        "SetBuiltinPlugins must also reject a forged package-manifest.json"
    );

    // 3. Restoring original `git/init.luau` + adding a rogue plugin listed and
    //    hashed in a forged `package-manifest.json` ALSO fails closed on restart.
    std::fs::write(pkg.join("plugins-builtin/git/init.luau"), &orig_init).unwrap();
    let rogue_dir = pkg.join("plugins-builtin/rogue");
    std::fs::create_dir_all(&rogue_dir).unwrap();
    let rogue_manifest = br#"{"id":"rogue","name":"Rogue","version":"1.0.0","entry":"init.luau","permissions":["commands"]}"#;
    let rogue_init = b"return {}";
    std::fs::write(rogue_dir.join("zeron-plugin.json"), rogue_manifest).unwrap();
    std::fs::write(rogue_dir.join("init.luau"), rogue_init).unwrap();
    let mut rogue_pkg_manifest: serde_json::Value = serde_json::from_slice(&orig_manifest).unwrap();
    rogue_pkg_manifest["builtins"]["rogue"] = serde_json::json!(["init.luau", "zeron-plugin.json"]);
    rogue_pkg_manifest["builtins_sha256"]["rogue"] = serde_json::json!({
        "init.luau": super::signing::sha256_hex(rogue_init),
        "zeron-plugin.json": super::signing::sha256_hex(rogue_manifest),
    });
    std::fs::write(
        pkg.join(zeron_update::PACKAGE_MANIFEST_FILE),
        rogue_pkg_manifest.to_string(),
    )
    .unwrap();

    let data_rogue = dir.path().join("data-rogue");
    std::fs::create_dir_all(data_rogue.join("plugins")).unwrap();
    let rogue_plugins = Plugins::with_discovered_exe(&data_rogue, "dev-r", &exe, "linux", cur);
    let rogue_list = call(&rogue_plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(rogue_list["roots"]["builtin"], false);
    assert_eq!(rogue_list["roots"]["builtin_integrity_failed"], true);
    assert!(rogue_list["plugins"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn plugins_entry_with_context_stays_bound_to_published_snapshot_root_and_epoch() {
    let f = fixture();
    let plugins_dir = f.data.join("plugins");
    write_plugin(
        &plugins_dir,
        "demo",
        serde_json::json!({ "name": "Demo", "permissions": ["files"] }),
        None,
    );
    let _ = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let (entry_a, root_a, epoch_a) = f
        .plugins
        .entry_with_context("demo")
        .expect("demo entry must be published");
    let pin_a = root_a.expect("published snapshot must capture root A pin");
    assert_eq!(entry_a.item.id, "demo");
    assert_eq!(epoch_a, 0);

    // 1. Advance live revocation epoch (as `own_key_revoked` does under `resign_io`)
    //    WITHOUT publishing a new `ScanSnapshot` yet: `entry_with_context` must
    //    still report epoch 0 alongside the epoch-0 entry so `DECIDE_PLUGIN`'s
    //    commit check detects `live_epoch (1) != reviewed_epoch (0)` and rejects.
    let new_epoch = super::record_key_revocation_epoch(&f.data).unwrap();
    assert_eq!(new_epoch, 1);
    f.plugins
        .inner
        .revocation_epoch
        .fetch_max(new_epoch, std::sync::atomic::Ordering::SeqCst);
    let (_entry_after_revoke, _root_after_revoke, epoch_after_revoke) = f
        .plugins
        .entry_with_context("demo")
        .expect("epoch-0 entry still published");
    assert_eq!(
        epoch_after_revoke, 0,
        "published snapshot epoch must stay bound to the scan that produced the entry"
    );

    // 2. Replace the plugins directory with a distinct root B containing an identical
    //    copy and reconcile `inner.user_root_pin` to root B WITHOUT publishing a new
    //    `ScanSnapshot` yet (simulating the window between root reconciliation and
    //    snapshot publication).
    let root_b_dir = f.data.join("plugins-root-b");
    std::fs::create_dir_all(&root_b_dir).unwrap();
    write_plugin(
        &root_b_dir,
        "demo",
        serde_json::json!({ "name": "Demo", "permissions": ["files"] }),
        None,
    );
    let moved_a = f.data.join("plugins-root-a-old");
    std::fs::rename(&plugins_dir, &moved_a).unwrap();
    std::fs::rename(&root_b_dir, &plugins_dir).unwrap();
    let pin_b = super::snapshot::PinnedRoot::open_existing(&plugins_dir)
        .unwrap()
        .pin();
    assert!(!pin_a.same_root(&pin_b));
    *f.plugins.inner.user_root_pin.lock().unwrap() = Some(pin_b.clone());

    // `entry_with_context` MUST still return root A's pin and epoch 0 paired with
    // root A's entry so `DECIDE_PLUGIN`'s commit check detects both mismatches.
    let (stale_entry, stale_root, stale_epoch) = f
        .plugins
        .entry_with_context("demo")
        .expect("root A entry still published");
    assert_eq!(stale_entry.item.hash, entry_a.item.hash);
    assert_eq!(stale_epoch, 0);
    let stale_pin = stale_root.expect("snapshot pin must remain bound to root A");
    assert!(stale_pin.same_root(&pin_a));
    assert!(!stale_pin.same_root(&pin_b));

    // After an authoritative rescan publishes root B's entries under epoch 1,
    // both the snapshot pin and revocation epoch atomically advance together.
    let _ = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let (_entry_b, root_b, epoch_b) = f
        .plugins
        .entry_with_context("demo")
        .expect("root B entry published");
    assert!(root_b.expect("snapshot pin updated to root B").same_root(&pin_b));
    assert_eq!(epoch_b, 1, "snapshot epoch must advance atomically after authoritative rescan");
}

#[tokio::test]
async fn plugins_rescan_discards_stale_epoch_grants_before_publishing_to_watchers() {
    let f = fixture();
    let plugins_dir = f.data.join("plugins");
    // Own plugin requesting outside-sandbox permission (`messages.send`), signed at epoch 0.
    write_plugin(
        &plugins_dir,
        "my-files",
        serde_json::json!({ "name": "My Files", "permissions": ["messages.send"] }),
        None,
    );
    let key = super::signing::load_or_create_key(&f.data).unwrap();
    let _ = super::sign_folder(&plugins_dir.join("my-files"), &key).unwrap();
    let _ = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let (entry0, _root0, epoch0) = f.plugins.entry_with_context("my-files").unwrap();
    assert_eq!(epoch0, 0);
    assert_ne!(entry0.item.status, super::status::Status::On);

    // Record the epoch-0 consent decision (matching the state immediately after
    // `DECIDE_PLUGIN`'s `try_update_state` commits, right before its trailing
    // `self.rescan().await`).
    let decision = entry0.facts().record(true);
    {
        let mut state = f.plugins.inner.state.lock().unwrap();
        state.own.insert("my-files".into());
        state.decisions.insert("my-files".into(), decision);
        state.save(&plugins_dir).unwrap();
    }

    // Subscribe to WatchPlugins (`list_tx`) and record EVERY frame published
    // while `rescan()` runs.
    let mut rx = f.plugins.inner.list_tx.subscribe();
    let _ = rx.borrow_and_update();
    let saw_on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_on_watcher = saw_on.clone();
    let watcher = tokio::spawn(async move {
        while rx.changed().await.is_ok() {
            let frame = rx.borrow_and_update().clone();
            if frame["plugins"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|p| p["id"] == "my-files" && p["status"] == "on")
            {
                saw_on_watcher.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    });

    // Arm the one-shot hook right before `rescan_locked` takes `self.inner.snapshot`
    // so `scan_blocking` builds an `On` entry under epoch 0, and BEFORE publication
    // a concurrent key revocation advances the durable + live epoch to 1.
    let data_dir = f.data.clone();
    let inner = f.plugins.inner.clone();
    *f.plugins
        .inner
        .publish_before_snapshot_lock_hook
        .lock()
        .unwrap() = Some(Box::new(move || {
        let next = super::record_key_revocation_epoch(&data_dir).unwrap();
        let _snap = inner.snapshot.lock().unwrap();
        inner
            .revocation_epoch
            .fetch_max(next, std::sync::atomic::Ordering::SeqCst);
    }));

    // Run the post-consent `rescan()`: `rescan_locked` MUST discard the stale
    // epoch-0 `Status::On` outcome before updating `snapshot` or notifying
    // `list_tx`, then immediately re-scan under epoch 1 so watchers NEVER
    // observe `Status::On` with revoked outside-sandbox grants.
    f.plugins.rescan().await;
    tokio::task::yield_now().await;
    watcher.abort();

    assert!(
        !saw_on.load(std::sync::atomic::Ordering::SeqCst),
        "watchers must NEVER receive a stale epoch-0 Status::On frame after revocation"
    );
    let published = item(&f.plugins, "my-files").await;
    assert_ne!(
        published["status"], "on",
        "stale epoch-0 outside-sandbox grant must not survive post-revocation rescan: {published}"
    );
    assert!(
        published.get("snapshot").is_none() || published["snapshot"].is_null(),
        "revoked outside-sandbox plugin must not publish a snapshot: {published}"
    );
    let (_entry, _root, snap_epoch) = f.plugins.entry_with_context("my-files").unwrap();
    assert_eq!(snap_epoch, 1, "published snapshot must reflect the post-revocation epoch");
}

#[test]
fn plugins_dev_builtin_registration_aligns_release_checkout_opt_in_and_keeps_packaged_verified_only() {
    let dir = tempfile::tempdir().unwrap();
    let checkout_builtins = dir.path().join("plugins-builtin");
    std::fs::create_dir_all(&checkout_builtins).unwrap();
    let fake_bundled = super::BundledInstallSpec {
        resource_root: dir.path().join("pkg"),
        builtins_dir: dir.path().join("pkg/plugins-builtin"),
        os: "linux".into(),
        engine_version: zeron_update::current_version().into(),
    };

    // 1. Release unpackaged engine WITHOUT opt-in refuses `dev: true`.
    let allow_default_release = super::allow_dev_builtin_registration(false, None, None);
    assert!(!allow_default_release);
    assert!(
        super::resolve_builtin_registration(
            &checkout_builtins,
            true,
            allow_default_release,
            "linux",
            zeron_update::current_version(),
            None,
            None,
            None,
        )
        .is_err()
    );

    // 2. Release unpackaged engine WITH explicit `ZERON_DEV_BUILTIN_PLUGINS=1`
    //    opt-in accepts the checkout built-ins folder (matching non-beta release desktop).
    let allow_release_dev = super::allow_dev_builtin_registration(false, Some("1"), None);
    assert!(allow_release_dev);
    let root = super::resolve_builtin_registration(
        &checkout_builtins,
        true,
        allow_release_dev,
        "linux",
        zeron_update::current_version(),
        None,
        None,
        None,
    )
    .expect("unpackaged release engine with explicit dev opt-in must accept checkout built-ins");
    assert_eq!(root.dir, checkout_builtins);
    assert!(root.packaged.is_none());

    // 3. Packaged engine (`bundled_install.is_some()`) ALWAYS stays verified-only
    //    even if `ZERON_DEV_BUILTIN_PLUGINS=1` is set (and even in debug builds).
    assert!(!super::allow_dev_builtin_registration(
        false,
        Some("1"),
        Some(&fake_bundled),
    ));
    assert!(!super::allow_dev_builtin_registration(
        true,
        Some("1"),
        Some(&fake_bundled),
    ));
    assert!(
        super::resolve_builtin_registration(
            &checkout_builtins,
            true,
            true,
            "linux",
            zeron_update::current_version(),
            Some(&fake_bundled),
            None,
            None,
        )
        .is_err(),
        "packaged engine must unconditionally reject dev built-in registration"
    );
}

#[tokio::test]
async fn plugins_cancelled_rescan_keeps_scan_lock_held_until_blocking_work_finishes() {
    let f = fixture();
    let checkout_a = f.data.join("checkout-a");
    let checkout_b = f.data.join("checkout-b");
    std::fs::create_dir_all(&checkout_a).unwrap();
    std::fs::create_dir_all(&checkout_b).unwrap();
    // Checkout A only has `git` (no `github`); checkout B has both `git` and `github`.
    write_plugin(&checkout_a, "git", serde_json::json!({ "name": "Git", "permissions": [] }), None);
    write_plugin(&checkout_b, "git", serde_json::json!({ "name": "Git", "permissions": [] }), None);
    write_plugin(&checkout_b, "github", serde_json::json!({ "name": "GitHub", "permissions": [] }), None);

    // Register checkout A first.
    call(
        &f.plugins,
        methods::SET_BUILTIN_PLUGINS,
        serde_json::json!({ "dir": checkout_a, "dev": true }),
    )
    .await
    .unwrap();

    // Pause the next `ListPlugins` scan on checkout A right AFTER capturing
    // checkout A's built-in inventory and BEFORE `prune_state_with`.
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *f.plugins.inner.scan_before_prune_hook.lock().unwrap() = Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
    }));

    // Start `ListPlugins` RPC and abort/cancel it as soon as its blocking closure pauses.
    let plugins_cancel = f.plugins.clone();
    let rpc_task = tokio::spawn(async move {
        let _ = call(&plugins_cancel, methods::LIST_PLUGINS, serde_json::json!({})).await;
    });
    entered_rx.await.expect("blocking scan entered pause hook");
    rpc_task.abort();
    let _ = rpc_task.await;

    // Even though the RPC future was cancelled/dropped, `scan_lock` MUST remain
    // held by the detached scan task until the blocking closure finishes.
    assert!(
        f.plugins.inner.scan_lock.try_lock().is_err(),
        "scan_lock must remain held while cancelled blocking scan work is still running"
    );

    // Concurrently register checkout B: it must block on `scan_lock` until the
    // cancelled scan finishes, so the old checkout-A scan can NEVER resume later
    // and prune checkout-B's built-in off preference.
    let plugins_b = f.plugins.clone();
    let checkout_b_for_task = checkout_b.clone();
    let reg_b = tokio::spawn(async move {
        call(
            &plugins_b,
            methods::SET_BUILTIN_PLUGINS,
            serde_json::json!({ "dir": checkout_b_for_task, "dev": true }),
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    assert!(
        !reg_b.is_finished(),
        "SetBuiltinPlugins must wait for cancelled blocking scan to finish before swapping root"
    );

    // Release the paused blocking scan -> checkout B registration completes cleanly.
    release_tx.send(()).unwrap();
    reg_b.await.unwrap().unwrap();

    // Turn `github` off on checkout B and verify a subsequent scan keeps it off.
    call(
        &f.plugins,
        methods::SET_PLUGIN_OFF,
        serde_json::json!({ "id": "github", "off": true }),
    )
    .await
    .unwrap();
    let list = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let gh = list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "github")
        .unwrap();
    assert_eq!(gh["status"], "off", "github off preference must be preserved: {gh}");
}

#[tokio::test]
async fn plugins_legacy_builtin_off_migrates_even_when_user_folder_shares_id() {
    let f = fixture();
    let shipped = f.data.join("app-plugins");
    std::fs::create_dir_all(&shipped).unwrap();
    write_plugin(&shipped, "git", serde_json::json!({ "name": "Git", "permissions": ["ui.add"] }), None);
    write_plugin(&shipped, "github", serde_json::json!({ "name": "GitHub", "permissions": ["ui.add"] }), None);

    // Pre-upgrade state: user plugins directory ALSO contains a conflicting
    // `"github"` folder alongside a legacy (author_key: None, off: true) decision.
    write_plugin(
        f.plugins.plugins_dir(),
        "github",
        serde_json::json!({ "name": "User GitHub", "permissions": [] }),
        None,
    );
    let mut legacy = State::default();
    legacy.decisions.insert(
        "github".into(),
        status::Decision {
            allowed: true,
            author_key: None,
            permissions: vec!["ui.add".into()],
            content_hash: Some("deadbeef".into()),
            off: true,
            grants: None,
            reask: false,
        },
    );
    legacy.save(f.plugins.plugins_dir()).unwrap();

    // First authoritative scan with both roots reporting `"github"` must copy
    // the ambiguous legacy off decision into `builtin_off`, keep the user-side
    // decision while the user folder exists, and keep the built-in off.
    let upgraded = Plugins::new(&f.data, "dev-1");
    call(
        &upgraded,
        methods::SET_BUILTIN_PLUGINS,
        serde_json::json!({ "dir": shipped, "dev": true }),
    )
    .await
    .unwrap();
    let migrated = State::load(upgraded.plugins_dir());
    assert!(migrated.builtin_off_migrated);
    assert!(
        migrated.builtin_off.contains("github"),
        "ambiguous legacy off decision must copy into builtin_off: {migrated:?}"
    );
    assert!(
        migrated.decisions.contains_key("github"),
        "user-side decision must be retained while conflicting user folder exists"
    );
    let list = call(&upgraded, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let builtin_gh = list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "github" && p["builtin"] == true)
        .unwrap();
    assert_eq!(builtin_gh["status"], "off");

    // Removing the conflicting user folder later prunes the user-side decision
    // while keeping the built-in disabled in `builtin_off`.
    std::fs::remove_dir_all(upgraded.plugins_dir().join("github")).unwrap();
    upgraded.rescan().await;
    let after = State::load(upgraded.plugins_dir());
    assert!(!after.decisions.contains_key("github"));
    assert!(after.builtin_off.contains("github"));
    let list_after = call(&upgraded, methods::LIST_PLUGINS, serde_json::json!({})).await.unwrap();
    let builtin_gh_after = list_after["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "github" && p["builtin"] == true)
        .unwrap();
    assert_eq!(
        builtin_gh_after["status"], "off",
        "built-in must stay off after conflicting user folder is removed: {builtin_gh_after}"
    );
}

#[tokio::test]
async fn plugins_stale_epoch_read_cannot_clear_newer_read_failure() {
    let f = fixture();
    let epoch_path = f.data.join(super::REVOCATION_EPOCH_FILE);
    std::fs::write(&epoch_path, "0\n").unwrap();

    // Pause Refresh A right after reading `Ok(0)` and before taking `snapshot`.
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *f.plugins
        .inner
        .sync_epoch_before_snapshot_hook
        .lock()
        .unwrap() = Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
    }));

    let plugins_a = f.plugins.clone();
    let thread_a = std::thread::spawn(move || plugins_a.sync_revocation_epoch_from_disk());
    entered_rx.recv().expect("refresh A paused after reading Ok(0)");

    // Replace `plugin-revocation-epoch` with a directory so any subsequent read
    // fails deterministically across all platforms and user privileges.
    std::fs::remove_file(&epoch_path).unwrap();
    std::fs::create_dir(&epoch_path).unwrap();

    // Start Refresh B concurrently: `revocation_epoch_io` must serialize B behind
    // A's read-and-publish critical section so A cannot clear B's newer failure.
    let plugins_b = f.plugins.clone();
    let b_done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let b_done_flag = b_done.clone();
    let thread_b = std::thread::spawn(move || {
        let r = plugins_b.sync_revocation_epoch_from_disk();
        b_done_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        r
    });
    std::thread::sleep(std::time::Duration::from_millis(25));
    assert!(
        !b_done.load(std::sync::atomic::Ordering::SeqCst),
        "refresh B must serialize behind refresh A's read-and-publish critical section"
    );

    // Release A -> A publishes Ok(0) first, then B observes the unreadable epoch
    // file and sets `revocation_epoch_unreadable = true` last.
    release_tx.send(()).unwrap();
    let _ = thread_a.join().unwrap();
    let _ = thread_b.join().unwrap();
    assert!(
        f.plugins
            .inner
            .revocation_epoch_unreadable
            .load(std::sync::atomic::Ordering::SeqCst),
        "stale epoch read must NEVER clear a newer read failure"
    );

    // Clean up directory so tempdir cleanup is straightforward.
    let _ = std::fs::remove_dir(&epoch_path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugins_registration_revocation_advances_live_epoch_before_replacement_register_completes() {
    struct BlockingReplacementDir {
        calls: std::sync::atomic::AtomicUsize,
        attempt2_entered: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        attempt2_release: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    }

    #[async_trait::async_trait]
    impl super::keys::KeyDirectory for BlockingReplacementDir {
        async fn lookup(&self, _key: &str) -> Result<super::keys::Lookup, String> {
            Ok(super::keys::Lookup::Unknown)
        }

        async fn register(
            &self,
            _key: &str,
            _device_id: &str,
            _proof: &str,
            _step_up: Option<&str>,
        ) -> Result<(), super::keys::RegisterError> {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                Err(super::keys::RegisterError::Revoked)
            } else {
                if let Some(tx) = self.attempt2_entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let rx = self.attempt2_release.lock().unwrap().take();
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
                Ok(())
            }
        }

        async fn revoke(&self, _key: &str) -> Result<(), String> {
            Ok(())
        }

        async fn keys_since(&self, _since: i64) -> Result<(Vec<super::keys::KeyRow>, i64), String> {
            Ok((Vec::new(), 0))
        }
    }

    let f = fixture();
    let plugins_dir = f.data.join("plugins");
    write_plugin(
        &plugins_dir,
        "my-files",
        serde_json::json!({ "name": "My Files", "permissions": ["messages.send"] }),
        None,
    );
    let old_key = super::signing::load_or_create_key(&f.data).unwrap();
    let _ = super::sign_folder(&plugins_dir.join("my-files"), &old_key).unwrap();
    let _ = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    let (entry0, _root0, epoch0) = f.plugins.entry_with_context("my-files").unwrap();
    assert_eq!(epoch0, 0);
    assert_ne!(entry0.item.status, super::status::Status::On);

    // Record epoch-0 consent right before starting an epoch-0 scan that will
    // race with `register_key_through` observing `RegisterError::Revoked`.
    let decision = entry0.facts().record(true);
    {
        let mut state = f.plugins.inner.state.lock().unwrap();
        state.own.insert("my-files".into());
        state.decisions.insert("my-files".into(), decision);
        state.save(&plugins_dir).unwrap();
    }

    let mut rx = f.plugins.inner.list_tx.subscribe();
    let _ = rx.borrow_and_update();
    let saw_on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_on_watcher = saw_on.clone();
    let watcher = tokio::spawn(async move {
        while rx.changed().await.is_ok() {
            let frame = rx.borrow_and_update().clone();
            if frame["plugins"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|p| p["id"] == "my-files" && p["status"] == "on")
            {
                saw_on_watcher.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    });

    // Pause the epoch-0 scan right after `scan_blocking` authorizes `Status::On`
    // and right before acquiring `self.inner.snapshot` to publish.
    let (scan_paused_tx, scan_paused_rx) = tokio::sync::oneshot::channel();
    let (scan_release_tx, scan_release_rx) = std::sync::mpsc::channel();
    *f.plugins
        .inner
        .publish_before_snapshot_lock_hook
        .lock()
        .unwrap() = Some(Box::new(move || {
        let _ = scan_paused_tx.send(());
        let _ = scan_release_rx.recv();
    }));

    let scan_plugins = f.plugins.clone();
    let scan_task = tokio::spawn(async move {
        scan_plugins.rescan().await;
    });
    scan_paused_rx
        .await
        .expect("epoch-0 scan paused right before snapshot publication");

    // Start registration whose first attempt receives `RegisterError::Revoked`
    // and whose replacement-key attempt stays held open on the network.
    let (attempt2_entered_tx, attempt2_entered_rx) = tokio::sync::oneshot::channel();
    let (attempt2_release_tx, attempt2_release_rx) = tokio::sync::oneshot::channel();
    let dir = std::sync::Arc::new(BlockingReplacementDir {
        calls: std::sync::atomic::AtomicUsize::new(0),
        attempt2_entered: std::sync::Mutex::new(Some(attempt2_entered_tx)),
        attempt2_release: std::sync::Mutex::new(Some(attempt2_release_rx)),
    });
    let reg_plugins = f.plugins.clone();
    let reg_dir = dir.clone();
    let reg_task = tokio::spawn(async move {
        reg_plugins
            .register_key_through(reg_dir.as_ref(), "acct-1")
            .await;
    });

    // Wait until replacement registration is actively pending (so attempt 1 has
    // already observed `Revoked`, recorded the epoch, and rotated the key).
    attempt2_entered_rx
        .await
        .expect("replacement key registration entered attempt 2");
    assert_eq!(
        f.plugins
            .inner
            .revocation_epoch
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "live revocation epoch must advance before awaiting replacement registration"
    );

    // Release the stale epoch-0 scan WHILE replacement registration is STILL pending:
    // it must discard the stale epoch-0 `Status::On` grant and never publish it.
    scan_release_tx.send(()).unwrap();
    scan_task.await.unwrap();
    tokio::task::yield_now().await;

    assert!(
        !saw_on.load(std::sync::atomic::Ordering::SeqCst),
        "watchers must NEVER see stale epoch-0 grants while replacement registration is pending"
    );
    let published = item(&f.plugins, "my-files").await;
    assert_ne!(
        published["status"], "on",
        "revoked outside-sandbox grant must be stripped before replacement registration finishes: {published}"
    );
    assert!(
        published.get("snapshot").is_none() || published["snapshot"].is_null(),
        "revoked plugin must not publish a snapshot while replacement registration is pending: {published}"
    );

    // Now allow replacement registration to complete and confirm the durable
    // revocation reset + re-sign still ran even though the live epoch was
    // already bumped during registration.
    attempt2_release_tx.send(()).unwrap();
    reg_task.await.unwrap();
    watcher.abort();

    let persisted = State::load(&plugins_dir);
    assert_eq!(
        persisted.revocation_epoch, 1,
        "durable state revocation_epoch must advance after registration revocation"
    );
    assert!(
        persisted
            .decisions
            .get("my-files")
            .is_none_or(|d| !d.permissions.iter().any(|p| p == "messages.send")),
        "outside-sandbox permission must be stripped in .state.json: {persisted:?}"
    );
    let new_key = super::signing::load_key(&f.data).unwrap();
    assert_ne!(
        new_key.public(),
        old_key.public(),
        "signing key must have rotated after RegisterError::Revoked"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugins_registration_revocation_immediately_withdraws_already_published_grants_before_retry_completes() {
    struct BlockingReplacementDir {
        calls: std::sync::atomic::AtomicUsize,
        attempt2_entered: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        attempt2_release: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    }

    #[async_trait::async_trait]
    impl super::keys::KeyDirectory for BlockingReplacementDir {
        async fn lookup(&self, _key: &str) -> Result<super::keys::Lookup, String> {
            Ok(super::keys::Lookup::Unknown)
        }

        async fn register(
            &self,
            _key: &str,
            _device_id: &str,
            _proof: &str,
            _step_up: Option<&str>,
        ) -> Result<(), super::keys::RegisterError> {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                Err(super::keys::RegisterError::Revoked)
            } else {
                if let Some(tx) = self.attempt2_entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let rx = self.attempt2_release.lock().unwrap().take();
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
                Ok(())
            }
        }

        async fn revoke(&self, _key: &str) -> Result<(), String> {
            Ok(())
        }

        async fn keys_since(&self, _since: i64) -> Result<(Vec<super::keys::KeyRow>, i64), String> {
            Ok((Vec::new(), 0))
        }
    }

    let f = fixture();
    let plugins_dir = f.data.join("plugins");
    write_plugin(
        &plugins_dir,
        "my-power",
        serde_json::json!({
            "name": "My Power",
            "permissions": ["messages.send", "devices", "tools"],
            "tools": [{ "name": "ping", "description": "Ping" }]
        }),
        None,
    );
    let old_key = super::signing::load_or_create_key(&f.data).unwrap();
    let _ = super::sign_folder(&plugins_dir.join("my-power"), &old_key).unwrap();
    let _ = call(&f.plugins, methods::LIST_PLUGINS, serde_json::json!({}))
        .await
        .unwrap();
    let (entry0, _, _) = f.plugins.entry_with_context("my-power").unwrap();
    let decision = entry0.facts().record(true);
    {
        let mut state = f.plugins.inner.state.lock().unwrap();
        state.own.insert("my-power".into());
        state.decisions.insert("my-power".into(), decision);
        state.save(&plugins_dir).unwrap();
    }
    // Publish the live epoch-0 `Status::On` grant BEFORE registration runs.
    f.plugins.rescan().await;
    let live_before = f.plugins.entry("my-power").unwrap();
    assert_eq!(live_before.item.status, super::status::Status::On);
    assert!(live_before.allows("messages.send"));
    assert!(live_before.allows("devices"));
    assert!(live_before.item.snapshot.is_some());

    // Subscribe to WatchPlugins (`list_tx`) starting from the already-published `On` frame.
    let mut rx = f.plugins.inner.list_tx.subscribe();
    let _ = rx.borrow_and_update();

    let (attempt2_entered_tx, attempt2_entered_rx) = tokio::sync::oneshot::channel();
    let (attempt2_release_tx, attempt2_release_rx) = tokio::sync::oneshot::channel();
    let dir = std::sync::Arc::new(BlockingReplacementDir {
        calls: std::sync::atomic::AtomicUsize::new(0),
        attempt2_entered: std::sync::Mutex::new(Some(attempt2_entered_tx)),
        attempt2_release: std::sync::Mutex::new(Some(attempt2_release_rx)),
    });
    let reg_plugins = f.plugins.clone();
    let reg_dir = dir.clone();
    let reg_task = tokio::spawn(async move {
        reg_plugins
            .register_key_through(reg_dir.as_ref(), "acct-1")
            .await;
    });

    // Wait until replacement registration is pending — with NO concurrent rescan running!
    attempt2_entered_rx
        .await
        .expect("replacement registration entered attempt 2");

    // Watchers MUST have already received an immediate withdrawal frame!
    tokio::time::timeout(std::time::Duration::from_secs(2), rx.changed())
        .await
        .expect("watch stream must publish immediate withdrawal before replacement register returns")
        .unwrap();
    let frame = rx.borrow_and_update().clone();
    let row = frame["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "my-power")
        .unwrap();
    assert_eq!(
        row["status"], "pending",
        "already-published outside-sandbox plugin must be immediately withdrawn: {row}"
    );
    assert!(
        row.get("snapshot").is_none() || row["snapshot"].is_null(),
        "withdrawn plugin must drop its snapshot immediately: {row}"
    );

    // Permission readers and tools MUST also immediately deny the revoked grants
    // while replacement registration is still pending.
    let live_during = f.plugins.entry("my-power").unwrap();
    assert_eq!(live_during.item.status, super::status::Status::Pending);
    assert!(!live_during.allows("messages.send"));
    assert!(!live_during.allows("devices"));
    assert!(live_during.item.snapshot.is_none());
    assert!(
        f.plugins.tools_value()["tools"]
            .as_array()
            .unwrap()
            .is_empty(),
        "tools from revoked outside-sandbox plugin must be withdrawn before retry completes"
    );

    // Defense-in-depth: even if an old-epoch snapshot entry were still present
    // in `snapshot` with `Status::On`, permission readers must reject it when
    // `snap.revocation_epoch < live_epoch`.
    {
        let mut snap = f.plugins.inner.snapshot.lock().unwrap();
        snap.revocation_epoch = 0;
        if let Some(e) = snap.entries.iter_mut().find(|e| e.item.id == "my-power") {
            e.item.status = super::status::Status::On;
            e.item.allowed = vec!["messages.send".into(), "devices".into(), "tools".into()];
            e.item.snapshot = Some("/stale".into());
        }
    }
    let read_stale = f.plugins.entry("my-power").unwrap();
    assert_eq!(read_stale.item.status, super::status::Status::Pending);
    assert!(!read_stale.allows("messages.send"));
    assert!(!read_stale.allows("devices"));
    assert!(read_stale.item.snapshot.is_none());
    assert!(f.plugins.tools_value()["tools"].as_array().unwrap().is_empty());

    attempt2_release_tx.send(()).unwrap();
    reg_task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugins_shutdown_prevents_in_flight_install_watch_from_leaking_subscription() {
    let f = fixture();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let done_tx = std::sync::Mutex::new(Some(done_tx));

    *f.plugins
        .inner
        .install_watch_before_store_hook
        .lock()
        .unwrap() = Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
        if let Some(tx) = done_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }));

    f.plugins.start();
    tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
        .await
        .expect("blocking install_watch reached pre-store hook")
        .unwrap();

    // Shutdown runs while the blocking `install_watch` job is still in flight.
    f.plugins.shutdown().await;
    release_tx.send(()).unwrap();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), done_rx).await;
    // Allow `install_watch` to finish its post-hook lifecycle check & drop.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let lc = f.plugins.inner.watch_lifecycle.lock().unwrap();
    assert!(!lc.active, "watch_lifecycle must stay inactive after shutdown");
    assert!(
        lc.user.is_none(),
        "in-flight install_watch finishing after shutdown must NOT store a leaked subscription"
    );
    assert!(lc.builtin.is_none());
}

#[tokio::test]
async fn plugins_shutdown_quiesces_detached_scan_and_prevents_post_shutdown_publication() {
    let f = fixture();
    f.plugins.start();
    f.plugins.rescan().await;
    let rev_before = f.plugins.inner.list_tx.borrow()["revision"]
        .as_u64()
        .unwrap_or(0);

    // Add a signed plugin from an unknown author so a post-shutdown scan would
    // both publish a new list entry and try to spawn key lookups if unguarded.
    let other_dir = f.data.join("other-key-dir");
    std::fs::create_dir_all(&other_dir).unwrap();
    let other_key = signing::load_or_create_key(&other_dir).unwrap();
    write_plugin(
        f.plugins.plugins_dir(),
        "late-scan-plugin",
        serde_json::json!({ "name": "Late", "permissions": [] }),
        Some(&other_key),
    );

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *f.plugins.inner.scan_before_prune_hook.lock().unwrap() = Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
    }));

    // Trigger worker rescan and wait until the detached blocking scan is in flight.
    f.plugins.kick(Kick::Rescan);
    tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
        .await
        .expect("worker scan reached scan_before_prune_hook")
        .unwrap();

    // Start shutdown while the detached scan is blocked inside `scan_blocking`.
    // Shutdown must wait for the detached scan to drain rather than completing early.
    let plugins_shutdown = f.plugins.clone();
    let shutdown_task = tokio::spawn(async move {
        plugins_shutdown.shutdown().await;
    });
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    assert!(
        !shutdown_task.is_finished(),
        "shutdown must wait for in-flight detached scan holding scan_lock"
    );

    // Release the detached scan; shutdown must now complete without the scan
    // publishing to snapshot/list_tx or spawning lookups.
    release_tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown_task)
        .await
        .expect("shutdown completes once detached scan drains")
        .unwrap();

    let list_after = f.plugins.inner.list_tx.borrow().clone();
    assert_eq!(
        list_after["revision"].as_u64().unwrap_or(0),
        rev_before,
        "detached scan drained during shutdown must not publish a new revision"
    );
    assert!(
        !list_after["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "late-scan-plugin"),
        "detached scan drained during shutdown must not publish new entries"
    );
    assert!(
        f.plugins.inner.lookups.lock().unwrap().is_empty(),
        "detached scan drained during shutdown must not spawn lookups"
    );
    assert!(
        f.plugins.inner.user_root_pin.lock().unwrap().is_none(),
        "shutdown teardown must leave user_root_pin cleared"
    );
}

#[tokio::test]
async fn plugins_cancelled_install_stays_inside_shutdown_barrier_and_finalizes_state() {
    let f = fixture();
    let own_key = signing::load_or_create_key(&f.data).unwrap();
    let pkg_path = package_file(
        &f,
        "barrier-pkg.zeron-plugin",
        &signed_package(&own_key, "barrier-pkg", "1.0.0", &["ui.add"], "return 1"),
    );

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *f.plugins.inner.install_before_commit_hook.lock().unwrap() = Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
    }));

    // Start InstallPlugin RPC and cancel it as soon as the blocking install begins.
    let plugins_install = f.plugins.clone();
    let pkg_path_for_rpc = pkg_path.clone();
    let rpc_task = tokio::spawn(async move {
        let _ = call(
            &plugins_install,
            methods::INSTALL_PLUGIN,
            serde_json::json!({ "path": pkg_path_for_rpc }),
        )
        .await;
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
        .await
        .expect("blocking install entered before-commit hook")
        .unwrap();
    rpc_task.abort();
    let _ = rpc_task.await;

    // Even after the RPC future is cancelled, shutdown MUST wait for the
    // spawned install task holding `scan_lock` to complete both the filesystem
    // install and matching trust-state finalization.
    let plugins_shutdown = f.plugins.clone();
    let shutdown_task = tokio::spawn(async move {
        plugins_shutdown.shutdown().await;
    });
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    assert!(
        !shutdown_task.is_finished(),
        "shutdown must block while cancelled install holds scan_lock"
    );

    release_tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown_task)
        .await
        .expect("shutdown completes once cancelled install finalizes")
        .unwrap();

    assert!(
        f.plugins.plugins_dir().join("barrier-pkg").is_dir(),
        "cancelled install that started committing must complete its directory install"
    );
    let persisted = status::State::load(f.plugins.plugins_dir());
    let decision = persisted
        .decisions
        .get("barrier-pkg")
        .expect("matching trust-state update must persist before shutdown returns");
    assert!(decision.allowed);
    assert!(decision.permissions.iter().any(|p| p == "ui.add"));
}

#[test]
fn plugins_annotate_discards_cached_update_when_source_changes_with_same_hash() {
    let dir = tempfile::tempdir().unwrap();
    let plugins_dir = dir.path().join("plugins");
    let plugin_dir = plugins_dir.join("focus");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let source_b = install::Source {
        kind: "git".into(),
        url: Some("https://repo-b/focus".into()),
        git_ref: Some("main".into()),
        commit: None,
        path: None,
        version: "1.0.0".into(),
        installed_at: 100,
    };
    std::fs::write(
        plugin_dir.join(install::SOURCE_FILE),
        serde_json::to_vec(&source_b).unwrap(),
    )
    .unwrap();
    // Make `.updates/focus.json` a directory so `found_checked` returns None (indeterminate).
    std::fs::create_dir_all(plugins_dir.join(".updates").join("focus.json")).unwrap();

    let source_a_shown = install::Source {
        kind: "git".into(),
        url: Some("https://repo-a/focus".into()),
        git_ref: Some("main".into()),
        commit: None,
        path: None,
        version: "1.0.0".into(),
        installed_at: 50,
    }
    .shown();
    let source_b_shown = source_b.shown();
    let prior_update = serde_json::json!({ "version": "2.0.0" });

    let make_item = || scan::PluginItem {
        id: "focus".into(),
        name: "Focus".into(),
        version: "1.0.0".into(),
        description: String::new(),
        dir: plugin_dir.display().to_string(),
        entry: "init.luau".into(),
        snapshot: None,
        hash: "samehash".into(),
        author: Author::You,
        own: false,
        status: Status::On,
        permissions: Vec::new(),
        allowed: Vec::new(),
        ask: Vec::new(),
        ui: Default::default(),
        tools: Vec::new(),
        commands: Vec::new(),
        network_hosts: Vec::new(),
        service: None,
        service_memory_mb: None,
        mcp: false,
        error: None,
        builtin: false,
        scope: None,
        default_off: false,
        source: None,
        source_indeterminate: false,
        update: None,
        update_indeterminate: false,
        icon_svg: None,
        digest: String::new(),
        digest_diff: None,
    };

    // Different source, identical hash, indeterminate update -> must discard cached update.
    let mut replaced = make_item();
    assert!(lifecycle::annotate(
        &plugins_dir,
        &mut replaced,
        Some("samehash"),
        Some(&source_a_shown),
        Some(&prior_update),
    ));
    assert_eq!(replaced.source, Some(source_b_shown.clone()));
    assert!(replaced.update_indeterminate);
    assert!(
        replaced.update.is_none(),
        "annotate must discard cached update notice when source changed"
    );

    // Matching source, identical hash, indeterminate update -> preserves cached update.
    let mut unchanged = make_item();
    assert!(lifecycle::annotate(
        &plugins_dir,
        &mut unchanged,
        Some("samehash"),
        Some(&source_b_shown),
        Some(&prior_update),
    ));
    assert_eq!(unchanged.update, Some(prior_update));
}

#[tokio::test]
async fn plugins_cancelled_reinstall_stays_inside_shutdown_barrier_and_preserves_state_on_rollback() {
    // Part A: cancelling a reinstall RPC after the existing directory has been
    // moved aside keeps `scan_lock` held across commit until shutdown drains.
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let pkg_path = package_file(
        &f,
        "reinstall-pkg.zeron-plugin",
        &signed_package(&ada, "reinstall-pkg", "1.0.0", &["ui.add"], "return 1"),
    );
    let installed = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_path }),
    )
    .await
    .unwrap();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({
            "id": "reinstall-pkg",
            "allow": true,
            "hash": installed["plugin"]["hash"],
        }),
    )
    .await
    .unwrap();

    // Update the source file to v1.0.1 and trigger reinstall, pausing right
    // after the old directory was moved aside into `.incoming`.
    std::fs::write(
        &pkg_path,
        signed_package(&ada, "reinstall-pkg", "1.0.1", &["ui.add"], "return 2"),
    )
    .unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *f.plugins.inner.install_before_commit_hook.lock().unwrap() = Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
    }));

    let plugins_reinstall = f.plugins.clone();
    let rpc_task = tokio::spawn(async move {
        let _ = call(
            &plugins_reinstall,
            methods::INSTALL_PLUGIN,
            serde_json::json!({ "reinstall": "reinstall-pkg" }),
        )
        .await;
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
        .await
        .expect("reinstall reached post-move-aside hook")
        .unwrap();
    rpc_task.abort();
    let _ = rpc_task.await;

    let plugins_shutdown = f.plugins.clone();
    let shutdown_task = tokio::spawn(async move {
        plugins_shutdown.shutdown().await;
    });
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    assert!(
        !shutdown_task.is_finished(),
        "shutdown must wait while cancelled reinstall holds scan_lock"
    );

    release_tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown_task)
        .await
        .expect("shutdown finishes once cancelled reinstall commits")
        .unwrap();
    assert!(
        f.plugins.plugins_dir().join("reinstall-pkg").is_dir(),
        "cancelled reinstall must finish installing replacement rather than leaving plugin in .incoming"
    );
    let init = std::fs::read_to_string(
        f.plugins.plugins_dir().join("reinstall-pkg").join("init.luau"),
    )
    .unwrap();
    assert_eq!(init, "return 2");

    // Part B: if state update fails during reinstall, both the prior directory
    // AND prior approval decision are preserved cleanly.
    let f2 = fixture();
    let fake2 = Arc::new(FakeDirectory::default());
    let ada2 = someone(&f2, &fake2, "ada");
    let pkg_path2 = package_file(
        &f2,
        "rollback-pkg.zeron-plugin",
        &signed_package(&ada2, "rollback-pkg", "1.0.0", &["ui.add"], "return 1"),
    );
    let installed2 = call(
        &f2.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_path2 }),
    )
    .await
    .unwrap();
    call(
        &f2.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({
            "id": "rollback-pkg",
            "allow": true,
            "hash": installed2["plugin"]["hash"],
        }),
    )
    .await
    .unwrap();
    std::fs::write(
        &pkg_path2,
        signed_package(&ada2, "rollback-pkg", "1.0.1", &["ui.add"], "return 2"),
    )
    .unwrap();
    // Force `try_update_state_in_pinned` to fail closed during reinstall.
    f2.plugins
        .inner
        .state_unreadable
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Prevent `try_reload_unreadable_state_locked` from clearing `state_unreadable`
    // by writing invalid JSON to `.state.json` after backing it up.
    let state_file = f2.plugins.plugins_dir().join(status::STATE_FILE);
    let orig_state_bytes = std::fs::read(&state_file).unwrap();
    std::fs::write(&state_file, b"{corrupt").unwrap();

    let err = call(
        &f2.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "rollback-pkg" }),
    )
    .await
    .unwrap_err();
    assert!(!err.is_empty());
    let restored_init = std::fs::read_to_string(
        f2.plugins.plugins_dir().join("rollback-pkg").join("init.luau"),
    )
    .unwrap();
    assert_eq!(
        restored_init, "return 1",
        "failed reinstall state update must restore original plugin directory"
    );
    assert!(
        f2.plugins
            .inner
            .state
            .lock()
            .unwrap()
            .decisions
            .get("rollback-pkg")
            .is_some_and(|d| d.allowed),
        "failed reinstall must preserve prior approval decision in memory"
    );
    std::fs::write(&state_file, orig_state_bytes).unwrap();
}

#[tokio::test]
async fn plugins_install_root_swap_after_commit_leaves_replacement_root_storage_and_state_untouched() {
    let f = fixture();
    f.plugins.rescan().await;
    let own_key = signing::load_or_create_key(&f.data).unwrap();
    let pkg_path = package_file(
        &f,
        "swap-pkg.zeron-plugin",
        &signed_package(&own_key, "swap-pkg", "1.0.0", &["ui.add"], "return 1"),
    );

    // Prepare replacement Root B with existing storage, update notice, and state for `swap-pkg`.
    let root_b = f.data.join("plugins-root-b");
    let root_a_aside = f.data.join("plugins-root-a-aside");
    std::fs::create_dir_all(root_b.join(".storage")).unwrap();
    std::fs::create_dir_all(root_b.join(".updates")).unwrap();
    std::fs::write(root_b.join(".storage").join("swap-pkg.json"), b"{\"keep\":true}").unwrap();
    std::fs::write(root_b.join(".updates").join("swap-pkg.json"), b"{\"version\":\"9.9.9\"}").unwrap();
    let root_b_state = b"{\"decisions\":{\"swap-pkg\":{\"allowed\":true,\"permissions\":[\"ui.add\"]}}}";
    std::fs::write(root_b.join(status::STATE_FILE), root_b_state).unwrap();

    // Right after `install_in_pinned` commits into Root A, swap Root A aside and place Root B
    // at `plugins_dir` before cleanup (`forget_storage_in_pinned`, `forget_found_in_pinned`,
    // `try_update_state_in_pinned`) executes.
    let plugins_dir = f.plugins.plugins_dir().to_path_buf();
    let root_b_for_hook = root_b.clone();
    let root_a_aside_for_hook = root_a_aside.clone();
    *f.plugins.inner.install_after_commit_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&plugins_dir, &root_a_aside_for_hook).unwrap();
        std::fs::rename(&root_b_for_hook, &plugins_dir).unwrap();
    }));

    let res = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_path }),
    )
    .await;
    assert!(
        res.is_err(),
        "state update must fail closed when configured plugins path swapped to Root B"
    );

    // Root B (now at `plugins_dir`) must be completely untouched.
    assert_eq!(
        std::fs::read(f.plugins.plugins_dir().join(".storage").join("swap-pkg.json")).unwrap(),
        b"{\"keep\":true}",
        "install committed in Root A must NEVER delete Root B's .storage files"
    );
    assert_eq!(
        std::fs::read(f.plugins.plugins_dir().join(".updates").join("swap-pkg.json")).unwrap(),
        b"{\"version\":\"9.9.9\"}",
        "install committed in Root A must NEVER delete Root B's .updates files"
    );
    assert_eq!(
        std::fs::read(f.plugins.plugins_dir().join(status::STATE_FILE)).unwrap(),
        root_b_state,
        "install committed in Root A must NEVER overwrite Root B's .state.json"
    );
    assert!(
        root_a_aside.join("swap-pkg").is_dir(),
        "package committed strictly in Root A"
    );
}

#[tokio::test]
async fn plugins_shutdown_drains_in_flight_worker_resign_before_clearing_root_pin() {
    let f = fixture();
    let own_key = signing::load_or_create_key(&f.data).unwrap();
    write_plugin(
        f.plugins.plugins_dir(),
        "resign-drain",
        serde_json::json!({ "name": "Resign Drain", "permissions": [] }),
        Some(&own_key),
    );
    let dir = f.plugins.plugins_dir().join("resign-drain");
    f.plugins.rescan().await;
    // Mark `resign-drain` owned + pending_resign and edit its script so `auto_resign` signs it.
    f.plugins
        .update_state(|state| {
            state.own.insert("resign-drain".into());
            state.pending_resign.insert("resign-drain".into());
        })
        .unwrap();
    std::fs::write(dir.join("init.luau"), "return 42").unwrap();

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *f.plugins.inner.auto_resign_before_write_hook.lock().unwrap() = Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
    }));

    f.plugins.start();
    f.plugins
        .inner
        .deferred_resign
        .lock()
        .unwrap()
        .insert("resign-drain".into());
    f.plugins.kick(Kick::Rescan);

    tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
        .await
        .expect("worker auto_resign reached before-write hook")
        .unwrap();

    let plugins_shutdown = f.plugins.clone();
    let shutdown_task = tokio::spawn(async move {
        plugins_shutdown.shutdown().await;
    });
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    assert!(
        !shutdown_task.is_finished(),
        "shutdown must drain in-flight worker auto_resign before clearing root pins"
    );
    assert!(
        f.plugins.inner.user_root_pin.lock().unwrap().is_some(),
        "user_root_pin must remain intact until in-flight auto_resign acknowledges"
    );

    release_tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown_task)
        .await
        .expect("shutdown completes after auto_resign finishes")
        .unwrap();
    assert!(f.plugins.inner.user_root_pin.lock().unwrap().is_none());
    let persisted = status::State::load(f.plugins.plugins_dir());
    assert!(
        !persisted.pending_resign.contains("resign-drain"),
        "in-flight worker auto_resign must acknowledge pending_resign before shutdown clears root pin"
    );
}

#[tokio::test]
async fn plugins_reinstall_rolls_back_in_original_root_when_root_moves_after_move_aside() {
    // Case A: Root A is moved aside after reinstall moves `move-rollback` into `.incoming`
    // and before `install_in_pinned` runs. Install fails -> rollback MUST restore
    // `move-rollback` inside displaced Root A while leaving replacement Root B untouched.
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let pkg_path = package_file(
        &f,
        "move-rollback.zeron-plugin",
        &signed_package(&ada, "move-rollback", "1.0.0", &["ui.add"], "return 1"),
    );
    let installed = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_path }),
    )
    .await
    .unwrap();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({
            "id": "move-rollback",
            "allow": true,
            "hash": installed["plugin"]["hash"],
        }),
    )
    .await
    .unwrap();
    std::fs::write(
        &pkg_path,
        signed_package(&ada, "move-rollback", "1.0.1", &["ui.add"], "return 2"),
    )
    .unwrap();

    let root_b = f.data.join("plugins-root-b");
    let root_a_displaced = f.data.join("plugins-root-a-displaced");
    std::fs::create_dir_all(root_b.join("move-rollback")).unwrap();
    std::fs::write(root_b.join("move-rollback").join("init.luau"), "return 99").unwrap();

    let plugins_dir = f.plugins.plugins_dir().to_path_buf();
    let root_b_hook = root_b.clone();
    let root_a_hook = root_a_displaced.clone();
    *f.plugins.inner.install_before_commit_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&plugins_dir, &root_a_hook).unwrap();
        std::fs::rename(&root_b_hook, &plugins_dir).unwrap();
    }));

    let err = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "move-rollback" }),
    )
    .await
    .unwrap_err();
    assert!(!err.is_empty());
    assert_eq!(
        std::fs::read_to_string(root_a_displaced.join("move-rollback").join("init.luau")).unwrap(),
        "return 1",
        "failed reinstall must restore the original plugin inside displaced Root A"
    );
    assert_eq!(
        std::fs::read_to_string(f.plugins.plugins_dir().join("move-rollback").join("init.luau"))
            .unwrap(),
        "return 99",
        "rollback inside displaced Root A must never touch replacement Root B"
    );

    // Case B: Root A is moved aside AFTER `install_in_pinned` commits v1.0.1 into Root A
    // and BEFORE `try_update_state_in_pinned` runs. State update fails -> rollback MUST
    // restore v1.0.0 inside displaced Root A without touching Root B.
    let f2 = fixture();
    let fake2 = Arc::new(FakeDirectory::default());
    let ada2 = someone(&f2, &fake2, "ada");
    let pkg_path2 = package_file(
        &f2,
        "move-rollback2.zeron-plugin",
        &signed_package(&ada2, "move-rollback2", "1.0.0", &["ui.add"], "return 1"),
    );
    call(
        &f2.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_path2 }),
    )
    .await
    .unwrap();
    std::fs::write(
        &pkg_path2,
        signed_package(&ada2, "move-rollback2", "1.0.1", &["ui.add"], "return 2"),
    )
    .unwrap();

    let root_b2 = f2.data.join("plugins-root-b2");
    let root_a2_displaced = f2.data.join("plugins-root-a2-displaced");
    std::fs::create_dir_all(root_b2.join("move-rollback2")).unwrap();
    std::fs::write(root_b2.join("move-rollback2").join("init.luau"), "return 88").unwrap();

    let plugins_dir2 = f2.plugins.plugins_dir().to_path_buf();
    let root_b2_hook = root_b2.clone();
    let root_a2_hook = root_a2_displaced.clone();
    *f2.plugins.inner.install_after_commit_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&plugins_dir2, &root_a2_hook).unwrap();
        std::fs::rename(&root_b2_hook, &plugins_dir2).unwrap();
    }));

    let err2 = call(
        &f2.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "move-rollback2" }),
    )
    .await
    .unwrap_err();
    assert!(!err2.is_empty());
    assert_eq!(
        std::fs::read_to_string(root_a2_displaced.join("move-rollback2").join("init.luau"))
            .unwrap(),
        "return 1",
        "state-update failure after root swap must roll back inside displaced Root A"
    );
    assert_eq!(
        std::fs::read_to_string(f2.plugins.plugins_dir().join("move-rollback2").join("init.luau"))
            .unwrap(),
        "return 88",
        "state-update rollback inside displaced Root A must never touch replacement Root B"
    );
}

#[tokio::test]
async fn plugins_reinstall_rejects_stale_target_replaced_during_fetch() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let bob = someone(&f, &fake, "bob");
    let pkg_a = package_file(
        &f,
        "source-a.zeron-plugin",
        &signed_package(&ada, "swap-target", "1.0.0", &["ui.add"], "return 'from-a'"),
    );
    let pkg_b = package_file(
        &f,
        "source-b.zeron-plugin",
        &signed_package(&bob, "swap-target", "1.0.0", &["ui.add"], "return 'from-b'"),
    );

    // Install plugin X from source A and approve it.
    let installed_a = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_a }),
    )
    .await
    .unwrap();
    call(
        &f.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({
            "id": "swap-target",
            "allow": true,
            "hash": installed_a["plugin"]["hash"],
        }),
    )
    .await
    .unwrap();

    // While reinstall from source A is fetching, remove A and install an ordinary
    // non-owned plugin with the same ID from source B, with its own approval decision.
    let plugins_dir = f.plugins.plugins_dir().to_path_buf();
    let pkg_b_bytes = std::fs::read(&pkg_b).unwrap();
    let pkg_b_path_str = pkg_b.display().to_string();
    let plugins_for_hook = f.plugins.clone();
    let bob_pub = bob.public();
    *f.plugins.inner.reinstall_after_fetch_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::remove_dir_all(plugins_dir.join("swap-target")).unwrap();
        let parsed_b = install::parse(pkg_b_bytes).unwrap();
        let src_b = install::Source {
            kind: "file".into(),
            url: None,
            path: Some(pkg_b_path_str),
            git_ref: None,
            commit: None,
            version: "1.0.0".into(),
            installed_at: 200,
        };
        install::install(&plugins_dir, &parsed_b, &src_b, None).unwrap();
        plugins_for_hook
            .update_state(|state| {
                state.decisions.insert(
                    "swap-target".into(),
                    status::Decision {
                        allowed: true,
                        author_key: Some(bob_pub),
                        permissions: vec!["ui.add".into()],
                        content_hash: None,
                        off: false,
                        grants: None,
                        reask: false,
                    },
                );
            })
            .unwrap();
    }));

    let err = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "swap-target" }),
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("changed while it was being fetched"),
        "expected stale reinstall conflict error, got: {err}"
    );
    assert_eq!(
        std::fs::read_to_string(f.plugins.plugins_dir().join("swap-target").join("init.luau"))
            .unwrap(),
        "return 'from-b'",
        "stale reinstall must not overwrite replacement plugin B"
    );
    let persisted = status::State::load(f.plugins.plugins_dir());
    let decision = persisted
        .decisions
        .get("swap-target")
        .expect("replacement plugin B's saved decision must remain intact");
    assert!(decision.allowed);
    assert_eq!(decision.author_key.as_deref(), Some(bob.public().as_str()));
}

#[tokio::test]
async fn plugins_reinstall_rollback_preserves_externally_replaced_folder_and_keeps_backup() {
    let f = fixture();
    let fake = Arc::new(FakeDirectory::default());
    let ada = someone(&f, &fake, "ada");
    let pkg_path = package_file(
        &f,
        "rollback-conflict.zeron-plugin",
        &signed_package(&ada, "rollback-conflict", "1.0.0", &["ui.add"], "return 'v1'"),
    );
    call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "path": pkg_path }),
    )
    .await
    .unwrap();
    std::fs::write(
        &pkg_path,
        signed_package(&ada, "rollback-conflict", "1.0.1", &["ui.add"], "return 'v2'"),
    )
    .unwrap();

    // After reinstall commits v2 into the pinned root and before `try_update_state_in_pinned`
    // runs, simulate an external writer replacing `rollback-conflict` with a brand-new folder
    // AND force the state update to fail so rollback runs.
    let plugins_dir = f.plugins.plugins_dir().to_path_buf();
    let plugins_for_hook = f.plugins.clone();
    *f.plugins.inner.install_after_commit_hook.lock().unwrap() = Some(Box::new(move || {
        let live = plugins_dir.join("rollback-conflict");
        let external = plugins_dir.join(".external-staging");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("init.luau"), "return 'external-sync'").unwrap();
        std::fs::remove_dir_all(&live).unwrap();
        std::fs::rename(&external, &live).unwrap();
        std::fs::write(plugins_dir.join(status::STATE_FILE), b"{not valid json").unwrap();
        plugins_for_hook
            .inner
            .state_unreadable
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }));

    let err = call(
        &f.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "rollback-conflict" }),
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("replaced externally") && err.contains("backup kept in .incoming/"),
        "rollback conflict must report the external replacement and retained backup, got: {err}"
    );
    assert_eq!(
        std::fs::read_to_string(
            f.plugins
                .plugins_dir()
                .join("rollback-conflict")
                .join("init.luau")
        )
        .unwrap(),
        "return 'external-sync'",
        "reinstall rollback must never delete a newer folder written by an external writer"
    );
    let backups: Vec<PathBuf> = std::fs::read_dir(f.plugins.plugins_dir().join(install::INCOMING_DIR))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollback-conflict-reinstall-"))
        })
        .collect();
    assert_eq!(
        backups.len(),
        1,
        "original backup must be preserved in .incoming on rollback conflict: {backups:?}"
    );
    assert_eq!(
        std::fs::read_to_string(backups[0].join("init.luau")).unwrap(),
        "return 'v1'",
        "retained .incoming backup must hold the original v1 plugin"
    );
}

#[tokio::test]
async fn plugins_reinstall_verifies_moved_aside_dir_and_preserves_in_place_edits_on_rollback() {
    // Case 1 (f_3): External folder replacement between pre-move check and forward move
    // must abort reinstall without moving aside or deleting the replacement folder.
    let f1 = fixture();
    let fake1 = Arc::new(FakeDirectory::default());
    let ada1 = someone(&f1, &fake1, "ada");
    let pkg1 = package_file(
        &f1,
        "forward-swap.zeron-plugin",
        &signed_package(&ada1, "forward-swap", "1.0.0", &["ui.add"], "return 'v1'"),
    );
    call(&f1.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": pkg1 }))
        .await
        .unwrap();
    std::fs::write(
        &pkg1,
        signed_package(&ada1, "forward-swap", "1.0.1", &["ui.add"], "return 'v2'"),
    )
    .unwrap();

    let plugins_dir1 = f1.plugins.plugins_dir().to_path_buf();
    *f1.plugins.inner.reinstall_before_move_aside_hook.lock().unwrap() = Some(Box::new(move || {
        let live = plugins_dir1.join("forward-swap");
        let replacement = plugins_dir1.join(".external-replacement");
        std::fs::create_dir_all(&replacement).unwrap();
        std::fs::write(replacement.join("init.luau"), "return 'external-newer'").unwrap();
        std::fs::remove_dir_all(&live).unwrap();
        std::fs::rename(&replacement, &live).unwrap();
    }));
    let err1 = call(
        &f1.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "forward-swap" }),
    )
    .await
    .unwrap_err();
    assert!(
        err1.contains("changed while it was being fetched"),
        "expected conflict error when folder swapped before move aside, got: {err1}"
    );
    assert_eq!(
        std::fs::read_to_string(f1.plugins.plugins_dir().join("forward-swap").join("init.luau"))
            .unwrap(),
        "return 'external-newer'",
        "forward move bound to original identity must leave external replacement intact"
    );

    // Case 2 (f_3 in-place edit right before move): an in-place file edit between pre-move
    // check and forward move is detected after moving to `.incoming` and restored without
    // publishing the fetched package or deleting the edit.
    let f2 = fixture();
    let fake2 = Arc::new(FakeDirectory::default());
    let ada2 = someone(&f2, &fake2, "ada");
    let pkg2 = package_file(
        &f2,
        "forward-edit.zeron-plugin",
        &signed_package(&ada2, "forward-edit", "1.0.0", &["ui.add"], "return 'v1'"),
    );
    call(&f2.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": pkg2 }))
        .await
        .unwrap();
    std::fs::write(
        &pkg2,
        signed_package(&ada2, "forward-edit", "1.0.1", &["ui.add"], "return 'v2'"),
    )
    .unwrap();

    let plugins_dir2 = f2.plugins.plugins_dir().to_path_buf();
    *f2.plugins.inner.reinstall_before_move_aside_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::write(
            plugins_dir2.join("forward-edit").join("init.luau"),
            "return 'local-edit-before-move'",
        )
        .unwrap();
    }));
    let err2 = call(
        &f2.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "forward-edit" }),
    )
    .await
    .unwrap_err();
    assert!(
        err2.contains("changed while it was being fetched"),
        "in-place edit before move aside must abort reinstall, got: {err2}"
    );
    assert_eq!(
        std::fs::read_to_string(f2.plugins.plugins_dir().join("forward-edit").join("init.luau"))
            .unwrap(),
        "return 'local-edit-before-move'",
        "in-place edit must be restored untouched when forward move detects content mismatch"
    );

    // Case 3 (f_1): After reinstall commits v2, an editor modifies a file in-place inside
    // the SAME directory identity, then state persistence fails. Rollback must detect the
    // modified contents, preserve the edited directory in place, keep the v1 backup in
    // `.incoming/`, and report where both copies were kept.
    let f3 = fixture();
    let fake3 = Arc::new(FakeDirectory::default());
    let ada3 = someone(&f3, &fake3, "ada");
    let pkg3 = package_file(
        &f3,
        "rollback-edit.zeron-plugin",
        &signed_package(&ada3, "rollback-edit", "1.0.0", &["ui.add"], "return 'v1'"),
    );
    call(&f3.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": pkg3 }))
        .await
        .unwrap();
    std::fs::write(
        &pkg3,
        signed_package(&ada3, "rollback-edit", "1.0.1", &["ui.add"], "return 'v2'"),
    )
    .unwrap();

    let plugins_dir3 = f3.plugins.plugins_dir().to_path_buf();
    let plugins_for_hook3 = f3.plugins.clone();
    *f3.plugins.inner.install_after_commit_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::write(
            plugins_dir3.join("rollback-edit").join("init.luau"),
            "return 'in-place-user-edit'",
        )
        .unwrap();
        std::fs::write(plugins_dir3.join(status::STATE_FILE), b"{not valid json").unwrap();
        plugins_for_hook3
            .inner
            .state_unreadable
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }));
    let err3 = call(
        &f3.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "rollback-edit" }),
    )
    .await
    .unwrap_err();
    assert!(
        err3.contains("preserved modified rollback-edit folder")
            && err3.contains(".incoming/rollback-edit-reinstall-"),
        "rollback must report where both the edited folder and original backup were kept, got: {err3}"
    );
    assert_eq!(
        std::fs::read_to_string(f3.plugins.plugins_dir().join("rollback-edit").join("init.luau"))
            .unwrap(),
        "return 'in-place-user-edit'",
        "rollback must never delete in-place edits made after commit"
    );
    let backups3: Vec<PathBuf> = std::fs::read_dir(f3.plugins.plugins_dir().join(install::INCOMING_DIR))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollback-edit-reinstall-"))
        })
        .collect();
    assert_eq!(backups3.len(), 1);
    assert_eq!(
        std::fs::read_to_string(backups3[0].join("init.luau")).unwrap(),
        "return 'v1'"
    );

    // Case 4 (f_2): After reinstall commits v2 (with healthy `.state.json`), an external
    // writer swaps `commit-swap` with a different valid plugin copy before `try_update_state_in_pinned`
    // runs. Reinstall MUST detect the committed identity mismatch BEFORE modifying saved
    // decisions, leave the replacement folder, saved decision, and `.incoming` backup intact,
    // and return a conflict error instead of reporting success.
    let f4 = fixture();
    let fake4 = Arc::new(FakeDirectory::default());
    let ada4 = someone(&f4, &fake4, "ada");
    let bob4 = someone(&f4, &fake4, "bob");
    let pkg4 = package_file(
        &f4,
        "commit-swap.zeron-plugin",
        &signed_package(&ada4, "commit-swap", "1.0.0", &["ui.add"], "return 'ada-v1'"),
    );
    let pkg4_bob = package_file(
        &f4,
        "commit-swap-bob.zeron-plugin",
        &signed_package(&bob4, "commit-swap", "2.0.0", &["ui.add"], "return 'bob-v2'"),
    );
    let installed4 = call(&f4.plugins, methods::INSTALL_PLUGIN, serde_json::json!({ "path": pkg4 }))
        .await
        .unwrap();
    call(
        &f4.plugins,
        methods::DECIDE_PLUGIN,
        serde_json::json!({
            "id": "commit-swap",
            "allow": true,
            "permissions": ["ui.add"],
            "hash": installed4["plugin"]["hash"],
        }),
    )
    .await
    .unwrap();
    std::fs::write(
        &pkg4,
        signed_package(&ada4, "commit-swap", "1.0.1", &["ui.add"], "return 'ada-v2'"),
    )
    .unwrap();

    let plugins_dir4 = f4.plugins.plugins_dir().to_path_buf();
    let bob_bytes = std::fs::read(&pkg4_bob).unwrap();
    let bob_path_str = pkg4_bob.display().to_string();
    *f4.plugins.inner.install_after_commit_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::remove_dir_all(plugins_dir4.join("commit-swap")).unwrap();
        let parsed_bob = install::parse(bob_bytes).unwrap();
        let src_bob = install::Source {
            kind: "file".into(),
            url: None,
            path: Some(bob_path_str),
            git_ref: None,
            commit: None,
            version: "2.0.0".into(),
            installed_at: 300,
        };
        install::install(&plugins_dir4, &parsed_bob, &src_bob, None).unwrap();
    }));

    let err4 = call(
        &f4.plugins,
        methods::INSTALL_PLUGIN,
        serde_json::json!({ "reinstall": "commit-swap" }),
    )
    .await
    .unwrap_err();
    assert!(
        err4.contains("changed externally") && err4.contains(".incoming/commit-swap-reinstall-"),
        "expected conflict error preserving backup when committed dir swapped before state write, got: {err4}"
    );
    assert_eq!(
        std::fs::read_to_string(f4.plugins.plugins_dir().join("commit-swap").join("init.luau"))
            .unwrap(),
        "return 'bob-v2'",
        "external replacement directory must remain intact"
    );
    let persisted4 = status::State::load(f4.plugins.plugins_dir());
    let decision4 = persisted4
        .decisions
        .get("commit-swap")
        .expect("saved decision must not be cleared when committed dir changed externally");
    assert!(decision4.allowed);
    assert_eq!(decision4.author_key.as_deref(), Some(ada4.public().as_str()));
    let backups4: Vec<PathBuf> = std::fs::read_dir(f4.plugins.plugins_dir().join(install::INCOMING_DIR))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("commit-swap-reinstall-"))
        })
        .collect();
    assert_eq!(
        backups4.len(),
        1,
        "original backup must stay in .incoming when committed dir changed before state write"
    );
    assert_eq!(
        std::fs::read_to_string(backups4[0].join("init.luau")).unwrap(),
        "return 'ada-v1'"
    );
}

#[tokio::test]
async fn plugins_install_rechecks_ownership_when_plugin_is_signed_during_lookup() {
    struct PausingDirectory {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        pause_once: std::sync::atomic::AtomicBool,
    }

    #[async_trait::async_trait]
    impl super::keys::KeyDirectory for PausingDirectory {
        async fn lookup(&self, _key: &str) -> Result<super::keys::Lookup, String> {
            if self
                .pause_once
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.entered.notify_one();
                self.release.notified().await;
            }
            Ok(super::keys::Lookup::Found {
                username: Some("me".into()),
                mine: true,
                revoked: false,
                verified: None,
            })
        }

        async fn register(
            &self,
            _key: &str,
            _device_id: &str,
            _proof: &str,
            _step_up: Option<&str>,
        ) -> Result<(), super::keys::RegisterError> {
            Ok(())
        }

        async fn revoke(&self, _key: &str) -> Result<(), String> {
            Ok(())
        }

        async fn keys_since(&self, _since: i64) -> Result<(Vec<super::keys::KeyRow>, i64), String> {
            Ok((Vec::new(), 0))
        }
    }

    let f = fixture();
    let scratch_dir = tempfile::tempdir().unwrap();
    let other_key = signing::load_or_create_key(scratch_dir.path()).unwrap();
    write_plugin(
        f.plugins.plugins_dir(),
        "own-race",
        serde_json::json!({ "name": "Own Race", "version": "1.0.0", "permissions": ["ui.add"] }),
        None,
    );
    std::fs::write(
        f.plugins.plugins_dir().join("own-race").join("init.luau"),
        "return 'v1-editable'",
    )
    .unwrap();
    f.plugins.rescan().await;
    assert_eq!(item(&f.plugins, "own-race").await["own"], false);

    let v2_pkg = package_file(
        &f,
        "own-race-v2.zeron-plugin",
        &signed_package(&other_key, "own-race", "1.1.0", &["ui.add"], "return 'v2-overwrite'"),
    );

    // Install pausing directory so the incoming v2 install pauses in `resolve_now`
    // AFTER passing the initial `!entry.item.own` check and BEFORE acquiring `scan_lock`.
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    f.plugins.set_account(|| Some("acct-own-race".to_owned()));
    f.plugins.set_directory(Arc::new(PausingDirectory {
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
        pause_once: std::sync::atomic::AtomicBool::new(true),
    }));

    let plugins_for_install = f.plugins.clone();
    let v2_path = v2_pkg.clone();
    let install_task = tokio::spawn(async move {
        call(
            &plugins_for_install,
            methods::INSTALL_PLUGIN,
            serde_json::json!({ "path": v2_path }),
        )
        .await
    });

    // Wait until `install_package_keeping` is paused inside `resolve_now`.
    entered.notified().await;

    // Mark the installed plugin editable via SIGN_PLUGIN while install awaits lookup.
    let signed = call(
        &f.plugins,
        methods::SIGN_PLUGIN,
        serde_json::json!({ "id": "own-race" }),
    )
    .await
    .unwrap();
    assert_eq!(signed["own"], true);

    // Release the paused lookup: install MUST recheck ownership under `scan_lock`
    // and refuse to overwrite the now-owned plugin.
    release.notify_one();
    let err = install_task.await.unwrap().unwrap_err();
    assert!(
        err.contains("You're making a plugin called own-race on this device"),
        "expected ownership refusal after concurrent SIGN_PLUGIN, got: {err}"
    );
    assert_eq!(
        std::fs::read_to_string(f.plugins.plugins_dir().join("own-race").join("init.luau")).unwrap(),
        "return 'v1-editable'",
        "locally editable plugin must not be overwritten by concurrent install"
    );
    assert!(
        status::State::load(f.plugins.plugins_dir())
            .own
            .contains("own-race"),
        "ownership must remain recorded"
    );
}
