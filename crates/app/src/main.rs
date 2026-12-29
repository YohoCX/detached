#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(clippy::unwrap_used, clippy::expect_used)]

use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use detached_app::{actions, files, keymap, owner, shell};
use detached_core::app_log;
use detached_core::logger;
use detached_core::owner::Bound;
use detached_core::state::AppState;
use detached_core::store::Tiers;
use gpui_kit::{App, QuitMode, WindowingRequest};
use kernel::host::{self, Identity};
use kernel::ui_state;

#[cfg(debug_assertions)]
mod session_cli;

/// Set once interactive desktop launch is decided, so headless and CLI runs never pop dialogs.
static INTERACTIVE: AtomicBool = AtomicBool::new(false);

struct Launch {
    smoke: bool,
    service: bool,
    headless: bool,
    paths: Vec<PathBuf>,
    bound: Option<Bound>,
    core: Arc<AppState>,
    #[cfg(unix)]
    terminal_broker: Result<Option<kernel::pty::Ptys>, String>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    signals: Option<detached_core::os::Sigterm>,
}

fn main() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    detached_core::proc::run_agent_leash();
    #[cfg(target_os = "linux")]
    exec_appimage_cli();
    install_panic_hook();
    let args: Vec<String> = std::env::args().collect();
    #[cfg(unix)]
    if ran_terminal(&args) {
        return;
    }
    // Before GPUI starts any thread: the self-test sets environment variables.
    #[cfg(unix)]
    if let Some(dest) = args.iter().skip_while(|a| *a != "--self-test").nth(1) {
        let ok = detached_core::selftest::run(dest.as_ref());
        std::process::exit(if ok { 0 } else { 1 });
    }
    let smoke = args.iter().any(|a| a == "--smoke");
    let session = cfg!(debug_assertions) && args.iter().any(|a| a == "--session");
    let service = cfg!(any(target_os = "linux", target_os = "macos"))
        && !smoke
        && !session
        && args.iter().any(|a| a == "--host-service");
    let headless =
        !smoke && !session && (service || args.iter().any(|a| a == "--headless") || no_display());
    INTERACTIVE.store(!smoke && !session && !headless, Ordering::Relaxed);
    let paths = if session {
        vec![]
    } else {
        files::cli_paths(&args)
    };
    let kind = if smoke {
        "a trial start"
    } else if session {
        "one session of the console"
    } else if service {
        "the host service"
    } else if headless {
        "a host without a window"
    } else {
        "the app with its windows"
    };
    let bound = if smoke || session {
        start_log(kind);
        None
    } else if let Some(bound) = claim(kind, headless, service, &paths) {
        Some(bound)
    } else {
        return;
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if bound.is_some()
        && let Ok(dir) = detached_core::paths::config_dir()
    {
        _ = detached_core::crash::install(&dir);
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let signals = service.then(|| detached_core::os::Sigterm::watch().unwrap_or_else(|e| fail(e)));
    let core = match AppState::boot() {
        Ok(s) => s,
        Err(e) => {
            drop(bound);
            fail(e);
        }
    };
    #[cfg(target_os = "linux")]
    let core = {
        let mut core = core;
        if service {
            core.use_host_env_key();
        }
        core
    };
    let core = Arc::new(core);
    #[cfg(debug_assertions)]
    if let Some(i) = args.iter().position(|a| a == "--session") {
        session_cli::run(core, &args[i + 1..]);
    }
    #[cfg(unix)]
    let terminal_broker = if bound.is_some() {
        configure_terminal_broker(core.config_dir.clone(), service)
    } else {
        Ok(None)
    };
    run(Launch {
        smoke,
        service,
        headless,
        paths,
        bound,
        core,
        #[cfg(unix)]
        terminal_broker,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        signals,
    });
}

#[cfg(target_os = "linux")]
fn exec_appimage_cli() {
    if std::env::var_os("APPIMAGE").is_some()
        && std::env::var_os("ARGV0").is_some_and(|arg| {
            std::path::Path::new(&arg).file_name() == Some("detached-cli".as_ref())
        })
    {
        use std::os::unix::process::CommandExt;

        let exe = std::env::current_exe().unwrap_or_else(|e| fail(e));
        fail(
            std::process::Command::new(exe.with_file_name("detached-cli"))
                .args(std::env::args_os().skip(1))
                .env_remove("ARGV0")
                .exec(),
        );
    }
}

fn run(launch: Launch) {
    let Launch {
        smoke,
        service,
        headless,
        paths,
        bound,
        core,
        #[cfg(unix)]
        terminal_broker,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        signals,
    } = launch;
    let (ui, ui_problem) = ui_state::load(&core.config_dir);
    let text_size = core.get_settings().text_size();
    let app = application(headless, smoke);
    // Before `run`: macOS delivers the files Finder opens us with once the app has launched.
    let (urls, opened) = futures::channel::mpsc::unbounded();
    app.on_open_urls(move |u| _ = urls.unbounded_send(u));
    #[cfg(target_os = "macos")]
    app.on_reopen(|cx| {
        if kernel::workspace::windows(cx).is_empty() {
            let shown = owner::show(owner::current_display(), cx);
            kernel::spawn(cx, async move |cx| {
                if let Err(e) = shown.await {
                    let msg = e.to_string();
                    if cx.update(|cx| kernel::workspace::windows(cx).is_empty()) {
                        record_failure(&msg);
                        if should_alert() {
                            cx.background_executor()
                                .spawn(async move { detached_core::os::alert("Detached", &msg) })
                                .detach();
                        }
                    } else {
                        cx.update(|cx| kernel::activity::say(msg, true, cx));
                    }
                }
            })
            .detach();
        }
    });
    app.run(move |cx: &mut App| {
        cx.on_app_quit(|_| async { logger::end("Detached quits") })
            .detach();
        gpui_kit::init(cx);
        cx.set_app_identity("com.w-devs.detached", "Detached");
        actions::init(cx);
        ui_state::install(ui, cx);
        detached_app::appearance::seed_text_size(text_size, cx);
        kernel::init(core.clone(), cx);
        #[cfg(unix)]
        match terminal_broker {
            Ok(Some(ptys)) => kernel::pty::install(ptys, cx),
            Err(problem) => kernel::activity::say(
                format!("Persistent terminal setup failed: {problem}"),
                true,
                cx,
            ),
            Ok(None) => {}
        }
        if let Some(problem) = ui_problem {
            kernel::activity::Activity::config_problem(&problem, cx);
        }
        let keys = keymap::load(core, cx);
        kernel::invalidate::watch(cx);
        detached_app::register(cx);
        if headless {
            detached_app::appearance::init(cx);
        }
        if !smoke {
            detached_app::remote::install(service, cx);
            shell::start_waiting_alerts(cx);
        }
        #[cfg(target_os = "macos")]
        mac::init(keys, cx);
        #[cfg(not(target_os = "macos"))]
        keys.detach();
        owner::watch_window_close(headless, cx);
        // Before the window: the tabs it restores start their shells as it opens.
        if let Some(bound) = bound {
            let read = |scope: kernel::calls::ScopeId, q: &str, cx: &mut App| {
                host::query_in(cx, scope, &Identity::owner(), q)
            };
            if let Err(e) = owner::attach(bound, read, cx) {
                fail(e);
            }
        }
        owner::sync_display(cx);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(signals) = signals {
            watch_sigterm(signals, cx);
        }
        if !headless {
            open_ui(smoke, paths, cx);
        }
        files::listen(opened, cx);
        if smoke {
            // Opening the window drew its first frame. Presenting it is not awaited: a hidden
            // or occluded window gets no frames. Linux's event loop drops a quit made before it runs.
            kernel::spawn(cx, async |cx| cx.update(|cx| cx.quit())).detach();
        } else {
            run_startup_chores(cx);
            kernel::agents::start(cx);
            kernel::session::probe::start(cx).detach();
            if !headless {
                kernel::update::start(cx);
                detached_app::today::welcome(cx);
            }
        }
        if !headless && !smoke {
            cx.activate(true);
        }
    });
}

fn open_ui(smoke: bool, paths: Vec<PathBuf>, cx: &mut App) {
    let opened = if smoke {
        shell::open_smoke(cx)
    } else {
        shell::open(cx)
    };
    if let Err(e) = opened {
        fail(e);
    }
    files::open_paths(cx, paths);
}

/// Takes the data directory before boot migrations, atomically. Another launch hands off to its owner, and gets None.
fn claim(kind: &str, headless: bool, service: bool, paths: &[PathBuf]) -> Option<Bound> {
    #[cfg(not(target_os = "linux"))]
    let _ = service;
    let tiers = Tiers::detect().unwrap_or_else(|e| fail(e));
    let bound = match owner::claim_or_handoff(&tiers.data, headless, paths) {
        Ok(bound) => bound?,
        #[cfg(target_os = "linux")]
        Err(e) if service && detached_core::owner::is_in_use(&e) => {
            eprintln!("detached: {e}");
            std::process::exit(owner::service::OWNER_IN_USE);
        }
        Err(e) => fail(e),
    };
    start_log(kind);
    #[cfg(target_os = "macos")]
    let recovered = detached_core::update::recover_running_app().unwrap_or_else(|e| {
        logger::warn(
            "update",
            format!("Could not look after the last update: {e}"),
        );
        None
    });
    #[cfg(target_os = "macos")]
    if let Some(exe) = recovered {
        use std::os::unix::process::CommandExt;
        detached_core::update::mark_undone(&tiers.data);
        drop(bound);
        logger::end("The update was not finished: the version before it starts");
        fail(
            std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .exec(),
        );
    }
    Some(bound)
}

fn start_log(kind: &str) {
    if let Ok(tiers) = Tiers::detect() {
        logger::start(&tiers.data, kind);
    }
}

/// Runs as the helper of one terminal, when started as one.
#[cfg(unix)]
fn ran_terminal(args: &[String]) -> bool {
    let [_, flag, dir] = args else {
        return false;
    };
    if flag != "--pty-broker" {
        return false;
    }
    #[cfg(target_os = "macos")]
    hide_from_dock();
    detached_app::terminal::run_broker(dir.into());
    true
}

fn application(headless: bool, smoke: bool) -> gpui_kit::Application {
    let hidden = smoke && cfg!(target_os = "macos");
    #[cfg(target_os = "macos")]
    if hidden {
        hide_from_dock();
    }
    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    match (headless, hidden) {
        (true, _) => app
            .with_windowing(WindowingRequest::Headless)
            .with_quit_mode(QuitMode::Explicit),
        (_, true) => app.with_windowing(WindowingRequest::Headless),
        _ => app,
    }
}

/// The trial run of an update and the helper of each terminal run beside the app, and the Dock would keep their icons. It
/// hears of an app before GPUI can set a policy, by this key of the bundle.
#[cfg(target_os = "macos")]
fn hide_from_dock() {
    use objc2_foundation::{NSBundle, ns_string};
    if let Some(info) = NSBundle::mainBundle().infoDictionary() {
        let (yes, key) = (ns_string!("1"), ns_string!("LSUIElement"));
        // SAFETY: the main bundle keeps its info in a mutable dictionary, and nothing reads it yet.
        let () = unsafe { objc2::msg_send![&info, setObject: yes, forKey: key] };
    }
}

fn install_panic_hook() {
    if let Ok(dir) = detached_core::paths::config_dir() {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            default(info);
            detached_core::crash::save(&dir, info);
        }));
    }
}

#[cfg(unix)]
fn configure_terminal_broker(
    config_dir: std::path::PathBuf,
    service: bool,
) -> Result<Option<kernel::pty::Ptys>, String> {
    let Some(runtime) = kernel::pty::broker_runtime_dir().map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let Ok(program) = std::env::current_exe() else {
        return Ok(None);
    };
    let ptys = kernel::pty::Ptys::default();
    ptys.configure_broker(runtime, config_dir, program, service)
        .map(|()| Some(ptys))
        .map_err(|e| e.to_string())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn watch_sigterm(signals: detached_core::os::Sigterm, cx: &mut App) {
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("sigterm".into())
        .spawn(move || {
            if signals.wait().is_ok() {
                let _ = tx.send(());
            }
        })
        .unwrap_or_else(|e| fail(e));
    kernel::spawn(cx, async move |cx| {
        if rx.await.is_ok() {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
    #[cfg(target_os = "linux")]
    owner::service::start(cx);
}

fn run_startup_chores(cx: &mut App) {
    let core = kernel::core(cx).clone();
    kernel::spawn(cx, async move |cx| {
        let keymap_changed = cx
            .update(|cx| {
                let core = core.clone();
                kernel::blocking::run(cx, move || core.run_startup_chores())
            })
            .await;
        if keymap_changed {
            cx.update(|cx| keymap::load(core, cx)).await;
        }
    })
    .detach();
}

fn no_display() -> bool {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        gpui_kit::GraphicalEnvironment::detect().guess_compositor() == "Headless"
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        false
    }
}

fn record_failure(msg: &str) {
    eprintln!("detached: {msg}");
    if let Ok(tiers) = Tiers::detect() {
        app_log::keep(&tiers.data, logger::Level::Error, msg);
    }
    start_log("a start that failed");
    logger::flush();
}

fn should_alert() -> bool {
    detached_core::os::should_alert(
        !INTERACTIVE.load(Ordering::Relaxed),
        std::io::stderr().is_terminal(),
    )
}

fn fail(e: impl std::fmt::Display) -> ! {
    let msg = e.to_string();
    record_failure(&msg);
    logger::end(&format!("Detached cannot go on: {msg}"));
    if should_alert() {
        detached_core::os::alert("Detached", &msg);
    }
    std::process::exit(1);
}

/// The menu bar: the app menu, the actions by group with their chords, and the window menu.
#[cfg(target_os = "macos")]
mod mac {
    use detached_app::actions::{self, Group, Run};
    use gpui_kit::{App, KeyBinding, Menu, MenuItem, Task};

    const NEW: &str = "window.new";

    gpui_kit::actions!(detached, [Quit, Hide, HideOthers, ShowAll, Minimize, Zoom]);

    pub fn init(keys: Task<()>, cx: &mut App) {
        cx.on_action(|_: &Quit, cx| detached_app::dock::quit(cx));
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        cx.on_action(|_: &Minimize, cx| with_window(cx, |w| w.minimize_window()));
        cx.on_action(|_: &Zoom, cx| with_window(cx, |w| w.zoom_window()));
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
        ]);
        let state = std::rc::Rc::new(std::cell::RefCell::new(None::<MenuState>));
        let initial_state = state.clone();
        let refresh = move |cx: &mut App| {
            let current = menu_state(cx);
            let mut prev = state.borrow_mut();
            if prev.as_ref() != Some(&current) {
                *prev = Some(current);
                drop(prev);
                menus(cx);
            }
        };
        actions::observe_plugins(cx, refresh.clone()).detach();
        kernel::workspace::observe_all(cx, refresh).detach();
        // Menus show the chords bound when they are built.
        let on_keys = initial_state.clone();
        detached_app::keymap::observe(cx, move |cx| {
            *on_keys.borrow_mut() = Some(menu_state(cx));
            menus(cx);
        })
        .detach();
        kernel::spawn(cx, async move |cx| {
            keys.await;
            cx.update(|cx| {
                if initial_state.borrow().is_none() {
                    *initial_state.borrow_mut() = Some(menu_state(cx));
                    menus(cx);
                }
            });
        })
        .detach();
    }

    type MenuState = Vec<(&'static str, &'static str, bool)>;

    /// The actions of plugins, which come, go and turn off while the app runs.
    fn menu_state(cx: &App) -> MenuState {
        actions::all(cx)
            .into_iter()
            .filter(|(a, _)| a.group == Group::Plugins)
            .map(|(a, available)| (a.id, a.title, available))
            .collect()
    }

    fn with_window(cx: &mut App, f: impl FnOnce(&mut gpui_kit::Window)) {
        if let Some(window) = detached_app::shell::main_window(cx) {
            window.update(cx, |_, window, _| f(window)).ok();
        }
    }

    fn menus(cx: &mut App) {
        let all = actions::all(cx);
        let group = |name: &'static str, g: Group| {
            let items = all
                .iter()
                .filter(|(a, _)| a.group == g && !["app.quit", NEW].contains(&a.id));
            Menu::new(name).items(items.map(|(a, available)| {
                MenuItem::action(a.title, Run(a.id))
                    .disabled(a.group == Group::Plugins && !available)
            }))
        };
        let mut list = vec![
            Menu::new("Detached").items([
                MenuItem::action("Hide Detached", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Detached", Quit),
            ]),
            group("Navigate", Group::Navigate),
            group("Search", Group::Search),
            group("VCS", Group::Vcs),
            group("Diff", Group::Diff),
            group("View", Group::View),
        ];
        if all.iter().any(|(a, _)| a.group == Group::Plugins) {
            list.push(group("Plugins", Group::Plugins));
        }
        list.push(Menu::new("Window").items([
            MenuItem::action("New Window", Run(NEW)),
            MenuItem::separator(),
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]));
        cx.set_menus(list);
    }
}
