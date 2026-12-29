#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::common::*;
use detached_app::terminal::{Grid, Session, Terminals};
use detached_core::proc::pty::CommandBuilder;
use gpui_kit::TestAppContext;
use kernel::calls::{HostedPty, Scope, WriteOutcome};
use kernel::pty::{Change, Control, Event, Place, Ptys, Size};
use kernel::workspace::Workspace;

fn find_shell(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([
            PathBuf::from("/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ])
        .map(|dir| dir.join(name))
        .find(|candidate| {
            candidate
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn shell_command(shell: &Path, home: &Path) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(shell);
    cmd.arg("-l");
    cmd.env("HOME", home);
    cmd.env("SHELL", shell);
    cmd.env("USER", "detached-test");
    cmd.env("TERM", "xterm-256color");
    cmd.env("LANG", "en_US.UTF-8");
    cmd.env("XDG_CONFIG_HOME", home.join(".config"));
    cmd.env("XDG_DATA_HOME", home.join(".local").join("share"));
    cmd.env("XDG_CACHE_HOME", home.join(".cache"));
    for key in [
        "ZDOTDIR",
        "XDG_DATA_DIRS",
        "BASH_ENV",
        "ENV",
        "PROMPT_COMMAND",
        "PS0",
        "PS1",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

fn exercise_shell(
    cx: &mut TestAppContext,
    shell_name: &str,
    setup_home: impl FnOnce(&Path),
    expected_markers: &[&str],
) {
    let Some(shell) = find_shell(shell_name) else {
        assert!(
            !(matches!(shell_name, "zsh" | "bash") && std::env::var_os("CI").is_some()),
            "{shell_name} is missing in CI"
        );
        eprintln!("skipping {shell_name} test: {shell_name} is not installed");
        return;
    };

    let mut app = open_app(cx);
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let start_dir = home.join("start");
    let sub_dir = home.join("sub dir");
    fs::create_dir_all(&start_dir).unwrap();
    fs::create_dir_all(&sub_dir).unwrap();
    setup_home(&home);

    let workspace = app.update(|_, cx| Workspace::get(cx).local_id().workspace.clone());
    let ptys = app.update(|_, cx| Ptys::get(cx));
    let cmd = shell_command(&shell, &home);
    let ws = workspace.clone();
    let cwd = start_dir.clone();
    let launch = app.update(|_, cx| {
        kernel::blocking::run(cx, move || {
            ptys.open_shell(Place::new(ws, cwd), Some(cmd), None)
        })
    });
    let id = app.foreground_executor().block_test(launch).unwrap();

    let scope = Scope::local(workspace);
    let pty = HostedPty::local(id);
    // Start the session with `home` (distinct from `start_dir`) so `cwd == start_dir` proves
    // the shell finished startup and emitted its first OSC 7.
    let session = app.update(|_, cx| {
        Session::attach_hosted(home.clone(), scope.clone(), pty.clone(), cx).unwrap()
    });

    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            let s = session.read(cx);
            s.host_status().is_none() && s.cwd == start_dir
        })
    });
    let loaded = fs::read_to_string(home.join("loaded")).unwrap_or_default();
    for marker in expected_markers {
        assert!(
            loaded.lines().any(|line| line.trim() == *marker),
            "{shell_name} startup files missed {marker:?}; got {loaded:?}"
        );
    }
    assert!(app.update(|_, cx| !session.read(cx).running()));

    app.update(|_, cx| {
        session.update(cx, |s, cx| {
            assert!(s.write(b"cd '../sub dir'\r".to_vec(), cx));
        });
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            let s = session.read(cx);
            s.cwd == sub_dir && !s.running()
        })
    });

    app.update(|_, cx| {
        session.update(cx, |s, cx| {
            let line = b"sh -c 'touch ../up; exec sleep 30'\r";
            assert!(s.write(line.to_vec(), cx));
        });
    });
    wait_until(&mut app, |cx| cx.update(|_, cx| session.read(cx).running()));
    // Bash does not tell what it runs.
    if shell_name != "bash" {
        wait_until(&mut app, |cx| {
            cx.update(|_, cx| session.read(cx).tab_title(cx).contains("sleep"))
        });
    }

    // The shell says that a command runs before it starts it, and drops a Ctrl+C in between.
    wait_until(&mut app, |_| home.join("up").exists());

    app.update(|_, cx| {
        session.update(cx, |s, cx| {
            assert!(s.write(b"\x03".to_vec(), cx));
        });
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| !session.read(cx).running())
    });
    assert_eq!(
        app.update(|_, cx| session.read(cx).tab_title(cx)),
        "sub dir"
    );

    let close = app.update(|_, cx| scope.close_pty(cx, &pty));
    assert!(matches!(
        app.foreground_executor().block_test(close),
        WriteOutcome::Confirmed(())
    ));
}

#[gpui_kit::test]
fn zsh_shell_integration_loads_user_files_tracks_cwd_and_running(cx: &mut TestAppContext) {
    exercise_shell(
        cx,
        "zsh",
        |home| {
            // Ubuntu's global zshrc runs compinit, which stops on a prompt over insecure dirs.
            fs::write(
                home.join(".zshenv"),
                "skip_global_compinit=1\necho \"zshenv:${DETACHED_USER_ZDOTDIR-unset}\" >> \"$HOME/loaded\"\n",
            )
            .unwrap();
            fs::write(
                home.join(".zprofile"),
                "echo zprofile >> \"$HOME/loaded\"\n",
            )
            .unwrap();
            fs::write(home.join(".zshrc"), "echo zshrc >> \"$HOME/loaded\"\n").unwrap();
        },
        &["zshenv:unset", "zprofile", "zshrc"],
    );
}

#[gpui_kit::test]
fn bash_shell_integration_loads_user_files_tracks_cwd_and_running(cx: &mut TestAppContext) {
    exercise_shell(
        cx,
        "bash",
        |home| {
            fs::write(
                home.join(".bash_profile"),
                "echo \"bash_profile:${DETACHED_BASH_LOGIN-unset}\" >> \"$HOME/loaded\"\n",
            )
            .unwrap();
        },
        &["bash_profile:unset"],
    );
}

#[gpui_kit::test]
fn fish_shell_integration_loads_user_files_tracks_cwd_and_running(cx: &mut TestAppContext) {
    exercise_shell(
        cx,
        "fish",
        |home| {
            let conf = home.join(".config").join("fish");
            fs::create_dir_all(&conf).unwrap();
            fs::write(
                conf.join("config.fish"),
                "echo fish_config >> \"$HOME/loaded\"\n",
            )
            .unwrap();
        },
        &["fish_config"],
    );
}

#[gpui_kit::test]
fn new_terminal_opened_from_a_focused_terminal_starts_in_its_live_cwd(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, solo_layout);
    let solo = app.sb.solo();
    let sub = solo.join("nested");
    fs::create_dir_all(&sub).unwrap();
    let sub = sub.canonicalize().unwrap();
    app.workspace(|w, cx| w.set_current(Some(solo.display().to_string()), cx));
    open_tab(&mut app, "tab.docs");
    app.press("secondary-t");
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| Terminals::global(cx).read(cx).docked.len() == 1)
    });

    let first = app.update(|_, cx| Terminals::global(cx).read(cx).docked[0].clone());
    wait_until(&mut app, |cx| {
        cx.update(|w, cx| {
            let s = first.read(cx);
            s.pty_id().is_some() && s.host_status().is_none() && s.focus.is_focused(w)
        })
    });

    let escaped = sub.to_string_lossy().replace('\'', "'\\''");
    let osc7 = format!("cd '{escaped}'; printf '\\033]7;file://localhost{escaped}\\007'\r");
    app.update(|_, cx| {
        first.update(cx, |s, cx| assert!(s.write(osc7.into_bytes(), cx)));
    });
    wait_until(&mut app, |cx| cx.update(|_, cx| first.read(cx).cwd == sub));

    app.press("secondary-shift-t");
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| Terminals::global(cx).read(cx).docked.len() == 2)
    });
    let second_cwd = app.update(|_, cx| {
        Terminals::global(cx).read(cx).docked[1]
            .read(cx)
            .cwd
            .clone()
    });
    assert_eq!(second_cwd, sub);
}

#[gpui_kit::test]
fn attach_size_applies_before_snapshot_and_on_leader_promotion(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().canonicalize().unwrap();
    let workspace = app.update(|_, cx| Workspace::get(cx).local_id().workspace.clone());
    let ptys = app.update(|_, cx| Ptys::get(cx));
    let mut cmd = CommandBuilder::new("/bin/sh");
    cmd.args(["-c", "read line"]);
    let ws = workspace.clone();
    let launch_cwd = cwd.clone();
    let launch = app.update(|_, cx| {
        kernel::blocking::run(cx, move || {
            ptys.open_shell(Place::new(ws, launch_cwd), Some(cmd), None)
        })
    });
    let id = app.foreground_executor().block_test(launch).unwrap();
    let scope = Scope::local(workspace);
    let pty = HostedPty::local(id);
    let exec = app.foreground_executor().clone();

    // First leader attaches at 105x31 before any output; resize is recorded immediately.
    let first_size = Size {
        cols: 105,
        rows: 31,
        pixel_width: 840,
        pixel_height: 496,
    };
    let attach1 = app.update(|_, cx| scope.attach_pty_sized(cx, &pty, 0, Some(first_size)));
    let mut leader = exec.block_test(attach1).unwrap();
    let mut saw_first_resize = false;
    loop {
        match exec.block_test(leader.recv()).unwrap() {
            Event::Changed {
                change: Change::Resize(s),
                ..
            } if s == first_size => saw_first_resize = true,
            Event::Leader(true) => break,
            _ => {}
        }
    }
    assert!(saw_first_resize);

    // Follower attaches with 77x22, updates to 66x19, and receives 66x19 immediately on promotion.
    let follower_attach = Size {
        cols: 77,
        rows: 22,
        pixel_width: 616,
        pixel_height: 352,
    };
    let follower_final = Size {
        cols: 66,
        rows: 19,
        pixel_width: 528,
        pixel_height: 304,
    };
    let attach2 = app.update(|_, cx| scope.attach_pty_sized(cx, &pty, 0, Some(follower_attach)));
    let mut follower = exec.block_test(attach2).unwrap();
    while !matches!(
        exec.block_test(follower.recv()).unwrap(),
        Event::Leader(false)
    ) {}
    exec.block_test(follower.send(Control::Resize(follower_final)))
        .unwrap();
    app.run_until_parked();

    drop(leader);
    let mut promoted = false;
    let mut resized = false;
    while !(promoted && resized) {
        match exec.block_test(follower.recv()).unwrap() {
            Event::Leader(true) => promoted = true,
            Event::Changed {
                change: Change::Resize(s),
                ..
            } => {
                assert_ne!(s, follower_attach);
                if s == follower_final {
                    resized = true;
                }
            }
            _ => {}
        }
    }

    drop(follower);
    let close = app.update(|_, cx| scope.close_pty(cx, &pty));
    assert!(matches!(
        exec.block_test(close),
        WriteOutcome::Confirmed(())
    ));
}

fn frame(value: &impl serde::Serialize) -> Vec<u8> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, value).unwrap();
    let len = (bytes.len() - 4) as u32;
    bytes[..4].copy_from_slice(&len.to_be_bytes());
    bytes
}

#[gpui_kit::test]
fn attach_hosted_sends_initial_size_and_resizes_older_host(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use detached_core::error::Error;
    use futures::channel::mpsc;
    use futures::{SinkExt, StreamExt};
    use gpui_kit::{px, size};
    use kernel::calls::{self, Pipe};
    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let mut client = open_app(cx);
    let sb = Sandbox::new();
    let cwd = sb.dir.path().to_path_buf();
    detached_core::api::add_folder(&sb.state, None, cwd.display().to_string()).unwrap();

    let (server, mut incoming) = mpsc::channel::<Pipe>(8);
    let attached_sizes = Arc::new(Mutex::new(Vec::<Option<Size>>::new()));
    let older_resizes = Arc::new(Mutex::new(Vec::<Size>::new()));
    let simulate_older = Arc::new(AtomicBool::new(false));
    let _listener = host.update(|cx| {
        kernel::init(Arc::new(sb.state), cx);
        detached_app::register(cx);
        let (attached_sizes, older_resizes, simulate_older) = (
            attached_sizes.clone(),
            older_resizes.clone(),
            simulate_older.clone(),
        );
        kernel::spawn(cx, async move |cx| {
            while let Some(mut pipe) = incoming.next().await {
                let (attached_sizes, older_resizes, simulate_older) = (
                    attached_sizes.clone(),
                    older_resizes.clone(),
                    simulate_older.clone(),
                );
                cx.update(|cx| {
                    kernel::spawn(cx, async move |cx| {
                        let Some(first) = pipe.rx.next().await else {
                            return;
                        };
                        let parsed: serde_json::Value =
                            serde_json::from_slice(&first[4..]).unwrap();
                        if let Some(attach) = parsed.get("attachPty") {
                            let got: Option<Size> = serde_json::from_value(
                                attach.get("size").cloned().unwrap_or_default(),
                            )
                            .unwrap();
                            attached_sizes.lock().unwrap().push(got);
                            if simulate_older.load(Ordering::Acquire) {
                                let _ = pipe
                                    .tx
                                    .send(frame(&Ok::<Option<bool>, String>(Some(true))))
                                    .await;
                                let _ = pipe
                                    .tx
                                    .send(frame(&serde_json::json!({"Ready": {"next": 0}})))
                                    .await;
                                let _ = pipe.tx.send(frame(&Event::Leader(true))).await;
                                while let Some(bytes) = pipe.rx.next().await {
                                    if let Ok(Control::Resize(size)) =
                                        serde_json::from_slice(&bytes[4..])
                                    {
                                        older_resizes.lock().unwrap().push(size);
                                    }
                                }
                                return;
                            }
                        }
                        let (mut to_serve, serve_pipe) = Pipe::pair();
                        let _ = to_serve.tx.send(first).await;
                        let serve = cx.update(|cx| calls::serve_local(cx, serve_pipe));
                        cx.spawn(async move |_| {
                            let _ = serve.await;
                        })
                        .detach();
                        let Pipe { mut tx, mut rx } = pipe;
                        let Pipe {
                            tx: mut serve_tx,
                            rx: mut serve_rx,
                        } = to_serve;
                        let up = async move {
                            while let Some(bytes) = rx.next().await {
                                if serve_tx.send(bytes).await.is_err() {
                                    break;
                                }
                            }
                            drop(serve_tx);
                        };
                        let down = async move {
                            while let Some(bytes) = serve_rx.next().await {
                                if tx.send(bytes).await.is_err() {
                                    break;
                                }
                            }
                            drop(tx);
                        };
                        futures::future::join(up, down).await;
                    })
                    .detach();
                });
            }
        })
    });
    wait_until(&mut client, |_| {
        host.read(|cx| kernel::settings::Settings::ready(cx) && !kernel::invalidate::rescanning(cx))
    });
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let remote = client.update(|_, cx| {
        Remote::connect(
            "home".into(),
            workspace.clone(),
            move || {
                let mut server = server.clone();
                async move {
                    let (client, host) = Pipe::pair();
                    server
                        .send(host)
                        .await
                        .map_err(|err| Error::Other(err.to_string()))?;
                    Ok(client)
                }
            },
            cx,
        )
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = client.update(|_, cx| remote.read(cx).scope().clone());
    let exec = client.foreground_executor().clone();
    let opened = client.update(|_, cx| scope.open_pty(cx, cwd.clone(), None));
    let pty = match exec.block_test(opened) {
        WriteOutcome::Confirmed(pty) => pty,
        other => panic!("Cannot open hosted PTY: {other:?}"),
    };

    // Initial attach through Session::attach_hosted waits for resize and sends its size up front.
    let target = Grid {
        cols: 100,
        rows: 30,
    };
    let expected = Size {
        cols: 100,
        rows: 30,
        pixel_width: 800,
        pixel_height: 480,
    };
    let session = client.update(|_, cx| {
        Session::attach_hosted(cwd.clone(), scope.clone(), pty.clone(), cx).unwrap()
    });
    client.update(|_, cx| {
        session.update(cx, |s, _| {
            s.resize(target, size(px(8.), px(16.)));
        });
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let s = session.read(cx);
            s.host_status().is_none() && s.grid == target
        })
    });
    assert_eq!(*attached_sizes.lock().unwrap(), vec![Some(expected)]);

    // An older host that ignores Attach::size still receives Control::Resize after Leader(true).
    simulate_older.store(true, Ordering::Release);
    let older_target = Grid {
        cols: 120,
        rows: 40,
    };
    let older_expected = Size {
        cols: 120,
        rows: 40,
        pixel_width: 960,
        pixel_height: 640,
    };
    let older_session = client.update(|_, cx| {
        Session::attach_hosted(cwd.clone(), scope.clone(), pty.clone(), cx).unwrap()
    });
    client.update(|_, cx| {
        older_session.update(cx, |s, _| {
            s.resize(older_target, size(px(8.), px(16.)));
        });
    });
    wait_until(&mut client, |_| {
        older_resizes.lock().unwrap().contains(&older_expected)
    });

    drop(older_session);
    drop(session);
    let close = client.update(|_, cx| scope.close_pty(cx, &pty));
    assert!(matches!(
        exec.block_test(close),
        WriteOutcome::Confirmed(())
    ));
}
