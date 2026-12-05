#![cfg_attr(all(windows, feature = "beta"), windows_subsystem = "windows")]

mod about;
#[cfg(all(windows, feature = "beta"))]
mod windows_install;
mod acp_registry;
mod agents;
mod appshots;
mod auth;
mod carried_settings;
mod chat;
mod cloud;
mod dev;
mod dictation;
mod completion;
mod desktop_blur;
mod engine;
mod engine_update;
mod editor_menu;
mod errors;
mod favicons;
mod files;
mod fonts;
mod github;
mod haptics;
mod heap;
mod images;
mod intro_handoff;
mod links;
mod pasted;
mod math;
mod mcp;
mod menu_bar;
mod mermaid;
mod plugins;
mod previews;
mod projects;
mod quit_prompt;
mod relaunch;
mod session_home;
mod sessions;
mod settings;
#[cfg(target_os = "macos")]
mod system_sound;
mod terminal;
mod tool_details;
mod themes;
mod transparency;
mod visuals;
#[cfg(test)]
mod audit_shots;
#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod label_fade_tests;
#[cfg(test)]
mod waiting_toast_tests;
#[cfg(test)]
mod split_tests;
#[cfg(test)]
mod route_motion_tests;
#[cfg(test)]
mod composer_metrics_tests;
#[cfg(test)]
mod composer_layout_tests;
#[cfg(test)]
mod composer_motion_tests;
#[cfg(test)]
mod hit_sweep_tests;
#[cfg(test)]
mod hit_tests;
#[cfg(test)]
mod shortcut_tests;
#[cfg(test)]
mod menu_bar_tests;
#[cfg(test)]
mod window_buttons_tests;
#[cfg(test)]
mod focus_tests;
#[cfg(test)]
mod palette_focus_tests;
#[cfg(test)]
mod popups_tests;
#[cfg(test)]
mod placement_tests;
#[cfg(test)]
mod gif_tests;
#[cfg(test)]
mod picture_aspect_tests;
#[cfg(test)]
mod chip_copy_tests;
#[cfg(test)]
mod composer_atoms_tests;
#[cfg(test)]
mod drop_tests;
#[cfg(test)]
mod picker_settle_tests;
#[cfg(test)]
mod fit_tests;
#[cfg(test)]
mod access_mode_tests;
#[cfg(all(test, unix))]
mod slide_bench_tests;
#[cfg(all(test, unix))]
mod activity_cost_tests;
#[cfg(all(test, unix))]
mod scroll_script_tests;
#[cfg(test)]
mod transcript_scroll_tests;
#[cfg(test)]
mod transcript_paint_tests;
#[cfg(test)]
mod long_thread_tests;
#[cfg(test)]
mod editor_scroll_tests;
#[cfg(test)]
mod i18n_tests;
mod updates;
#[cfg(test)]
mod visuals_tests;

use std::{cell::RefCell, path::{Path, PathBuf}, rc::Rc, sync::Arc, time::Duration};

use intro_handoff::Handoff;
use zgx::{compose::component, platform::PlatformService, reactive::Signal, scene::Rect, widgets::Ui};
use zgx_desktop::{
    Application, FontData, Glass, GlassMaterial, Titlebar, WindowBounds, WindowContext,
    WindowHandle, WindowOptions,
};
use zgx_script::{ScriptHost, Shared, Value};

const APP_ID: &str = if cfg!(feature = "beta") { "zeron" } else { "zeron-zgx" };

const ONBOARDING_SIZE: (f64, f64) = (680., 500.);

#[derive(Clone)]
enum Screen {
    Intro,
    Onboarding,
    Main,
    Gallery,
    Fixture(String),
}

#[cfg(unix)]
fn raise_open_files() {
    const WANTED: libc::rlim_t = 10_240;
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 || limit.rlim_cur >= WANTED {
            return;
        }
        limit.rlim_cur = WANTED.min(limit.rlim_max);
        if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
            eprintln!("zeron-zgx: couldn't raise the open file limit: {}", std::io::Error::last_os_error());
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(unix)]
    raise_open_files();
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("terminal-bridge") {
        std::process::exit(terminal::bridge(&argv[2..]));
    }
    relaunch::remember();
    if std::env::var_os("ZGX_CHECK").is_none() {
        unsafe { std::env::set_var("ZGX_CHECK", "0") };
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DMABUF_RENDERER_FORCE_SHM").is_none() {
        unsafe { std::env::set_var("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1") };
    }
    let mut open_url = None;
    zeron_update::set_app_version(about::app_version());
    #[cfg(feature = "beta")]
    zeron_update::set_app_follows_channels();
    #[cfg(all(windows, feature = "beta"))]
    {
        windows_install::complete_if_needed(&argv)?;
        if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(zeron_update::windows::install_directory) {
            zeron_launch::set_full_app_engine(
                zeron_update::windows::version_files(&dir, about::app_version()).join("engine").join("zeron.exe"),
            );
        }
    }
    if cfg!(feature = "beta") || !dev_launch(&argv[1..]) {
        match zeron_cli::run(about::app_version(), zeron_cli::Engines::Helper) {
            zeron_cli::Launch::Done(result) => {
                return result.map_err(Into::into);
            }
            zeron_cli::Launch::Window { open_url: url, safe_mode } => {
                open_url = url;
                if safe_mode {
                    plugins::ask_zeron_template();
                }
            }
            zeron_cli::Launch::Engine(_) => unreachable!("the helper runs the engine's commands"),
            #[cfg(target_os = "linux")]
            zeron_cli::Launch::Appshot => return Err("Appshots from the command line aren't in this app yet".into()),
        }
    }
    errors::init();
    let mut screen = Screen::Intro;
    let mut asked_for_intro = false;
    let mut inspect = false;
    for arg in std::env::args().skip(1).filter(|_| !cfg!(feature = "beta") && open_url.is_none()) {
        match arg.as_str() {
            "intro" => {
                screen = Screen::Intro;
                asked_for_intro = true;
            }
            "onboarding" => screen = Screen::Onboarding,
            "main" => screen = Screen::Main,
            "gallery" => screen = Screen::Gallery,
            "--inspect" => inspect = true,
            "--zeron-template" | "--safe-mode" => plugins::ask_zeron_template(),
            other if other.starts_with("fixture=") && other.ends_with(".luau") => {
                screen = Screen::Fixture(other["fixture=".len()..].to_string());
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}`: expected intro, onboarding, main, gallery, --inspect, --safe-mode or --zeron-template"
                )
                .into());
            }
        }
    }
    inspect |= dev::inspect_asked();
    if inspect {
        if std::env::var_os("ZGX_LAYOUT_WARNINGS").is_none() {
            unsafe { std::env::set_var("ZGX_LAYOUT_WARNINGS", "1") };
        }
    }
    if matches!(screen, Screen::Intro) && !asked_for_intro {
        let session = auth::session_exists();
        match opening(session, session && finished_setup_before(), welcomed(), onboarded()) {
            Opening::Intro => {}
            Opening::Welcome => WELCOME.store(true, std::sync::atomic::Ordering::Relaxed),
            Opening::Setup => screen = Screen::Onboarding,
            Opening::Main => screen = Screen::Main,
        }
    }

    compile_ahead(&screen);
    if matches!(screen, Screen::Intro | Screen::Onboarding | Screen::Main) {
        engine::start_ahead();
    }

    let mut application = Application::new();
    for font in fonts() {
        application = application.font(font?);
    }
    if cfg!(feature = "beta") {
        application = application
            .application_id("sh.zeron.app")?
            .on_application_event(|event, _| {
                if let zgx_desktop::ApplicationEvent::OpenUrls(urls) = event {
                    for url in urls {
                        links::open(&url);
                    }
                }
            });
    }
    links::take_banner_clicks();
    let options = match screen {
        Screen::Intro => intro_window(),
        Screen::Onboarding => onboarding_window(),
        Screen::Main => main_window(),
        Screen::Gallery | Screen::Fixture(_) => gallery_window(),
    };
    application.window(options).run(move |cx| {
        match &screen {
            Screen::Intro => intro(cx, inspect),
            Screen::Onboarding => open(cx, "app.luau", inspect),
            Screen::Main => open_main(cx, inspect),
            Screen::Gallery => open(cx, "gallery.luau", inspect),
            Screen::Fixture(entry) => open(cx, entry, inspect),
        }
        if let Some(url) = &open_url {
            links::open(url);
        }
    })?;
    if !relaunch::asked() {
        quit_prompt::after_quit();
    }
    zeron_voice::release_models();
    about::install_on_quit();
    relaunch::after_quit();
    Ok(())
}

fn dev_launch(args: &[String]) -> bool {
    args.iter().all(|arg| {
        matches!(arg.as_str(), "intro" | "onboarding" | "main" | "gallery" | "--inspect" | "--zeron-template" | "--safe-mode")
            || (arg.starts_with("fixture=") && arg.ends_with(".luau"))
    })
}

fn compile_ahead(screen: &Screen) {
    // A bundle is opened on a thread (its modules' libraries checked), then
    // its scripts: checked ones are compiled already (its build's bytecode),
    // so they are read and checked ahead, the bytes checked handed to the
    // load; source is compiled ahead, as any folder's. Whatever asks for the
    // bundle first waits for it only if it isn't open yet.
    if bundle_root().is_some() {
        let ahead = |screen: &Screen| match checked_ui() {
            Some(bundle) => bundle.read_ahead(),
            None => compile_source_ahead(screen),
        };
        let again = screen.clone();
        let opened = std::thread::Builder::new().name("zeron-bundle".into()).spawn(move || ahead(&again));
        if opened.is_err() {
            ahead(screen);
        }
        return;
    }
    compile_source_ahead(screen);
}

/// `compile_ahead`, of scripts that are source: a checkout's, an install's
/// without a bundle or with a bundle of source, `.live`'s.
fn compile_source_ahead(screen: &Screen) {
    let ui = ui_dir();
    let ahead = |dir: &std::path::Path, entry: &str| {
        let ds = dir.join("ds");
        zgx_script::compile_ahead(&dir.join(entry), &[("ds", ds.as_path())]);
    };
    match screen {
        Screen::Intro => {
            ahead(&ui, "intro.luau");
            ahead(&ui, "app.luau");
        }
        Screen::Onboarding => ahead(&ui, "app.luau"),
        Screen::Main => {
            let live = plugins::templates_root()
                .map(|root| root.join(plugins::live::LIVE))
                .filter(|live| live.join("app.luau").is_file());
            ahead(live.as_deref().unwrap_or(&ui), "app.luau");
        }
        Screen::Gallery => ahead(&ui, "gallery.luau"),
        Screen::Fixture(entry) => ahead(&ui, entry),
    }
}

fn intro(cx: &mut WindowContext, inspect: bool) {
    cx.window.set_pointer_passthrough(true);
    let host = script_host(cx, "intro.luau");
    host.shared("onboarding.width", ONBOARDING_SIZE.0);
    host.shared("onboarding.height", ONBOARDING_SIZE.1);
    let radius = host.shared("onboarding.radius", 0.);
    host.shared("onboarding.arrived", false);
    host.shared("onboarding.prepare_hidden", true);
    let setup: Rc<RefCell<Option<WindowHandle>>> = Rc::default();
    let arrival: Rc<RefCell<Option<Shared>>> = Rc::default();
    let epoch: Rc<RefCell<Option<Shared>>> = Rc::default();
    let setup_active: Rc<RefCell<Option<Signal<bool>>>> = Rc::default();
    let handoff = Rc::new(Handoff::new(intro_handoff::HostWindows {
        intro: cx.window.clone(),
        intro_active: cx.ui.observe_window_active(),
        setup: setup.clone(),
        setup_active: setup_active.clone(),
        windows: cx.windows.clone(),
        open_setup: Box::new(|windows| {
            windows.open(onboarding_window(), move |cx| open(cx, "app.luau", false));
        }),
    }));
    let closing = handoff.clone();
    cx.on_closed(move || closing.intro_closed());

    let (window, interactive) = (cx.window.clone(), handoff.clone());
    host.action("interactive", move |_| {
        window.set_pointer_passthrough(false);
        interactive.interactive();
    });
    let (prepared, windows, opened) = (handoff.clone(), cx.windows.clone(), setup.clone());
    let (bounds, viewport) = (cx.window_info.bounds.clone(), cx.viewport.clone());
    let (arriving, epoch_slot) = (arrival.clone(), epoch.clone());
    host.action("prepare", move |rect| {
        if opened.borrow().is_some() {
            return;
        }
        let at = |key| rect.field(key).and_then(Value::as_f64).unwrap_or(0.);
        let (origin, physical_width) =
            bounds.with_untracked(|b| (b.position.unwrap_or((0, 0)), f64::from(b.size.0)));
        let scale = physical_width / viewport.with_untracked(|v| f64::from(v.0)).max(1.);
        let px = |points: f64| (points * scale).round();
        let options = WindowOptions {
            bounds: Some(WindowBounds {
                position: Some((origin.0 + px(at("x")) as i32, origin.1 + px(at("y")) as i32)),
                size: (px(at("w")) as u32, px(at("h")) as u32),
            }),
            visible: false,
            ..onboarding_window()
        };
        let (prepared, radius, arriving, epoch_slot, setup_active) =
            (prepared.clone(), radius.clone(), arriving.clone(), epoch_slot.clone(), setup_active.clone());
        let handle = windows.open(options, move |cx| {
            *setup_active.borrow_mut() = Some(cx.ui.observe_window_active());
            radius.set(cx.window_info.corner_radius.with_untracked(|r| *r).into());
            let host = script_host(cx, "app.luau");
            *arriving.borrow_mut() = Some(host.shared("onboarding.arrived", false));
            *epoch_slot.borrow_mut() = Some(host.shared("onboarding.epoch", 0.));
            serve(cx, host, "app.luau", false);
            prepared.prepared();
        });
        *opened.borrow_mut() = Some(handle);
    });
    let shown = handoff.clone();
    host.action("reveal", move |at| {
        if let (Some(epoch), Some(at)) = (&*epoch.borrow(), at.as_f64()) {
            epoch.set(Value::Num(at));
        }
        shown.reveal();
    });
    host.action("done", move |_| {
        if let Some(arrived) = &*arrival.borrow() {
            arrived.set(Value::Bool(true));
        }
        handoff.done();
    });
    serve(cx, host, "intro.luau", inspect);
}

fn open(cx: &mut WindowContext, entry: &str, inspect: bool) {
    let host = script_host(cx, entry);
    plugins::dev_plugins(&host);
    let chrome = plugins::host_bar::dev_toasts(cx);
    let floor = chrome.is_some().then(|| host.shared("toast_floor", 16.));
    serve_with(cx, host, entry, inspect, chrome, menu_bar::Role::Bar);
    if let Some(floor) = floor {
        plugins::host_bar::follow(floor);
    }
}

fn open_main(cx: &mut WindowContext, inspect: bool) {
    if cfg!(feature = "beta") {
        let from = engine::data_dir().map(|dir| dir.join("ui-settings.json"));
        let state = zgx_script::app_data_dir(APP_ID).map(|dir| dir.join("script-state").join("app.luau"));
        carried_settings::carry(from.as_deref(), state.as_deref());
    }
    let live = plugins::prepare_live();
    zgx::profile::mark("templates laid");
    let host = script_host_at(cx, live, "app.luau");
    host.shared("window", "main");
    plugins::install(cx, &host);
    let chrome = plugins::host_bar::view(cx, host.shared("zeron.locale", "en").signal());
    let floor = host.shared("toast_floor", 16.);
    let view = serve_with(cx, host, "app.luau", inspect, Some(chrome), menu_bar::Role::Bar);
    plugins::host_bar::follow(floor);
    if let Some(why) = WINDOWS_WRONG.get() {
        plugins::host_bar::notice(plugins::host_bar::Notice::windows_wrong(why));
    }
    plugins::set_view(view);
    heap::install(cx);
}

fn onboarded_marker() -> Option<PathBuf> {
    zgx_script::app_data_dir(APP_ID).map(|dir| dir.join("onboarded"))
}

fn onboarded() -> bool {
    onboarded_marker().is_some_and(|path| path.is_file()) || (cfg!(feature = "beta") && finished_in_zeron_app())
}

static WELCOME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn welcomed_marker() -> Option<PathBuf> {
    zgx_script::app_data_dir(APP_ID).map(|dir| dir.join("welcomed"))
}

fn welcomed() -> bool {
    welcomed_marker().is_some_and(|path| path.is_file())
}

fn finished_setup_before() -> bool {
    onboarded_marker().is_some_and(|path| path.is_file()) || finished_in_zeron_app()
}

#[derive(Debug, PartialEq, Eq)]
enum Opening {
    Intro,
    Welcome,
    Setup,
    Main,
}

fn opening(session: bool, finished_before: bool, welcomed: bool, onboarded: bool) -> Opening {
    if session && welcome_due(finished_before, welcomed) {
        Opening::Welcome
    } else if onboarded {
        Opening::Main
    } else if session {
        Opening::Setup
    } else {
        Opening::Intro
    }
}

fn welcome_due(finished_before: bool, welcomed: bool) -> bool {
    finished_before && !welcomed
}

fn finished_in_zeron_app() -> bool {
    engine::data_dir()
        .and_then(|dir| std::fs::read(dir.join("ui-settings.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|settings| settings["onboardingCompleted"].as_bool() == Some(true))
}

const LOAD_BUDGET: Duration = Duration::from_secs(5);

fn script_limits() -> zgx_script::Limits {
    zgx_script::Limits { memory: Some(1 << 30), load: Some(LOAD_BUDGET), ..zgx_script::Limits::app_budgets() }
}

/// A plugin's VM: the app's budgets, in a heap of its own that counts what
/// its states hold, so one plugin's runaway allocation stops it alone.
pub(crate) fn plugin_limits() -> zgx_script::Limits {
    zgx_script::Limits { memory: Some(32 << 20), count_state: true, ..script_limits() }
}

fn script_host(cx: &mut WindowContext, entry: &str) -> ScriptHost {
    script_host_at(cx, ui_dir().join(entry), entry)
}

fn script_host_at(cx: &mut WindowContext, path: PathBuf, entry: &str) -> ScriptHost {
    let lent = path.clone();
    let host = plugins::lend_design_system(
        ui_host(&cx.ui.runtime, path).app_id(APP_ID).large_heap_goal(150).limits(script_limits()),
        &lent,
    );
    errors::attach_host(&host, entry);
    zgx_run::install_fetcher(&host);
    host.window_chrome(
        cx.window_info.titlebar_area.clone(),
        cx.window_info.controls.clone(),
    );
    host.window_zoom(&cx.ui);
    host.window_size(cx.viewport.clone());
    {
        let transition = cx.full_screen_transition.clone();
        host.window_full_screen(cx.window_info.fullscreen.clone(), move || {
            transition.get().map(|transition| match transition {
                zgx_desktop::FullScreenTransition::Entering(duration) => (true, duration.as_secs_f64()),
                zgx_desktop::FullScreenTransition::Leaving(duration) => (false, duration.as_secs_f64()),
            })
        });
    }
    host.shared("platform", std::env::consts::OS);
    if let Ok(step) = std::env::var("ZERON_ZGX_STEP") {
        host.shared("onboarding.start", step.as_str());
    }
    if WELCOME.load(std::sync::atomic::Ordering::Relaxed) {
        host.shared("onboarding.welcome", true);
    }
    if std::env::var_os("ZERON_ZGX_REPLAY").is_some() {
        host.shared("onboarding.replay", true);
    }
    if std::env::var("ZERON_ZGX_TRACE_TRANSCRIPT").is_ok_and(|v| v == "1") {
        host.shared("trace.transcript", true);
    }
    desktop_blur::install(cx, &host);
    let window = cx.window.clone();
    host.action("close", move |_| window.close());
    let window = cx.window.clone();
    host.action("window.full_screen", move |on| window.set_fullscreen(matches!(on, Value::Bool(true))));
    let windows = cx.windows.clone();
    host.action("app.relaunch", move |_| relaunch::ask(|| windows.quit()));
    let (window, windows) = (cx.window.clone(), cx.windows.clone());
    let left = std::cell::Cell::new(false);
    host.action("app.open_main", move |_| {
        if left.replace(true) {
            return;
        }
        WELCOME.store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(path) = onboarded_marker() {
            let _ = path.parent().map(std::fs::create_dir_all);
            if let Err(error) = std::fs::write(&path, b"") {
                eprintln!("zeron-zgx: setup's end wasn't remembered: {error}");
            }
        }
        if let Some(path) = welcomed_marker() {
            let _ = path.parent().map(std::fs::create_dir_all);
            if let Err(error) = std::fs::write(&path, b"") {
                eprintln!("zeron-zgx: the welcome wasn't remembered: {error}");
            }
        }
        windows.open(main_window(), move |cx| open_main(cx, false));
        window.close();
    });
    let (window, windows) = (cx.window.clone(), cx.windows.clone());
    let left = std::cell::Cell::new(false);
    host.action("app.onboard", move |_| {
        if left.replace(true) {
            return;
        }
        WELCOME.store(false, std::sync::atomic::Ordering::Relaxed);
        windows.open(onboarding_window(), move |cx| open(cx, "app.luau", false));
        window.close();
    });
    host.action("open_url", |url| {
        if plugins::preview::current().is_some() {
            plugins::host_bar::links_need_keeping();
            return;
        }
        if let Value::Str(url) = url
            && (url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:"))
            && !url.chars().any(char::is_control)
            && let Err(error) = open::that_detached(&*url)
        {
            eprintln!("zeron-zgx: the browser didn't open: {error}");
        }
    });
    let selection = host.shared("selection", Value::Nil);
    let ui = cx.ui.downgrade();
    host.action("read_selection", move |_| {
        if let Some(ui) = ui.upgrade() {
            selection.set(selected(&ui));
        }
    });
    let ui = cx.ui.downgrade();
    host.action("clear_selection", move |_| {
        if let Some(ui) = ui.upgrade() {
            ui.clear_text_selection();
        }
    });
    let window = cx.window.clone();
    host.action("appearance", move |value| {
        set_appearance(
            &window,
            match value {
                Value::Bool(dark) => Some(dark),
                _ => None,
            },
        )
    });
    transparency::install(cx, &host);
    math::install(&host);
    mermaid::install(&host);
    haptics::install(&host);
    if entry != "intro.luau" {
        auth::install(cx, &host);
        agents::install(&host);
        mcp::install(&host);
        acp_registry::install(cx, &host);
        github::install(cx, &host);
        cloud::install(cx, &host);
        sessions::install(cx, &host);
        updates::install(&host);
        projects::install(&host);
        files::install(cx, &host);
        completion::install(&host);
        tool_details::install(&host);
        appshots::install(cx, &host);
        terminal::install(cx, &host);
        session_home::install(&host);
        engine_update::install(cx, &host);
        chat::install(cx, &host);
        dictation::install(cx, &host);
        visuals::install(cx, &host);
        settings::install(cx, &host);
        fonts::install(&host);
        about::install(cx, &host);
        links::install(&host);
        themes::install(cx, &host);
    }
    host
}

fn selected(ui: &Ui) -> Value {
    if !ui.has_text_selection() {
        return Value::Nil;
    }
    let text = ui.selected_text();
    let mut lines: Vec<Rect> = Vec::new();
    if let Some((anchor, focus)) = ui.text_selection() {
        let scene = ui.scene.borrow();
        for node in [anchor.node, focus.node] {
            if !scene.contains(node) {
                continue;
            }
            let at = scene.bounds(node);
            if let Some(highlight) = scene.text_highlight(node) {
                lines.extend(highlight.rects.iter().map(|r| Rect {
                    x: at.x + r.x,
                    y: at.y + r.y,
                    ..*r
                }));
            }
        }
    }
    let line = |r: &Rect| {
        let n = |v: f32| Value::from(f64::from(v));
        Value::record([
            ("x", n(r.x)),
            ("y", n(r.y)),
            ("w", n(r.width)),
            ("h", n(r.height)),
        ])
    };
    let mut fields = vec![("text", Value::from(text.as_str()))];
    if let Some(top) = lines.iter().min_by(|a, b| a.y.total_cmp(&b.y)) {
        fields.push(("top", line(top)));
    }
    if let Some(bottom) = lines.iter().max_by(|a, b| a.y.total_cmp(&b.y)) {
        fields.push(("bottom", line(bottom)));
    }
    Value::record(fields)
}

#[cfg(target_os = "macos")]
fn set_appearance(_window: &zgx_desktop::WindowHandle, dark: Option<bool>) {
    use objc2::{class, msg_send, runtime::AnyObject};
    use objc2_foundation::NSString;
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let appearance: *mut AnyObject = match dark {
            Some(dark) => {
                let name = NSString::from_str(if dark {
                    "NSAppearanceNameDarkAqua"
                } else {
                    "NSAppearanceNameAqua"
                });
                msg_send![class!(NSAppearance), appearanceNamed: &*name]
            }
            None => std::ptr::null_mut(),
        };
        let _: () = msg_send![app, setAppearance: appearance];
    }
}

#[cfg(not(target_os = "macos"))]
fn set_appearance(window: &zgx_desktop::WindowHandle, dark: Option<bool>) {
    use zgx::theme::Appearance;
    window.set_theme(dark.map(|dark| if dark { Appearance::Dark } else { Appearance::Light }));
}

fn selection_platform(cx: &mut WindowContext, host: &ScriptHost) -> Rc<RefCell<Option<PlatformService>>> {
    let platform: Rc<RefCell<Option<PlatformService>>> = Rc::default();
    let (ui, service) = (cx.ui.downgrade(), platform.clone());
    host.action("copy_selection", move |_| {
        if let (Some(ui), Some(service)) = (ui.upgrade(), &*service.borrow()) {
            service.0.set_clipboard_rich_text(ui.selected_text(), ui.selected_html());
        }
    });
    let (ui, service) = (cx.ui.downgrade(), platform.clone());
    host.action("look_up_selection", move |_| {
        if let (Some(ui), Some(service)) = (ui.upgrade(), &*service.borrow()) {
            ui.look_up_selection(service);
        }
    });
    let ui = cx.ui.downgrade();
    host.action("select_all", move |_| {
        if let Some(ui) = ui.upgrade()
            && let Some((anchor, _)) = ui.text_selection()
        {
            ui.select_all_text(anchor.node);
        }
    });
    platform
}

fn serve(cx: &mut WindowContext, host: ScriptHost, entry: &str, inspect: bool) -> zgx::compose::ViewHandle {
    serve_with(cx, host, entry, inspect, None, menu_bar::Role::Bar)
}

fn serve_sheet(cx: &mut WindowContext, host: ScriptHost, entry: &str, inspect: bool) -> zgx::compose::ViewHandle {
    serve_with(cx, host, entry, inspect, None, menu_bar::Role::Sheet)
}

fn serve_with(
    cx: &mut WindowContext,
    host: ScriptHost,
    entry: &str,
    inspect: bool,
    chrome: Option<zgx::compose::View>,
    role: menu_bar::Role,
) -> zgx::compose::ViewHandle {
    let _ = host.reload();
    cx.tasks.spawn(host.watch(Duration::from_millis(250)));
    if inspect {
        zgx_script::inspect::prepare();
    }
    #[cfg(target_os = "macos")]
    cx.ui.input.set_drag_threshold(6.);
    let platform = selection_platform(cx, &host);
    editor_menu::install(&host, cx.ui.downgrade(), platform.clone());
    images::install(&host, platform.clone());
    pasted::install(&host, platform.clone());
    favicons::install(&host);
    previews::install(&host);
    let looks_up = host.shared("looks_up", false);
    let view = host.view();
    let handle = cx.render(component(move |cx| {
        let found = cx.try_service::<PlatformService>().map(|p| (*p).clone());
        looks_up.set(Value::from(found.as_ref().is_some_and(|p| p.0.looks_up())));
        *platform.borrow_mut() = found;
        match chrome {
            Some(chrome) => plugins::host_bar::compose(chrome, view),
            None => view,
        }
    }));
    let devtools = if inspect {
        let session = zgx_script::inspect::Session::new(
            &cx.ui,
            handle.clone(),
            &host,
            Some(cx.inspector.clone()),
        );
        let tasks = cx.tasks.clone();
        match zgx_script::inspect::serve(session, entry, move |task| tasks.spawn(task)) {
            Ok(server) => {
                eprintln!("zeron-zgx: devtools for {entry} at {}", server.path().display());
                Some(server)
            }
            Err(error) => {
                eprintln!("zeron-zgx: devtools: {error}");
                None
            }
        }
    } else {
        None
    };
    let commands = serve_commands(cx, &host, role);
    let reloading: Rc<RefCell<Option<ScriptHost>>> = Rc::new(RefCell::new(Some(host.clone())));
    let (slot, tasks) = (reloading.clone(), cx.tasks.clone());
    host.action("app.reload_interface", move |_| {
        let slot = slot.clone();
        tasks.spawn(async move {
            let host = slot.borrow().clone();
            if let Some(host) = host
                && let Err(error) = host.reload()
            {
                eprintln!("zeron-zgx: reload interface: {error}");
            }
        });
    });
    let (slot, tasks) = (reloading.clone(), cx.tasks.clone());
    host.action("app.run_menu_command", move |id| {
        let Value::Str(id) = id else { return };
        let slot = slot.clone();
        tasks.spawn(async move {
            let host = slot.borrow().clone();
            if let Some(host) = host {
                run_menu_command(&host, &id);
            }
        });
    });
    let corner = cfg!(windows).then(|| {
        let info = &cx.window_info;
        let (radius, fullscreen, bounds) = (info.corner_radius.clone(), info.fullscreen.clone(), info.bounds.clone());
        let told = host.shared("window.corner_radius", Value::Nil);
        cx.ui.runtime.effect(move || {
            let square = fullscreen.get() || bounds.with(fills_work_area);
            told.set(Value::from(if square { 0. } else { radius.get() }));
        })
    });
    let keep = RefCell::new(Some((host, devtools, commands, corner)));
    cx.on_closed(move || {
        reloading.borrow_mut().take();
        if let Some((host, devtools, commands, corner)) = keep.borrow_mut().take() {
            host.shared("app.closing", Value::Bool(false))
                .set(Value::Bool(true));
            host.save();
            drop(devtools);
            drop(commands);
            drop(corner);
        }
    });
    handle
}

#[cfg(windows)]
fn fills_work_area(bounds: &zgx_desktop::WindowBounds) -> bool {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    };
    let Some((x, y)) = bounds.position else { return false };
    let (w, h) = (bounds.size.0 as i32, bounds.size.1 as i32);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let found = unsafe { GetMonitorInfoW(MonitorFromPoint(POINT { x: x + w / 2, y: y + h / 2 }, MONITOR_DEFAULTTONEAREST), &mut info) } != 0;
    let work = info.rcWork;
    found && ((work.right - work.left) - w).abs() <= 1 && ((work.bottom - work.top) - h).abs() <= 1
}
#[cfg(not(windows))]
fn fills_work_area(_bounds: &zgx_desktop::WindowBounds) -> bool {
    false
}

fn serve_commands(cx: &mut WindowContext, host: &ScriptHost, role: menu_bar::Role) -> (menu_bar::Served, Option<zgx::reactive::Effect>) {
    let preview = cx.ui.runtime.signal(plugins::preview::current());
    let heard = preview.clone();
    plugins::preview::on_change(move |now| {
        heard.set(now.cloned());
    });
    let listing = (role == menu_bar::Role::Bar).then(|| {
        let listed = host.shared("app.menu_commands", Value::List(zgx_script::Slice::from([])));
        let (commands, reserved, from, preview) = (host.commands(), host.reserved_keys(), host.clone(), preview.clone());
        cx.ui.runtime.effect(move || {
            let commands = commands.get();
            let reserved = reserved.get();
            let bar = preview.with(|preview| menu_bar::Bar::of(&commands, &reserved, &from.dropped_shortcuts(), preview.as_ref()));
            listed.set(palette_commands(&bar.menus, &commands));
        })
    });
    let served = menu_bar::of(&cx.windows).serve(&cx.ui.runtime, host, preview, role);
    let run = host.clone();
    cx.on_menu_action(move |action| {
        if action.0.starts_with(menu_bar::HOST_COMMANDS) {
            plugins::host_command(&action.0);
            return;
        }
        if role == menu_bar::Role::Sheet {
            return;
        }
        if !run.run_command(&action.0) {
            eprintln!("zeron-zgx: menus: {} chosen, but no command of this window runs it", action.0);
        }
    });
    (served, listing)
}

fn palette_commands(bar: &[zgx_desktop::AppMenu], all: &[zgx_script::Command]) -> Value {
    fn walk(menu: &str, entries: &[zgx_desktop::AppMenuEntry], all: &[zgx_script::Command], out: &mut Vec<Value>) {
        for entry in entries {
            match entry {
                zgx_desktop::AppMenuEntry::Item { label, action, accelerator, .. } if action.0 != plugins::KEEP_TEMPLATE => {
                    let key = accelerator.as_ref().and_then(|_| match all.iter().find(|c| c.id == action.0) {
                        Some(command) => command.key.clone(),
                        None => (action.0 == plugins::USE_ZERON_TEMPLATE).then(|| menu_bar::DEFAULT_INTERFACE_KEY.to_string()),
                    });
                    let mut fields = vec![("id", Value::from(action.0.as_str())), ("title", Value::from(label.as_str())), ("menu", Value::from(menu))];
                    if let Some(key) = key {
                        fields.push(("key", Value::from(key.as_str())));
                    }
                    out.push(Value::record(fields));
                }
                zgx_desktop::AppMenuEntry::Submenu(sub) => walk(&sub.label, &sub.entries, all, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for menu in bar {
        walk(&menu.label, &menu.entries, all, &mut out);
    }
    Value::List(out.into())
}

fn run_menu_command(host: &ScriptHost, id: &str) {
    if id.starts_with(menu_bar::HOST_COMMANDS) {
        if id == plugins::USE_ZERON_TEMPLATE {
            plugins::host_command(id);
        }
        return;
    }
    host.run_command(id);
}

/// Which zgx.json said a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaidBy {
    /// A bundle's, checked against its manifest as it was read.
    Bundle,
    /// A folder's (a checkout's, or an install without a bundle), as it is.
    Folder,
}

/// The bundle the scripts in `ui` are read from, if they are a bundle's
/// (as `ui_host` reads them).
fn bundle_of<'a>(
    bundle: Option<&'a zgx_script::app_bundle::Opened>,
    ui: &Path,
) -> Option<&'a zgx_script::app_bundle::Opened> {
    bundle.filter(|bundle| ui.starts_with(&bundle.ui))
}

/// The bundle this executable was installed with, where its interface is
/// the build's checked bytecode: which runs from the bundle's folder alone,
/// never from a copy (`.live`), and has no source to lay a template over.
/// None where it is source, as in an install without a bundle: the modules
/// and the version are `bundle`'s, and the interface is a folder.
pub(crate) fn checked_ui() -> Option<&'static zgx_script::app_bundle::Opened> {
    bundle().filter(|bundle| bundle.kind() == zgx_script::app_bundle::Ui::Bytecode)
}

/// The window `name` of the zgx.json of the scripts in `ui`, and which said
/// it: through `bundle`'s checked files where the scripts are a bundle's,
/// so a zgx.json changed since the build is refused, as a script is.
fn window_said(
    bundle: Option<&zgx_script::app_bundle::Opened>,
    ui: &Path,
    name: &str,
) -> Result<(WindowOptions, SaidBy), String> {
    match bundle_of(bundle, ui) {
        Some(bundle) => {
            let (options, _) = zgx_run::window_options_in(bundle, Some(name))?;
            Ok((options, SaidBy::Bundle))
        }
        None => {
            let (options, _) = zgx_run::window_options(&ui.join("app.luau"), Some(name))?;
            Ok((options, SaidBy::Folder))
        }
    }
}

fn window_of(name: &str) -> WindowOptions {
    match window_in(checked_ui(), &ui_dir(), name) {
        Ok((options, None)) => options,
        Ok((options, Some(why))) => {
            eprintln!("zeron-zgx: its windows: {why}; they open as Zeron builds them");
            let _ = WINDOWS_WRONG.set(why);
            options
        }
        Err(why) => {
            eprintln!("zeron-zgx: its windows: {why}");
            std::process::exit(1);
        }
    }
}

fn window_in(
    bundle: Option<&zgx_script::app_bundle::Opened>,
    ui: &Path,
    name: &str,
) -> Result<(WindowOptions, Option<String>), String> {
    match window_said(bundle, ui, name) {
        Ok((options, _)) => Ok((options, None)),
        Err(why) if bundle_of(bundle, ui).is_some() => Err(why),
        Err(why) => Ok((window_built(name), Some(why))),
    }
}

static WINDOWS_WRONG: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn window_built(name: &str) -> WindowOptions {
    match name {
        "intro" => WindowOptions {
            title: "Zeron".into(),
            transparent: true,
            decorations: false,
            resizable: false,
            covers_display: true,
            level: zgx_desktop::WindowLevel::AlwaysOnTop,
            shadow: false,
            ..Default::default()
        },
        "onboarding" => WindowOptions {
            resizable: false,
            ..zeron_window(ONBOARDING_SIZE.0, ONBOARDING_SIZE.1)
        },
        "gallery" => WindowOptions {
            min_size: Some((900., 560.)),
            frame_autosave: Some("zeron-zgx-gallery".into()),
            ..zeron_window(1240., 820.)
        },
        _ => WindowOptions {
            min_size: Some((760., 500.)),
            frame_autosave: Some("zeron-zgx-main".into()),
            ..zeron_window(1240., 820.)
        },
    }
}

fn intro_window() -> WindowOptions {
    window_of("intro")
}

fn zeron_glass() -> Glass {
    Glass::new(GlassMaterial::UnderWindowBackground).plain()
}

fn zeron_window(width: f64, height: f64) -> WindowOptions {
    WindowOptions {
        title: "Zeron".into(),
        width,
        height,
        decorations: cfg!(target_os = "macos"),
        titlebar: Titlebar::Inset,
        glass: Some(zeron_glass()),
        caption_height: Some(38.),
        ..Default::default()
    }
}

fn onboarding_window() -> WindowOptions {
    window_of("onboarding")
}

fn main_window() -> WindowOptions {
    placed(window_of("main"))
}

fn placed(mut options: WindowOptions) -> WindowOptions {
    let Some(frame) = std::env::var("ZERON_ZGX_FRAME").ok() else {
        return options;
    };
    let n: Vec<f64> = frame.split(',').filter_map(|v| v.trim().parse().ok()).collect();
    if let [x, y, w, h, scale] = n[..] {
        options.width = w / scale.max(1.);
        options.height = h / scale.max(1.);
        options.frame_autosave = None;
        options.bounds = Some(WindowBounds {
            position: Some((x as i32, y as i32)),
            size: (w as u32, h as u32),
        });
    }
    options
}

fn gallery_window() -> WindowOptions {
    window_of("gallery")
}

fn ui_dir() -> PathBuf {
    match dev::smoke_switch("ZERON_ZGX_UI") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => bundled_ui().unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui")),
    }
}

fn bundled_ui() -> Option<PathBuf> {
    static BUNDLED: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            if let Some(bundle) = bundle() {
                return Some(bundle.ui.clone());
            }
            let exe = std::env::current_exe().ok()?;
            let dir = exe.parent()?;
            let ui = if cfg!(target_os = "macos") {
                dir.parent()?.join("Resources").join("ui")
            } else if cfg!(windows) {
                windows_version_files(dir)?.join("ui")
            } else {
                dir.join("ui")
            };
            ui.join("app.luau").is_file().then_some(ui)
        })
        .clone()
}

pub(crate) fn bundle() -> Option<&'static zgx_script::app_bundle::Opened> {
    static BUNDLE: std::sync::OnceLock<Option<zgx_script::app_bundle::Opened>> = std::sync::OnceLock::new();
    BUNDLE
        .get_or_init(|| {
            let root = bundle_root()?;
            match zgx_script::app_bundle::open(&root) {
                Ok(opened) => {
                    if std::env::var_os("ZGX_BUNDLE_TIMING").is_some() {
                        eprintln!(
                            "zeron-zgx: bundle checked in {:.2} ms",
                            opened.checked_in.as_secs_f64() * 1e3
                        );
                    }
                    Some(opened)
                }
                Err(why) => {
                    eprintln!("zeron-zgx: {why}");
                    std::process::exit(1);
                }
            }
        })
        .as_ref()
}

fn bundle_root() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let root = if cfg!(target_os = "macos") { dir.parent()?.join("Resources") } else { dir.to_path_buf() };
    zgx_script::app_bundle::is_bundle(&root).then_some(root)
}

pub(crate) fn ui_host(runtime: &zgx::reactive::Runtime, path: PathBuf) -> ScriptHost {
    match checked_ui().and_then(|bundle| Some((bundle, bundle.files()?))) {
        Some((bundle, files)) if path.starts_with(&bundle.ui) => {
            let entry = path.strip_prefix(&bundle.ui).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            ScriptHost::from_files(
                runtime,
                files,
                &entry,
                zgx_script::Code::VerifiedBytecode,
            )
        }
        _ => ScriptHost::new(runtime, path),
    }
}

fn windows_version_files(dir: &std::path::Path) -> Option<PathBuf> {
    #[cfg(windows)]
    return Some(zeron_update::windows::version_files(dir, about::app_version()));
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

fn fonts() -> impl Iterator<Item = Result<FontData, Box<dyn std::error::Error>>> {
    [
        &include_bytes!("../fonts/Geist.ttf")[..],
        include_bytes!("../fonts/Geist-Italic.ttf"),
        include_bytes!("../fonts/Geist-Medium.ttf"),
        include_bytes!("../fonts/Geist-SemiBold.ttf"),
        include_bytes!("../fonts/Geist-Bold.ttf"),
        include_bytes!("../fonts/GeistMono.ttf"),
        include_bytes!("../fonts/GeistMono-Medium.ttf"),
        include_bytes!("../fonts/InstrumentSerif-Regular.ttf"),
        include_bytes!("../fonts/InstrumentSerif-Italic.ttf"),
    ]
    .into_iter()
    .map(|bytes| FontData::new(Arc::<[u8]>::from(bytes)).map_err(Into::into))
}

#[cfg(test)]
mod window_tests {
    use super::*;
    /// Zeron's windows as `ui/zgx.json` says them are the windows it builds
    /// in Rust (`window_built`), field by field (what `WindowOptions`
    /// prints), on the platform this runs on: the same options, so the same
    /// native calls.
    #[test]
    fn zgx_json_says_the_windows_zeron_built() {
        for name in ["intro", "onboarding", "main", "gallery"] {
            let (said, wrong) = window_in(None, &ui_dir(), name).unwrap();
            // (Read, not fallen back to.)
            assert_eq!(wrong, None);
            assert_eq!(format!("{said:?}"), format!("{:?}", window_built(name)), "{name}");
        }
    }

    /// A folder's zgx.json cut short, naming no such window, or gone opens
    /// Zeron's windows as it builds them, and says why.
    #[test]
    fn a_zgx_json_that_cant_be_used_opens_the_windows_zeron_builds() {
        let dir = std::env::temp_dir().join(format!("zeron-windows-wrong-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.luau"), "return ui.text('x')").unwrap();
        for wrong in [Some("{ \"named_windows\": { \"main\": {"), Some("{}"), None] {
            match wrong {
                Some(text) => std::fs::write(dir.join("zgx.json"), text).unwrap(),
                None => std::fs::remove_file(dir.join("zgx.json")).unwrap(),
            }
            for name in ["intro", "onboarding", "main", "gallery"] {
                let (options, why) = window_in(None, &dir, name).unwrap();
                assert!(why.is_some(), "{wrong:?} {name}");
                assert_eq!(format!("{options:?}"), format!("{:?}", window_built(name)), "{wrong:?} {name}");
            }
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod window_source_tests {
    use super::*;
    /// A bundle's windows come from its checked files and a folder's from
    /// the folder: told by what each does with a zgx.json changed on the
    /// disk after the build, as well as by what `window_said` says ran.
    #[test]
    fn a_bundles_windows_are_read_checked_and_a_folders_as_they_are() {
        let dir = std::env::temp_dir().join(format!("zeron-window-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = dir.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("app.luau"), "return ui.text(\"x\")").unwrap();
        let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui").join("zgx.json");
        std::fs::copy(&ours, app.join("zgx.json")).unwrap();
        let out = dir.join("bundle");
        let options = zgx_script::app_bundle::Options {
            out: Some(out.clone()),
            ..Default::default()
        };
        zgx_script::app_bundle::write(&app, &options).unwrap();
        let bundle = zgx_script::app_bundle::open(&out).unwrap();

        let (checked, said) = window_said(Some(&bundle), &bundle.ui, "main").unwrap();
        assert_eq!((said, checked.min_size), (SaidBy::Bundle, Some((760., 500.))));
        // A folder that isn't the bundle's, with a bundle beside it.
        let (_, said) = window_said(Some(&bundle), &app, "main").unwrap();
        assert_eq!(said, SaidBy::Folder);
        assert_eq!(window_said(None, &app, "main").unwrap().1, SaidBy::Folder);

        // Changed since the build: the checked read refuses it, where a
        // plain read of the same folder takes it.
        let on_disk = bundle.ui.join("zgx.json");
        let altered = std::fs::read_to_string(&on_disk).unwrap().replace("760", "10");
        std::fs::write(&on_disk, altered).unwrap();
        let refused = window_said(Some(&bundle), &bundle.ui, "main").unwrap_err();
        assert!(refused.contains("isn't the file its bundle's manifest names"), "{refused}");
        // (And Zeron's own windows don't stand in for a bundle's.)
        assert_eq!(window_in(Some(&bundle), &bundle.ui, "main").unwrap_err(), refused);
        let (taken, said) = window_said(None, &bundle.ui, "main").unwrap();
        assert_eq!((said, taken.min_size), (SaidBy::Folder, Some((10., 500.))));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Of a bundle whose interface is source, the windows are its folder's:
    /// read from it, an edit and all, and Zeron's own where it can't be used.
    #[test]
    fn a_source_bundles_windows_are_its_folders() {
        use zgx_script::app_bundle::{Options, Ui, open, write};
        let dir = std::env::temp_dir().join(format!("zeron-windows-source-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let app = dir.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("app.luau"), "return ui.text('x')").unwrap();
        std::fs::copy(ui_dir().join("zgx.json"), app.join("zgx.json")).unwrap();
        let out = dir.join("out");
        write(&app, &Options { out: Some(out.clone()), ui: Ui::Source, ..Default::default() }).unwrap();
        let bundle = open(&out).unwrap();
        assert!(bundle.kind() == Ui::Source && bundle.files().is_none());
        // `checked_ui`'s rule: its windows aren't asked of the bundle.
        let checked = Some(&bundle).filter(|bundle| bundle.kind() == Ui::Bytecode);
        let main = || window_in(checked, &bundle.ui, "main").unwrap();
        assert_eq!((main().0.min_size, main().1), (Some((760., 500.)), None));
        let config = bundle.ui.join("zgx.json");
        let edited = std::fs::read_to_string(&config).unwrap().replace("760", "700");
        std::fs::write(&config, edited).unwrap();
        assert_eq!((main().0.min_size, main().1), (Some((700., 500.)), None));
        std::fs::write(&config, "{").unwrap();
        assert_eq!(main().0.min_size, Some((760., 500.)));
        assert!(main().1.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod glass_tests {
    #[test]
    fn the_window_s_glass_is_plain_everywhere() {
        let glass = super::zeron_glass();
        assert_eq!(glass.material, super::GlassMaterial::UnderWindowBackground);
        assert!(glass.plain);
    }
}

#[cfg(test)]
mod welcome_tests {
    #[test]
    fn the_welcome_is_for_who_had_finished_setup_and_only_once() {
        assert!(super::welcome_due(true, false));
        assert!(!super::welcome_due(true, true));
        assert!(!super::welcome_due(false, false));
    }

    #[test]
    fn setup_finished_without_an_account_opens_the_main_window() {
        use super::{Opening, opening};
        assert_eq!(opening(false, false, false, true), Opening::Main);
        assert_eq!(opening(false, false, false, false), Opening::Intro);
        assert_eq!(opening(true, false, false, true), Opening::Main);
        assert_eq!(opening(true, false, false, false), Opening::Setup);
        assert_eq!(opening(true, true, false, true), Opening::Welcome);
        assert_eq!(opening(true, true, true, true), Opening::Main);
    }
}
