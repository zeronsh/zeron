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
mod heavier_text;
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

use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use intro_handoff::Handoff;
use zgx::{compose::component, platform::PlatformService, reactive::Signal, scene::Rect, widgets::Ui};
use zgx_desktop::{
    Application, FontData, Glass, GlassMaterial, Titlebar, WindowBounds, WindowContext,
    WindowHandle, WindowLevel, WindowOptions,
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

// The intro, setup and main windows replace each other. A prepared setup
// window stays hidden until the intro hands it the screen.
#[cfg(target_os = "macos")]
thread_local! {
    static REOPEN: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

#[cfg(target_os = "macos")]
fn reopen_target(window: &WindowHandle) {
    let window = window.clone();
    REOPEN.set(Some(Box::new(move || {
        window.set_minimized(false);
        window.request_focus();
    })));
}

fn application_event(event: zgx_desktop::ApplicationEvent) {
    use zgx_desktop::ApplicationEvent;
    match event {
        ApplicationEvent::OpenUrls(urls) => {
            for url in urls {
                links::open(&url);
            }
        }
        ApplicationEvent::Reopen => {
            #[cfg(target_os = "macos")]
            REOPEN.with_borrow(|target| {
                if let Some(restore) = target {
                    restore();
                }
            });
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
    zeron_update::set_app_version(about::APP_VERSION);
    #[cfg(feature = "beta")]
    zeron_update::set_app_follows_channels();
    if is_verify_package_command(&argv) {
        return verify_packaged_resources();
    }
    // On Windows this app's engine is a whole Zeron `zeron.exe`, in this
    // version's folder (scripts/package-windows.ps1), which an older updater
    // may not have brought: bring it in first (src/windows_install.rs), then
    // cache the single verified version directory for both engine and UI,
    // skipping verification altogether for metadata-only CLI invocations.
    #[cfg(all(windows, feature = "beta"))]
    {
        let verified_version_dir = windows_install::complete_if_needed(&argv)?;
        if !is_metadata_cli_command(&argv) {
            cache_windows_verified_version_dir(verified_version_dir);
            if let Some(engine) = windows_engine_path() {
                zeron_launch::set_full_app_engine(engine);
            }
        }
    }
    if cfg!(feature = "beta") || !dev_launch(&argv[1..]) {
        match zeron_cli::run(about::APP_VERSION, zeron_cli::Engines::Helper) {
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
    // A packaged release runs from its bundled `ui/` folder (never the build
    // runner's `CARGO_MANIFEST_DIR`). If the folder is missing — e.g. a
    // standalone Windows `.exe` or `zeron.exe` launched straight from inside
    // an unextracted ZIP — stop cleanly instead of opening a broken window on
    // a non-existent CI path.
    #[cfg(all(feature = "beta", not(test)))]
    if bundled_ui().is_none() {
        let message = missing_bundled_ui_message();
        #[cfg(windows)]
        windows_install::show_missing_files(&message);
        return Err(message.into());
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

    heavier_text::start(zgx_script::app_data_dir(APP_ID).map(|dir| dir.join("script-state").join("app.luau")).as_deref());
    let mut application = Application::new();
    for font in fonts() {
        application = application.font(font?);
    }
    if cfg!(feature = "beta") {
        application = application
            .application_id("sh.zeron.app")?
            .on_application_event(|event, _| application_event(event));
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

fn resolve_main_entry(prepared: plugins::PreparedLive, ui: &std::path::Path) -> plugins::PreparedLive {
    if prepared.uses_live && std::fs::symlink_metadata(&prepared.entry).is_ok_and(|m| m.is_file()) {
        prepared
    } else {
        if prepared.uses_live {
            plugins::reset_live_fallback();
        }
        plugins::PreparedLive {
            entry: ui.join("app.luau"),
            uses_live: false,
        }
    }
}

/// Only watch script/theme files from `ScriptHost::watch` in development builds.
/// Packaged (`--features beta`) builds load immutable bundled `ui/` and
/// `.loaded/` plugin snapshots, and already trigger explicit `host.reload()`
/// calls for template changes (`plugins::Bridge::looked`) and plugin updates
/// (`plugins::Bridge::apply`). Running `ScriptHost::watch` in packaged builds
/// keeps an idle file-watcher thread on read-only paths and fires spurious
/// ENOENT reloads whenever old `.loaded/<plugin>/<hash>` snapshots or temp
/// install directories are cleaned up.
const fn should_watch_script_files() -> bool {
    !cfg!(feature = "beta")
}

fn dev_launch(args: &[String]) -> bool {
    args.iter().all(|arg| {
        matches!(arg.as_str(), "intro" | "onboarding" | "main" | "gallery" | "--inspect" | "--zeron-template" | "--safe-mode")
            || (arg.starts_with("fixture=") && arg.ends_with(".luau"))
    })
}

fn compile_ahead(screen: &Screen) {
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
    #[cfg(target_os = "macos")]
    reopen_target(&cx.window);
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
    #[cfg(target_os = "macos")]
    reopen_target(&cx.window);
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
    #[cfg(target_os = "macos")]
    reopen_target(&cx.window);
    if cfg!(feature = "beta") {
        let from = engine::data_dir().map(|dir| dir.join("ui-settings.json"));
        let state = zgx_script::app_data_dir(APP_ID).map(|dir| dir.join("script-state").join("app.luau"));
        carried_settings::carry(from.as_deref(), state.as_deref());
    }
    let live = plugins::prepare_live();
    let prepared = resolve_main_entry(live, &ui_dir());
    zgx::profile::mark("templates laid");
    let host = script_host_at(cx, prepared.entry, "app.luau");
    host.shared("window", "main");
    plugins::install(cx, &host, prepared.uses_live);
    let chrome = plugins::host_bar::view(cx, host.shared("zeron.locale", "en").signal());
    let floor = host.shared("toast_floor", 16.);
    let view = serve_with(cx, host, "app.luau", inspect, Some(chrome), menu_bar::Role::Bar);
    plugins::host_bar::follow(floor);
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

const LOAD_BUDGET: Duration = Duration::from_secs(30);
const CALL_BUDGET: Duration = Duration::from_secs(5);

#[cfg(target_pointer_width = "64")]
const PLUGIN_MEMORY_LIMIT: usize = 512 << 20;
#[cfg(not(target_pointer_width = "64"))]
const PLUGIN_MEMORY_LIMIT: usize = 256 << 20;

pub(crate) fn script_limits() -> zgx_script::Limits {
    zgx_script::Limits { load: Some(LOAD_BUDGET), call: Some(CALL_BUDGET), ..Default::default() }
}

pub(crate) fn plugin_limits() -> zgx_script::Limits {
    zgx_script::Limits { memory: Some(PLUGIN_MEMORY_LIMIT), count_state: true, ..script_limits() }
}

fn script_host(cx: &mut WindowContext, entry: &str) -> ScriptHost {
    script_host_at(cx, ui_dir().join(entry), entry)
}

fn script_host_at(cx: &mut WindowContext, path: PathBuf, entry: &str) -> ScriptHost {
    let lent = path.clone();
    let host = plugins::lend_design_system(
        ScriptHost::new(&cx.ui.runtime, path).app_id(APP_ID).large_heap_goal(150).limits(script_limits()),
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
    heavier_text::install(cx, &host);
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
    if should_watch_script_files() {
        cx.tasks.spawn(host.watch(Duration::from_millis(250)));
    }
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
    let (slot, tasks, is_main_app) = (reloading.clone(), cx.tasks.clone(), entry == "app.luau");
    host.action("app.reload_interface", move |_| {
        let slot = slot.clone();
        tasks.spawn(async move {
            if is_main_app {
                plugins::prune_missing_entries();
            }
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
        let listed = host.shared("app.menu_commands", Value::List(zgx_script::List::from([])));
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
    if id.contains('/') && plugins::preview::current().is_some() {
        eprintln!("zeron-zgx: {id} waits until the template in preview is kept");
        return;
    }
    host.run_command(id);
}

fn intro_window() -> WindowOptions {
    WindowOptions {
        title: "Zeron".into(),
        transparent: true,
        decorations: false,
        resizable: false,
        covers_display: true,
        level: WindowLevel::AlwaysOnTop,
        shadow: false,
        ..Default::default()
    }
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
    WindowOptions {
        resizable: false,
        ..zeron_window(ONBOARDING_SIZE.0, ONBOARDING_SIZE.1)
    }
}

fn main_window() -> WindowOptions {
    placed(WindowOptions {
        min_size: Some((760., 500.)),
        frame_autosave: Some("zeron-zgx-main".into()),
        ..zeron_window(1240., 820.)
    })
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
    WindowOptions {
        min_size: Some((900., 560.)),
        frame_autosave: Some("zeron-zgx-gallery".into()),
        ..zeron_window(1240., 820.)
    }
}

fn ui_dir() -> PathBuf {
    match dev::smoke_switch("ZERON_ZGX_UI") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => bundled_ui().unwrap_or_else(fallback_ui_dir),
    }
}

fn fallback_ui_dir() -> PathBuf {
    // Packaged release builds never fall back to the build machine's
    // `CARGO_MANIFEST_DIR` (e.g. `D:\a\zeron\zeron\apps\zgx\ui`).
    #[cfg(all(feature = "beta", not(test)))]
    {
        #[cfg(windows)]
        if let Some(root) = windows_install_root() {
            return root.join("beta").join(about::APP_VERSION).join("ui");
        }
        #[cfg(not(windows))]
        if let Ok(exe) = std::env::current_exe() {
            let canonical = std::fs::canonicalize(&exe)
                .ok()
                .map(zeron_update::strip_verbatim_prefix);
            let installed_at = windows_installed_at_env();
            if let Some(first) = bundled_ui_candidates(
                Platform::CURRENT,
                &exe,
                canonical.as_deref(),
                installed_at.as_deref(),
                about::APP_VERSION,
            )
            .into_iter()
            .next()
            {
                return first;
            }
        }
        PathBuf::from("ui")
    }
    #[cfg(not(all(feature = "beta", not(test))))]
    {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui")
    }
}

/// Whether `plugins::builtin_dir()` points to a development source checkout
/// rather than a packaged desktop resource root (always `false` in shipped
/// `--features beta` builds).
pub(crate) fn is_dev_builtin_root() -> bool {
    !cfg!(feature = "beta")
        && (dev::smoke_switch("ZERON_ZGX_UI").is_some() || bundled_ui().is_none())
}

#[cfg(any(not(all(windows, feature = "beta")), test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    MacOs,
    Windows,
    Other,
}

#[cfg(any(not(all(windows, feature = "beta")), test))]
impl Platform {
    const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(windows) {
        Self::Windows
    } else {
        Self::Other
    };
}

/// Resolve the single Windows install root for `exe` (preferring
/// `canonical_exe` and validating `ZERON_INSTALLED_AT` for staged update
/// trials) so repair, engine selection, and UI discovery always agree on one
/// installation.
fn resolve_windows_root_for(
    exe: &std::path::Path,
    canonical_exe: Option<&std::path::Path>,
    windows_installed_at: Option<&std::ffi::OsStr>,
    version: &str,
) -> Option<PathBuf> {
    zeron_update::resolve_windows_install_root(exe, canonical_exe, windows_installed_at, Some(version))
}

/// Resolve the packaged Windows engine executable path from the single
/// resolved Windows install root (`<root>\beta\<version>\engine\zeron.exe`),
/// verifying `<root>\beta\<version>` (and its real `beta` parent) is complete.
#[cfg(test)]
fn resolve_windows_engine_for(
    exe: &std::path::Path,
    canonical_exe: Option<&std::path::Path>,
    windows_installed_at: Option<&std::ffi::OsStr>,
    version: &str,
) -> Option<PathBuf> {
    let root = resolve_windows_root_for(exe, canonical_exe, windows_installed_at, version)?;
    let version_dir = root.join("beta").join(version);
    zeron_update::windows_version_files_complete(&version_dir)
        .then(|| version_dir.join("engine").join("zeron.exe"))
}

/// Metadata-only CLI invocations (`--version`, `--help`, `help`) that clap
/// answers directly without needing the packaged engine helper or UI folder.
#[cfg(any(all(windows, feature = "beta"), test))]
pub(crate) fn is_metadata_cli_command(argv: &[String]) -> bool {
    matches!(
        argv.get(1).map(String::as_str),
        Some("--version" | "-V" | "--help" | "-h" | "help")
    )
}

#[cfg(all(windows, feature = "beta"))]
static WINDOWS_VERIFIED_VERSION_DIR: std::sync::OnceLock<Option<PathBuf>> =
    std::sync::OnceLock::new();

#[cfg(all(windows, feature = "beta"))]
fn cache_windows_verified_version_dir(verified: Option<PathBuf>) {
    let _ = WINDOWS_VERIFIED_VERSION_DIR.set(verified);
}

#[cfg(all(windows, feature = "beta"))]
fn windows_install_root() -> Option<PathBuf> {
    static ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let canonical = std::fs::canonicalize(&exe)
            .ok()
            .map(zeron_update::strip_verbatim_prefix);
        let installed_at = windows_installed_at_env();
        resolve_windows_root_for(
            &exe,
            canonical.as_deref(),
            installed_at.as_deref(),
            about::APP_VERSION,
        )
    })
    .clone()
}

#[cfg(all(windows, feature = "beta"))]
fn windows_verified_version_dir() -> Option<PathBuf> {
    WINDOWS_VERIFIED_VERSION_DIR
        .get_or_init(|| {
            let version_dir = windows_install_root()?.join("beta").join(about::APP_VERSION);
            zeron_update::windows_version_files_complete(&version_dir).then_some(version_dir)
        })
        .clone()
}

#[cfg(all(windows, feature = "beta"))]
fn windows_engine_path() -> Option<PathBuf> {
    windows_verified_version_dir().map(|version_dir| version_dir.join("engine").join("zeron.exe"))
}

#[cfg(any(not(all(windows, feature = "beta")), test))]
fn bundled_ui_candidates(
    platform: Platform,
    exe: &std::path::Path,
    canonical_exe: Option<&std::path::Path>,
    windows_installed_at: Option<&std::ffi::OsStr>,
    version: &str,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push = |candidate: PathBuf| {
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    };
    // When canonicalization succeeds, derive the resource root strictly from
    // the canonical executable so a launcher symlink cannot fall back to an
    // unrelated package beside the alias if the canonical package is damaged.
    let target_exe = canonical_exe.unwrap_or(exe);
    match platform {
        Platform::MacOs => {
            if let Some(ui) = target_exe
                .parent()
                .and_then(|d| d.parent())
                .map(|d| d.join("Resources").join("ui"))
            {
                push(ui);
            }
        }
        Platform::Windows => {
            if let Some(root) = resolve_windows_root_for(exe, canonical_exe, windows_installed_at, version) {
                push(root.join("beta").join(version).join("ui"));
            }
        }
        Platform::Other => {
            if let Some(dir) = target_exe.parent() {
                push(dir.join("ui"));
            }
        }
    }
    out
}

#[cfg(any(not(all(windows, feature = "beta")), test))]
fn resolve_bundled_ui_for(
    platform: Platform,
    exe: &std::path::Path,
    canonical_exe: Option<&std::path::Path>,
    windows_installed_at: Option<&std::ffi::OsStr>,
    version: &str,
) -> Option<PathBuf> {
    bundled_ui_candidates(platform, exe, canonical_exe, windows_installed_at, version)
        .into_iter()
        .find(|ui| match platform {
            Platform::Windows => ui
                .parent()
                .is_some_and(zeron_update::windows_version_files_complete),
            Platform::MacOs | Platform::Other => ui
                .parent()
                .is_some_and(zeron_update::packaged_resources_complete),
        })
}

/// The packaged scripts of the install this executable runs from, if any:
/// `Contents/Resources/ui` of a macOS bundle, `ui` beside it on Linux (the
/// tarball's, scripts/package-linux.sh), `beta\<version>\ui` beside it (or in
/// a verified staged update trial's `ZERON_INSTALLED_AT`) on Windows
/// (scripts/package-windows.ps1).
fn bundled_ui() -> Option<PathBuf> {
    static BUNDLED: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            #[cfg(all(windows, feature = "beta"))]
            {
                return windows_verified_version_dir().map(|version_dir| version_dir.join("ui"));
            }
            #[cfg(not(all(windows, feature = "beta")))]
            {
                let exe = std::env::current_exe().ok()?;
                let canonical = std::fs::canonicalize(&exe)
                    .ok()
                    .map(zeron_update::strip_verbatim_prefix);
                let installed_at = windows_installed_at_env();
                resolve_bundled_ui_for(
                    Platform::CURRENT,
                    &exe,
                    canonical.as_deref(),
                    installed_at.as_deref(),
                    about::APP_VERSION,
                )
            }
        })
        .clone()
}

fn windows_installed_at_env() -> Option<std::ffi::OsString> {
    #[cfg(windows)]
    return std::env::var_os(zeron_update::INSTALLED_AT_ENV);
    #[cfg(not(windows))]
    None
}

fn is_verify_package_command(argv: &[String]) -> bool {
    argv.len() == 2 && argv[1] == "--verify-package"
}

#[cfg(any(target_os = "linux", test))]
fn linux_engine_helper_valid(resource_root: &std::path::Path) -> bool {
    let engine = resource_root.join("zeron-engine");
    let Ok(meta) = std::fs::symlink_metadata(&engine) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.len() == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

#[cfg(all(unix, any(target_os = "linux", test)))]
const HELPER_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
#[cfg(all(unix, any(target_os = "linux", test)))]
const HELPER_PROBE_MAX_BYTES: usize = 64 * 1024;

#[cfg(all(unix, any(target_os = "linux", test)))]
fn set_nonblocking(fd: std::os::unix::io::RawFd) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(format!(
            "fcntl(F_GETFL) failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if rc < 0 {
        return Err(format!(
            "fcntl(F_SETFL) failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(all(unix, any(target_os = "linux", test)))]
fn drain_pipe_nonblocking<R: std::io::Read>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    truncated: &mut bool,
    eof: &mut bool,
    deadline: std::time::Instant,
) {
    if *eof {
        return;
    }
    let mut chunk = [0u8; 4096];
    while std::time::Instant::now() < deadline {
        match reader.read(&mut chunk) {
            Ok(0) => {
                *eof = true;
                break;
            }
            Ok(n) => {
                if buf.len() < HELPER_PROBE_MAX_BYTES {
                    let take = n.min(HELPER_PROBE_MAX_BYTES - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                    if take < n {
                        *truncated = true;
                    }
                } else {
                    *truncated = true;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(_) => {
                *eof = true;
                break;
            }
        }
    }
}

#[cfg(all(unix, any(target_os = "linux", test)))]
fn linux_engine_helper_starts(
    resource_root: &std::path::Path,
    expected_engine_version: &str,
) -> Result<(), String> {
    linux_engine_helper_starts_within(resource_root, expected_engine_version, HELPER_PROBE_TIMEOUT)
}

#[cfg(all(unix, any(target_os = "linux", test)))]
fn linux_engine_helper_starts_within(
    resource_root: &std::path::Path,
    expected_engine_version: &str,
    timeout: std::time::Duration,
) -> Result<(), String> {
    use std::os::unix::io::AsRawFd as _;
    use std::os::unix::process::CommandExt as _;

    if !linux_engine_helper_valid(resource_root) {
        return Err(format!(
            "Zeron {} couldn't find an executable zeron-engine helper next to this executable. Reinstall Zeron and try again.",
            about::APP_VERSION
        ));
    }
    let expected_version = expected_engine_version.trim();
    if expected_version.is_empty() {
        return Err("package-manifest.json has an empty engine_version".into());
    }
    let engine = resource_root.join("zeron-engine");
    let mut cmd = std::process::Command::new(&engine);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setpgid(0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed to launch {}: {err}", engine.display()))?;
    let pgid = child.id() as libc::pid_t;
    let kill_group = |child: &mut std::process::Child| {
        if pgid > 0 {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| format!("missing stdout pipe for {}", engine.display()))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| format!("missing stderr pipe for {}", engine.display()))?;
    if let Err(err) = set_nonblocking(stdout_pipe.as_raw_fd())
        .and_then(|()| set_nonblocking(stderr_pipe.as_raw_fd()))
    {
        kill_group(&mut child);
        return Err(err);
    }

    let deadline = std::time::Instant::now() + timeout;
    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    let mut stdout_truncated = false;
    let mut stderr_truncated = false;
    let mut stdout_eof = false;
    let mut stderr_eof = false;

    loop {
        drain_pipe_nonblocking(
            &mut stdout_pipe,
            &mut stdout_buf,
            &mut stdout_truncated,
            &mut stdout_eof,
            deadline,
        );
        drain_pipe_nonblocking(
            &mut stderr_pipe,
            &mut stderr_buf,
            &mut stderr_truncated,
            &mut stderr_eof,
            deadline,
        );
        if stdout_eof && stderr_eof {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let stdout = String::from_utf8_lossy(&stdout_buf);
                    let stdout = stdout.trim();
                    let stderr = String::from_utf8_lossy(&stderr_buf);
                    let stderr = stderr.trim();
                    let expected = format!("zeron-engine {expected_version}");
                    if status.success() && !stdout_truncated && stdout == expected {
                        return Ok(());
                    }
                    return Err(if stderr.is_empty() {
                        format!(
                            "{} --version failed ({status}; got {stdout:?}, expected {expected:?})",
                            engine.display()
                        )
                    } else {
                        format!(
                            "{} --version failed ({status}; expected {expected:?}): {stderr}",
                            engine.display()
                        )
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    kill_group(&mut child);
                    return Err(format!(
                        "waiting for {} --version failed: {err}",
                        engine.display()
                    ));
                }
            }
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            kill_group(&mut child);
            return Err(format!("{} --version timed out", engine.display()));
        }
        let remaining_ms = deadline
            .saturating_duration_since(now)
            .min(std::time::Duration::from_millis(25))
            .as_millis()
            .clamp(1, i32::MAX as u128) as libc::c_int;
        if !stdout_eof || !stderr_eof {
            let mut fds = [
                libc::pollfd {
                    fd: if stdout_eof { -1 } else { stdout_pipe.as_raw_fd() },
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: if stderr_eof { -1 } else { stderr_pipe.as_raw_fd() },
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            unsafe {
                libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, remaining_ms);
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(remaining_ms as u64));
        }
    }
}

fn verify_packaged_resources() -> Result<(), Box<dyn std::error::Error>> {
    let Some(ui) = bundled_ui() else {
        return Err(missing_bundled_ui_message().into());
    };
    #[cfg(target_os = "linux")]
    {
        let Some(root) = ui.parent() else {
            return Err(missing_bundled_ui_message().into());
        };
        let manifest = zeron_update::verify_packaged_resources(
            root,
            zeron_update::ManifestPolicy::Required,
        )
        .map_err(|err| err.to_string())?
        .ok_or_else(missing_bundled_ui_message)?;
        linux_engine_helper_starts(root, &manifest.engine_version)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = ui;
    Ok(())
}

fn missing_bundled_ui_message() -> String {
    let version = about::APP_VERSION;
    if cfg!(windows) {
        let exe_name = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "zeron.exe".into());
        format!(
            "Zeron {version} couldn't find its packaged interface files (beta\\{version}\\ui) next to {exe_name}.\n\nIf you downloaded the ZIP archive, extract all files before running zeron.exe. Otherwise, install Zeron using the Windows installer (zeron-{version}-windows-{}-setup.exe).",
            std::env::consts::ARCH
        )
    } else {
        format!(
            "Zeron {version} couldn't find its packaged interface files next to this executable. Reinstall Zeron and try again."
        )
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

#[cfg(all(test, target_os = "macos"))]
#[test]
fn dock_reopen_restores_only_the_current_window() {
    use std::cell::Cell;
    use zgx_desktop::ApplicationEvent;

    let calls = Rc::new(Cell::new(0));
    REOPEN.set(Some(Box::new(|| panic!("restored the previous window"))));
    let count = calls.clone();
    REOPEN.set(Some(Box::new(move || count.set(count.get() + 1))));
    application_event(ApplicationEvent::OpenUrls(vec![]));
    assert_eq!(calls.get(), 0);
    application_event(ApplicationEvent::Reopen);
    assert_eq!(calls.get(), 1);
    REOPEN.set(None);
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

#[cfg(test)]
mod script_limits_tests {
    use std::time::{Duration, Instant};

    use zgx_script::{Script, ScriptHost, testing::TestApp};

    #[test]
    fn desktop_script_limits_are_generous_and_bounded() {
        let limits = super::script_limits();
        assert_eq!(limits.memory, None);
        let plugin = super::plugin_limits().memory.unwrap();
        assert!((256 << 20..=512 << 20).contains(&plugin));
        let (load, call) = (limits.load.unwrap(), limits.call.unwrap());
        assert!(load >= Duration::from_secs(10) && load <= Duration::from_secs(60));
        assert!(call >= Duration::from_secs(1) && call <= Duration::from_secs(10));
        let now = Instant::now();
        assert!(now.checked_add(load).is_some());
        assert!(now.checked_add(call).is_some());
    }

    #[test]
    fn desktop_script_host_allows_slow_calls_and_large_plugin_memory() {
        let dir = std::env::temp_dir().join(format!("zgx-script-limits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugin")).unwrap();
        let entry = dir.join("app.luau");
        let plugin_entry = dir.join("plugin/init.luau");
        std::fs::write(
            &entry,
            r#"
local done = ui.state("done", "idle")
return ui.column {
	id = "root",
	ui.button {
		id = "run",
		"Run",
		on_click = function()
			local t0 = os.clock()
			local sum = 0
			while os.clock() - t0 < 0.08 do
				sum += 1
			end
			done:set("ran:" .. tostring(sum > 0))
		end,
	},
	ui.text { function() return done:get() end },
}
"#,
        )
        .unwrap();
        std::fs::write(
            &plugin_entry,
            r##"
local keep = {}
local chunk = string.rep("p", 1024)
for i = 1, 40000 do
	keep[i] = chunk .. tostring(i)
end
ui.contribute {
	target = "#run",
	after = ui.text { "plugin:" .. tostring(#keep) },
}
"##,
        )
        .unwrap();
        let mut app = TestApp::new(move |runtime| {
            let host = ScriptHost::new(runtime, &entry).limits(super::script_limits());
            host.set_scripts(vec![Script::file("big", plugin_entry.clone()).limits(super::plugin_limits())]);
            host
        });
        app.frames(10);
        assert_eq!(app.error(), None);
        assert!(app.tree().contains("plugin:40000"), "{}", app.tree());
        app.click(r#"role:button "Run""#);
        app.frames(10);
        assert_eq!(app.error(), None);
        assert!(app.tree().contains("ran:true"), "{}", app.tree());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_tree_sync_and_statuses_rollup_correctly() {
        let dir = std::env::temp_dir().join(format!("zgx-file-tree-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("app.luau");
        std::fs::write(
            &entry,
            r#"
local FileTree = require("@ds/file_tree")
local m = FileTree.lines(
	"fixture",
	"src/a.luau\t10\t\nsrc/b.luau\t10\t\nsrc/c.luau\t10\t\nsrc/sub/deep.luau\t10\t\nREADME.md\t10\t"
)
assert(FileTree.sync(m, "src", {
	{ name = "b.luau", dir = false },
	{ name = "d.luau", dir = false },
	{ name = "sub", dir = true },
}) == true)
assert(m.by_path["src/a.luau"] == nil)
assert(m.by_path["src/c.luau"] == nil)
assert(m.by_path["src/b.luau"] ~= nil)
assert(m.by_path["src/d.luau"] ~= nil)
assert(m.by_path["src/sub/deep.luau"] ~= nil)
assert(FileTree.statuses(m, {
	["src/b.luau"] = "untracked",
	["src/sub/deep.luau"] = "modified",
	["src/sub/unloaded/x.luau"] = "conflict",
}) == true)
assert(m.nodes[m.by_path["src/b.luau"]].status == "untracked")
assert(m.nodes[m.by_path["src/sub/deep.luau"]].status == "modified")
assert(m.nodes[m.by_path["src/sub"]].roll == "conflict")
assert(m.nodes[m.by_path["src"]].roll == "conflict")
assert(FileTree.statuses(m, {}) == true)
assert(m.nodes[m.by_path["src"]].roll == nil)
assert(m.nodes[m.by_path["src/sub/deep.luau"]].status == nil)
return ui.text { "file_tree_ok" }
"#,
        )
        .unwrap();
        let ui = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui");
        let ds_dir = ui.join("ds");
        let mut app = TestApp::new(move |runtime| {
            ScriptHost::new(runtime, &entry)
                .package("ds", ds_dir.clone())
                .limits(super::script_limits())
        });
        app.frames(4);
        assert_eq!(app.error(), None);
        assert!(app.tree().contains("file_tree_ok"), "{}", app.tree());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn luau_perf_regression_tests_pass() {
        let ui = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui");
        for filter in [
            "project default: group_copies matches copies for shared repos, local repos, and folders",
            "acronym, scattered, and long non-matching queries resolve accurately",
            "a file is named by the shortest end of its path that is its own",
            "a folder joining the stack leaves the one there the same node",
            "a file made or deleted on disk reaches the tree in place",
            "a picture on the line under some words is drawn, not its alt text",
            "typing and narrowing over a fresh item list does not error",
            "groups stand the most recently active first, by project and by device",
        ] {
            let report = zgx_script::test_runner::run(&ui, Some(filter), |outcome| {
                if let Some(failure) = &outcome.failure {
                    eprintln!("{}: {failure}", outcome.name);
                }
            })
            .expect("luau tests load");
            assert!(report.outcomes.len() >= 1, "no tests matched {filter}");
            assert_eq!(report.failed(), 0, "{filter}: {report:?}");
        }
    }

    #[test]
    fn luau_stability_batch2_regression_tests_pass() {
        let ui = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui");
        for filter in [
            "streaming markdown with multi-byte UTF-8 and shifting syntax never splits a character",
            "fenced code with backslash before multi-byte UTF-8 keeps every character intact",
            "a streaming reply's links and inline code fade in and settle without an error",
            "mention token helpers handle nil sources, clamped carets, and UTF-8 labels",
            "`@` opens the launcher: what's typed and how many match, the scopes, the sections in order, the keys",
            "pictures together share one tray: one row, as tall, ending on its edge",
            "the rail's tiles and an open flyout stay as sessions are pinned and sections renamed",
            "the open list's headers stay as their sessions come and go",
            "the view menu: both levels on at once, None off; their handles reorder the tree, dragged or with ⌥↑ ⌥↓",
            "a group folds and opens in one motion: the rows under it never pass their place and don't move once there",
            "Activity: the view menu opens its settings, and holds what it stands aside from out of reach",
            "on the shelf it has its project's icon, and keeps it brought back",
            "Appearance: an interface font picked from this computer's is the window's at once, and kept",
            "Your agents changes in place, the page holding its scroll",
        ] {
            let report = zgx_script::test_runner::run(&ui, Some(filter), |outcome| {
                if let Some(failure) = &outcome.failure {
                    eprintln!("{}: {failure}", outcome.name);
                }
            })
            .expect("luau tests load");
            assert!(report.outcomes.len() >= 1, "no tests matched {filter}");
            assert_eq!(report.failed(), 0, "{filter}: {report:?}");
        }

        let dir = std::env::temp_dir().join(format!(
            "zeron-zgx-stability-b2-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let templates = dir.join("templates");
        super::plugins::live::sync_zeron(&ui, &templates).unwrap();
        super::plugins::live::compose(&templates, super::plugins::live::BUILTIN, &Default::default(), false).unwrap();
        let live_dir = templates.join(super::plugins::live::LIVE);
        let entry = live_dir.join("batch2_check.luau");
        std::fs::write(
            &entry,
            r#"
local ds = require("@ds")
ds.setup()
local ReplyPicture = require("@ds/reply_picture")
local Launcher = require("@ds/mention_launcher")
local Mentions = require("@ds/composer_mentions")
local SidebarV3 = require("@ds/sidebar")
local Syntax = require("@ds/syntax")
local Markdown = require("@ds/markdown")

local syntax_cases = {
	{ lang = "python", line = 'path = "C:\\日本語"' },
	{ lang = "bash", line = 'echo "C:\\日本語" $\'\\🚀\'' },
	{ lang = "javascript", line = 'const re = /\\日本語/g; const s = "\\café"' },
	{ lang = "yaml", line = 'path: "C:\\日本語"' },
	{ lang = "zig", line = 'const x = @"\\日本語";' },
}
for _, c in syntax_cases do
	local lines = Syntax.lines(c.line, c.lang)
	assert(#lines == 1)
	local joined = {}
	for _, r in lines[1] do
		assert(utf8.len(r.text) ~= nil, c.lang)
		table.insert(joined, r.text)
	end
	assert(table.concat(joined) == c.line, c.lang)
end

local empty_places, ew, eh = ReplyPicture.layout({}, 600)
assert(next(empty_places) == nil and ew == 0 and eh == 0)
local empty_places0, ew0, eh0 = ReplyPicture.layout({}, 0)
assert(next(empty_places0) == nil and ew0 == 0 and eh0 == 0)
local bad_places, bw, bh = ReplyPicture.layout({
	{ src = "a.png", w = 0, h = 0 },
	{ src = "b.png", w = 0 / 0, h = 10 },
	{ src = "c.png", w = math.huge, h = 10 },
}, 0)
assert(bw > 0 and bw == bw and bw ~= math.huge)
assert(bh > 0 and bh == bh and bh ~= math.huge)
assert(bad_places["a.png"].w >= 1 and bad_places["a.png"].h >= 1)
assert(bad_places["b.png"].w >= 1 and bad_places["b.png"].h >= 1)
assert(bad_places["c.png"].w >= 1 and bad_places["c.png"].h >= 1)
local truncated = ReplyPicture.plain(string.rep("日本語—🚀", 40))
assert(truncated ~= nil and utf8.len(truncated :: string) ~= nil)

local failed = ui.state("b2_failed", false)
local pictures = {
	resolve = function(src: string)
		if failed:get() then
			return { state = "failed", error = "gone" }
		end
		return { state = "loading", src = src }
	end,
	fetch = function(_src: string) end,
}
local items = { { src = "a.png", alt = "A" }, { src = "b.png", alt = "B" } }

local Root = ui.component(function()
	local run_node = ReplyPicture.Run {
		pictures = pictures,
		items = function()
			return items
		end,
		group = "b2",
		set = function()
			return items
		end,
	}
	local thumbs_node = ReplyPicture.Thumbs {
		pictures = pictures,
		items = function()
			return items
		end,
		group = "b2t",
		set = function()
			return items
		end,
	}

	local nil_sources = ui.computed(function()
		return nil
	end)
	local draft = ui.use_state("@café")
	local m = Mentions.use {
		field = ui.ref(),
		value = draft,
		sources = nil_sources,
	}
	local nil_shown = ui.computed(function()
		return nil
	end)
	local utf8_shown = ui.use_state({
		{ section = "files", value = "docs/résumé—日本語.md", label = "résumé—日本語.md", detail = "docs/日本語", file = true },
		{ section = "files", value = "🔥notes.txt", label = "🔥notes.txt", file = true },
	})
	local scope = ui.use_state("all")
	local active = ui.use_state(1)
	local tok = ui.use_state({ trigger = "@", query = "日本語", from = 0, to = 10 })
	local launcher_utf8 = Launcher.Panel {
		token = tok,
		shown = utf8_shown,
		active = active,
		scope = scope,
		sections = { { id = "files", label = "Files" } },
		counts = function()
			return { all = 2, files = 2 }
		end,
		loading = function()
			return false
		end,
		empty = function()
			return "none"
		end,
		choose = function() end,
	}
	local launcher_nil = Launcher.Panel {
		token = tok,
		shown = nil_shown,
		active = active,
		scope = scope,
		sections = { { id = "files", label = "Files" } },
		counts = function()
			return nil :: any
		end,
		loading = function()
			return false
		end,
		empty = function()
			return "none"
		end,
		choose = function() end,
	}

	local compact = ui.use_state(false)
	local collapsed = ui.use_state(false)
	local selected = ui.use_state(nil :: string?)
	local sb_v3 = SidebarV3 { compact = compact, collapsed = collapsed, selected = selected, projects = {} }

	ui.after(0, function()
		failed:set(true)
	end)

	assert(m.shown:get() ~= nil)
	return ui.column {
		run_node,
		thumbs_node,
		launcher_utf8,
		launcher_nil,
		sb_v3,
		Markdown { text = '```python\npath = "C:\\日本語"\n```' },
		ui.text { "batch2_ok" },
	}
end)
return Root {}
"#,
        )
        .unwrap();
        let mut app = TestApp::new(move |runtime| {
            let host = ScriptHost::new(runtime, &entry).limits(super::script_limits());
            host.action("appearance", |_| {});
            host.async_action("appearance", |_| async { Ok(zgx_script::Value::Nil) });
            host
        });
        app.frames(10);
        assert_eq!(app.error(), None);
        assert!(app.tree().contains("batch2_ok"), "{}", app.tree());
        assert!(app.tree().contains(r#"C:\\日本語"#), "{}", app.tree());

        let stale_entry = live_dir.join("stale_completions_check.luau");
        std::fs::write(
            &stale_entry,
            r#"
local ds = require("@ds")
ds.setup()
local Completions = require("@app/screens/chat/completions")

local Root = ui.component(function()
	local draft = ui.shared("stale_test.draft", "")
	local c = Completions.bind {
		key = "stale_test",
		text = draft,
		agent = function()
			return nil
		end,
		target = function()
			return nil
		end,
		files = function()
			return { device = "d1", chat = "c1" }
		end,
		in_chat = function()
			return true
		end,
		run = function() end,
	}
	return ui.text {
		function(): string
			local lists = c.lists:get()
			local labels = {}
			for _, item in (if type(lists) == "table" then lists["@"] else nil) or {} do
				if item.section == "files" then
					table.insert(labels, item.label)
				end
			end
			return "files=" .. table.concat(labels, ",")
		end,
	}
end)
return Root {}
"#,
        )
        .unwrap();
        let pending_searches: std::rc::Rc<
            std::cell::RefCell<
                Vec<(
                    String,
                    zgx::task::LatestSender<Result<Vec<String>, String>>,
                )>,
            >,
        > = Default::default();
        let pending_for_host = pending_searches.clone();
        let mut stale_app = TestApp::new(move |runtime| {
            let host = ScriptHost::new(runtime, &stale_entry).limits(super::script_limits());
            let pending = pending_for_host.clone();
            host.async_action("files.search", move |arg| {
                let query = match arg.field("query") {
                    Some(zgx_script::Value::Str(s)) => s.to_string(),
                    _ => String::new(),
                };
                let (tx, mut rx) = zgx::task::latest::<Result<Vec<String>, String>>();
                pending.borrow_mut().push((query, tx));
                async move {
                    let paths = rx.recv().await.unwrap_or_else(|| Err("dropped".into()))?;
                    Ok(zgx_script::Value::List(
                        paths
                            .into_iter()
                            .map(|path| {
                                zgx_script::Value::record([
                                    ("path", zgx_script::Value::from(path.as_str())),
                                    ("dir", zgx_script::Value::Bool(false)),
                                ])
                            })
                            .collect::<Vec<_>>()
                            .into(),
                    ))
                }
            });
            host
        });
        stale_app.frames(4);
        assert_eq!(stale_app.error(), None);
        assert!(pending_searches.borrow().is_empty());

        stale_app
            .host
            .shared("stale_test.draft", "")
            .set(zgx_script::Value::from("@old"));
        stale_app.frames(15);
        assert_eq!(pending_searches.borrow().len(), 1);
        assert_eq!(pending_searches.borrow()[0].0, "old");

        stale_app
            .host
            .shared("stale_test.draft", "")
            .set(zgx_script::Value::from("@new"));
        stale_app.frames(15);
        assert_eq!(pending_searches.borrow().len(), 2);
        assert_eq!(pending_searches.borrow()[1].0, "new");

        let old_tx = pending_searches.borrow()[0].1.clone();
        let new_tx = pending_searches.borrow()[1].1.clone();
        new_tx.send(Ok(vec!["src/new.rs".into()]));
        stale_app.frames(4);
        assert_eq!(stale_app.error(), None);
        assert!(stale_app.tree().contains("files=new.rs"), "{}", stale_app.tree());

        old_tx.send(Err("stale failure".into()));
        stale_app.frames(4);
        assert_eq!(stale_app.error(), None);
        assert!(
            stale_app.tree().contains("files=new.rs"),
            "stale rejection wiped newer results: {}",
            stale_app.tree()
        );

        stale_app
            .host
            .shared("stale_test.draft", "")
            .set(zgx_script::Value::from("@slow"));
        stale_app.frames(15);
        assert_eq!(pending_searches.borrow().len(), 3);
        assert_eq!(pending_searches.borrow()[2].0, "slow");
        let slow_tx = pending_searches.borrow()[2].1.clone();

        stale_app
            .host
            .shared("stale_test.draft", "")
            .set(zgx_script::Value::from("@fresh"));
        stale_app.frames(2);
        slow_tx.send(Err("stale during debounce".into()));
        stale_app.frames(2);
        assert!(
            stale_app.tree().contains("files=new.rs"),
            "stale rejection during debounce wiped results: {}",
            stale_app.tree()
        );
        stale_app.frames(15);
        assert_eq!(pending_searches.borrow().len(), 4);
        assert_eq!(pending_searches.borrow()[3].0, "fresh");
        let fresh_tx = pending_searches.borrow()[3].1.clone();
        fresh_tx.send(Ok(vec!["src/fresh.rs".into()]));
        stale_app.frames(4);
        assert!(stale_app.tree().contains("files=fresh.rs"), "{}", stale_app.tree());

        stale_app
            .host
            .shared("stale_test.draft", "")
            .set(zgx_script::Value::from("@fail"));
        stale_app.frames(15);
        assert_eq!(pending_searches.borrow().len(), 5);
        let fail_tx = pending_searches.borrow()[4].1.clone();
        fail_tx.send(Err("current failure".into()));
        stale_app.frames(4);
        assert!(
            !stale_app.tree().contains("files=fresh.rs"),
            "{}",
            stale_app.tree()
        );
        stale_app
            .host
            .shared("stale_test.draft", "")
            .set(zgx_script::Value::from("@fresh"));
        stale_app.frames(15);
        assert_eq!(pending_searches.borrow().len(), 6);
        assert_eq!(pending_searches.borrow()[5].0, "fresh");
        let retry_tx = pending_searches.borrow()[5].1.clone();
        retry_tx.send(Ok(vec!["src/fresh.rs".into()]));
        stale_app.frames(4);
        assert_eq!(stale_app.error(), None);
        assert!(stale_app.tree().contains("files=fresh.rs"), "{}", stale_app.tree());

        super::plugins::live::compose(&templates, "zeron-v2", &Default::default(), false).unwrap();
        let v2_entry = live_dir.join("v2_sidebar_check.luau");
        std::fs::write(
            &v2_entry,
            r#"
local ds = require("@ds")
ds.setup()
local SidebarV2 = require("@ds/sidebar")
local compact = ui.state("v2_compact", false)
local collapsed = ui.state("v2_collapsed", false)
local selected = ui.state("v2_selected", nil :: string?)
return ui.column {
	SidebarV2 { compact = compact, collapsed = collapsed, selected = selected, projects = {} },
	ui.text { "v2_sidebar_ok" },
}
"#,
        )
        .unwrap();
        let mut v2_app = TestApp::new(move |runtime| {
            let host = ScriptHost::new(runtime, &v2_entry).limits(super::script_limits());
            host.action("appearance", |_| {});
            host.async_action("appearance", |_| async { Ok(zgx_script::Value::Nil) });
            host
        });
        v2_app.frames(6);
        assert_eq!(v2_app.error(), None);
        assert!(v2_app.tree().contains("v2_sidebar_ok"), "{}", v2_app.tree());

        let legacy = templates.join("legacy");
        std::fs::create_dir_all(legacy.join("ds")).unwrap();
        std::fs::write(legacy.join("zeron-template.json"), r#"{"name":"Legacy"}"#).unwrap();
        let settings_src = std::fs::read_to_string(ui.join("ds/settings.luau")).unwrap();
        let legacy_settings = settings_src
            .replace("function M.Later(", "local function _legacy_later(")
            .replace("function M.Rule(", "local function _legacy_rule(")
            .replace("M.Rule()", "_legacy_rule()");
        assert!(!legacy_settings.contains("function M.Later("));
        assert!(!legacy_settings.contains("function M.Rule("));
        std::fs::write(legacy.join("ds/settings.luau"), legacy_settings).unwrap();
        super::plugins::live::compose(&templates, "legacy", &Default::default(), false).unwrap();
        let settings_entry = live_dir.join("legacy_settings_check.luau");
        std::fs::write(
            &settings_entry,
            r#"
local ds = require("@ds")
ds.setup()
assert(ds.Settings.Later == nil)
assert(ds.Settings.Rule == nil)
local Appearance = require("@app/screens/settings/appearance")
local Providers = require("@app/screens/settings/providers")
return ui.column {
	Appearance.view(),
	Providers.view(),
	ui.text { "legacy_later_ok" },
}
"#,
        )
        .unwrap();
        let mut legacy_app = TestApp::new(move |runtime| {
            let host = ScriptHost::new(runtime, &settings_entry).limits(super::script_limits());
            for name in [
                "appearance",
                "fonts.list",
                "settings.engine",
                "agents.list",
                "agents.load",
                "acp_registry.load",
                "account.orgs",
                "providers.list",
                "registry.list",
                "cloud.status",
            ] {
                host.action(name, |_| {});
                host.async_action(name, |_| async { Ok(zgx_script::Value::Nil) });
            }
            host
        });
        legacy_app.frames(10);
        assert_eq!(legacy_app.error(), None);
        assert!(legacy_app.tree().contains("legacy_later_ok"), "{}", legacy_app.tree());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod bundled_ui_tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zeron-zgx-bundled-ui-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::Digest as _;
        let digest = sha2::Sha256::digest(bytes);
        let mut out = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    fn write_complete_ui(ui: &std::path::Path) {
        std::fs::create_dir_all(ui).unwrap();
        for file in zeron_update::REQUIRED_UI_FILES {
            std::fs::write(ui.join(file), "return {}").unwrap();
        }
    }

    fn write_complete_windows_pkg(version_dir: &std::path::Path) {
        std::fs::create_dir_all(version_dir.join("engine")).unwrap();
        std::fs::write(version_dir.join("engine/zeron.exe"), "engine").unwrap();
        write_complete_ui(&version_dir.join("ui"));
        let mut builtins = serde_json::Map::new();
        let mut builtins_sha256 = serde_json::Map::new();
        for id in zeron_update::REQUIRED_BUILTIN_PLUGINS {
            let plugin = version_dir.join("plugins-builtin").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            let manifest_json = format!(r#"{{"id":"{id}","entry":"init.luau"}}"#);
            let init_src = "return {}";
            std::fs::write(plugin.join("zeron-plugin.json"), &manifest_json).unwrap();
            std::fs::write(plugin.join("init.luau"), init_src).unwrap();
            builtins.insert(
                (*id).to_owned(),
                serde_json::json!(["init.luau", "zeron-plugin.json"]),
            );
            builtins_sha256.insert(
                (*id).to_owned(),
                serde_json::json!({
                    "init.luau": sha256_hex(init_src.as_bytes()),
                    "zeron-plugin.json": sha256_hex(manifest_json.as_bytes()),
                }),
            );
        }
        std::fs::write(
            version_dir.join(zeron_update::PACKAGE_MANIFEST_FILE),
            serde_json::json!({
                "engine_version": "0.3.23",
                "ui": zeron_update::REQUIRED_UI_FILES,
                "builtins": builtins,
                "builtins_sha256": builtins_sha256,
            })
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn windows_prefers_canonical_install_over_env_and_rejects_flat_or_partial_ui() {
        let root = temp_dir("win");
        let installed = root.join("install");
        let evil = root.join("evil");
        let stage = installed.join(".zeron-update-trial1");
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::create_dir_all(&evil).unwrap();
        std::fs::write(installed.join("zeron-update.json"), "{}").unwrap();
        std::fs::write(evil.join("zeron-update.json"), "{}").unwrap();
        std::fs::write(stage.join("version"), "0.3.23\n").unwrap();

        let installed_pkg = installed.join("beta/0.3.23");
        write_complete_windows_pkg(&installed_pkg);
        let evil_pkg = evil.join("beta/0.3.23");
        write_complete_windows_pkg(&evil_pkg);

        let installed_exe = installed.join("zeron.exe");
        let staged_exe = stage.join("zeron.exe");
        std::fs::write(&installed_exe, "").unwrap();
        std::fs::write(&staged_exe, "").unwrap();

        // Installed exe prefers its own canonical versioned package even when
        // ZERON_INSTALLED_AT points to a conflicting valid package.
        assert_eq!(
            resolve_bundled_ui_for(
                Platform::Windows,
                &installed_exe,
                Some(&installed_exe),
                Some(evil.as_os_str()),
                "0.3.23"
            ),
            Some(installed_pkg.join("ui"))
        );

        // Verified staged update trial inside `installed` resolves `installed\beta\0.3.23\ui`.
        assert_eq!(
            resolve_bundled_ui_for(
                Platform::Windows,
                &staged_exe,
                Some(&staged_exe),
                Some(installed.as_os_str()),
                "0.3.23"
            ),
            Some(installed_pkg.join("ui"))
        );

        // Unverified / hostile ZERON_INSTALLED_AT (wrong parent, wrong version,
        // empty, relative, or non-staged standalone exe) is ignored.
        let standalone_dir = root.join("standalone");
        std::fs::create_dir_all(&standalone_dir).unwrap();
        let standalone_exe = standalone_dir.join("zeron.exe");
        std::fs::write(&standalone_exe, "").unwrap();
        for env_val in [
            Some(installed.as_os_str()),
            Some(std::ffi::OsStr::new("")),
            Some(std::ffi::OsStr::new("relative/path")),
        ] {
            assert_eq!(
                resolve_bundled_ui_for(Platform::Windows, &standalone_exe, Some(&standalone_exe), env_val, "0.3.23"),
                None
            );
        }
        assert_eq!(
            resolve_bundled_ui_for(
                Platform::Windows,
                &staged_exe,
                Some(&staged_exe),
                Some(evil.as_os_str()),
                "0.3.23"
            ),
            None
        );

        // Flat sibling `ui/` beside a standalone Windows exe is NOT accepted.
        write_complete_ui(&standalone_dir.join("ui"));
        assert_eq!(
            resolve_bundled_ui_for(Platform::Windows, &standalone_exe, Some(&standalone_exe), None, "0.3.23"),
            None
        );

        // Partial Windows package missing `intro.luau` is rejected!
        std::fs::remove_file(installed_pkg.join("ui/intro.luau")).unwrap();
        assert_eq!(
            resolve_bundled_ui_for(Platform::Windows, &installed_exe, Some(&installed_exe), None, "0.3.23"),
            None
        );

        // Canonicalized symlink/alias target resolves BOTH UI and engine from
        // the canonical install (even if a separate package exists beside the alias).
        std::fs::write(installed_pkg.join("ui/intro.luau"), "return {}").unwrap();
        let alias_pkg = standalone_dir.join("beta/0.3.23");
        write_complete_windows_pkg(&alias_pkg);
        assert_eq!(
            resolve_bundled_ui_for(Platform::Windows, &standalone_exe, Some(&installed_exe), None, "0.3.23"),
            Some(installed_pkg.join("ui"))
        );
        assert_eq!(
            resolve_windows_engine_for(&standalone_exe, Some(&installed_exe), None, "0.3.23"),
            Some(installed_pkg.join("engine/zeron.exe"))
        );
        // Verified staged trial resolves BOTH UI and engine from the managed install.
        assert_eq!(
            resolve_windows_engine_for(&staged_exe, Some(&staged_exe), Some(installed.as_os_str()), "0.3.23"),
            Some(installed_pkg.join("engine/zeron.exe"))
        );

        // Replacing `<install>/beta` with a symlink to a complete external tree
        // must be rejected by BOTH UI and engine startup resolution.
        #[cfg(unix)]
        {
            let external_beta = root.join("external-beta");
            std::fs::rename(installed.join("beta"), &external_beta).unwrap();
            std::os::unix::fs::symlink(&external_beta, installed.join("beta")).unwrap();
            assert_eq!(
                resolve_bundled_ui_for(Platform::Windows, &installed_exe, Some(&installed_exe), None, "0.3.23"),
                None,
                "symlinked <install>/beta must NOT pass bundled UI verification"
            );
            assert_eq!(
                resolve_windows_engine_for(&installed_exe, Some(&installed_exe), None, "0.3.23"),
                None,
                "symlinked <install>/beta must NOT pass Windows engine resolution"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn macos_and_linux_resolve_bundled_ui_including_symlinks() {
        let write_packaged = |resource_root: &std::path::Path| {
            let ui = resource_root.join("ui");
            write_complete_ui(&ui);
            std::fs::create_dir_all(ui.join("ds")).unwrap();
            std::fs::write(ui.join("ds/transcript.luau"), "return {}").unwrap();
            let mut builtins = serde_json::Map::new();
            let mut builtins_sha256 = serde_json::Map::new();
            for id in zeron_update::REQUIRED_BUILTIN_PLUGINS {
                let plugin = resource_root.join("plugins-builtin").join(id);
                std::fs::create_dir_all(&plugin).unwrap();
                let manifest_json = format!(r#"{{"id":"{id}","entry":"init.luau"}}"#);
                let init_src = "return {}";
                std::fs::write(plugin.join("zeron-plugin.json"), &manifest_json).unwrap();
                std::fs::write(plugin.join("init.luau"), init_src).unwrap();
                builtins.insert(
                    (*id).to_owned(),
                    serde_json::json!(["init.luau", "zeron-plugin.json"]),
                );
                builtins_sha256.insert(
                    (*id).to_owned(),
                    serde_json::json!({
                        "init.luau": sha256_hex(init_src.as_bytes()),
                        "zeron-plugin.json": sha256_hex(manifest_json.as_bytes()),
                    }),
                );
            }
            let mut ui_files: Vec<&str> = zeron_update::REQUIRED_UI_FILES.to_vec();
            ui_files.push("ds/transcript.luau");
            std::fs::write(
                resource_root.join(zeron_update::PACKAGE_MANIFEST_FILE),
                serde_json::json!({
                    "engine_version": "0.3.23",
                    "ui": ui_files,
                    "builtins": builtins,
                    "builtins_sha256": builtins_sha256,
                })
                .to_string(),
            )
            .unwrap();
        };

        let root = temp_dir("unix");
        let mac_res = root.join("Zeron.app/Contents/Resources");
        let mac_ui = mac_res.join("ui");
        write_packaged(&mac_res);
        let mac_exe = root.join("Zeron.app/Contents/MacOS/zeron");
        assert_eq!(
            resolve_bundled_ui_for(Platform::MacOs, &mac_exe, None, None, "0.3.23"),
            Some(mac_ui.clone())
        );
        let shim = root.join("bin/zeron");
        assert_eq!(
            resolve_bundled_ui_for(Platform::MacOs, &shim, Some(&mac_exe), None, "0.3.23"),
            Some(mac_ui.clone())
        );
        // Missing listed UI module (`ds/transcript.luau`) is rejected on macOS.
        std::fs::remove_file(mac_ui.join("ds/transcript.luau")).unwrap();
        assert_eq!(
            resolve_bundled_ui_for(Platform::MacOs, &mac_exe, None, None, "0.3.23"),
            None
        );
        std::fs::write(mac_ui.join("ds/transcript.luau"), "return {}").unwrap();
        // Extra unlisted file in `ui/` is rejected on macOS.
        std::fs::write(mac_ui.join("unlisted.luau"), "return {}").unwrap();
        assert_eq!(
            resolve_bundled_ui_for(Platform::MacOs, &mac_exe, None, None, "0.3.23"),
            None
        );
        std::fs::remove_file(mac_ui.join("unlisted.luau")).unwrap();
        // Partial macOS UI missing intro.luau is rejected — and MUST NOT fall
        // back to an intact bundle beside a launcher symlink/alias!
        let mac_alias_res = root.join("Alias.app/Contents/Resources");
        write_packaged(&mac_alias_res);
        let mac_alias_exe = root.join("Alias.app/Contents/MacOS/zeron");
        std::fs::remove_file(mac_ui.join("intro.luau")).unwrap();
        assert_eq!(
            resolve_bundled_ui_for(Platform::MacOs, &mac_exe, None, None, "0.3.23"),
            None
        );
        assert_eq!(
            resolve_bundled_ui_for(Platform::MacOs, &mac_alias_exe, Some(&mac_exe), None, "0.3.23"),
            None,
            "damaged canonical macOS bundle must NOT fall back to an intact bundle beside the alias"
        );
        // When canonicalization fails (`canonical_exe: None`), the invocation path is still used.
        assert_eq!(
            resolve_bundled_ui_for(Platform::MacOs, &mac_alias_exe, None, None, "0.3.23"),
            Some(mac_alias_res.join("ui"))
        );

        let linux_res = root.join("linux");
        let linux_ui = linux_res.join("ui");
        write_packaged(&linux_res);
        let linux_exe = linux_res.join("zeron");
        assert_eq!(
            resolve_bundled_ui_for(Platform::Other, &linux_exe, None, None, "0.3.23"),
            Some(linux_ui.clone())
        );
        // Missing listed UI module (`ds/transcript.luau`) is rejected on Linux too —
        // and MUST NOT fall back to an intact portable package beside a symlink alias!
        let linux_alias_res = root.join("linux-alias");
        write_packaged(&linux_alias_res);
        let linux_alias_exe = linux_alias_res.join("zeron");
        std::fs::remove_file(linux_ui.join("ds/transcript.luau")).unwrap();
        assert_eq!(
            resolve_bundled_ui_for(Platform::Other, &linux_exe, None, None, "0.3.23"),
            None
        );
        assert_eq!(
            resolve_bundled_ui_for(Platform::Other, &linux_alias_exe, Some(&linux_exe), None, "0.3.23"),
            None,
            "damaged canonical Linux package must NOT fall back to an intact package beside the alias"
        );
        assert_eq!(
            resolve_bundled_ui_for(Platform::Other, &linux_alias_exe, None, None, "0.3.23"),
            Some(linux_alias_res.join("ui"))
        );

        // Metadata-only CLI commands skip packaged verification altogether.
        for flag in ["--version", "-V", "--help", "-h", "help"] {
            assert!(
                is_metadata_cli_command(&["zeron.exe".into(), flag.into()]),
                "{flag} should be classified as a metadata-only CLI command"
            );
        }
        for args in [
            &[][..],
            &["status"][..],
            &["engine"][..],
            &["--safe-mode"][..],
            &["--verify-package"][..],
            &["zeron://open"][..],
        ] {
            let mut cmd = vec!["zeron.exe".to_owned()];
            cmd.extend(args.iter().map(|s| (*s).to_owned()));
            assert!(
                !is_metadata_cli_command(&cmd),
                "{cmd:?} should NOT bypass packaged verification"
            );
        }

        assert!(is_verify_package_command(&[
            "zeron".into(),
            "--verify-package".into()
        ]));
        assert!(!is_verify_package_command(&[
            "zeron".into(),
            "--version".into()
        ]));
        assert!(!is_verify_package_command(&[
            "zeron".into(),
            "--verify-package".into(),
            "extra".into()
        ]));

        // Linux package verification requires a real, non-empty, executable sibling `zeron-engine`.
        let helper_root = root.join("linux-helper");
        std::fs::create_dir_all(&helper_root).unwrap();
        assert!(!linux_engine_helper_valid(&helper_root));
        let engine_path = helper_root.join("zeron-engine");
        std::fs::write(&engine_path, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&engine_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(!linux_engine_helper_valid(&helper_root), "empty zeron-engine must be rejected");
        std::fs::write(&engine_path, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&engine_path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!linux_engine_helper_valid(&helper_root), "non-executable zeron-engine must be rejected");
            std::fs::set_permissions(&engine_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(linux_engine_helper_valid(&helper_root));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::write(&engine_path, b"#!/bin/sh\necho 'zeron-engine 0.3.23'\n").unwrap();
            std::fs::set_permissions(&engine_path, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(linux_engine_helper_starts(&helper_root, "0.3.23").is_ok());
            let mismatch = linux_engine_helper_starts(&helper_root, "0.3.24").unwrap_err();
            assert!(
                mismatch.contains("0.3.23") && mismatch.contains("0.3.24"),
                "mismatched helper version must be rejected with reported & expected versions, got {mismatch:?}"
            );

            std::fs::write(
                &engine_path,
                b"#!/bin/sh\necho 'libmissing.so.1: cannot open shared object file' >&2\nexit 127\n",
            )
            .unwrap();
            std::fs::set_permissions(&engine_path, std::fs::Permissions::from_mode(0o755)).unwrap();
            let err = linux_engine_helper_starts(&helper_root, "0.3.23").unwrap_err();
            assert!(
                err.contains("libmissing.so.1"),
                "expected loader error in message, got {err:?}"
            );

            std::fs::write(&engine_path, b"#!/bin/sh\necho 'not-an-engine'\n").unwrap();
            std::fs::set_permissions(&engine_path, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(
                linux_engine_helper_starts(&helper_root, "0.3.23").is_err(),
                "helper printing unexpected --version output must be rejected"
            );

            std::fs::write(
                &engine_path,
                b"#!/bin/sh\necho 'zeron-engine 0.3.23'\nsleep 30 &\nexit 0\n",
            )
            .unwrap();
            std::fs::set_permissions(&engine_path, std::fs::Permissions::from_mode(0o755)).unwrap();
            let started = std::time::Instant::now();
            let timed_out = linux_engine_helper_starts_within(
                &helper_root,
                "0.3.23",
                std::time::Duration::from_millis(250),
            )
            .unwrap_err();
            assert!(
                timed_out.contains("timed out"),
                "expected timeout when descendant holds pipe open, got {timed_out:?}"
            );
            assert!(
                started.elapsed() < std::time::Duration::from_secs(3),
                "probe must not wait past deadline for descendant EOF (elapsed {:?})",
                started.elapsed()
            );

            let target = root.join("external-engine");
            std::fs::write(&target, b"#!/bin/sh\necho 'zeron-engine 0.3.23'\n").unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::remove_file(&engine_path).unwrap();
            std::os::unix::fs::symlink(&target, &engine_path).unwrap();
            assert!(!linux_engine_helper_valid(&helper_root), "symlinked zeron-engine must be rejected");
            assert!(linux_engine_helper_starts(&helper_root, "0.3.23").is_err());
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn strip_verbatim_prefix_only_strips_short_drive_paths() {
        assert_eq!(
            zeron_update::strip_verbatim_prefix(PathBuf::from(r"\\?\C:\Users\alice\Zeron\zeron.exe")),
            PathBuf::from(r"C:\Users\alice\Zeron\zeron.exe")
        );
        assert_eq!(
            zeron_update::strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\zeron.exe")),
            PathBuf::from(r"\\?\UNC\server\share\zeron.exe")
        );
        assert_eq!(
            zeron_update::strip_verbatim_prefix(PathBuf::from(r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\zeron.exe")),
            PathBuf::from(r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\zeron.exe")
        );
        assert_eq!(
            zeron_update::strip_verbatim_prefix(PathBuf::from(r"\\?\GLOBALROOT\Device\HarddiskVolume1\zeron.exe")),
            PathBuf::from(r"\\?\GLOBALROOT\Device\HarddiskVolume1\zeron.exe")
        );
        let long_path = format!(r"\\?\C:\{}\zeron.exe", "a".repeat(250));
        assert_eq!(
            zeron_update::strip_verbatim_prefix(PathBuf::from(&long_path)),
            PathBuf::from(&long_path)
        );
        assert_eq!(
            zeron_update::strip_verbatim_prefix(PathBuf::from("/Applications/Zeron.app")),
            PathBuf::from("/Applications/Zeron.app")
        );
    }

    #[test]
    fn resolve_main_entry_falls_back_to_ui_dir_when_live_entry_is_missing() {
        let root = std::env::temp_dir().join(format!("zgx-main-entry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ui = root.join("ui");
        let live_dir = root.join("templates/.live");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("app.luau"), "return ui.column {}").unwrap();

        let missing_live = live_dir.join("app.luau");
        assert_eq!(
            resolve_main_entry(
                plugins::PreparedLive { entry: missing_live.clone(), uses_live: true },
                &ui,
            ),
            plugins::PreparedLive { entry: ui.join("app.luau"), uses_live: false },
            "missing .live/app.luau must fall back to bundled ui/app.luau and mark uses_live = false"
        );

        std::fs::create_dir_all(&live_dir).unwrap();
        std::fs::write(&missing_live, "return ui.column {}").unwrap();
        assert_eq!(
            resolve_main_entry(
                plugins::PreparedLive { entry: missing_live.clone(), uses_live: true },
                &ui,
            ),
            plugins::PreparedLive { entry: missing_live.clone(), uses_live: true },
            "existing .live/app.luau is kept with uses_live = true"
        );
        assert_eq!(
            resolve_main_entry(
                plugins::PreparedLive { entry: ui.join("app.luau"), uses_live: false },
                &ui,
            ),
            plugins::PreparedLive { entry: ui.join("app.luau"), uses_live: false },
            "fallback entry from prepare_live stays uses_live = false"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
