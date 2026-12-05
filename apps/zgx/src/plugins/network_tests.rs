use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use zgx_script::testing::TestApp;
use zgx_script::{Script, ScriptHost};

use super::network::Network;

struct Server {
    port: u16,
    asked: Arc<std::sync::Mutex<Vec<String>>>,
    hits: Arc<AtomicUsize>,
}

fn serve() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let asked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let (counted, noted) = (hits.clone(), asked.clone());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            counted.fetch_add(1, Ordering::SeqCst);
            let mut head = Vec::new();
            let mut buffer = [0; 4096];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(n) if n > 0 => head.extend_from_slice(&buffer[..n]),
                    _ => break,
                }
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            noted.lock().unwrap().push(head.split(' ').nth(1).unwrap_or_default().to_owned());
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    Server { port, asked, hits }
}

fn fetching(url: &str) -> String {
    format!(
        r#"
local out = ui.state("out", "")
ui.fetch("{url}", {{}}):after(
    function(r) out:set(`ok {{r.status}}`) end,
    function(e) out:set(`failed {{e}}`) end
)
local shown = ui.text {{ id = "out", function() return out:get() end }}
"#
    )
}

fn as_plugin(code: &str, network: bool) -> TestApp {
    let dir = std::env::temp_dir().join(format!("zgx-plugin-network-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("init.luau");
    std::fs::write(&entry, format!("{code}\nui.contribute(\"bar\", shown)")).unwrap();
    TestApp::new(move |runtime| {
        let host = ScriptHost::inline(runtime, "app", r#"return ui.column { ui.slot("bar") }"#);
        zgx_run::install_fetcher(&host);
        let plugins = Network::default();
        plugins.set([("plug".to_string(), network)]);
        plugins.install(&host);
        host.set_scripts(vec![Script::file("plug", entry)]);
        host
    })
}

fn answered(app: &mut TestApp) -> String {
    assert!(app.wait_until(|app| !app.text("out").is_empty()), "no answer: {:?}", app.error());
    app.text("out")
}

fn hits(server: &Server) -> usize {
    server.hits.load(Ordering::SeqCst)
}

#[test]
fn a_plugin_without_the_permission_reaches_nothing() {
    let server = serve();
    let out = answered(&mut as_plugin(&fetching(&format!("http://127.0.0.1:{}/", server.port)), false));
    assert!(out.starts_with("failed") && out.contains("\"network\""), "{out}");
    assert_eq!(hits(&server), 0);
}

#[test]
fn a_plugin_with_it_reaches_what_the_app_does() {
    let server = serve();
    let out = answered(&mut as_plugin(&fetching(&format!("http://127.0.0.1:{}/", server.port)), true));
    assert_eq!(out, "ok 200");
    assert_eq!(hits(&server), 1);
}

#[test]
fn the_app_s_own_requests_are_unchanged() {
    let server = serve();
    let code = format!("{}\nreturn ui.column {{ shown }}", fetching(&format!("http://127.0.0.1:{}/", server.port)));
    let mut app = TestApp::new(move |runtime| {
        let host = ScriptHost::inline(runtime, "app", code);
        zgx_run::install_fetcher(&host);
        let plugins = Network::default();
        plugins.set([("plug".to_string(), false)]);
        plugins.install(&host);
        host
    });
    assert_eq!(answered(&mut app), "ok 200");
    assert_eq!(hits(&server), 1);
}

#[test]
fn a_plugin_s_picture_is_held_to_the_permission() {
    let server = serve();
    let code = format!(r#"local shown = ui.image {{ id = "picture", w = 10, h = 10, src = "http://127.0.0.1:{}/a.png" }}"#, server.port);
    let pictures = |server: &Server| server.asked.lock().unwrap().iter().filter(|p| p.as_str() == "/a.png").count();
    let mut app = as_plugin(&code, false);
    for _ in 0..20 {
        app.frames(2);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(pictures(&server), 0, "a plugin's picture went without the permission");
    let mut app = as_plugin(&code, true);
    assert!(app.wait_until(|_| pictures(&server) > 0), "a picture it may fetch never went");
}
