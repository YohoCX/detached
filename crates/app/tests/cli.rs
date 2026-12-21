use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use crate::common::*;
use detached_app::owner;
use detached_core::owner::{REFUSED, SOCKET_VAR};
use detached_core::secrets;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{Task, TestAppContext, VisualTestContext};
use serde_json::json;

fn cli() -> PathBuf {
    static CLI: OnceLock<PathBuf> = OnceLock::new();
    CLI.get_or_init(|| detached_core::testutil::bin("detached-cli", "detached-cli"))
        .clone()
}

/// The app with its socket answering every `q` with `{"stub": 42}`, the queries it got, and a
/// shell in the Terminal app; the env profile `dev` has `GREETING`.
fn open(cx: &mut TestAppContext) -> (TestApp, Arc<Mutex<Vec<String>>>) {
    #[cfg(unix)]
    // SAFETY: every test of this file sets the same value before any shell starts.
    unsafe {
        std::env::set_var("SHELL", "/bin/sh")
    };
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let vars = [("GREETING".into(), "hello".into())];
        secrets::save(&sb.state, "dev", &vars).unwrap();
    });
    let seen = Arc::new(Mutex::new(vec![]));
    let s = seen.clone();
    let listening = app.update(|_, cx| {
        owner::start(
            move |q, _| {
                s.lock().unwrap().push(q.to_string());
                Task::ready(Ok(json!({ "stub": 42 })))
            },
            cx,
        )
    });
    app.foreground_executor()
        .block_test(listening)
        .expect("the socket listens");
    app.press("secondary-t");
    #[cfg(unix)]
    enter_posix_shell(&mut app);
    (app, seen)
}

#[cfg(unix)]
#[gpui_kit::test]
fn cli_start_reports_an_occupied_connection_differently_from_a_startup_error(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app(cx);
    let path = app.update(|_, cx| detached_core::owner::socket(&kernel::core(cx).data_dir));
    let start = |app: &mut TestApp| {
        let listening = app.update(|_, cx| owner::start(|_, _| Task::ready(Ok(json!(null))), cx));
        assert!(app.foreground_executor().block_test(listening).is_err());
        app.activity(|activity, _| activity.log.last().unwrap().text.clone())
    };
    let server =
        detached_core::owner::serve(&path, Arc::default(), Box::new(|_, _| Ok(json!(null))))
            .unwrap();
    let occupied = start(app);
    assert!(
        occupied.contains("already in use") && occupied.contains("relaunch"),
        "{occupied}"
    );
    drop(server);

    let dir = path.parent().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    std::fs::write(dir, "blocks creation of the CLI socket directory").unwrap();
    let unavailable = start(app);
    assert!(
        unavailable.contains("could not start detached-cli support"),
        "{unavailable}"
    );
    assert!(
        !unavailable.contains("another Detached instance"),
        "{unavailable}"
    );
}

fn rows(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| w.try_find(("terminal.row", i)))
            .map(|e| e.label().unwrap_or_default().trim().to_string())
            .collect()
    })
}

/// A command that prints `got-` and the profile's `GREETING`.
const GREET: &str = if cfg!(windows) {
    "cmd /C echo got-%GREETING%"
} else {
    "sh -c 'echo got-$GREETING'"
};

/// The rows where `env run` ran with the profile.
fn greeted(cx: &mut VisualTestContext) -> usize {
    rows(cx).iter().filter(|r| *r == "got-hello").count()
}

fn wait_for_row(cx: &mut VisualTestContext, row: impl Fn(&str) -> bool) {
    wait_until(cx, |cx| rows(cx).iter().any(|r| row(r)));
}

/// Runs `detached-cli` with `args` in the shell, as typed.
fn cli_in_tab(cx: &mut VisualTestContext, args: &str) {
    let cli = cli();
    let cli = cli.display();
    let line = if cfg!(windows) {
        format!("& '{cli}' {args}")
    } else {
        format!("'{cli}' {args}")
    };
    cx.input(&line);
    cx.press("enter");
}

/// What `cmd` prints, started as a session's Bash is, outside every tab, told where the socket is.
/// The app runs meanwhile, so an answer it should not give fails the test rather than hangs it.
fn outside(cx: &mut TestApp, mut cmd: Command) -> String {
    let socket = cx.update(|_, cx| owner::socket(cx)).unwrap();
    detached_core::os::group(cmd.env(SOCKET_VAR, socket));
    let run = std::thread::spawn(move || cmd.output().unwrap());
    wait_until(cx, |_| run.is_finished());
    let out = run.join().unwrap();
    String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout)
}

#[test]
fn version_runs_without_a_socket() {
    let out = Command::new(cli())
        .arg("--version")
        .env_remove(SOCKET_VAR)
        .output()
        .unwrap();
    assert!(out.status.success());
    let version = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        version.trim(),
        format!("detached-cli {}", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn host_tty_recovers_remote_access_without_paired_clients(cx: &mut TestAppContext) {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    use detached_app::remote::{fingerprint_for, pair::Invitation};
    use detached_core::git::testutil::Sandbox;
    use detached_core::proc::pty::{self, CommandBuilder, PtySize};
    use kernel::calls::{self, Pipe};
    use kernel::remote::{self, devices};

    #[track_caller]
    fn wait_for_tty(cx: &TestAppContext, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + detached_core::testutil::scaled(Duration::from_secs(30));
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for detached-cli"
            );
            cx.foreground_executor()
                .block_test(cx.executor().timer(Duration::from_millis(10)));
        }
    }

    let Sandbox { dir, state } = Sandbox::new();
    let dirs = [
        ("DETACHED_CONFIG_DIR", state.config_dir.clone()),
        ("DETACHED_DATA_DIR", state.data_dir.clone()),
        ("DETACHED_CACHE_DIR", state.cache_dir.clone()),
    ];
    let bound = detached_core::owner::bind(&detached_core::owner::socket(&state.data_dir)).unwrap();
    cx.executor().allow_parking();
    cx.update(|cx| {
        kernel::init(Arc::new(state), cx);
        owner::attach(bound, |_, _| Task::ready(Ok(json!(null))), cx).unwrap();
    });
    let run = |args: &[&str]| {
        let mut command = Command::new(cli());
        command.args(args).env_remove(SOCKET_VAR).envs(dirs.clone());
        let run = std::thread::spawn(move || command.output().unwrap());
        wait_for_tty(cx, || run.is_finished());
        let out = run.join().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let listed = run(&["devices"]);
    assert!(listed.contains("Remote access is off.") && listed.contains("No paired devices."));
    assert!(run(&["remote", "on"]).contains("Remote access is on."));

    for (name, expected, approve, success) in [
        (" ", "Invalid device name", false, false),
        (
            "Replacement laptop",
            "Paired \"Replacement laptop\".",
            true,
            true,
        ),
        (
            "Renamed laptop",
            "Renamed laptop was already paired; reconnected",
            false,
            true,
        ),
    ] {
        let mut command = CommandBuilder::new(cli());
        command.arg("pair");
        command.env_remove(SOCKET_VAR);
        for (key, dir) in &dirs {
            command.env(key, dir);
        }
        let pty::Spawned {
            pty,
            mut reader,
            mut writer,
            mut child,
        } = pty::spawn(command, PtySize::default()).unwrap();
        let (send, read) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut buf = [0; 1024];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if send.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut text = Vec::new();
        let saw = |text: &mut Vec<u8>, needle: &str| {
            text.extend(read.try_iter().flatten());
            String::from_utf8_lossy(text).contains(needle)
        };
        wait_for_tty(cx, || saw(&mut text, "Waiting for a device to knock"));
        let transcript = String::from_utf8_lossy(&text);
        let encoded = transcript
            .lines()
            .find_map(|line| line.strip_prefix("Invitation: "))
            .unwrap();
        let invite = Invitation::decode(encoded).unwrap();
        assert!(transcript.contains(&invite.fingerprint().join(" · ")));
        let code = invite.code;
        let (client, host) = Pipe::pair();
        let pairing = cx.update(|cx| {
            calls::serve(cx, host, "replacement-endpoint".into()).detach();
            cx.spawn(async move |cx| remote::knock(client, code, name.into(), cx).await)
        });
        let pairing = cx.foreground_executor().block_test(pairing);
        let prompt = "Approve this device? [y/N]:";
        if approve {
            wait_for_tty(cx, || saw(&mut text, prompt));
            assert!(saw(&mut text, "replacement-endpoint"));
            assert!(saw(
                &mut text,
                &fingerprint_for("replacement-endpoint").join(" · ")
            ));
            assert!(cx.read(|cx| devices::snapshot(cx).unwrap().paired.is_empty()));
            writer.write_all(b"y\n").unwrap();
        }
        if success {
            cx.foreground_executor()
                .block_test(pairing.unwrap().wait())
                .unwrap();
        } else {
            assert!(pairing.is_err());
        }
        wait_for_tty(cx, || saw(&mut text, expected));
        assert_eq!(saw(&mut text, prompt), approve);
        let mut status = None;
        wait_for_tty(cx, || {
            status = child.try_wait().unwrap();
            status.is_some()
        });
        assert_eq!(status.unwrap().success(), success);
        drop(pty);
        reader.join().unwrap();
    }

    let listed = run(&["devices"]);
    assert!(listed.contains("Renamed laptop") && !listed.contains("Replacement laptop"));
    assert!(run(&["revoke", "Renamed laptop"]).contains("Revoked"));
    assert!(run(&["devices"]).contains("No paired devices."));
    assert!(cx.read(|cx| cx.windows().is_empty()));
    assert!(dir.path().join("data/remote-devices.json").is_file());
}

#[cfg(target_os = "linux")]
#[test]
fn the_appimage_cli_link_runs_the_bundled_cli() {
    let dir = tempfile::tempdir().unwrap();
    let usr = dir.path().join("usr");
    std::fs::create_dir(&usr).unwrap();
    let detached = env!("CARGO_BIN_EXE_detached");
    let app = usr.join("detached");
    std::fs::hard_link(detached, &app)
        .or_else(|_| std::fs::copy(detached, &app).map(|_| ()))
        .unwrap();
    std::os::unix::fs::symlink(cli(), usr.join("detached-cli")).unwrap();
    let image = dir.path().join("Detached.AppImage");
    let link = dir.path().join("detached-cli");
    std::fs::write(&image, "").unwrap();
    std::os::unix::fs::symlink(&image, &link).unwrap();
    let out = Command::new(&app)
        .arg("--version")
        .env("APPIMAGE", &image)
        .env("ARGV0", &link)
        .env("DETACHED_CONFIG_DIR", image.join("config"))
        .env("DETACHED_DATA_DIR", image.join("data"))
        .env("DETACHED_CACHE_DIR", image.join("cache"))
        .env_remove(SOCKET_VAR)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        format!("detached-cli {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn the_packages_ship_it() {
    let manifest = include_str!("../Cargo.toml")
        .parse::<toml::Table>()
        .unwrap();
    let binaries = &manifest["package"]["metadata"]["packager"]["binaries"];
    let paths: Vec<_> = binaries
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["detached", "detached-cli"]);
}

#[gpui_kit::test]
fn q_answers_in_a_terminal_tab_and_nowhere_else(cx: &mut TestAppContext) {
    let (mut app, seen) = open(cx);
    cli_in_tab(&mut app, "q '{ schema }'");
    wait_for_row(&mut app, |r| r == "\"stub\": 42");
    assert_eq!(*seen.lock().unwrap(), ["{ schema }"]);
    let mut q = Command::new(cli());
    q.args(["q", "{ schema }"]);
    let said = outside(&mut app, q);
    assert!(said.contains(REFUSED), "{said}");
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[cfg(unix)]
#[gpui_kit::test]
fn events_follow_reads_only_from_a_terminal_tab(cx: &mut TestAppContext) {
    use detached_core::owner::EventPage;
    use kernel::activity::{Activity, Level};

    let (mut app, _) = open(cx);
    let mut cmd = Command::new(cli());
    cmd.args(["events", "--follow"]);
    assert!(outside(&mut app, cmd).contains(REFUSED));
    let report = app.sb.root().join("events.jsonl");
    cli_in_tab(
        &mut app,
        &format!("events --follow >'{}' & events_pid=$!", report.display()),
    );
    let pages = || {
        std::fs::read_to_string(&report)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<EventPage>(line).ok())
            .collect::<Vec<_>>()
    };
    wait_until(&mut app, |_| pages().first().is_some_and(|page| page.reset));
    app.update(|_, cx| {
        Activity::global(cx).update(cx, |activity, cx| {
            activity.record(Level::Info, "isolated test event", cx);
        })
    });
    wait_until(&mut app, |_| {
        pages()
            .iter()
            .any(|p| !p.reset && p.entries.iter().any(|e| e.text == "isolated test event"))
    });
    app.input(r#"kill "$events_pid""#);
    app.press("enter");
}

/// Leaves its session: forks, then calls setsid and runs the command.
#[cfg(unix)]
const SETSID: &str = "perl -MPOSIX -e 'fork ? wait : (POSIX::setsid(), exec @ARGV)'";

#[cfg(unix)]
#[gpui_kit::test]
fn q_refuses_a_double_fork_or_setsid_outside_and_setsid_inside_a_tab(cx: &mut TestAppContext) {
    let (mut app, seen) = open(cx);
    let sh = |script: String| {
        let mut c = Command::new("sh");
        c.args(["-c", &script]);
        c
    };
    let cli_path = cli();
    let cli_str = cli_path.display();
    for script in [
        format!("('{cli_str}' q x &)"),
        format!("{SETSID} '{cli_str}' q x"),
    ] {
        let said = outside(&mut app, sh(script.clone()));
        assert!(said.contains(REFUSED), "{script}: {said}");
    }
    cli_in_tab(&mut app, "q x > /dev/null && echo answered-$((6*7))");
    wait_for_row(&mut app, |r| r == "answered-42");
    app.input(&format!("{SETSID} '{cli_str}' q x"));
    app.press("enter");
    wait_for_row(&mut app, |r| r.contains("Refused:"));
    assert_eq!(*seen.lock().unwrap(), ["x"]);
}

#[cfg(windows)]
#[test]
fn breakaway_probe() {
    use std::os::windows::process::CommandExt;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let Some(cli_path) = std::env::var_os("DETACHED_TEST_BREAKAWAY_CLI") else {
        return;
    };
    let err = Command::new(cli_path)
        .args(["q", "x"])
        .creation_flags(CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
    println!("\nbreakaway-denied");
}

#[cfg(windows)]
#[gpui_kit::test]
fn q_refuses_detached_outside_and_a_tabs_job_refuses_breakaway(cx: &mut TestAppContext) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let (mut app, seen) = open(cx);
    let cli_path = cli();
    let mut nested = Command::new("powershell");
    nested.args([
        "-NoProfile",
        "-Command",
        &format!("& '{}' q x", cli_path.display()),
    ]);
    assert!(outside(&mut app, nested).contains(REFUSED));

    let socket = app.update(|_, cx| owner::socket(cx)).unwrap();
    let detached_cli = cli_path.clone();
    let run = std::thread::spawn(move || {
        Command::new(detached_cli)
            .args(["q", "x"])
            .env(SOCKET_VAR, socket)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .output()
            .unwrap()
    });
    wait_until(&mut app, |_| run.is_finished());
    let out = run.join().unwrap();
    let said =
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    assert!(said.contains(REFUSED), "{said}");

    cli_in_tab(
        &mut app,
        "q x | Out-Null; if ($LASTEXITCODE -eq 0) { Write-Output ('answered-' + (6*7)) }",
    );
    wait_for_row(&mut app, |r| r == "answered-42");
    let exe = std::env::current_exe().unwrap();
    app.input(&format!(
        "$env:DETACHED_TEST_BREAKAWAY_CLI = '{}'; & '{}' --exact cli::breakaway_probe --nocapture",
        cli_path.display(),
        exe.display()
    ));
    app.press("enter");
    wait_for_row(&mut app, |r| r == "breakaway-denied");
    assert_eq!(*seen.lock().unwrap(), ["x"]);
}

#[gpui_kit::test]
fn env_run_asks_the_owner_once_per_profile_in_each_tab(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let run = format!("env run dev -- {GREET}");
    cli_in_tab(&mut app, &run);
    wait_until(&mut app, |cx| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow this profile");
    wait_until(&mut app, |cx| greeted(cx) == 1);
    cli_in_tab(&mut app, &run);
    wait_until(&mut app, |cx| greeted(cx) == 2);
    assert!(!app.has_pending_prompt());
    cli_in_tab(&mut app, "env run nope -- true");
    wait_until(&mut app, |cx| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow this profile");
    wait_for_row(&mut app, |r| r.contains("No env profile \"nope\""));
    app.update(|w, cx| detached_app::dock::open("terminal", w, cx));
    settle(&app);
    cli_in_tab(&mut app, &run);
    wait_until(&mut app, |cx| cx.has_pending_prompt());
    app.simulate_prompt_answer("Deny");
    wait_for_row(&mut app, |r| r.contains("did not allow"));
}

#[gpui_kit::test]
fn env_run_is_refused_outside_a_tab_with_no_prompt(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let mut run = Command::new(cli());
    run.args(["env", "run", "dev", "--", "true"]);
    let said = outside(&mut app, run);
    assert!(said.contains(REFUSED), "{said}");
    #[cfg(unix)]
    for script in [
        format!("('{}' env run dev -- true &)", cli().display()),
        format!("{SETSID} '{}' env run dev -- true", cli().display()),
    ] {
        let mut sh = Command::new("sh");
        sh.args(["-c", &script]);
        let said = outside(&mut app, sh);
        assert!(said.contains(REFUSED), "{script}: {said}");
    }
    #[cfg(windows)]
    {
        let mut nested = Command::new("powershell");
        nested.args([
            "-NoProfile",
            "-Command",
            &format!("& '{}' env run dev -- true", cli().display()),
        ]);
        let said = outside(&mut app, nested);
        assert!(said.contains(REFUSED), "{said}");
    }
    assert!(!app.has_pending_prompt());
}

#[gpui_kit::test]
fn env_run_twice_at_once_asks_once(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    // Each run's own file: the two answers come at once, and the tab may show their lines torn.
    let said = ["one", "two"].map(|f| app.sb.path(f));
    let [one, two] = said.each_ref().map(|p| p.display().to_string());
    if cfg!(windows) {
        let cli = cli();
        let cli = cli.display();
        app.input(&format!(
            "$c = '{cli}'; $a = 'env run dev -- {GREET}'; \
             Start-Process -NoNewWindow -FilePath $c -ArgumentList $a -RedirectStandardOutput '{one}'; \
             Start-Process -NoNewWindow -FilePath $c -ArgumentList $a -RedirectStandardOutput '{two}'"
        ));
        app.press("enter");
    } else {
        cli_in_tab(
            &mut app,
            &format!(
                "env run dev -- {GREET} >'{one}' & '{}' env run dev -- {GREET} >'{two}'",
                cli().display()
            ),
        );
    }
    wait_until(&mut app, |cx| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow this profile");
    let greeted = |p| std::fs::read_to_string(p).is_ok_and(|s| s.trim() == "got-hello");
    wait_until(&mut app, |_| said.iter().all(greeted));
    assert!(!app.has_pending_prompt());
}

#[gpui_kit::test]
fn show_is_answered_outside_a_tab_without_opening_a_second_window(cx: &mut TestAppContext) {
    let (mut app, _) = open(cx);
    let data = app.update(|_, cx| kernel::core(cx).data_dir.clone());
    let run = std::thread::spawn(move || {
        detached_core::owner::show(&data, detached_core::owner::DisplayEnv::default())
    });
    wait_until(&mut app, |_| run.is_finished());
    run.join().unwrap().unwrap();
    assert_eq!(app.update(|_, cx| cx.windows().len()), 1);
}

#[gpui_kit::test]
fn install_to_path_says_when_no_cli_is_beside_the_app(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.update(|_, cx| detached_app::settings::open(cx, "cli"));
    settle(cx);
    cx.click("settings.cli.install");
    wait_until(cx, |cx| cx.find("settings.cli.said").is_some());
    let said = cx.find("settings.cli.said").unwrap();
    assert!(said.label().unwrap().ends_with("beside Detached."));
}

#[gpui_kit::test]
fn cli_install_button_uses_short_label_with_stable_min_width_at_130_percent(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(768.)));
    cx.update(|_, cx| detached_app::settings::open(cx, "cli"));
    settle(cx);

    let page = cx.find("settings.cli").unwrap().bounds();
    let install = cx.find("settings.cli.install").unwrap();
    assert_eq!(install.label(), Some("Install to PATH"));
    let bounds = install.bounds();
    assert!(
        bounds.right() <= page.right() + gpui_kit::px(1.),
        "Install button stays inside page: {bounds:?} vs {page:?}"
    );
    assert!(
        bounds.size.width >= gpui_kit::px(136.) * 1.3 - gpui_kit::px(1.),
        "Install button reserves scaled min width: {bounds:?}"
    );
}

#[test]
fn plugin_new_check_and_test_work_headlessly() {
    use std::env::consts::EXE_SUFFIX;

    let tmp = tempfile::tempdir().unwrap();
    for (id, template) in [
        ("demo-mcp", "mcp"),
        ("demo-table", "table"),
        ("demo-hook", "hook"),
        ("demo-skills", "skills"),
        ("demo-tracker", "tracker"),
    ] {
        let created = Command::new(cli())
            .args(["plugin", "new", id, "--template", template])
            .current_dir(tmp.path())
            .env_remove(SOCKET_VAR)
            .output()
            .unwrap();
        assert!(
            created.status.success(),
            "new {template}: {}",
            String::from_utf8_lossy(&created.stderr)
        );
        let dir = tmp.path().join(id);
        let checked = Command::new(cli())
            .args(["plugin", "check"])
            .arg(&dir)
            .env_remove(SOCKET_VAR)
            .output()
            .unwrap();
        assert!(
            checked.status.success(),
            "check {template}: {}",
            String::from_utf8_lossy(&checked.stderr)
        );
    }

    // Adding an unknown key fails check with exit 1 and prints its key.
    let bad_toml = tmp.path().join("demo-mcp/plugin.toml");
    let mut text = std::fs::read_to_string(&bad_toml).unwrap();
    text.push_str("unknown_flag = 1\n");
    std::fs::write(&bad_toml, text).unwrap();
    let failed = Command::new(cli())
        .args(["plugin", "check"])
        .arg(tmp.path().join("demo-mcp"))
        .env_remove(SOCKET_VAR)
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains("unknown_flag"), "{stderr}");

    // Help lists all five templates and --tracker-smoke.
    let help = Command::new(cli())
        .args(["plugin", "--help"])
        .env_remove(SOCKET_VAR)
        .output()
        .unwrap();
    assert!(help.status.success());
    let help_out = String::from_utf8_lossy(&help.stdout);
    assert!(
        help_out.contains("mcp|table|hook|skills|tracker"),
        "{help_out}"
    );
    assert!(help_out.contains("--tracker-smoke"), "{help_out}");

    // plugin test runs fake-mcp headlessly with --env and --call, printing latency and redacted stderr.
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        detached_core::testutil::fake_mcp(),
        bin.join(format!("fake-mcp{EXE_SUFFIX}")),
    )
    .unwrap();
    std::fs::copy(
        detached_core::testutil::fake_hook(),
        bin.join(format!("fake-hook{EXE_SUFFIX}")),
    )
    .unwrap();
    std::fs::copy(
        detached_core::testutil::fake_tracker(),
        bin.join(format!("fake-tracker{EXE_SUFFIX}")),
    )
    .unwrap();
    let mcp_dir = tmp.path().join("fake-demo");
    std::fs::create_dir_all(&mcp_dir).unwrap();
    std::fs::write(
        mcp_dir.join("plugin.toml"),
        "detached = 2\nid = \"fake-demo\"\nname = \"Fake Demo\"\n\
         [mcp]\nrun = [\"fake-mcp\"]\n\
         [[secrets]]\nname = \"API_TOKEN\"\ntitle = \"Token\"\nrequired = true\n",
    )
    .unwrap();
    let secret = "cli-secret-token-9988";
    let tested = Command::new(cli())
        .args(["plugin", "test"])
        .arg(&mcp_dir)
        .args(["--env", &format!("PATH={}", bin.display())])
        .args(["--env", &format!("API_TOKEN={secret}")])
        .args(["--call", "read_item", r#"{"key":"stderr_env:API_TOKEN"}"#])
        .env_remove(SOCKET_VAR)
        .output()
        .unwrap();
    assert!(
        tested.status.success(),
        "{}",
        String::from_utf8_lossy(&tested.stderr)
    );
    let stdout = String::from_utf8_lossy(&tested.stdout);
    assert!(stdout.contains("initialize: ok"), "{stdout}");
    assert!(stdout.contains("tools/call read_item: ok"), "{stdout}");
    assert!(stdout.contains("total:"), "{stdout}");
    assert!(stdout.contains("leaked: [redacted]"), "{stdout}");
    assert!(!stdout.contains(secret), "{stdout}");

    // plugin test --hook runs matching hooks headlessly.
    let hook_dir = tmp.path().join("fake-hook-plug");
    std::fs::create_dir_all(&hook_dir).unwrap();
    let hook_log = tmp.path().join("hook-events.jsonl");
    let hook_reply = tmp.path().join("hook-reply.json");
    std::fs::write(&hook_reply, r#"{"notice":{"title":"Red CI"}}"#).unwrap();
    std::fs::write(
        hook_dir.join("plugin.toml"),
        format!(
            "detached = 2\nid = \"fake-hook-plug\"\nname = \"Fake Hook\"\n\
             [[hooks]]\nid = \"red-ci\"\non = [\"pipeline.failed\"]\n\
             run = [\"fake-hook\", \"record\", {:?}, {:?}]\n",
            hook_log.display().to_string(),
            hook_reply.display().to_string(),
        ),
    )
    .unwrap();
    let hook_out = Command::new(cli())
        .args(["plugin", "test"])
        .arg(&hook_dir)
        .args(["--env", &format!("PATH={}", bin.display())])
        .args(["--hook", "pipeline.failed"])
        .env_remove(SOCKET_VAR)
        .output()
        .unwrap();
    assert!(
        hook_out.status.success(),
        "{}",
        String::from_utf8_lossy(&hook_out.stderr)
    );
    let hook_stdout = String::from_utf8_lossy(&hook_out.stdout);
    assert!(
        hook_stdout.contains("hook pipeline.failed: 1 run(s)"),
        "{hook_stdout}"
    );
    assert!(hook_stdout.contains("red-ci: ok"), "{hook_stdout}");
    assert!(hook_stdout.contains("notice: Red CI"), "{hook_stdout}");

    // plugin test --tracker-smoke runs the tracker RPC smoke suite headlessly.
    let tracker_dir = tmp.path().join("fake-tracker-plug");
    std::fs::create_dir_all(&tracker_dir).unwrap();
    std::fs::write(
        tracker_dir.join("plugin.toml"),
        "detached = 2\nid = \"fake-tracker-plug\"\nname = \"Fake Tracker\"\n\
         [tracker]\nrun = [\"fake-tracker\"]\n",
    )
    .unwrap();
    let tracker_out = Command::new(cli())
        .args(["plugin", "test"])
        .arg(&tracker_dir)
        .args(["--env", &format!("PATH={}", bin.display())])
        .arg("--tracker-smoke")
        .env_remove(SOCKET_VAR)
        .output()
        .unwrap();
    assert!(
        tracker_out.status.success(),
        "{}",
        String::from_utf8_lossy(&tracker_out.stderr)
    );
    let tracker_stdout = String::from_utf8_lossy(&tracker_out.stdout);
    assert!(
        tracker_stdout.contains("tracker/verify: ok (Alice Dev"),
        "{tracker_stdout}"
    );
    assert!(
        tracker_stdout.contains("tracker/issue ENG-1: ok"),
        "{tracker_stdout}"
    );
}
