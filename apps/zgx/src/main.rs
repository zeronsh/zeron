//! Zeron's interface in zgx, starting with onboarding: the intro plays over
//! the desktop (zgx's `agents_intro`), then setup opens in a window of its
//! own.
//!
//! The hand-off is seamless: once the intro's way in shows, setup's window
//! opens hidden (out of Mission Control too) and builds its interface; the
//! click shows it under the scene, opaque there, so its first frame and
//! macOS's opening play before anything uncovers it. Over it the intro
//! decodes setup's first screen (sign-in) out of characters, the scene
//! closes around it, and that screen fades onto the window, which draws the
//! same: setup holds it to the intro's frame until the host tells it the
//! window is its own (`onboarding.arrived`).
//!
//! The interface is Luau under `ui/`, read from the source tree and
//! reloaded as it is saved, keeping its state. This host only makes the
//! windows, registers the fonts and answers the scripts' actions.
//!
//! Once setup is finished and the account is signed in, a launch opens the
//! main window instead (sessions, chats, files: `ui/screens/shell`), and so
//! does finishing setup; signed out, or new, it is setup again.
//!
//! Run: cargo run --release -- [intro | onboarding | main | gallery] [--inspect]
//! `ZERON_ZGX_STEP=<step>` starts onboarding at a step (signin, appearance,
//! username, card, org, invite, github, providers, done).
//! `ZERON_ZGX_REPLAY=1` shows every page, as if none were finished.
//! `--inspect` (or `ZGX_INSPECT_SOCKET=1`) serves devtools to `zgx inspect`.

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
// (Unix only: it reads thread CPU time through libc.)
#[cfg(all(test, unix))]
mod slide_bench_tests;
// (Unix only: it reads thread CPU time through libc.)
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

/// Where `ui.persist` keeps its files: the Zeron app's (the beta), apart from
/// development builds', which are staging's.
const APP_ID: &str = if cfg!(feature = "beta") { "zeron" } else { "zeron-zgx" };

/// Setup's window, in points: room for a step and its footer, no more.
const ONBOARDING_SIZE: (f64, f64) = (680., 500.);

#[derive(Clone)]
enum Screen {
    Intro,
    Onboarding,
    Main,
    Gallery,
    /// A fixture under ui/ (development).
    Fixture(String),
}

/// Room for open files. An app the Finder starts is given 256, which its pictures,
/// scripts, sockets and file watches can use up, and then nothing can be opened:
/// no icon, no lazily loaded screen, no template. (A shell usually gives far more,
/// so a build started from one never shows it.)
#[cfg(unix)]
fn raise_open_files() {
    // macOS refuses more than this however high the hard limit reads (`OPEN_MAX`).
    const WANTED: libc::rlim_t = 10_240;
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `limit` is a valid rlimit for each call to read or write.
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
    // A terminal tab's bridge (src/terminal.rs): this binary, run by zgx's
    // terminal, passing a shell's bytes to and from the engine.
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("terminal-bridge") {
        std::process::exit(terminal::bridge(&argv[2..]));
    }
    // This launch as it started, for Reload Zeron (src/relaunch.rs), before
    // anything below sets a variable; started by one, the launch it
    // replaces waited out first.
    relaunch::remember();
    // No type check after each reload unless asked (`ZGX_CHECK=1`): a debug
    // zgx host runs `luau-lsp analyze` over the whole app on every reload,
    // on a thread of its own that a newer reload doesn't stop. With several
    // chats saving under ui/ that piled up hundreds of luau-lsp processes
    // (Nov 1). `zgx check ui` is the check; run it on purpose.
    if std::env::var_os("ZGX_CHECK").is_none() {
        // SAFETY: first thing in main, before any thread is started.
        unsafe { std::env::set_var("ZGX_CHECK", "0") };
    }
    // The browser tab's pages on Linux (zgx-desktop's `webkitgtk`) are drawn
    // in GTK 3 offscreen windows, which can't make a GL context. Where
    // WebKitGTK (2.42 and later) shares a page's frames as GPU buffers
    // (DMA-BUF: a GPU it can render with, as on NVIDIA), it needs one in
    // this process to show them and aborts the app without it ("GDK is not
    // able to create a GL context"). Shared memory instead: the web process
    // still renders, and its frames come back as pixels zgx copies anyway.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DMABUF_RENDERER_FORCE_SHM").is_none() {
        // SAFETY: first thing in main, before any thread is started.
        unsafe { std::env::set_var("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1") };
    }
    // `zeron`'s command line (crates/cli), as the Zeron app's: help,
    // `--version`, `update`, `daemon` here; `headless`, `login`, `status`,
    // `plugin` and the engine's other subcommands in the engine helper beside
    // this app (which doesn't link the engine), with the same arguments. A
    // development build keeps its own launch words (intro, gallery, a
    // fixture, --inspect) and its bare launch, which would otherwise log as
    // the Zeron app does (in ~/.zeron).
    let mut open_url = None;
    // (This app's own version for crates/update, before `zeron update` or
    // the app's updater compares releases with it: a beta's isn't the
    // workspace's.)
    zeron_update::set_app_version(about::APP_VERSION);
    // The Zeron app's updater follows the channel on record on every
    // platform, a stable build's too (crates/update `follows_channels`).
    #[cfg(feature = "beta")]
    zeron_update::set_app_follows_channels();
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
                // (Its error is `main`'s: "Error: …", exit status 1.)
                return result.map_err(Into::into);
            }
            zeron_cli::Launch::Window { open_url: url, safe_mode } => {
                open_url = url;
                // Zeron's own interface (src/plugins/preview.rs safe mode):
                // as Alt (⌥) held as it opens.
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
            // Zeron's own template, whatever was in use (src/plugins/live.rs):
            // for one that breaks before its window can switch back.
            "--zeron-template" | "--safe-mode" => plugins::ask_zeron_template(),
            // (Development: a fixture under ui/ in a window of its own, as
            // the gallery's; with `ZERON_ZGX_DEV_PLUGINS`, plugins in it.)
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
    // (`ZGX_INSPECT_SOCKET=1`: debug builds alone, src/dev.rs.)
    inspect |= dev::inspect_asked();
    if inspect {
        // Devtools label every node with the script line that made it, and
        // turn the layout warnings on as they start. Asked for from the
        // first load, the scripts record those lines as they first mount;
        // otherwise zgx loads them all a second time just after the first
        // frame, so the window comes up twice (focus, scroll and anything
        // still loading lost on every launch). Nothing else changes: the
        // warnings were on under devtools already.
        if std::env::var_os("ZGX_LAYOUT_WARNINGS").is_none() {
            // SAFETY: no other thread runs yet (arguments only, above).
            unsafe { std::env::set_var("ZGX_LAYOUT_WARNINGS", "1") };
        }
    }
    // Where a launch opens (`opening`). Asking for `intro` still plays it.
    if matches!(screen, Screen::Intro) && !asked_for_intro {
        let session = auth::session_exists();
        match opening(session, session && finished_setup_before(), welcomed(), onboarded()) {
            Opening::Intro => {}
            Opening::Welcome => WELCOME.store(true, std::sync::atomic::Ordering::Relaxed),
            Opening::Setup => screen = Screen::Onboarding,
            Opening::Main => screen = Screen::Main,
        }
    }

    // The scripts this launch runs, compiled on a worker while AppKit, the
    // GPU and the window are set up (zgx's `compile_ahead`): the first load's
    // requires find them compiled. (After the last `set_var` above: it
    // starts a thread.)
    compile_ahead(&screen);
    // The engine, if none is running, started as the launch begins (on a
    // thread of its own), not once the first window is up: it's ready about
    // when the window is.
    if matches!(screen, Screen::Intro | Screen::Onboarding | Screen::Main) {
        engine::start_ahead();
    }

    let mut application = Application::new();
    for font in fonts() {
        application = application.font(font?);
    }
    // The Zeron app's links (`zeron://`: a clicked banner, a chat's link),
    // delivered to the app as Zeron.app's are (src/links.rs).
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
    // A clicked banner: Zeron forward on its chat (src/links.rs).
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
        // Launched on a link (`zeron <url>`).
        if let Some(url) = &open_url {
            links::open(url);
        }
    })?;
    // Quitting with "Keep Zeron running after you quit" off: the engine
    // stops once its work is done, asking first about any still running
    // (src/quit_prompt.rs). (Not for a relaunch: the app is coming back.)
    if !relaunch::asked() {
        quit_prompt::after_quit();
    }
    // Quitting: no speech model left loaded (Metal's device, a C++ static,
    // aborts the app at exit if one is; zeron_voice also does this at exit,
    // for a quit that never comes back here, as macOS's ⌘Q).
    zeron_voice::release_models();
    // Quitting: an update downloaded and never restarted for installs now,
    // so the next launch is on it (src/about.rs).
    about::install_on_quit();
    // Reload Zeron: the windows closed, a fresh launch in this one's place.
    relaunch::after_quit();
    Ok(())
}

/// Whether `args` are a development launch's own words (a screen, a
/// fixture, devtools), or none: not `zeron`'s command line.
fn dev_launch(args: &[String]) -> bool {
    args.iter().all(|arg| {
        matches!(arg.as_str(), "intro" | "onboarding" | "main" | "gallery" | "--inspect" | "--zeron-template" | "--safe-mode")
            || (arg.starts_with("fixture=") && arg.ends_with(".luau"))
    })
}

/// What `screen` loads first, compiled ahead with the design system it
/// lends (`ds`): the intro, then setup's `app.luau` it leads to; setup; the
/// main window's `app.luau` in `.live` as the last launch laid it (laid
/// again as the window opens: a file that changes then compiles at its
/// require, as before), else ui/'s; the gallery or a fixture.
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

/// The intro: a transparent, frameless window over the whole display, above
/// other windows, letting the pointer through until the script asks for it.
fn intro(cx: &mut WindowContext, inspect: bool) {
    cx.window.set_pointer_passthrough(true);
    let host = script_host(cx, "intro.luau");
    host.shared("onboarding.width", ONBOARDING_SIZE.0);
    host.shared("onboarding.height", ONBOARDING_SIZE.1);
    // Setup's window's corner radius, which the card ends on: the window
    // reports it once it exists.
    let radius = host.shared("onboarding.radius", 0.);
    // The intro's copy of setup's screen is never the window: it holds the
    // frame the window holds until `done`.
    host.shared("onboarding.arrived", false);
    // Setup's window is made hidden (`prepare`): the intro may ask for it at
    // launch, over the desktop.
    host.shared("onboarding.prepare_hidden", true);
    let setup: Rc<RefCell<Option<WindowHandle>>> = Rc::default();
    // Setup's `onboarding.arrived`, set once the window is its own.
    let arrival: Rc<RefCell<Option<Shared>>> = Rc::default();
    // Setup's `onboarding.epoch`: when the way in was taken, which its card
    // wall reckons its drift from, as the intro's copy of it does.
    let epoch: Rc<RefCell<Option<Shared>>> = Rc::default();
    // What the hand-off does with the two windows (src/intro_handoff.rs).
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
    // `prepare { x, y, w, h }`: setup's window at that rect (points from the
    // overlay's top left, where the intro draws its screen over it), once,
    // made hidden (its screen built and its first frame drawn meanwhile, so
    // the intro can ask for it at launch, over the desktop) until `reveal`
    // shows it whole.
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
            // Not a window yet, to the user or to Mission Control: shown by
            // `reveal`, under the scene.
            visible: false,
            ..onboarding_window()
        };
        let (prepared, radius, arriving, epoch_slot, setup_active) =
            (prepared.clone(), radius.clone(), arriving.clone(), epoch_slot.clone(), setup_active.clone());
        let handle = windows.open(options, move |cx| {
            *setup_active.borrow_mut() = Some(cx.ui.observe_window_active());
            radius.set(cx.window_info.corner_radius.with_untracked(|r| *r).into());
            // Devtools are one socket a process: the intro keeps them (run
            // `onboarding` to inspect setup).
            let host = script_host(cx, "app.luau");
            *arriving.borrow_mut() = Some(host.shared("onboarding.arrived", false));
            *epoch_slot.borrow_mut() = Some(host.shared("onboarding.epoch", 0.));
            serve(cx, host, "app.luau", false);
            // Keys stay with the intro until it hands over.
            prepared.prepared();
        });
        *opened.borrow_mut() = Some(handle);
    });
    // The way in taken (at `ui.now()`'s time, the argument): setup's window
    // shows, under the scene's picture, its card wall reckoned from then.
    let shown = handoff.clone();
    host.action("reveal", move |at| {
        if let (Some(epoch), Some(at)) = (&*epoch.borrow(), at.as_f64()) {
            epoch.set(Value::Num(at));
        }
        shown.reveal();
    });
    // The card has faded over setup's window: it takes over.
    host.action("done", move |_| {
        if let Some(arrived) = &*arrival.borrow() {
            arrived.set(Value::Bool(true));
        }
        handoff.done();
    });
    serve(cx, host, "intro.luau", inspect);
}

/// The script `entry` under `ui/` in the window.
fn open(cx: &mut WindowContext, entry: &str, inspect: bool) {
    let host = script_host(cx, entry);
    // (Development: `ZERON_ZGX_DEV_PLUGINS` loads plugin folders into a
    // fixture's window, no engine. src/plugins `dev_plugins`.)
    plugins::dev_plugins(&host);
    // (Development: `ZERON_ZGX_HOST_TOASTS=1` lays the host's toasts over a
    // fixture, a template in preview and a notice of each kind.)
    let chrome = plugins::host_bar::dev_toasts(cx);
    let floor = chrome.is_some().then(|| host.shared("toast_floor", 16.));
    serve_with(cx, host, entry, inspect, chrome, menu_bar::Role::Bar);
    if let Some(floor) = floor {
        plugins::host_bar::follow(floor);
    }
}

/// The main window: app.luau as the shell (`window` = "main"), where setup
/// is app.luau as onboarding.
fn open_main(cx: &mut WindowContext, inspect: bool) {
    // The active template laid over Zeron's own, in `<data>/templates/.live/`
    // (src/plugins/live.rs): the host's file is fixed as it's made, so it's
    // that folder's, whichever template is in use.
    // (A beta: the sidebar as it was in the app it replaces.)
    if cfg!(feature = "beta") {
        let from = engine::data_dir().map(|dir| dir.join("ui-settings.json"));
        let state = zgx_script::app_data_dir(APP_ID).map(|dir| dir.join("script-state").join("app.luau"));
        carried_settings::carry(from.as_deref(), state.as_deref());
    }
    let live = plugins::prepare_live();
    zgx::profile::mark("templates laid");
    let host = script_host_at(cx, live, "app.luau");
    host.shared("window", "main");
    // Plugins and your templates (src/plugins): the main window's alone.
    plugins::install(cx, &host);
    // The host's own toasts over it (a template in preview, a switch you
    // didn't make, signing keys, safe mode at launch).
    let chrome = plugins::host_bar::view(cx, host.shared("zeron.locale", "en").signal());
    // Where the app's toasts stand, over the host's (host_bar.rs `follow`).
    let floor = host.shared("toast_floor", 16.);
    let view = serve_with(cx, host, "app.luau", inspect, Some(chrome), menu_bar::Role::Bar);
    plugins::host_bar::follow(floor);
    // What zgx reports of the window's elements, for plugins' places.
    plugins::set_view(view);
    // Launch's allocator peak handed back once it has settled (src/heap.rs).
    heap::install(cx);
}

/// Where finishing setup on this Mac is remembered: a launch signed in
/// opens the main window once it's there.
fn onboarded_marker() -> Option<PathBuf> {
    zgx_script::app_data_dir(APP_ID).map(|dir| dir.join("onboarded"))
}

fn onboarded() -> bool {
    onboarded_marker().is_some_and(|path| path.is_file()) || (cfg!(feature = "beta") && finished_in_zeron_app())
}

/// This launch welcomes someone who already had Zeron to this interface.
static WELCOME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where that welcome having been seen on this computer is remembered.
fn welcomed_marker() -> Option<PathBuf> {
    zgx_script::app_data_dir(APP_ID).map(|dir| dir.join("welcomed"))
}

fn welcomed() -> bool {
    welcomed_marker().is_some_and(|path| path.is_file())
}

/// Whether someone signed in had finished setup, here or in the Zeron app.
fn finished_setup_before() -> bool {
    onboarded_marker().is_some_and(|path| path.is_file()) || finished_in_zeron_app()
}

/// Where a launch that asked for no screen opens.
#[derive(Debug, PartialEq, Eq)]
enum Opening {
    /// The intro, then setup from its start.
    Intro,
    /// The intro, then their username and card only (`welcome_due`).
    Welcome,
    /// Setup at once, where sign-in leads (src/auth.rs).
    Setup,
    /// The main window.
    Main,
}

/// Where a launch opens: signed in on an earlier run, no intro, setup at once
/// (the first launch of this interface by someone who finished setup before
/// is the exception: the intro, then their username and card, once), or the
/// main window once setup was finished on this computer. Setup finished
/// without an account opens the main window too: it works without one
/// (screens/shell), and only the session was asked here before, so whoever
/// went on without signing in saw the intro and setup on every launch.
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

/// Whether someone signed in gets the welcome: they'd finished setup before and
/// haven't seen it. (Mid-way through their first setup, they carry on with that.)
fn welcome_due(finished_before: bool, welcomed: bool) -> bool {
    finished_before && !welcomed
}

/// Whether setup was finished in the Zeron app's own interface before this
/// one replaced it (its `onboardingCompleted` in the data dir's
/// ui-settings.json, crates/ui settings.rs): someone who has used Zeron isn't
/// walked through it again.
fn finished_in_zeron_app() -> bool {
    engine::data_dir()
        .and_then(|dir| std::fs::read(dir.join("ui-settings.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|settings| settings["onboardingCompleted"].as_bool() == Some(true))
}

/// How long a window's scripts get to load; zgx's 500 ms is too short for
/// `app.luau` on a slow machine (#1561).
const LOAD_BUDGET: Duration = Duration::from_secs(5);

fn script_limits() -> zgx_script::Limits {
    zgx_script::Limits { load: LOAD_BUDGET, ..Default::default() }
}

/// A host for the script `entry` under `ui/`, with what every window gives
/// its scripts.
fn script_host(cx: &mut WindowContext, entry: &str) -> ScriptHost {
    script_host_at(cx, ui_dir().join(entry), entry)
}

/// `script_host`, its script at `path` (the main window's, in its template's
/// folder).
fn script_host_at(cx: &mut WindowContext, path: PathBuf, entry: &str) -> ScriptHost {
    // Zeron's design system, lent to the window's plugins (`@ds`).
    let lent = path.clone();
    // A long chat's heap, past 32 MB, collected aiming for 150% of what's in
    // use rather than Luau's double: its rows' nodes, which the collector
    // can't see the size of, go sooner (zgx #1837, the carry it replaces).
    let host = plugins::lend_design_system(
        ScriptHost::new(&cx.ui.runtime, path).app_id(APP_ID).large_heap_goal(150).limits(script_limits()),
        &lent,
    );
    errors::attach_host(&host, entry);
    // The network, for `ui.fetch` and remote images: the app's scripts, and
    // plugins granted "network" (zgx's own transport; a plugin without the
    // grant reaches none).
    zgx_run::install_fetcher(&host);
    host.window_chrome(
        cx.window_info.titlebar_area.clone(),
        cx.window_info.controls.clone(),
    );
    host.window_zoom(&cx.ui);
    // `ui.window.size` (the lightbox fills the window with it).
    host.window_size(cx.viewport.clone());
    // `ui.window.full_screen` and its transition (macOS's animation, going
    // in or out, and how long it takes): the title bar's controls slide
    // over to where the traffic lights were, in step with it.
    {
        let transition = cx.full_screen_transition.clone();
        host.window_full_screen(cx.window_info.fullscreen.clone(), move || {
            transition.get().map(|transition| match transition {
                zgx_desktop::FullScreenTransition::Entering(duration) => (true, duration.as_secs_f64()),
                zgx_desktop::FullScreenTransition::Leaving(duration) => (false, duration.as_secs_f64()),
            })
        });
    }
    // The platform the window is on ("macos", "linux", "windows"): what the
    // window's own buttons are (ds/title_bar: macOS's traffic lights).
    host.shared("platform", std::env::consts::OS);
    if let Ok(step) = std::env::var("ZERON_ZGX_STEP") {
        host.shared("onboarding.start", step.as_str());
    }
    // Their username and card only (`welcome_due`).
    if WELCOME.load(std::sync::atomic::Ordering::Relaxed) {
        host.shared("onboarding.welcome", true);
    }
    // Every page again, whatever the account and this Mac have finished.
    if std::env::var_os("ZERON_ZGX_REPLAY").is_some() {
        host.shared("onboarding.replay", true);
    }
    // ds/transcript's trace (`ZERON_ZGX_TRACE_TRANSCRIPT=1`): the hover lane
    // and the rows' heights as they change, a line each on stdout.
    if std::env::var("ZERON_ZGX_TRACE_TRANSCRIPT").is_ok_and(|v| v == "1") {
        host.shared("trace.transcript", true);
    }
    // How much the desktop blurs behind the glass (`window.blur`), for the
    // glass's tint (ds/material).
    desktop_blur::install(cx, &host);
    let window = cx.window.clone();
    host.action("close", move |_| window.close());
    // Full screen, entered or left (`ui.invoke("window.full_screen", on)`),
    // as the green button does: macOS animates it, and `ui.window`'s
    // full_screen and its transition say so (a fixture drives the title
    // bar's slide with it).
    let window = cx.window.clone();
    host.action("window.full_screen", move |on| window.set_fullscreen(matches!(on, Value::Bool(true))));
    // Reload Zeron: the app quits and starts again, the same launch
    // (src/relaunch.rs).
    let windows = cx.windows.clone();
    host.action("app.relaunch", move |_| relaunch::ask(|| windows.quit()));
    // Setup finished: remembered, and the main window opens in its place.
    let (window, windows) = (cx.window.clone(), cx.windows.clone());
    let left = std::cell::Cell::new(false);
    host.action("app.open_main", move |_| {
        // (Once a window, as `app.onboard`: no second main window.)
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
        // (Through setup in this interface, however they came: no welcome after.)
        if let Some(path) = welcomed_marker() {
            let _ = path.parent().map(std::fs::create_dir_all);
            if let Err(error) = std::fs::write(&path, b"") {
                eprintln!("zeron-zgx: the welcome wasn't remembered: {error}");
            }
        }
        windows.open(main_window(), move |cx| open_main(cx, false));
        window.close();
    });
    // Signed out in the main window: setup again, in its window.
    let (window, windows) = (cx.window.clone(), cx.windows.clone());
    let left = std::cell::Cell::new(false);
    host.action("app.onboard", move |_| {
        // (Once a window: asked again before it has closed, no second setup.)
        if left.replace(true) {
            return;
        }
        // (Whoever signs in next is someone else's first run, not this welcome.)
        WELCOME.store(false, std::sync::atomic::Ordering::Relaxed);
        windows.open(onboarding_window(), move |cx| open(cx, "app.luau", false));
        window.close();
    });
    // A web page in the browser (a post's draft on X, a link's Open), or a
    // `mailto:` in the mail app: what a link's `href` opens. Anything else
    // is ignored.
    host.action("open_url", |url| {
        // A link carries out what a preview put in it.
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
    // Scripts can't reach the text selection (zgx gives Luau no API for it):
    // `read_selection` puts it in the shared state `selection`, and
    // `clear_selection` ends it.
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
    // `appearance(dark)`: the windows' own chrome (the traffic lights, the
    // title bar's material; Windows' caption buttons and Mica) in the
    // theme's appearance, `true` dark, `false` light, nil the system's. zgx
    // themes the content only.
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
    // Whether the system asks for no transparency (Windows' Transparency
    // effects off): every glass solid (src/transparency.rs).
    transparency::install(cx, &host);
    // LaTeX math laid out for `ds/math` (src/math.rs): every window.
    math::install(&host);
    // Mermaid diagrams drawn for `ds/mermaid` (src/mermaid.rs).
    mermaid::install(&host);
    // A slider's detents tapped under the trackpad (src/haptics.rs).
    haptics::install(&host);
    // The engine's account (src/auth.rs), this Mac's agents (src/agents.rs)
    // and GitHub for Cloud (src/github.rs): every window but the intro's.
    if entry != "intro.luau" {
        auth::install(cx, &host);
        agents::install(&host);
        mcp::install(&host);
        acp_registry::install(cx, &host);
        github::install(cx, &host);
        // Cloud and Billing (src/cloud.rs): Settings' pages, the new chat's
        // Cloud choice.
        cloud::install(cx, &host);
        // The sessions behind the main window (src/sessions.rs).
        sessions::install(cx, &host);
        // What there is to update, on every device (src/updates.rs).
        updates::install(&host);
        // Adding a project, removing one (src/projects.rs).
        projects::install(&host);
        // A session's files (src/files.rs): the files pane and editor.
        files::install(cx, &host);
        // The composer's `/` commands and `$` skills, from the engine.
        completion::install(&host);
        // What a tool row opens to: its whole output or diff, fetched.
        tool_details::install(&host);
        // Appshots: the frontmost window, captured on its shortcut.
        appshots::install(cx, &host);
        // The panel's terminal tabs (src/terminal.rs).
        terminal::install(cx, &host);
        // The panel's home: run actions, the branch's totals (src/session_home.rs).
        session_home::install(&host);
        engine_update::install(cx, &host);
        // A chat: its transcript, sending, approvals (src/chat.rs).
        chat::install(cx, &host);
        // Holding to dictate, and Settings → Voice (src/dictation.rs).
        dictation::install(cx, &host);
        // Agent visuals in a transcript (src/visuals.rs).
        visuals::install(cx, &host);
        // Settings' account, organization and engine calls (src/settings.rs).
        settings::install(cx, &host);
        // The installed fonts, for Settings → Appearance's font pickers
        // (src/fonts.rs).
        fonts::install(&host);
        // Settings → About & updates: versions and the engine's updater
        // (src/about.rs).
        about::install(cx, &host);
        // `zeron://` links the system handed the app (src/links.rs).
        links::install(&host);
        // Your imported VS Code themes (src/themes.rs).
        themes::install(cx, &host);
    }
    host
}

/// The selection for scripts: its text, and its first and last lines as they
/// show, in the window's points (`top`, `bottom`). Either is missing while the
/// row holding that end is scrolled away. Nil with nothing selected.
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

/// Every window's native appearance: dark, light, or (`None`) the system's.
#[cfg(target_os = "macos")]
fn set_appearance(_window: &zgx_desktop::WindowHandle, dark: Option<bool>) {
    use objc2::{class, msg_send, runtime::AnyObject};
    use objc2_foundation::NSString;
    // SAFETY: `+[NSApplication sharedApplication]` and `+[NSAppearance
    // appearanceNamed:]` return objects AppKit keeps (unretained, used at
    // once); `-[NSApplication setAppearance:]` takes one or nil. On the main
    // thread, as every host action runs.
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

/// The window's own chrome in the theme's appearance, or (`None`) the
/// system's: Windows' caption buttons (zgx's, which follow the window's
/// theme, not zgx's) and its Mica, and Linux's dark or light variant. Per
/// window: there's no app-wide one.
#[cfg(not(target_os = "macos"))]
fn set_appearance(window: &zgx_desktop::WindowHandle, dark: Option<bool>) {
    use zgx::theme::Appearance;
    window.set_theme(dark.map(|dark| if dark { Appearance::Dark } else { Appearance::Light }));
}

/// What a menu over selected text does (zgx keeps its own menu's actions from
/// scripts): `copy_selection`, as rich text and plain; `look_up_selection`;
/// `select_all`, in the region the selection is in. The platform they go
/// through is the caller's to fill in.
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

/// Loads `host`'s scripts into the window, reloading them as they change,
/// with devtools when asked.
fn serve(cx: &mut WindowContext, host: ScriptHost, entry: &str, inspect: bool) -> zgx::compose::ViewHandle {
    serve_with(cx, host, entry, inspect, None, menu_bar::Role::Bar)
}

/// `serve`, for a sheet in a window of its own (a plugin's or a template's
/// consent): its commands, if any, are never the app's menu bar, which
/// stays the window's that has it (src/menu_bar.rs).
fn serve_sheet(cx: &mut WindowContext, host: ScriptHost, entry: &str, inspect: bool) -> zgx::compose::ViewHandle {
    serve_with(cx, host, entry, inspect, None, menu_bar::Role::Sheet)
}

/// `serve`, with what the host draws above the scripts' view (`chrome`: the
/// main window's own bar, src/plugins/host_bar.rs), outside anything the
/// scripts build.
fn serve_with(
    cx: &mut WindowContext,
    host: ScriptHost,
    entry: &str,
    inspect: bool,
    chrome: Option<zgx::compose::View>,
    role: menu_bar::Role,
) -> zgx::compose::ViewHandle {
    let _ = host.reload();
    // (The scripts' garbage is collected as the window goes idle, by zgx
    // itself: `zgx::idle`. The app once looked for quiet twice a second.)
    cx.tasks.spawn(host.watch(Duration::from_millis(250)));
    if inspect {
        zgx_script::inspect::prepare();
    }
    // A press travels 6 points before it's a drag, so a click that wavers
    // stays a click (a tab's above all). On macOS only: it gives no setting
    // (zgx's own is 4); elsewhere zgx follows the system's.
    #[cfg(target_os = "macos")]
    cx.ui.input.set_drag_threshold(6.);
    // The platform, which the selection's Copy and Look Up go through, is
    // found as the view mounts.
    let platform = selection_platform(cx, &host);
    // An editor's menu (ds/editor_menu): Cut, Copy, Paste, Select All, Look Up.
    editor_menu::install(&host, cx.ui.downgrade(), platform.clone());
    // A picture copied or shown in Finder (the lightbox's).
    images::install(&host, platform.clone());
    // A picture pasted into the composer, written out to send.
    pasted::install(&host, platform.clone());
    // A page's icon, for the panel's browser tab.
    favicons::install(&host);
    // The project's dev servers, for the browser tab's start page.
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
    // Reload interface: every script evaluated again and the window's
    // interface mounted anew, as a save under ui/ does (state kept), on the
    // next turn rather than inside the command that asks. (The host is held
    // only while the window is open.)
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
    // A menu item from the command palette (`run_menu_command`), on the next
    // turn rather than inside the script that asks.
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
    // The window's corner radius as it is now, for the scripts' cards to stay
    // concentric with it (`window.corner_radius`, ui/ds/tokens.luau): on
    // Windows 11 8, square while maximized or in full screen (Windows rounds
    // neither), and on Windows 10 (0 from zgx). Windows' alone: macOS's cards
    // keep their own corner, and zgx knows no other platform's (it says 0).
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
            // The scripts' last word before what they saved is written: a
            // save still waiting on a timer (the new chat's draft,
            // ui/screens/chat/shared.luau) goes now, as no timer fires
            // after this. (Read at once: setting it runs what follows it.)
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

/// Whether a window at `bounds` fills its monitor's work area (the screen less
/// the taskbar): maximized, as a frameless window's client is then (winit
/// fits it to the work area), within a pixel.
#[cfg(windows)]
fn fills_work_area(bounds: &zgx_desktop::WindowBounds) -> bool {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    };
    let Some((x, y)) = bounds.position else { return false };
    let (w, h) = (bounds.size.0 as i32, bounds.size.1 as i32);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the monitor nearest the window's middle (always one, by the
    // flag), and a MONITORINFO sized as the call asks.
    let found = unsafe { GetMonitorInfoW(MonitorFromPoint(POINT { x: x + w / 2, y: y + h / 2 }, MONITOR_DEFAULTTONEAREST), &mut info) } != 0;
    let work = info.rcWork;
    found && ((work.right - work.left) - w).abs() <= 1 && ((work.bottom - work.top) - h).abs() <= 1
}
#[cfg(not(windows))]
fn fills_work_area(_bounds: &zgx_desktop::WindowBounds) -> bool {
    false
}

/// The scripts' commands as the app's menu bar while this window has it
/// (src/menu_bar.rs: one bar for the whole app, the last opened window's
/// that has one; a sheet never takes it), and each item it shows chosen
/// here run in this window's scripts; and the bar's items listed for the
/// command palette. Keep what it returns while the window lives: dropped,
/// the bar is the next window's again.
fn serve_commands(cx: &mut WindowContext, host: &ScriptHost, role: menu_bar::Role) -> (menu_bar::Served, Option<zgx::reactive::Effect>) {
    // The host's own items follow a template going in and out of preview.
    let preview = cx.ui.runtime.signal(plugins::preview::current());
    let heard = preview.clone();
    plugins::preview::on_change(move |now| {
        heard.set(now.cloned());
    });
    // What the menus hold, for the command palette (`app.menu_commands`):
    // where the system draws no menu bar (Windows, Linux: zgx's drawn one
    // isn't mounted, src/plugins/host_bar.rs) the palette is how a pointer
    // reaches each item. The bar `menu_bar` makes of this window's commands;
    // their shortcuts are zgx's key bindings still. (A sheet's bar is the
    // window's under it: nothing of its own to list.)
    let listing = (role == menu_bar::Role::Bar).then(|| {
        let listed = host.shared("app.menu_commands", Value::List(Rc::from([])));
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
        // The host's own items (no script's: `zeron.` is the host's, and the
        // bar leaves the scripts' out): a way back from any template, and
        // keeping the one in preview, from any window.
        if action.0.starts_with(menu_bar::HOST_COMMANDS) {
            plugins::host_command(&action.0);
            return;
        }
        // A sheet's bar is the window's under it: its items aren't the
        // sheet's to run.
        if role == menu_bar::Role::Sheet {
            return;
        }
        if !run.run_command(&action.0) {
            eprintln!("zeron-zgx: menus: {} chosen, but no command of this window runs it", action.0);
        }
    });
    (served, listing)
}

/// Every item of the menus (`bar`), in their order, for the command
/// palette: `{ id, title, menu, key }`, `key` as the scripts wrote it where
/// the item has its shortcut (`all`'s). Not the host's Keep: that's the
/// preview toast's, never a script's to run.
fn palette_commands(bar: &[zgx_desktop::AppMenu], all: &[zgx_script::Command]) -> Value {
    fn walk(menu: &str, entries: &[zgx_desktop::AppMenuEntry], all: &[zgx_script::Command], out: &mut Vec<Value>) {
        for entry in entries {
            match entry {
                zgx_desktop::AppMenuEntry::Item { label, action, accelerator, .. } if action.0 != plugins::KEEP_TEMPLATE => {
                    let key = accelerator.as_ref().and_then(|_| match all.iter().find(|c| c.id == action.0) {
                        Some(command) => command.key.clone(),
                        // The host's own way back has its key too.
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

/// A menu item run from the command palette (`app.run_menu_command`, the
/// id `palette_commands` gave it), on the next turn, as its menu item would:
/// the host's way back to Zeron v3, or a script's command. A plugin's waits
/// until a template in preview is kept, as the host's dangerous actions do.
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

/// The glass under Zeron's window: the under-window blur alone, untinted
/// (`plain`), which the theme's frost (`glass.tint`, Zeron's `glass` at
/// 0.80) tints, on every platform. On Windows that's the acrylic accent's
/// blur of what's behind the window (zgx #1495), gpui's `Blurred`, as the
/// shipping app's: the frost values are that app's, made for it. The
/// material's own backdrop there is Mica, which blurs nothing (solid under
/// the frost); Acrylic, a transient material's, adds the system's tint
/// under it and goes solid whenever the window isn't active. With
/// Transparency effects off, plain glass goes solid (zgx #1496).
fn zeron_glass() -> Glass {
    Glass::new(GlassMaterial::UnderWindowBackground).plain()
}

/// Zeron's window: an inset title bar over the colourless under-window
/// blur, which the theme's `background` tints (the shipping app's glass).
fn zeron_window(width: f64, height: f64) -> WindowOptions {
    WindowOptions {
        title: "Zeron".into(),
        width,
        height,
        decorations: cfg!(target_os = "macos"),
        titlebar: Titlebar::Inset,
        glass: Some(zeron_glass()),
        // (Windows: the caption buttons keep to the title row at any zoom,
        // the bar's whole 38, as Zeron's: shell.rs
        // `render_windows_caption_controls`, `Theme::TITLEBAR_HEIGHT`.)
        caption_height: Some(38.),
        ..Default::default()
    }
}

/// Setup: a fixed size, placed by the intro's hand-off (or the platform),
/// on the glass as every window is; its frame (ds.Onboarding.Frame) covers
/// it with its own colour when the app is opaque.
fn onboarding_window() -> WindowOptions {
    WindowOptions {
        resizable: false,
        ..zeron_window(ONBOARDING_SIZE.0, ONBOARDING_SIZE.1)
    }
}

/// The main window: resizable, its frame kept across launches.
fn main_window() -> WindowOptions {
    placed(WindowOptions {
        min_size: Some((760., 500.)),
        frame_autosave: Some("zeron-zgx-main".into()),
        ..zeron_window(1240., 820.)
    })
}

/// A window put where `ZERON_ZGX_FRAME` says (`x,y,w,h,scale`: its corner
/// and size in physical pixels, and the display's scale), its frame neither
/// read from nor kept for the person's own window: scripts/smoke.sh's small
/// corner window.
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

/// The scripts: this folder's `ui/`, or `ZERON_ZGX_UI` (scripts/smoke.sh's
/// frozen copy, which other saves under ui/ can't reload mid-run), or, in
/// an installed Zeron app (the beta), the copy packaged with it (with
/// `plugins-builtin` beside it).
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

#[cfg(all(feature = "beta", not(test)))]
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

/// Geist (the iOS app's, copied into `fonts/` so this folder builds on its
/// own) for the interface, Instrument Serif (zeron.sh's) for display type.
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
mod glass_tests {
    /// The window's glass is the under-window blur alone on every
    /// platform: on Windows, the acrylic accent's blur the shipping app's
    /// frost was made for, not Mica, which blurs nothing.
    #[test]
    fn the_window_s_glass_is_plain_everywhere() {
        let glass = super::zeron_glass();
        assert_eq!(glass.material, super::GlassMaterial::UnderWindowBackground);
        assert!(glass.plain);
    }
}

#[cfg(test)]
mod welcome_tests {
    /// Someone who'd finished setup gets it once; someone new, or mid-way through
    /// their first setup, doesn't.
    #[test]
    fn the_welcome_is_for_who_had_finished_setup_and_only_once() {
        assert!(super::welcome_due(true, false));
        assert!(!super::welcome_due(true, true));
        assert!(!super::welcome_due(false, false));
    }

    /// Setup finished without an account opens the main window on the next
    /// launch, as it does signed in; the intro is for whoever hasn't finished it.
    #[test]
    fn setup_finished_without_an_account_opens_the_main_window() {
        use super::{Opening, opening};
        // (session, finished before, welcomed, onboarded here)
        assert_eq!(opening(false, false, false, true), Opening::Main);
        assert_eq!(opening(false, false, false, false), Opening::Intro);
        assert_eq!(opening(true, false, false, true), Opening::Main);
        assert_eq!(opening(true, false, false, false), Opening::Setup);
        assert_eq!(opening(true, true, false, true), Opening::Welcome);
        assert_eq!(opening(true, true, true, true), Opening::Main);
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
            &["zeron://open"][..],
        ] {
            let mut cmd = vec!["zeron.exe".to_owned()];
            cmd.extend(args.iter().map(|s| (*s).to_owned()));
            assert!(
                !is_metadata_cli_command(&cmd),
                "{cmd:?} should NOT bypass packaged verification"
            );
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
}
