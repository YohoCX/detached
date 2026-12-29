use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use detached_core::logger;
use gpui::TestAppContext;

use super::*;

fn boot(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Activity>) {
    let dir = crate::boot(cx);
    (dir, cx.update(|cx| Activity::global(cx)))
}

fn record(n: usize, activity: &Entity<Activity>, cx: &mut TestAppContext) {
    activity.update(cx, |a, cx| {
        (0..n).for_each(|i| a.record(Level::Warn, i.to_string(), cx))
    });
}

#[gpui::test]
fn global_say_and_notify_helpers_update_activity(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    cx.update(|cx| {
        say("Copied sha", false, cx);
        say("Save failed", true, cx);
        say("Copied path", false, cx);
        say("Save failed", true, cx);
        notify(
            Notice {
                level: Level::Warn,
                title: "Heads up".into(),
                ..Notice::default()
            },
            cx,
        );
    });
    activity.read_with(cx, |a, _| {
        let titles: Vec<_> = a.notices.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles, ["Copied path", "Save failed", "Heads up"]);
        assert_eq!(a.log.len(), 2);
    });
}

#[gpui::test]
fn an_op_is_recorded_while_it_runs_and_removed_when_it_ends(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let ended = Rc::new(RefCell::new(vec![]));
    let seen = ended.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&activity, move |_, e: &OpEnded, _| {
            seen.borrow_mut().push(e.repo.clone())
        })
    });
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let task = activity.update(cx, |a, cx| {
        a.run_op(
            "/r",
            "Fetch",
            move |_, id, _| {
                wait.recv().unwrap();
                id
            },
            cx,
        )
    });
    let op = activity.read_with(cx, |a, _| a.ops.clone());
    assert_eq!((op.len(), op[0].repo.as_str()), (1, "/r"));
    go.send(()).unwrap();
    cx.executor().allow_parking();
    assert_eq!(cx.foreground_executor().block_test(task), op[0].id);
    assert!(activity.read_with(cx, |a, _| a.ops.is_empty()));
    assert_eq!(*ended.borrow(), ["/r"]);
}

#[gpui::test]
fn a_cancel_reaches_the_running_op_and_it_stops(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let task = activity.update(cx, |a, cx| {
        a.run_op(
            "/r",
            "Fetch",
            |core, id, _| {
                core.op(id, |cancel| {
                    while !cancel.load(Ordering::SeqCst) {
                        std::thread::yield_now();
                    }
                    "cancelled"
                })
            },
            cx,
        )
    });
    let id = activity.read_with(cx, |a, _| a.ops[0].id);
    cx.update(|cx| Activity::cancel_op(id, cx));
    cx.executor().allow_parking();
    assert_eq!(cx.foreground_executor().block_test(task), "cancelled");
    assert!(activity.read_with(cx, |a, _| a.ops.is_empty()));
}

#[gpui::test]
fn info_notices_go_after_6_s_and_others_stay(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let (a_hits, t_hits) = (Rc::new(Cell::new(0usize)), Rc::new(Cell::new(0usize)));
    let (a_seen, t_seen) = (a_hits.clone(), t_hits.clone());
    let _subs = cx.update(|cx| {
        (
            cx.observe(&activity, move |_, _| a_seen.set(a_seen.get() + 1)),
            cx.subscribe(&activity, move |_, _: &NoticeTick, _| {
                t_seen.set(t_seen.get() + 1)
            }),
        )
    });
    let notice = |level| Notice {
        level,
        title: "t".into(),
        ..Notice::default()
    };
    let (info, warn) = activity.update(cx, |a, cx| {
        (
            a.notify(notice(Level::Info), cx),
            a.notify(notice(Level::Warn), cx),
        )
    });
    assert_ne!(info, warn);
    cx.run_until_parked();
    a_hits.set(0);
    t_hits.set(0);
    cx.executor().advance_clock(Duration::from_secs(5));
    assert_eq!((a_hits.get(), t_hits.get()), (0, 20));
    assert_eq!(activity.read_with(cx, |a, _| a.notices.len()), 2);
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!((a_hits.get(), t_hits.get()), (1, 23));
    let ids = activity.read_with(cx, |a, _| {
        a.notices.iter().map(|n| n.id).collect::<Vec<_>>()
    });
    assert_eq!(ids, [warn]);
}

#[cfg(unix)]
#[gpui::test]
fn event_pages_reset_expired_and_foreign_cursors(cx: &mut TestAppContext) {
    use detached_core::owner::{EVENTS_PER_PAGE, EventCursor};
    let (_dir, activity) = boot(cx);
    record(LOG + 2, &activity, cx);
    activity.read_with(cx, |a, _| {
        let expired = EventCursor {
            epoch: "host".into(),
            seq: 1,
        };
        let page = a.events("host", Some(expired));
        assert!(page.reset);
        assert_eq!(page.entries.len(), EVENTS_PER_PAGE);
        assert_eq!(page.entries[0].seq, 3);
        let next = a.events("host", Some(page.cursor.clone()));
        assert!(!next.reset);
        assert_eq!(next.entries[0].seq, page.cursor.seq + 1);
        let other = a.events("next host", Some(page.cursor));
        assert!(other.reset);
        assert_eq!(other.entries[0].seq, 3);
    });
}

#[gpui::test]
fn a_report_keeps_diagnostics_in_one_event_and_shows_the_summary(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let title = "Fetch failed";
    let details = "fatal: '/tmp/remote.git' does not appear to be a git repository";
    activity.update(cx, |a, cx| {
        a.notify_with_details(
            Notice {
                level: Level::Error,
                title: title.into(),
                ..Notice::default()
            },
            Some(details.into()),
            cx,
        );
    });
    activity.read_with(cx, |a, _| {
        assert_eq!(a.notices[0].title, title);
        assert!(a.notices[0].body.is_none());
        assert_eq!(a.log.len(), 1);
        assert_eq!(a.log[0].level, Level::Error);
        assert_eq!(a.log[0].text, format!("{title}\n{details}"));
    });
}

#[gpui::test]
fn toast_hover_pauses_auto_dismiss_and_failures_stay(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let (ready, fail) = activity.update(cx, |a, cx| {
        let ready = a.notify(
            Notice {
                level: Level::Info,
                signal: Some(ToastSignal::Ready),
                title: "Ready".into(),
                duration_ms: Some(4_000),
                ..Notice::default()
            },
            cx,
        );
        let fail = a.notify(
            Notice {
                level: Level::Error,
                signal: Some(ToastSignal::Fail),
                title: "CI failed".into(),
                duration_ms: Some(2_000),
                ..Notice::default()
            },
            cx,
        );
        (ready, fail)
    });
    assert_eq!(activity.read_with(cx, |a, _| a.remaining(fail)), None);
    cx.executor().advance_clock(Duration::from_secs(2));
    assert_eq!(
        activity.read_with(cx, |a, _| a.remaining(ready)),
        Some((2_000, 4_000))
    );
    activity.update(cx, |a, cx| a.set_paused(ready, true, cx));
    cx.executor().advance_clock(Duration::from_secs(5));
    assert_eq!(
        activity.read_with(cx, |a, _| a.remaining(ready)),
        Some((2_000, 4_000))
    );
    activity.update(cx, |a, cx| a.set_paused(ready, false, cx));
    cx.executor().advance_clock(Duration::from_secs(2));
    let ids: Vec<_> = activity.read_with(cx, |a, _| a.notices.iter().map(|n| n.id).collect());
    assert_eq!(ids, [fail]);
}

#[gpui::test]
fn the_log_keeps_200_and_drops_the_oldest(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    record(LOG + 1, &activity, cx);
    activity.read_with(cx, |a, _| {
        assert_eq!(a.log.len(), LOG);
        assert_eq!(a.log[0].text, "1");
        assert_eq!(a.log[LOG - 1].text, LOG.to_string());
    });
}

#[gpui::test]
fn a_warning_outlives_its_toast_and_a_repeat_is_one_row(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    activity.update(cx, |a, cx| {
        a.say("failed", true, cx);
        a.notify(
            Notice {
                level: Level::Warn,
                title: "warning".into(),
                duration_ms: Some(250),
                ..Notice::default()
            },
            cx,
        );
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    activity.update(cx, |a, cx| a.record(Level::Error, "failed", cx));
    cx.update(|cx| super::background("no one waits", cx));
    activity.read_with(cx, |a, _| {
        let rows: Vec<_> = a.log.iter().map(|e| (e.text.as_str(), e.count)).collect();
        assert_eq!(rows, [("warning", 1), ("failed", 2), ("no one waits", 1)]);
        let titles: Vec<_> = a.notices.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles, ["failed"]);
    });
}

#[gpui::test]
fn actionable_info_notice_is_logged_while_plain_info_is_not(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    activity.update(cx, |a, cx| {
        a.notify(
            Notice {
                level: Level::Info,
                title: "Plain info".into(),
                ..Notice::default()
            },
            cx,
        );
        let back = ToastAction::BringBack {
            scope: ScopeId::local("w".into()),
            id: "m".into(),
        };
        a.notify(
            Notice {
                title: "Words of a prompt is in History".into(),
                action: Some(("Undo".into(), back)),
                ..Notice::default()
            },
            cx,
        );
        a.notify(
            Notice {
                level: Level::Info,
                title: "Export ready".into(),
                body: Some("Saved to disk".into()),
                action: Some(("Open".into(), ToastAction::Command("panel.log".into()))),
                ..Notice::default()
            },
            cx,
        );
    });
    activity.read_with(cx, |a, _| {
        assert_eq!(a.log.len(), 1);
        assert_eq!(a.log[0].level, Level::Info);
        assert_eq!(a.log[0].text, "Export ready\nSaved to disk");
    });
}

#[gpui::test]
fn dropping_an_op_ends_it_and_cancels_the_work(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let ended = Rc::new(RefCell::new(vec![]));
    let seen = ended.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&activity, move |_, e: &OpEnded, _| {
            seen.borrow_mut().push(e.repo.clone())
        })
    });
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let task = activity.update(cx, |a, cx| {
        a.run_op(
            "/r",
            "Fetch",
            move |core, id, _| {
                core.op(id, |c| {
                    while !c.load(Ordering::SeqCst) {
                        std::thread::yield_now();
                    }
                });
                let _ = done_tx.send(());
            },
            cx,
        )
    });
    assert_eq!(activity.read_with(cx, |a, _| a.ops.len()), 1);
    drop(task);
    cx.run_until_parked();
    done_rx
        .recv_timeout(detached_core::testutil::scaled(Duration::from_secs(5)))
        .unwrap();
    // Dropping an unpolled Task inside an Activity update must not re-enter App.
    activity.update(cx, |a, cx| drop(a.run_op("/u", "Fetch", |_, _, _| {}, cx)));
    cx.run_until_parked();
    assert!(activity.read_with(cx, |a, _| a.ops.is_empty() && a.op_scopes.is_empty()));
    assert_eq!(*ended.borrow(), ["/r", "/u"]);
}

#[gpui::test]
fn notices_cap_at_50_dropping_the_oldest(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let note = |level, title| Notice {
        level,
        title,
        ..Notice::default()
    };
    let first = activity.update(cx, |a, cx| {
        let first = a.notify(note(Level::Info, "n0".into()), cx);
        a.set_paused(first, true, cx);
        for i in 1..(NOTICES + 5) {
            a.notify(note(Level::Error, format!("n{i}")), cx);
        }
        first
    });
    activity.read_with(cx, |a, _| {
        assert_eq!(a.notices.len(), NOTICES);
        assert_eq!(a.notices[0].title, "n5");
        assert_eq!(a.notices[NOTICES - 1].title, "n54");
        assert!(a.remaining(first).is_none() && !a.paused.contains(&first));
        assert_eq!(a.log.len(), NOTICES + 4);
    });
}

#[gpui::test]
fn log_persists_last_200_with_secrets_redacted_across_restart(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    crate::wait_until(cx, |cx| Activity::global(cx).read(cx).log_loaded());
    let state = cx.read(|cx| crate::core(cx).clone());
    activity.update(cx, |a, cx| {
        a.say("Auth failed: Bearer super-secret-token-9999", true, cx);
    });

    logger::flush();
    let disk = std::fs::read_to_string(logger::path(&state.data_dir)).unwrap();
    assert!(!disk.contains("super-secret-token-9999"), "{disk}");
    assert!(disk.contains("Bearer [redacted]"), "{disk}");

    // The next start reads what was said in a millisecond before its own.
    let said = os::now_ms();
    crate::wait_until(cx, |_| os::now_ms() > said);
    cx.update(|cx| crate::init(state, cx));
    crate::wait_until(cx, |cx| {
        let a = Activity::global(cx).read(cx);
        a.log_loaded() && !a.log.is_empty()
    });
    let entries = cx.read(|cx| Activity::global(cx).read(cx).log.clone());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].text, "Auth failed: Bearer [redacted]");
    assert_eq!(entries[0].level, Level::Error);
}

#[gpui::test]
fn the_same_failure_stands_once(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let fail = |body: &str| Notice {
        level: Level::Error,
        title: "Fetched 0 of 1 repositories".into(),
        body: Some(body.into()),
        ..Notice::default()
    };
    activity.update(cx, |a, cx| {
        for body in ["api: offline", "api: offline", "web: offline"] {
            a.notify_with_details(fail(body), Some("fatal: no such host".into()), cx);
        }
        let signal = Some(ToastSignal::Fail);
        for _ in 0..2 {
            let title = "CI failed".into();
            a.notify(
                Notice {
                    signal,
                    title,
                    ..Notice::default()
                },
                cx,
            );
        }
    });
    activity.read_with(cx, |a, _| {
        let shown: Vec<_> = a.notices.iter().map(|n| n.body.as_deref()).collect();
        assert_eq!(shown, [Some("api: offline"), Some("web: offline"), None]);
        let counts: Vec<_> = a.log.iter().map(|e| e.count).collect();
        assert_eq!(counts, [2, 1]);
    });
}

#[gpui::test]
fn notice_text_and_log_include_conflicted_files(cx: &mut TestAppContext) {
    let (_dir, activity) = boot(cx);
    let notice = Notice {
        level: Level::Error,
        title: "Checked out spike, your changes did not apply cleanly".into(),
        body: Some("1 file has conflicts\nConflicts:".into()),
        files: vec!["README.md".into(), "src/lib.rs".into()],
        ..Notice::default()
    };
    assert_eq!(
        notice.text(None),
        "Checked out spike, your changes did not apply cleanly\n\
         1 file has conflicts\nConflicts:\nREADME.md\nsrc/lib.rs"
    );
    activity.update(cx, |a, cx| {
        a.notify_with_details(notice, Some("CONFLICT in README.md".into()), cx);
    });
    activity.read_with(cx, |a, _| {
        assert_eq!(a.log.len(), 1);
        assert_eq!(
            a.log[0].text,
            "Checked out spike, your changes did not apply cleanly\n\
             1 file has conflicts\nConflicts:\nREADME.md\nsrc/lib.rs\n\
             CONFLICT in README.md"
        );
    });
}
