use super::*;

#[gpui::test]
fn offline_recovery_resets_stall_clock_for_prompted_reviewer(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1", "f2"]);
    role(&f, "f1", &format!("fake: wait go1;{}", done()));
    role(
        &f,
        "f2",
        &format!("fake: wait go2;first died die\nfake-resume: {}", done()),
    );
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.live.len() == 2
            && p.live.iter().all(|l| {
                l.prompted
                    && l.session
                        .as_ref()
                        .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
            })
    });
    let cfg = f.dir.path().join("claude-config");
    cx.update(|cx| live::set_reach(cx, || false));
    std::fs::write(cfg.join("go2"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.offline.is_some() && p.state.paused.is_some()
    });
    p.read_with(cx, |p, _| {
        let f1 = p.live.iter().find(|l| l.name == "f1").unwrap();
        assert_eq!(
            (f1.status, f1.prompted, f1.attempt),
            (live::Status::Running, true, 1)
        );
    });

    let stall = cx.read(|cx| live::limits(cx).stall);
    clock::pass(cx, Duration::from_secs(stall + 30));

    cx.update(|cx| live::set_reach(cx, || true));
    clock::pass(cx, Duration::from_secs(35));
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.offline.is_none() && p.state.paused.is_none()
    });
    clock::pass(cx, Duration::from_secs(10));
    wait_for(cx, LONG, crate::blocking::idle);
    cx.run_until_parked();
    p.read_with(cx, |p, _| {
        let f1 = p.live.iter().find(|l| l.name == "f1").unwrap();
        assert_eq!(
            (f1.status, f1.attempt),
            (live::Status::Running, 1),
            "{:?}",
            p.state.timeline
        );
    });

    std::fs::write(cfg.join("go1"), "").unwrap();
    let s = ended(&p, cx);
    for name in ["f1", "f2"] {
        let part = s.participants.iter().find(|x| x.name == name).unwrap();
        assert_eq!((part.status, part.attempt), (Status::Done, 1), "{part:?}");
    }
}

#[gpui::test]
fn merge_stage_schedules_immediately_without_waiting_for_tick(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "merge"], &["f1", "f2"]);
    let both = format!("fake: {};{}", finding(1, LINE), done());
    role(&f, "f1", &both);
    role(&f, "f2", &both);
    let group = json!({"action": "report_group", "args": {"ids": ["f1-1", "f2-1"]}});
    role(&f, "merge", &format!("fake: act {group};{}", done()));
    let p = start(&f, "review", cx);

    let seen = Rc::new(Cell::new(None));
    let seen_cb = seen.clone();
    let _watch = cx.update(|cx| {
        cx.observe(&p, move |p, cx| {
            let p = p.read(cx);
            if seen_cb.get().is_none() && p.state.stage == Some(Stage::Merge) {
                let merge = p.live.iter().find(|l| l.name == "merge");
                seen_cb.set(merge.map(|l| (l.status, l.session.is_some())));
            }
        })
    });

    let s = ended(&p, cx);
    assert_eq!(seen.get(), Some((live::Status::Running, true)));
    assert_eq!(s.heads().count(), 1);
}
