use std::cell::RefCell;

use futures::FutureExt;
use gpui::TestAppContext;

use super::input::REPLY_BYTES;
use super::*;

fn size(cols: u16, rows: u16) -> Size {
    Size {
        cols,
        rows,
        pixel_width: cols * 8,
        pixel_height: rows * 16,
    }
}

fn attach_req(
    id: Id,
    offset: u64,
    snapshot_version: Option<&str>,
    req_size: Option<Size>,
) -> Attach {
    Attach {
        workspace: "workspace".into(),
        id,
        offset,
        snapshot_version: snapshot_version.map(str::to_owned),
        controls: true,
        size: req_size,
        from_kept: false,
    }
}

#[test]
fn the_pty_starts_the_selected_shell_in_login_mode() {
    let command = shell();
    let selected = os::login_shell();
    assert!(command.is_default_prog());
    assert_eq!(command.get_env("SHELL"), Some(selected.as_ref()));
    assert_eq!(command.get_shell(), selected);
}

#[test]
fn input_budget_keeps_replies_and_resizes_available() {
    let input = Io::new().input();
    let payload = || Control::Input(vec![b'a'; INPUT_BYTES]);
    input.send(payload()).unwrap();
    let refused = input.send(Control::Input(vec![b'b'])).unwrap_err();
    assert!(matches!(refused, Error::Io(error) if error.kind() == io::ErrorKind::WouldBlock));

    input.reply(vec![b'r'; REPLY_BYTES]).unwrap();
    assert!(input.reply(vec![b'r']).is_err());
    input.send(INITIAL_SIZE.into()).unwrap();
    assert_eq!(input.next_size().unwrap().0, INITIAL_SIZE.into());

    let (reply, reply_charge) = input.next_write().unwrap();
    assert_eq!(&*reply, vec![b'r'; REPLY_BYTES]);
    assert!(input.reply(vec![b'r']).is_err());
    drop(reply_charge);
    input.reply(vec![b's']).unwrap();
    assert_eq!(&*input.next_write().unwrap().0, b"s");

    let (bytes, write_charge) = input.next_write().unwrap();
    assert_eq!(&*bytes, vec![b'a'; INPUT_BYTES]);
    assert!(input.send(payload()).is_err());
    drop(write_charge);
    input.send(payload()).unwrap();

    input.close();
    assert!(input.next_write().is_none());
    assert!(input.next_size().is_none());
    assert!(input.send(payload()).is_err());
}

#[gpui::test]
fn input_wait_room_wakes_on_drain_and_close(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;

    let input = Io::new().input();
    input.send(Control::Input(vec![b'a'; INPUT_BYTES])).unwrap();
    let done = Rc::new(Cell::new(false));
    let flag = done.clone();
    let waiter = input.clone();
    let wait = cx.read(|cx| {
        cx.spawn(async move |_| {
            waiter.wait_room(64 * 1024).await;
            flag.set(true);
        })
    });
    cx.run_until_parked();
    assert!(!done.get());

    let (_bytes, charge) = input.next_write().unwrap();
    cx.run_until_parked();
    assert!(!done.get());
    drop(charge);
    cx.foreground_executor().block_test(wait);
    assert!(done.get());

    input.send(Control::Input(vec![b'b'; INPUT_BYTES])).unwrap();
    done.set(false);
    let flag = done.clone();
    let waiter = input.clone();
    let wait = cx.read(|cx| {
        cx.spawn(async move |_| {
            waiter.wait_room(64 * 1024).await;
            flag.set(true);
        })
    });
    cx.run_until_parked();
    assert!(!done.get());
    input.close();
    cx.foreground_executor().block_test(wait);
    assert!(done.get());
}

#[test]
fn history_keeps_only_offsets_inside_both_retention_limits() {
    let mut log = Journal::default();
    log.record(Change::Output(vec![0; HISTORY_BYTES]));
    log.record(Change::Output(vec![1]));
    assert_eq!(log.bytes, 1);
    assert!(log.index(0).is_err());
    assert_eq!(log.index(1).unwrap(), 0);

    for _ in 0..HISTORY_EVENTS {
        log.record(Change::Resize(INITIAL_SIZE.into()));
    }
    assert_eq!(log.changes.len(), HISTORY_EVENTS);
    assert_eq!(log.bytes, 0);
    assert!(log.index(1).is_err());
    assert_eq!(log.index(2).unwrap(), 0);
    assert_eq!(log.index(log.next).unwrap(), HISTORY_EVENTS);
    assert!(log.index(log.next + 1).is_err());
}

#[test]
fn pty_wire_format_accepts_older_frames() {
    let legacy_ready: Event = serde_json::from_str(r#"{"Ready":{"next":7}}"#).unwrap();
    assert!(matches!(
        legacy_ready,
        Event::Ready {
            next: 7,
            host: None
        }
    ));

    let with_host: Event =
        serde_json::from_str(r#"{"Ready":{"next":7,"host":"build-box"}}"#).unwrap();
    assert!(matches!(
        with_host,
        Event::Ready {
            next: 7,
            host: Some(ref h)
        } if h == "build-box"
    ));

    let without_host = serde_json::to_string(&Event::Ready {
        next: 7,
        host: None,
    })
    .unwrap();
    assert_eq!(without_host, r#"{"Ready":{"next":7}}"#);

    assert_eq!(
        serde_json::to_string(&Control::TakeControl).unwrap(),
        r#""TakeControl""#
    );
    assert_eq!(
        serde_json::to_string(&Control::Resize(size(80, 24))).unwrap(),
        r#"{"Resize":{"cols":80,"rows":24,"pixel_width":640,"pixel_height":384}}"#
    );
    let snap: Event = serde_json::from_str(
        r#"{"Snapshot":{"next":3,"size":{"cols":80,"rows":24,"pixel_width":640,"pixel_height":384},"bytes":[1,2]}}"#,
    )
    .unwrap();
    assert!(matches!(
        snap,
        Event::Snapshot {
            next: 3,
            size: s,
            bytes
        } if s == size(80, 24) && bytes == [1, 2]
    ));
}

#[gpui::test]
fn a_hosted_plugin_uses_its_spec_and_releases_its_id_on_exit(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let ptys = cx.read(Ptys::get);
    ptys.set_snapshot_version("fixture-v1".into());
    ptys.set_emulator(|_| {
        Ok(crate::pty::Emulator {
            change: Box::new(|_| {}),
            snapshot: Some(Box::new(|| Ok(b"snapshot".to_vec()))),
        })
    });
    ptys.set_socket(dir.path().join("owner.sock"), Arc::new(Tabs::default()));
    let host = ptys.clone();
    let cwd = dir.path().to_path_buf();
    let launch = cx.read(|cx| {
        crate::blocking::run(cx, move || {
            host.open_plugin(
                "workspace".into(),
                Spec {
                    program: "/bin/sh".into(),
                    args: [
                        "-c",
                        "read line; printf 'plugin %s/%s\\n' \"$MARKER\" \"${DETACHED_SOCKET:-none}\"",
                    ]
                    .map(Into::into)
                    .to_vec(),
                    cwd,
                    env: vec![("MARKER".into(), "approved".into())],
                    temporary_dir: None,
                },
            )
        })
    });
    let id = cx.foreground_executor().block_test(launch).unwrap();
    let (_, mut behind, _) = ptys.subscribe(&attach_req(id, 0, None, None)).unwrap();
    let next = {
        let mut log = behind.journal.lock().unwrap();
        for _ in 0..=HISTORY_EVENTS {
            log.record(Change::Resize(INITIAL_SIZE.into()));
        }
        log.next
    };
    assert!(behind.recv().now_or_never().unwrap().is_err());
    drop(behind);
    assert!(
        ptys.subscribe(&attach_req(id, 0, Some("fixture-v2"), None))
            .is_err()
    );
    let (input, feed, snapshot) = ptys
        .subscribe(&attach_req(id, 0, Some("fixture-v1"), None))
        .unwrap();
    assert!(
        matches!(snapshot, Some(Event::Snapshot { next: base, bytes, .. })
        if base == next && bytes == b"snapshot")
    );
    assert_eq!(feed.offset, next);
    input.send(Control::Input(b"go\n".to_vec())).unwrap();
    let received = RefCell::new((feed, Vec::new()));
    crate::wait_until(cx, |_| {
        let (feed, output) = &mut *received.borrow_mut();
        while let Some(event) = feed.recv().now_or_never() {
            match event.unwrap() {
                Event::Changed {
                    change: Change::Output(bytes),
                    ..
                } => output.extend(bytes),
                Event::Exited => return true,
                _ => {}
            }
        }
        false
    });
    assert!(String::from_utf8_lossy(&received.into_inner().1).contains("plugin approved/none"));
    assert!(ptys.cwd(id.as_u64()).is_none());
}

#[gpui::test]
fn attach_size_resizes_before_snapshot_and_promoted_leader_applies_remembered_size(
    cx: &mut TestAppContext,
) {
    let dir = crate::boot(cx);
    let ptys = cx.read(Ptys::get);
    let current = Arc::new(Mutex::new(Size::from(INITIAL_SIZE)));
    let recorded = current.clone();
    ptys.set_snapshot_version("size-v1".into());
    ptys.set_emulator(move |_| {
        let on_change = recorded.clone();
        let on_snap = recorded.clone();
        Ok(Emulator {
            change: Box::new(move |change| {
                if let Change::Resize(size) = change {
                    *on_change.lock().unwrap() = *size;
                }
            }),
            snapshot: Some(Box::new(move || {
                let s = *on_snap.lock().unwrap();
                Ok(format!("{}x{}", s.cols, s.rows).into_bytes())
            })),
        })
    });
    let host = ptys.clone();
    let cwd = dir.path().to_path_buf();
    let launch = cx.read(|cx| {
        crate::blocking::run(cx, move || {
            host.open_plugin(
                "workspace".into(),
                Spec {
                    program: "/bin/sh".into(),
                    args: ["-c", "read line"].map(Into::into).to_vec(),
                    cwd,
                    env: vec![],
                    temporary_dir: None,
                },
            )
        })
    });
    let id = cx.foreground_executor().block_test(launch).unwrap();

    // Roll over the journal so offset 0 requires a snapshot, then drop the sole reader.
    let (_, temp, _) = ptys.subscribe(&attach_req(id, 0, None, None)).unwrap();
    {
        let mut log = temp.journal.lock().unwrap();
        for _ in 0..=HISTORY_EVENTS {
            log.record(Change::Resize(INITIAL_SIZE.into()));
        }
    }
    drop(temp);

    // Joining leader sends its size and receives a snapshot already encoded at that size.
    let leader_size = size(110, 33);
    let (_, leader, snapshot) = ptys
        .subscribe(&attach_req(id, 0, Some("size-v1"), Some(leader_size)))
        .unwrap();
    assert!(matches!(
        snapshot,
        Some(Event::Snapshot { size: s, bytes, .. })
            if s == leader_size && bytes == b"110x33"
    ));
    assert_eq!(*current.lock().unwrap(), leader_size);

    // A joining follower does not resize the PTY; its later resize is remembered.
    let follower_attach = size(72, 20);
    let (input, follower, _) = ptys
        .subscribe(&attach_req(
            id,
            leader.offset,
            Some("size-v1"),
            Some(follower_attach),
        ))
        .unwrap();
    assert_eq!(*current.lock().unwrap(), leader_size);
    let follower_resized = size(64, 18);
    assert!(
        apply_control(
            &follower.journal,
            &input,
            follower.viewer,
            Control::Resize(follower_resized),
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(*current.lock().unwrap(), leader_size);

    // Dropping the leader promotes the follower and applies its last remembered size at once.
    drop(leader);
    let promoted = RefCell::new((follower, false, false));
    crate::wait_until(cx, |_| {
        let (feed, got_leader, got_resize) = &mut *promoted.borrow_mut();
        while let Some(event) = feed.recv().now_or_never() {
            match event.unwrap() {
                Event::Leader(true) => *got_leader = true,
                Event::Changed {
                    change: Change::Resize(s),
                    ..
                } if s == follower_resized => *got_resize = true,
                _ => {}
            }
        }
        *got_leader && *got_resize
    });
    assert_eq!(*current.lock().unwrap(), follower_resized);

    // Taking control also applies the newly promoted leader's attach size immediately.
    let (follower, _, _) = promoted.into_inner();
    let taker_size = size(90, 25);
    let (_, taker, _) = ptys
        .subscribe(&attach_req(
            id,
            follower.offset,
            Some("size-v1"),
            Some(taker_size),
        ))
        .unwrap();
    let ack = apply_control(&taker.journal, &input, taker.viewer, Control::TakeControl)
        .unwrap()
        .expect("TakeControl with a different remembered size schedules a resize");
    cx.foreground_executor().block_test(ack).unwrap().unwrap();
    assert_eq!(*current.lock().unwrap(), taker_size);

    drop(taker);
    drop(follower);
    ptys.close("workspace", id).unwrap();
}

#[gpui::test]
fn subscribe_validates_before_resizing_and_does_not_evict_replay_offset(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let ptys = cx.read(Ptys::get);
    let resizes = Arc::new(Mutex::new(Vec::new()));
    let recorded = resizes.clone();
    ptys.set_snapshot_version("size-v1".into());
    ptys.set_emulator(move |_| {
        let on_change = recorded.clone();
        Ok(Emulator {
            change: Box::new(move |change| {
                if let Change::Resize(size) = change {
                    on_change.lock().unwrap().push(*size);
                }
            }),
            snapshot: Some(Box::new(|| Ok(b"snap".to_vec()))),
        })
    });
    let host = ptys.clone();
    let cwd = dir.path().to_path_buf();
    let launch = cx.read(|cx| {
        crate::blocking::run(cx, move || {
            host.open_plugin(
                "workspace".into(),
                Spec {
                    program: "/bin/sh".into(),
                    args: ["-c", "read line"].map(Into::into).to_vec(),
                    cwd,
                    env: vec![],
                    temporary_dir: None,
                },
            )
        })
    });
    let id = cx.foreground_executor().block_test(launch).unwrap();

    let (_, temp, _) = ptys.subscribe(&attach_req(id, 0, None, None)).unwrap();
    let journal = temp.journal.clone();
    let (first, next) = {
        let mut log = journal.lock().unwrap();
        for _ in 0..=HISTORY_EVENTS {
            log.record(Change::Resize(INITIAL_SIZE.into()));
        }
        (log.next - log.changes.len() as u64, log.next)
    };
    drop(temp);
    resizes.lock().unwrap().clear();

    // Rejected attaches must not resize the PTY or mutate the journal.
    assert!(
        ptys.subscribe(&attach_req(id, 0, Some("wrong-v"), Some(size(100, 30))))
            .is_err()
    );
    assert!(
        ptys.subscribe(&attach_req(
            id,
            next + 1,
            Some("size-v1"),
            Some(size(100, 30))
        ))
        .is_err()
    );
    assert!(resizes.lock().unwrap().is_empty());
    assert_eq!(journal.lock().unwrap().next, next);

    // Replaying at the oldest retained offset when full must not evict that offset.
    let (_, mut feed, snapshot) = ptys
        .subscribe(&attach_req(id, first, None, Some(size(100, 30))))
        .unwrap();
    assert!(snapshot.is_none());
    assert!(feed.deferred_resize);

    // Asking from kept history recovers from a snapshot version mismatch at the first kept change.
    let mut recover = attach_req(id, 0, Some("wrong-v"), None);
    recover.from_kept = true;
    let (_, recovered, snapshot) = ptys.subscribe(&recover).unwrap();
    assert!(snapshot.is_none());
    assert_eq!(recovered.offset, first);
    drop(recovered);
    assert!(matches!(
        feed.recv().now_or_never().unwrap().unwrap(),
        Event::Changed { offset, .. } if offset == first
    ));

    drop(feed);
    ptys.close("workspace", id).unwrap();
}

#[gpui::test]
fn hosted_pty_exposes_its_process_session_until_closed(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let ptys = cx.read(Ptys::get);
    ptys.set_emulator(|_| {
        Ok(Emulator {
            change: Box::new(|_| {}),
            snapshot: None,
        })
    });
    let host = ptys.clone();
    let cwd = dir.path().to_path_buf();
    let launch = cx.read(|cx| {
        crate::blocking::run(cx, move || {
            host.open_plugin(
                "workspace".into(),
                Spec {
                    program: "/bin/sh".into(),
                    args: ["-c", "read line"].map(Into::into).to_vec(),
                    cwd,
                    env: vec![],
                    temporary_dir: None,
                },
            )
        })
    });
    let id = cx.foreground_executor().block_test(launch).unwrap();
    let processes = ptys
        .processes(id)
        .expect("live hosted PTY exposes its process session");
    assert!(processes.memory().is_some_and(|bytes| bytes > 0));
    ptys.close("workspace", id).unwrap();
    assert!(ptys.processes(id).is_none());
}

#[cfg(unix)]
#[gpui::test]
fn a_shell_tells_what_runs_in_it_and_the_folder_it_is_in_now(cx: &mut TestAppContext) {
    let dir = crate::boot(cx);
    let ptys = cx.read(Ptys::get);
    ptys.set_emulator(|_| {
        Ok(Emulator {
            change: Box::new(|_| {}),
            snapshot: None,
        })
    });
    let [first, second, third] = ["first", "second", "third"].map(|name| dir.path().join(name));
    for path in [&first, &second, &third] {
        std::fs::create_dir(path).unwrap();
    }
    let open = |script: &str| {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-ic", script]);
        let (host, place) = (
            ptys.clone(),
            Place::new("workspace".into(), first.clone()).of_session(Some("mission".into())),
        );
        let launch =
            cx.read(|cx| crate::blocking::run(cx, move || host.open_shell(place, Some(cmd), None)));
        cx.foreground_executor().block_test(launch).unwrap()
    };
    let at = |path: &std::path::Path| ptys.at_work_in(&[path.to_str().unwrap()], None);

    let front = open("cd ../second; sleep 60; :");
    detached_core::testutil::eventually("it runs in the second folder", || {
        at(&second).as_deref() == Some("sleep")
    });
    // Its end is the end of what runs in it, wherever that is.
    assert_eq!(at(&first).as_deref(), Some("sleep"));
    assert_eq!(ptys.at_work_in(&[], Some("mission")), at(&first));
    assert_eq!(at(&third), None);
    assert_eq!(ptys.at_work_in(&[], Some("another")), None);
    ptys.close("workspace", front).unwrap();

    let behind = open("sleep 60 & read line");
    detached_core::testutil::eventually("the job is seen", || {
        at(&first).as_deref() == Some("sleep")
    });
    ptys.look();
    let told = ptys.shells().pop().unwrap().work;
    assert_eq!(told, Some(Work::Behind("sleep".into())));
    ptys.close("workspace", behind).unwrap();

    let idle = open("echo; read line");
    ptys.look();
    assert_eq!(ptys.shells().pop().unwrap().work, Some(Work::Idle));
    assert_eq!(at(&first), None);
    ptys.close("workspace", idle).unwrap();
}
