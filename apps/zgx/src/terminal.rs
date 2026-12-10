use std::{
    io::Write,
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    time::Duration,
};
#[cfg(not(unix))]
use std::{io::Read, sync::mpsc};

use base64::Engine as _;
use serde_json::{Map, Value as Json, json};
use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Value};

use crate::engine::{self, rpc};

static ISSUED: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

pub(crate) fn note_issued(line: &str) {
    ISSUED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(line.to_string());
}

pub(crate) fn issued(line: &str) -> bool {
    ISSUED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).contains(line)
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    engine::install(cx);
    host.async_action("terminal.start", |arg| { let allowed = crate::plugins::preview::refuse("terminal.start"); async move { allowed?; start(arg).await } });
    host.async_action("terminal.claimed", |arg| async move { claimed(arg).await });
    host.async_action("terminal.command", |arg| { let allowed = crate::plugins::preview::refuse("terminal.command"); async move { allowed?;
        let device = crate::files::route_to(opt_text(arg.field("device"))).await;
        command(arg, device)
    } });
    host.async_action("terminal.status", |arg| async move {
        let reply = call_for("TerminalStatus", &arg, Map::new()).await?;
        Ok(Value::record([
            ("busy", Value::Bool(reply["busy"].as_bool().unwrap_or(false))),
            ("exited", Value::Bool(reply["exited"].as_bool().unwrap_or(false))),
        ]))
    });
    host.async_action("terminal.close", |arg| async move {
        call_for("CloseTerminal", &arg, Map::new()).await?;
        Ok(Value::Nil)
    });
    host.async_action("terminal.write", |arg| { let allowed = crate::plugins::preview::refuse("terminal.write"); async move { allowed?;
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(text(arg.field("text")));
        let mut params = Map::new();
        params.insert("data".into(), Json::String(data));
        call_for("WriteTerminal", &arg, params).await?;
        Ok(Value::Nil)
    } });
}

fn text(value: Option<&Value>) -> String {
    value.map(crate::auth::text).unwrap_or_default()
}

fn opt_text(value: Option<&Value>) -> Option<String> {
    let t = text(value);
    (!t.is_empty()).then_some(t)
}

fn said(error: String) -> String {
    if engine::outcome(&error) == "offline" {
        "offline".into()
    } else if error.to_ascii_lowercase().contains("unknown method") {
        "Update Zeron to use terminals here.".into()
    } else {
        error
    }
}

async fn call_for(method: &str, arg: &Value, mut params: Map<String, Json>) -> Result<Json, String> {
    params.insert("terminalId".into(), Json::String(text(arg.field("id"))));
    if let Some(device) = crate::files::route_to(opt_text(arg.field("device"))).await {
        params.insert("targetDeviceId".into(), Json::String(device));
    }
    engine::get().call(method, Json::Object(params)).await.map_err(said)
}

async fn open_params(target: &Value) -> Result<Map<String, Json>, String> {
    let mut params = Map::new();
    if let Some(chat) = opt_text(target.field("chat")) {
        params.insert("chatId".into(), Json::String(chat));
    } else if let Some(space) = opt_text(target.field("space")) {
        params.insert("chatId".into(), Json::String(format!("space-canvas:{space}")));
        if let Some(root) = opt_text(target.field("root")) {
            params.insert("cwd".into(), Json::String(root));
        }
    } else {
        return Err("no session or project".into());
    }
    if let Some(device) = crate::files::route_to(opt_text(target.field("device"))).await {
        params.insert("targetDeviceId".into(), Json::String(device));
    }
    Ok(params)
}

fn claims_dir() -> PathBuf {
    std::env::temp_dir().join("zeron-zgx-terminals")
}

async fn start(arg: Value) -> Result<Value, String> {
    let target = arg.field("target").ok_or("no target")?;
    let params = open_params(target).await?;
    let (port, data) = engine::get().ipc_endpoint().ok_or("Zeron isn't available here")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = claims_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let claim = dir.join(format!("{}-{}", std::process::id(), operation_nonce()));
    let open = base64::engine::general_purpose::STANDARD.encode(Json::Object(params).to_string());
    let endpoint_flags = match engine::get().active_remote_host() {
        Some(host_id) => format!("--host {} --data {}", quote(&host_id), quote(&data.to_string_lossy())),
        None => format!("--port {port} --data {}", quote(&data.to_string_lossy())),
    };
    let line = runnable(format!(
        "{} terminal-bridge {endpoint_flags} --open {} --claim {}",
        quote(&exe.to_string_lossy()),
        quote(&open),
        quote(&claim.to_string_lossy()),
    ));
    note_issued(&line);
    Ok(Value::record([("command", Value::from(line.as_str())), ("claim", Value::from(claim.to_string_lossy().as_ref()))]))
}

fn operation_nonce() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
    now ^ (NEXT.fetch_add(1, Ordering::Relaxed) << 48)
}

async fn claimed(arg: Value) -> Result<Value, String> {
    let claim = PathBuf::from(text(arg.field("claim")));
    if claim.parent() != Some(claims_dir().as_path()) {
        return Err("not a terminal's claim".into());
    }
    let (tx, mut rx) = zgx::task::latest::<Result<String, String>>();
    std::thread::spawn(move || {
        tx.send(await_claim(&claim, CLAIM_WAIT));
    });
    let id = rx.recv().await.unwrap_or_else(|| Err("The terminal didn't open.".into()))?;
    crate::plugins::preview::terminal_opened(&id, None);
    Ok(Value::from(id.as_str()))
}

const CLAIM_WAIT: Duration = Duration::from_secs(120);

fn await_claim(claim: &std::path::Path, wait: Duration) -> Result<String, String> {
    let until = std::time::Instant::now() + wait;
    loop {
        if let Ok(text) = std::fs::read_to_string(claim) {
            let _ = std::fs::remove_file(claim);
            let text = text.trim();
            if let Some(why) = text.strip_prefix("error: ") {
                return Err(why.to_owned());
            }
            if !text.is_empty() {
                return Ok(text.to_owned());
            }
        }
        if std::time::Instant::now() >= until {
            use std::io::Write as _;
            match std::fs::OpenOptions::new().write(true).create_new(true).open(claim) {
                Ok(mut file) => {
                    let _ = file.write_all(GONE.as_bytes());
                    return Err("The terminal didn't open.".into());
                }
                Err(_) => continue,
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

const GONE: &str = "gone";

fn quote(word: &str) -> String {
    if cfg!(windows) { quote_windows(word) } else { quote_posix(word) }
}

fn quote_posix(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn quote_windows(word: &str) -> String {
    let mut quoted = String::with_capacity(word.len() + 2);
    quoted.push('"');
    let mut backslashes = 0;
    for c in word.chars() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        let escapes = if c == '"' { backslashes * 2 + 1 } else { backslashes };
        quoted.extend(std::iter::repeat_n('\\', escapes));
        backslashes = 0;
        quoted.push(c);
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

fn command(arg: Value, device: Option<String>) -> Result<Value, String> {
    let (port, data) = engine::get().ipc_endpoint().ok_or("Zeron isn't available here")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let id = text(arg.field("id"));
    if id.is_empty() {
        return Err("no terminal".into());
    }
    let endpoint_flags = match engine::get().active_remote_host() {
        Some(host_id) => format!("--host {} --data {}", quote(&host_id), quote(&data.to_string_lossy())),
        None => format!("--port {port} --data {}", quote(&data.to_string_lossy())),
    };
    let mut line = format!(
        "{} terminal-bridge {endpoint_flags} --terminal {}",
        quote(&exe.to_string_lossy()),
        quote(&id),
    );
    if let Some(device) = device {
        line.push_str(&format!(" --device {}", quote(&device)));
    }
    let line = runnable(line);
    note_issued(&line);
    Ok(Value::from(line.as_str()))
}

#[cfg(all(windows, feature = "beta"))]
fn runnable(line: String) -> String {
    let cmd = std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
    format!("{} /d /s /c \"{line}\"", quote(&cmd))
}
#[cfg(not(all(windows, feature = "beta")))]
fn runnable(line: String) -> String {
    line
}

#[cfg(all(windows, feature = "beta"))]
fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE};
    unsafe {
        let mut mode = 0;
        if GetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), &mut mode) == 0 {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

struct Args {
    port: Option<u16>,
    host: Option<String>,
    data: PathBuf,
    terminal: Option<String>,
    open: Option<Map<String, Json>>,
    claim: Option<PathBuf>,
    device: Option<String>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut port = None;
    let mut host = None;
    let mut data = None;
    let mut terminal = None;
    let mut open = None;
    let mut claim = None;
    let mut device = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--port" => port = value.parse().ok(),
            "--host" => host = Some(value.clone()),
            "--data" => data = Some(PathBuf::from(value)),
            "--terminal" => terminal = Some(value.clone()),
            "--open" => {
                let decoded = base64::engine::general_purpose::STANDARD.decode(value).ok().and_then(|bytes| String::from_utf8(bytes).ok());
                match serde_json::from_str::<Json>(decoded.as_deref().unwrap_or(value)) {
                    Ok(Json::Object(params)) => open = Some(params),
                    _ => return Err("--open takes OpenTerminal's parameters".into()),
                }
            }
            "--claim" => claim = Some(PathBuf::from(value)),
            "--device" => device = Some(value.clone()),
            other => return Err(format!("unknown flag {other}")),
        }
    }
    if terminal.is_none() && (open.is_none() || claim.is_none()) {
        return Err("--terminal, or --open with --claim, is needed".into());
    }
    if port.is_none() && host.is_none() {
        return Err("--port or --host is needed".into());
    }
    Ok(Args {
        port,
        host,
        data: data.ok_or("--data is needed")?,
        terminal,
        open,
        claim,
        device,
    })
}

type Socket = tungstenite::WebSocket<rpc::Stream>;

fn dial(port: u16, token: Option<&str>) -> Result<Socket, String> {
    use tungstenite::client::IntoClientRequest;
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    let mut request = format!("ws://127.0.0.1:{port}").into_client_request().map_err(|e| e.to_string())?;
    if let Some(token) = token {
        let value = tungstenite::http::HeaderValue::from_str(&format!("Bearer {token}")).map_err(|e| e.to_string())?;
        request.headers_mut().insert(tungstenite::http::header::AUTHORIZATION, value);
    }
    let (socket, _) = tungstenite::client::client(request, rpc::Stream::Plain(stream)).map_err(|e| e.to_string())?;
    let _ = socket.get_ref().set_read_timeout(Some(Duration::from_millis(15)));
    Ok(socket)
}

fn dial_remote(data: &std::path::Path, host_id: &str) -> Result<Socket, String> {
    let (host, token, trust) = engine::direct::load_host_credentials(data, host_id)?;
    let (socket, _) = engine::direct::dial_wss(
        &host.address,
        &token,
        &trust,
        host.last_device_id.as_deref(),
    )
    .map_err(|e| e.describe())?;
    let _ = socket.get_ref().set_read_timeout(Some(Duration::from_millis(15)));
    Ok(socket)
}

#[cfg(unix)]
fn window_size() -> Option<(u16, u16)> {
    unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        (libc::ioctl(0, libc::TIOCGWINSZ, &mut size) == 0 && size.ws_col > 0).then_some((size.ws_col, size.ws_row))
    }
}
#[cfg(windows)]
fn window_size() -> Option<(u16, u16)> {
    use windows_sys::Win32::System::Console::{CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE};
    let info = unsafe {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        (GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) != 0).then_some(info)
    }?;
    console_window_size(info.srWindow.Left, info.srWindow.Top, info.srWindow.Right, info.srWindow.Bottom)
}

#[cfg(any(windows, test))]
fn console_window_size(left: i16, top: i16, right: i16, bottom: i16) -> Option<(u16, u16)> {
    let cols = i32::from(right) - i32::from(left) + 1;
    let rows = i32::from(bottom) - i32::from(top) + 1;
    (cols > 0 && rows > 0).then(|| (cols.min(i32::from(u16::MAX)) as u16, rows.min(i32::from(u16::MAX)) as u16))
}

#[cfg(not(any(unix, windows)))]
fn window_size() -> Option<(u16, u16)> {
    None
}

fn settled_size() -> (u16, u16) {
    let mut last = window_size();
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(40));
        let now = window_size();
        if now.is_some() && now == last {
            break;
        }
        last = now;
    }
    last.unwrap_or((80, 24))
}

fn leave_claim(claim: &std::path::Path, text: &str) -> bool {
    let aside = claim.with_extension("part");
    if std::fs::write(&aside, text).is_err() {
        return true;
    }
    let linked = std::fs::hard_link(&aside, claim).is_ok();
    let _ = std::fs::remove_file(&aside);
    if !linked {
        let _ = std::fs::remove_file(claim);
    }
    linked
}

fn open_terminal(socket: &mut Socket, open: &Map<String, Json>, size: (u16, u16)) -> Result<String, String> {
    const OPEN_ID: u64 = 1_000_000;
    let mut params = open.clone();
    params.insert("cols".into(), json!(size.0));
    params.insert("rows".into(), json!(size.1));
    send(socket, OPEN_ID, "OpenTerminal", params, &None).map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        match socket.read() {
            Ok(tungstenite::Message::Text(frame)) => {
                for line in frame.as_str().lines().filter(|l| !l.trim().is_empty()) {
                    let Ok(frame) = serde_json::from_str::<Json>(line) else {
                        continue;
                    };
                    if frame["id"].as_u64() != Some(OPEN_ID) {
                        continue;
                    }
                    if let Some(error) = frame["err"].as_str() {
                        return Err(said(error.to_owned()));
                    }
                    return frame["ok"]["id"].as_str().map(str::to_owned).ok_or_else(|| "no terminal".into());
                }
            }
            Ok(tungstenite::Message::Close(_)) => return Err("offline".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("The terminal didn't open in time.".into())
}

#[cfg(unix)]
struct Raw(Option<libc::termios>);
#[cfg(unix)]
impl Raw {
    fn new() -> Self {
        unsafe {
            let mut was: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut was) != 0 {
                return Raw(None);
            }
            let mut raw = was;
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(0, libc::TCSANOW, &raw);
            Raw(Some(was))
        }
    }
}
#[cfg(unix)]
impl Drop for Raw {
    fn drop(&mut self) {
        if let Some(was) = self.0 {
            unsafe {
                libc::tcsetattr(0, libc::TCSANOW, &was);
            }
        }
    }
}

#[cfg(windows)]
struct Raw(Option<RawWas>);
#[cfg(windows)]
struct RawWas {
    input: u32,
    output: u32,
    input_cp: u32,
    output_cp: u32,
}
#[cfg(windows)]
impl Raw {
    fn new() -> Self {
        use windows_sys::Win32::System::Console::{
            DISABLE_NEWLINE_AUTO_RETURN, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleCP, GetConsoleMode, GetConsoleOutputCP, GetStdHandle,
            STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP,
        };
        unsafe {
            let (stdin, stdout) = (GetStdHandle(STD_INPUT_HANDLE), GetStdHandle(STD_OUTPUT_HANDLE));
            let (mut input, mut output) = (0, 0);
            if GetConsoleMode(stdin, &mut input) == 0 || GetConsoleMode(stdout, &mut output) == 0 {
                return Raw(None);
            }
            let was = RawWas { input, output, input_cp: GetConsoleCP(), output_cp: GetConsoleOutputCP() };
            SetConsoleMode(stdin, raw_input_mode(input));
            SetConsoleMode(stdout, output | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN);
            const UTF8: u32 = 65001;
            SetConsoleCP(UTF8);
            SetConsoleOutputCP(UTF8);
            Raw(Some(was))
        }
    }
}
#[cfg(windows)]
impl Drop for Raw {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP};
        if let Some(was) = &self.0 {
            unsafe {
                SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), was.input);
                SetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), was.output);
                SetConsoleCP(was.input_cp);
                SetConsoleOutputCP(was.output_cp);
            }
        }
    }
}

#[cfg(any(windows, test))]
fn raw_input_mode(mode: u32) -> u32 {
    const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
    (mode & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT)) | ENABLE_VIRTUAL_TERMINAL_INPUT
}

fn send(socket: &mut Socket, id: u64, method: &str, mut params: Map<String, Json>, device: &Option<String>) -> tungstenite::Result<()> {
    if let Some(device) = device {
        params.insert("targetDeviceId".into(), Json::String(device.clone()));
    }
    let frame = json!({ "id": id, "method": method, "params": Json::Object(params) });
    socket.send(tungstenite::Message::text(frame.to_string()))
}

fn failed(sent: tungstenite::Result<()>) -> bool {
    sent.is_err_and(|e| !rpc::would_block(&e))
}

#[cfg(unix)]
static WINCH: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

#[cfg(unix)]
extern "C" fn on_winch(_: libc::c_int) {
    let fd = WINCH.load(std::sync::atomic::Ordering::Relaxed);
    if fd >= 0 {
        unsafe {
            libc::write(fd, [1u8].as_ptr().cast(), 1);
        }
    }
}

#[cfg(unix)]
fn resizes() -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::IntoRawFd;
    let (heard, told) = rpc::pipe().ok()?;
    WINCH.store(told.into_raw_fd(), std::sync::atomic::Ordering::Relaxed);
    unsafe {
        libc::signal(libc::SIGWINCH, on_winch as *const () as libc::sighandler_t);
    }
    Some(heard)
}

pub fn bridge(args: &[String]) -> i32 {
    #[cfg(all(windows, feature = "beta"))]
    attach_console();
    let args = match parse(args) {
        Ok(args) => args,
        Err(why) => {
            eprintln!("terminal-bridge: {why}");
            return 2;
        }
    };
    let mut socket = match (&args.host, args.port) {
        (Some(host_id), _) => match dial_remote(&args.data, host_id) {
            Ok(socket) => socket,
            Err(why) => {
                print!("\r\nRemote Engine can't be reached right now ({why}).\r\n");
                let _ = std::io::stdout().flush();
                return 1;
            }
        },
        (None, Some(port)) => {
            let token = rpc::read_token(&args.data);
            match dial(port, token.as_deref()) {
                Ok(socket) => socket,
                Err(why) => {
                    print!("\r\nZeron can't be reached right now ({why}).\r\n");
                    let _ = std::io::stdout().flush();
                    return 1;
                }
            }
        }
        (None, None) => return 2,
    };
    let mut device = args.device.clone();
    #[cfg(any(unix, windows))]
    let _raw = Raw::new();
    let mut size = None;
    let id = match (&args.terminal, &args.open, &args.claim) {
        (Some(id), _, _) => id.clone(),
        (None, Some(open), Some(claim)) => {
            let now = settled_size();
            match open_terminal(&mut socket, open, now) {
                Ok(id) => {
                    device = open.get("targetDeviceId").and_then(Json::as_str).map(str::to_owned);
                    if !leave_claim(claim, &id) {
                        let mut params = Map::new();
                        params.insert("terminalId".into(), Json::String(id));
                        let _ = send(&mut socket, 1, "CloseTerminal", params, &device);
                        print!("\r\nThe terminal took too long to open. Open another.\r\n");
                        let _ = std::io::stdout().flush();
                        return 1;
                    }
                    size = Some(now);
                    id
                }
                Err(why) => {
                    leave_claim(claim, &format!("error: {why}"));
                    let shown = if why == "offline" { "Zeron can't reach this session's device right now.".to_owned() } else { why };
                    print!("\r\n{shown}\r\n");
                    let _ = std::io::stdout().flush();
                    return 1;
                }
            }
        }
        _ => return 2,
    };
    let terminal = Json::String(id);
    let mut params = Map::new();
    params.insert("terminalId".into(), terminal.clone());
    params.insert("hostReplies".into(), Json::Bool(false));
    if failed(send(&mut socket, 1, "SubscribeTerminal", params, &device)) {
        return 1;
    }
    let mut next_id = 2u64;
    #[cfg(unix)]
    let Some(resized) = resizes() else { return 1 };
    #[cfg(unix)]
    let _ = socket.get_ref().set_nonblocking(true);
    #[cfg(not(unix))]
    let rx = {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 4096];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        rx
    };
    let mut stdout = std::io::stdout();
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut typed: Vec<Vec<u8>> = Vec::new();
    let mut look_at_size = true;
    loop {
        let now = if look_at_size { window_size() } else { size };
        look_at_size = cfg!(not(unix));
        if now.is_some() && now != size {
            size = now;
            let (cols, rows) = now.unwrap_or((80, 24));
            let mut p = Map::new();
            p.insert("terminalId".into(), terminal.clone());
            p.insert("cols".into(), json!(cols));
            p.insert("rows".into(), json!(rows));
            if failed(send(&mut socket, next_id, "ResizeTerminal", p, &device)) {
                return 1;
            }
            next_id += 1;
        }
        #[cfg(not(unix))]
        loop {
            match rx.try_recv() {
                Ok(bytes) => typed.push(bytes),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return 0,
            }
        }
        for bytes in typed.drain(..) {
            let mut p = Map::new();
            p.insert("terminalId".into(), terminal.clone());
            p.insert("data".into(), Json::String(b64.encode(bytes)));
            if failed(send(&mut socket, next_id, "WriteTerminal", p, &device)) {
                return 1;
            }
            next_id += 1;
        }
        let unsent = match socket.flush() {
            Ok(()) => false,
            Err(e) if rpc::would_block(&e) => true,
            Err(_) => return 1,
        };
        loop {
            match socket.read() {
                Ok(tungstenite::Message::Text(frame)) => {
                    for line in frame.as_str().lines().filter(|l| !l.trim().is_empty()) {
                        let Ok(frame) = serde_json::from_str::<Json>(line) else {
                            continue;
                        };
                        if frame["id"].as_u64() != Some(1) {
                            continue;
                        }
                        if let Some(error) = frame["err"].as_str() {
                            print!("\r\nThis terminal isn't there any more ({error}).\r\n");
                            let _ = stdout.flush();
                            return 1;
                        }
                        if frame.get("done").is_some() {
                            return 0;
                        }
                        let item = &frame["item"];
                        match item["type"].as_str() {
                            Some("data") => {
                                if let Some(bytes) = item["data"].as_str().and_then(|d| b64.decode(d).ok()) {
                                    let _ = stdout.write_all(&bytes);
                                    let _ = stdout.flush();
                                }
                            }
                            Some("exit") => {
                                return item["exitCode"].as_i64().unwrap_or(0) as i32;
                            }
                            _ => {}
                        }
                    }
                }
                Ok(tungstenite::Message::Close(_)) => return 1,
                Ok(_) => {}
                Err(e) if rpc::would_block(&e) => break,
                Err(_) => {
                    print!("\r\nZeron's connection ended.\r\n");
                    let _ = stdout.flush();
                    return 1;
                }
            }
        }
        #[cfg(unix)]
        {
            let out = if unsent || socket.get_ref().tls_wants_write() { libc::POLLOUT } else { 0 };
            let stdin = std::io::stdin();
            let mut fds = [
                rpc::poll_fd(socket.get_ref().as_tcp(), libc::POLLIN | out),
                rpc::poll_fd(&stdin, libc::POLLIN),
                rpc::poll_fd(&resized, libc::POLLIN),
            ];
            rpc::wait(&mut fds);
            if fds[2].revents != 0 {
                rpc::drain(&resized);
                look_at_size = true;
            }
            if fds[1].revents != 0 {
                let mut buf = [0u8; 4096];
                let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
                if n > 0 {
                    typed.push(buf[..n as usize].to_vec());
                } else if n == 0 || !matches!(std::io::Error::last_os_error().kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock) {
                    return 0;
                }
            }
        }
        #[cfg(not(unix))]
        let _ = unsent;
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::quote;
    use super::{parse, quote_posix, quote_windows, said};
    #[cfg(windows)]
    use std::path::PathBuf;

    #[test]
    fn a_claim_changes_hands_once_and_a_late_one_is_never_left_with_no_one() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("zgx-claims-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let claim = dir.join("one");
        assert!(super::leave_claim(&claim, "term-7"));
        assert_eq!(super::await_claim(&claim, Duration::from_millis(200)), Ok("term-7".into()));
        assert!(!claim.exists());
        let claim = dir.join("two");
        assert!(super::leave_claim(&claim, "error: offline"));
        assert_eq!(super::await_claim(&claim, Duration::from_millis(200)), Err("offline".into()));
        let claim = dir.join("three");
        assert!(super::await_claim(&claim, Duration::from_millis(100)).is_err());
        assert!(!super::leave_claim(&claim, "term-9"), "a late claim must fail");
        assert!(!claim.exists(), "the claim is cleared");
        assert!(!claim.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_raw_console_neither_echoes_nor_cooks_nor_signals() {
        let cooked = 0x0001 | 0x0002 | 0x0004 | 0x0020 | 0x0040 | 0x0080;
        assert_eq!(super::raw_input_mode(cooked), 0x0020 | 0x0040 | 0x0080 | 0x0200);
        assert_eq!(super::raw_input_mode(0x0200), 0x0200);
    }

    #[test]
    fn a_consoles_size_is_its_windows() {
        assert_eq!(super::console_window_size(0, 0, 79, 23), Some((80, 24)));
        assert_eq!(super::console_window_size(0, 900, 39, 947), Some((40, 48)));
        assert_eq!(super::console_window_size(5, 5, 4, 10), None);
    }

    #[test]
    fn an_older_engine_says_to_update() {
        assert_eq!(said("unknown method: TerminalStatus".into()), "Update Zeron to use terminals here.");
        assert_eq!(said("no such terminal".into()), "no such terminal");
    }

    #[test]
    fn quotes_and_parses_the_bridge_line() {
        assert_eq!(quote_posix("a b'c"), "'a b'\\''c'");
        assert_eq!(quote_posix("/Users/Some One/Zeron.app/zeron-zgx"), "'/Users/Some One/Zeron.app/zeron-zgx'");
        assert_eq!(quote_windows(r"C:\Program Files\Zeron\zeron.exe"), r#""C:\Program Files\Zeron\zeron.exe""#);
        assert_eq!(quote_windows(r"C:\Users\me\AppData\Local\Zeron\"), r#""C:\Users\me\AppData\Local\Zeron\\""#);
        assert_eq!(quote_windows(r#"{"chatId":"c1"}"#), r#""{\"chatId\":\"c1\"}""#);
        assert_eq!(quote_windows(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(quote_windows(""), r#""""#);
        let args: Vec<String> = ["--port", "27897", "--data", "/tmp/d", "--terminal", "t1", "--device", "dev"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parsed = parse(&args).unwrap();
        assert_eq!(parsed.port, Some(27897));
        assert_eq!(parsed.host, None);
        assert_eq!(parsed.terminal.as_deref(), Some("t1"));
        assert_eq!(parsed.device.as_deref(), Some("dev"));
        assert!(parse(&["--port".to_string()]).is_err());
        let host_args: Vec<String> = ["--host", "nas-1", "--data", "/tmp/d", "--terminal", "t2"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parsed_host = parse(&host_args).unwrap();
        assert_eq!(parsed_host.port, None);
        assert_eq!(parsed_host.host.as_deref(), Some("nas-1"));
        assert_eq!(parsed_host.terminal.as_deref(), Some("t2"));
        let args: Vec<String> = ["--port", "1", "--data", "/d", "--open", r#"{"chatId":"c1"}"#, "--claim", "/tmp/x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parsed = parse(&args).unwrap();
        assert!(parsed.terminal.is_none());
        assert_eq!(parsed.open.unwrap()["chatId"], "c1");
        let args: Vec<String> = ["--port", "1", "--data", "/d", "--open", "{}"].iter().map(|s| s.to_string()).collect();
        assert!(parse(&args).is_err(), "a new one needs somewhere to leave its id");
    }

    #[cfg(windows)]
    #[test]
    fn windows_reads_the_bridge_line_back_whole() {
        use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
        fn split(line: &str) -> Vec<String> {
            let wide: Vec<u16> = line.encode_utf16().chain([0]).collect();
            let mut count = 0;
            let argv = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut count) };
            assert!(!argv.is_null());
            let words = (0..count as usize)
                .map(|i| {
                    let word = unsafe { *argv.add(i) };
                    let len = (0..).take_while(|&j| unsafe { *word.add(j) } != 0).count();
                    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(word, len) })
                })
                .collect();
            unsafe { LocalFree(argv.cast()) };
            words
        }
        let exe = r"C:\Users\Some One\AppData\Local\Programs\Zeron\zeron.exe";
        let data = r"C:\Users\Some One\AppData\Local\Zeron\";
        let open = r#"{"chatId":"c 1","root":"C:\\work\\a \"b\""}"#;
        let claim = r"C:\Temp\zeron-zgx-terminals\12-34";
        let line = format!(
            "{} terminal-bridge --port 27654 --data {} --open {} --claim {}",
            quote(exe),
            quote(data),
            quote(open),
            quote(claim)
        );
        let words = split(&line);
        assert_eq!(words, [exe, "terminal-bridge", "--port", "27654", "--data", data, "--open", open, "--claim", claim]);
        let parsed = parse(&words[2..]).unwrap();
        assert_eq!(parsed.data, PathBuf::from(data));
        assert_eq!(parsed.open.unwrap()["root"], r#"C:\work\a "b""#);
    }
}
