#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use detached_app::{actions, files, keymap, owner, shell};
use detached_core::error::{Error, Result};
use detached_core::owner as core_owner;
use detached_core::state::AppState;
use gpui_kit::{App, QuitMode, WindowingRequest};
use kernel::host::{self, Identity};
use kernel::ui_state;

#[cfg(debug_assertions)]
mod session_cli;

fn main() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    detached_core::proc::run_agent_leash();
    #[cfg(target_os = "linux")]
    if std::env::var_os("APPIMAGE").is_some()
        && std::env::var_os("ARGV0")
            .is_some_and(|arg| Path::new(&arg).file_name() == Some("detached-cli".as_ref()))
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
    if let Ok(dir) = detached_core::paths::config_dir() {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            default(info);
            detached_core::crash::save(&dir, info);
        }));
    }
    let args: Vec<String> = std::env::args().collect();
    #[cfg(target_os = "linux")]
    if let [_, flag, dir] = args.as_slice()
        && flag == "--pty-broker"
    {
        detached_app::terminal::run_broker(dir.into());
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
    let paths = if session {
        vec![]
    } else {
        files::cli_paths(&args)
    };
    // Ownership is taken atomically before boot migrations; another launch hands off and exits.
    let bound = if !smoke && !session {
        let tiers = match detached_core::store::Tiers::detect() {
            Ok(t) => t,
            Err(e) => fail(e),
        };
        match claim_or_handoff(&tiers.data, headless, &paths) {
            Ok(Some(bound)) => Some(bound),
            Ok(None) => return,
            #[cfg(target_os = "linux")]
            Err(e) if service && core_owner::is_in_use(&e) => {
                eprintln!("detached: {e}");
                std::process::exit(owner::service::OWNER_IN_USE);
            }
            Err(e) => fail(e),
        }
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    if bound.is_some()
        && let Some(exe) = detached_core::update::recover_running_app().unwrap_or_else(|e| fail(e))
    {
        use std::os::unix::process::CommandExt;
        drop(bound);
        fail(
            std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .exec(),
        );
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if bound.is_some()
        && let Ok(dir) = detached_core::paths::config_dir()
    {
        _ = detached_core::crash::install(&dir);
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let signals = service.then(|| {
        async_signal::Signals::new([async_signal::Signal::Term]).unwrap_or_else(|e| fail(e))
    });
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
    #[cfg(target_os = "linux")]
    let terminal_broker = if bound.is_some()
        && let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && let Ok(program) = std::env::current_exe()
    {
        let ptys = kernel::pty::Ptys::default();
        ptys.configure_broker(runtime.into(), core.config_dir.clone(), program, service)
            .map(|()| ptys)
            .map_err(|e| e.to_string())
            .map(Some)
    } else {
        Ok(None)
    };
    let (ui, ui_problem) = ui_state::load(&core.config_dir);
    let text_size = core.get_settings().text_size();
    let mut app = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    if headless {
        app = app
            .with_windowing(WindowingRequest::Headless)
            .with_quit_mode(QuitMode::Explicit);
    }
    // Before `run`: macOS delivers the files Finder opens us with once the app has launched.
    let (urls, opened) = futures::channel::mpsc::unbounded();
    app.on_open_urls(move |u| _ = urls.unbounded_send(u));
    #[cfg(target_os = "macos")]
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            owner::show(owner::current_display(), cx).detach();
        }
    });
    app.run(move |cx: &mut App| {
        gpui_kit::init(cx);
        cx.set_app_identity("com.w-devs.detached", "Detached");
        actions::init(cx);
        ui_state::install(ui, cx);
        ui::theme::seed_text_size(text_size, cx);
        kernel::init(core.clone(), cx);
        #[cfg(target_os = "linux")]
        match terminal_broker {
            Ok(Some(ptys)) => cx.set_global(ptys),
            Err(problem) => kernel::activity::Activity::global(cx).update(cx, |a, cx| {
                a.say(
                    format!("Persistent terminal setup failed: {problem}"),
                    true,
                    cx,
                );
            }),
            Ok(None) => {}
        }
        if let Some(problem) = ui_problem {
            kernel::activity::Activity::config_problem(&problem, cx);
        }
        let keys = keymap::load(core, cx);
        kernel::invalidate::watch(cx);
        if headless {
            ui::theme::init(&kernel::core(cx).config_dir.clone(), cx);
            ui::theme::sync_headless(cx);
        }
        detached_app::register(cx);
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
            let read = |q: &str, cx: &mut App| host::query(cx, &Identity::owner(), q);
            if let Err(e) = owner::attach(bound, read, cx) {
                fail(e);
            }
        }
        owner::sync_display(cx);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(mut signals) = signals {
            use futures::StreamExt;
            kernel::spawn(cx, async move |cx| {
                if signals.next().await.is_some() {
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            #[cfg(target_os = "linux")]
            owner::service::start(cx);
        }
        if !headless {
            if let Err(e) = shell::open(cx) {
                fail(e);
            }
            files::open_paths(cx, paths);
        }
        files::listen(opened, cx);
        if smoke {
            // Opening the window drew its first frame. Presenting it is not awaited: a hidden
            // or occluded window gets no frames. Linux's event loop drops a quit made before it runs.
            kernel::spawn(cx, async |cx| cx.update(|cx| cx.quit())).detach();
        } else {
            kernel::update::start(cx);
            kernel::agents::start(cx);
            kernel::session::probe::start(cx).detach();
            if !headless {
                detached_app::tour::auto_start(cx);
            }
        }
        if !headless {
            cx.activate(true);
        }
    });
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

fn claim_or_handoff(
    data: &Path,
    headless: bool,
    paths: &[PathBuf],
) -> Result<Option<core_owner::Bound>> {
    let socket = core_owner::socket(data);
    let err = match core_owner::bind(&socket) {
        Ok(bound) => return Ok(Some(bound)),
        Err(e) if core_owner::is_in_use(&e) => e,
        Err(e) => return Err(e),
    };
    if headless {
        if !paths.is_empty() && core_owner::open(data, paths.to_vec()).is_ok() {
            return Ok(None);
        }
        return Err(err);
    }
    match core_owner::show(data, owner::current_display()) {
        Ok(()) => {
            if !paths.is_empty() {
                core_owner::open(data, paths.to_vec())?;
            }
            Ok(None)
        }
        // A Detached from before 0.8.0 owns the socket and refuses `Show` as a CLI ask.
        Err(e) if e.to_string() == core_owner::REFUSED => Err(Error::Other(
            "An older Detached is running on this data directory; quit it and start again.".into(),
        )),
        Err(show_err) => match core_owner::bind(&socket) {
            // The previous owner exited between bind and connect.
            Ok(bound) => Ok(Some(bound)),
            Err(_) => Err(show_err),
        },
    }
}

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("detached: {e}");
    std::process::exit(1);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_graphical_launch_hands_off_and_a_restarted_host_reclaims_the_socket() {
        use std::os::unix::net::UnixListener;
        use std::sync::mpsc;

        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let bound = claim_or_handoff(data, true, &[]).unwrap().unwrap();
        let (send, recv) = mpsc::channel();
        let server = bound
            .serve(
                Arc::default(),
                Box::new(move |_, ask| {
                    send.send(ask).unwrap();
                    Ok(serde_json::Value::Null)
                }),
            )
            .unwrap();
        assert!(claim_or_handoff(data, true, &[]).is_err_and(|e| core_owner::is_in_use(&e)));
        let paths = [data.join("notes.md")];
        assert!(claim_or_handoff(data, false, &paths).unwrap().is_none());
        assert_eq!(
            recv.try_recv().unwrap(),
            core_owner::Ask::Show(owner::current_display())
        );
        assert_eq!(
            recv.try_recv().unwrap(),
            core_owner::Ask::Open(paths.to_vec())
        );
        drop(server);

        let socket = core_owner::socket(data);
        drop(UnixListener::bind(&socket).unwrap());
        assert!(socket.exists());
        let restarted = claim_or_handoff(data, true, &[]).unwrap().unwrap();
        assert_eq!(restarted.path(), socket);
    }
}

/// The menu bar: the app menu, the actions by group with their chords, and the window menu.
#[cfg(target_os = "macos")]
mod mac {
    use detached_app::actions::{self, Group, Run};
    use gpui_kit::{App, KeyBinding, Menu, MenuItem, Task};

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
        let state = std::rc::Rc::new(std::cell::Cell::new([false, false]));
        let refresh = move |cx: &mut App| {
            let current = [false, true].map(|forward| detached_app::nav::can_travel(forward, cx));
            if state.replace(current) != current {
                menus(cx);
            }
        };
        let on_history = refresh.clone();
        kernel::nav::observe(cx, on_history).detach();
        cx.observe(&kernel::workspace::Workspace::global(cx), move |_, cx| {
            refresh(cx)
        })
        .detach();
        // Menus show the chords bound when they are built.
        kernel::spawn(cx, async move |cx| {
            keys.await;
            cx.update(menus);
        })
        .detach();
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
                .filter(|(a, _)| a.group == g && a.id != "app.quit");
            Menu::new(name).items(items.map(|(a, available)| {
                MenuItem::action(a.title, Run(a.id))
                    .disabled(matches!(a.id, "nav.back" | "nav.forward") && !available)
            }))
        };
        cx.set_menus([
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
            Menu::new("Window").items([
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
            ]),
        ]);
    }
}
