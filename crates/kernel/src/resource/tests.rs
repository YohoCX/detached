use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use detached_core::error::Error;
use gpui::{AppContext, TestAppContext};

use super::*;
use crate::{invalidate, wait_until};

/// A resource whose value counts its loads; a load fails while `fail` is set.
fn counter(
    cx: &mut TestAppContext,
    policy: Policy<usize>,
) -> (Entity<Resource<usize>>, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let (n, fail) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (loads, failing) = (n.clone(), fail.clone());
    let r = cx.update(|cx| {
        get(cx, "counter".into(), || {
            Resource::new(policy, move |_| {
                let (n, fail) = (loads.clone(), failing.clone());
                move || match fail.load(SeqCst) {
                    true => Err(Error::Other("down".into())),
                    false => Ok(n.fetch_add(1, SeqCst) + 1),
                }
            })
        })
    });
    (r, n, fail)
}

fn interest(cx: &mut TestAppContext, r: &Entity<Resource<usize>>) -> Interest<usize> {
    let i = cx.update(|cx| Interest::new(r.clone(), cx));
    settle(cx, r);
    i
}

fn settle(cx: &mut TestAppContext, r: &Entity<Resource<usize>>) {
    wait_until(cx, |cx| !r.read(cx).loading());
}

fn value(cx: &mut TestAppContext, r: &Entity<Resource<usize>>) -> Option<usize> {
    r.read_with(cx, |r, _| r.value)
}

/// Moves the clock on and says whether that loaded `r`.
fn advance(cx: &mut TestAppContext, r: &Entity<Resource<usize>>, secs: u64) -> bool {
    let before = value(cx, r);
    cx.executor().advance_clock(Duration::from_secs(secs));
    settle(cx, r);
    value(cx, r) != before
}

#[gpui::test]
fn scoped_invalidations_discard_running_reads_and_leave_other_workspaces_alone(
    cx: &mut TestAppContext,
) {
    let _dir = crate::boot(cx);
    let counter = Rc::new(Cell::new(1));
    let make = |id: &str, cx: &mut App| {
        let n = counter.clone();
        named(
            cx,
            Scope::local(id.into()),
            "same key".into(),
            Policy {
                fresh_for: None,
                poll: None,
            },
            vec![On::Status("/same".into())],
            move |_, _| Task::ready(Ok(n.get())),
        )
    };
    let (a, b) = cx.update(|cx| (make("a", cx), make("b", cx)));
    assert_ne!(a, b);
    let held = interest(cx, &a);
    let _b = interest(cx, &b);
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    let _watch =
        cx.update(|cx| cx.observe(&a, move |a, cx| log.borrow_mut().push(a.read(cx).value)));
    let id = ScopeId::local("a".into());
    let changes = [On::Status("/same".into())].into();
    cx.update(|cx| {
        counter.set(2);
        held.refresh(cx);
        counter.set(3);
        input(cx, Input::Scoped(&id, &changes));
    });
    settle(cx, &a);
    assert_eq!(value(cx, &a), Some(3));
    assert_eq!(value(cx, &b), Some(1));
    assert!(!seen.borrow().contains(&Some(2)));
    drop(held);
    cx.update(|cx| {
        counter.set(4);
        input(cx, Input::Scoped(&id, &changes));
    });
    assert_eq!(value(cx, &a), Some(3));
}

#[gpui::test]
fn an_interest_taken_while_a_load_runs_is_served_by_the_load_after_it(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let (r, ..) = counter(cx, policy);
    let _held = interest(cx, &r);
    r.update(cx, |r, cx| r.refresh(cx));
    let late = cx.update(|cx| Interest::new(r.clone(), cx));
    // At each change, the value and whether the late interest took it as its load.
    let seen = Rc::new(std::cell::RefCell::new(vec![]));
    let (log, due) = (seen.clone(), late.due);
    let _watch = cx.update(|cx| {
        cx.observe(late.resource(), move |r, cx| {
            let r = r.read(cx);
            log.borrow_mut().push((r.value, r.loads >= due));
        })
    });
    assert!(cx.read(|cx| late.loaded(cx).is_none()));
    settle(cx, &r);
    let seen = seen.borrow();
    assert!(
        seen.contains(&(Some(2), false)),
        "the running load landed unserving: {seen:?}"
    );
    assert!(!seen.contains(&(Some(2), true)), "{seen:?}");
    assert_eq!(
        cx.read(|cx| late.loaded(cx).map(|r| r.value)),
        Some(Some(3))
    );
}

#[gpui::test]
fn a_shared_interest_joins_the_running_load(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let (r, n, _) = counter(
        cx,
        Policy {
            fresh_for: Some(Duration::from_secs(30)),
            poll: None,
        },
    );
    let (first, second) = cx.update(|cx| {
        (
            cx.new(|cx| Interest::shared_view(r.clone(), cx)),
            cx.new(|cx| Interest::shared_view(r.clone(), cx)),
        )
    });
    settle(cx, &r);
    assert_eq!(n.load(SeqCst), 1);
    assert_eq!(
        cx.read(|cx| second.read(cx).loaded(cx).unwrap().value),
        Some(1)
    );

    cx.executor().advance_clock(Duration::from_secs(30));
    let third = cx.new(|cx| Interest::shared_view(r.clone(), cx));
    settle(cx, &r);
    assert_eq!(
        cx.read(|cx| third.read(cx).loaded(cx).unwrap().value),
        Some(2)
    );

    drop((first, second, third));
    cx.update(|_| {});
    let fourth = cx.new(|cx| Interest::shared_view(r.clone(), cx));
    settle(cx, &r);
    assert_eq!(
        cx.read(|cx| fourth.read(cx).loaded(cx).unwrap().value),
        Some(3)
    );
}

#[gpui::test]
fn refreshes_while_a_load_runs_end_in_one_more_load_after_it(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let (r, n, _) = counter(cx, policy);
    let _held = interest(cx, &r);
    r.update(cx, |r, cx| (0..10).for_each(|_| r.refresh(cx)));
    settle(cx, &r);
    assert_eq!(
        n.load(SeqCst),
        3,
        "the first, one of the ten, then one for the other nine"
    );
    assert_eq!(value(cx, &r), Some(3));
}

#[gpui::test]
fn an_edit_while_a_load_runs_drops_that_load_s_value(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let (r, ..) = counter(cx, policy);
    let _held = interest(cx, &r);
    r.update(cx, |r, cx| {
        r.refresh(cx);
        r.edit(|v| *v = 10, cx);
    });
    settle(cx, &r);
    assert_eq!(value(cx, &r), Some(10), "the load read before the edit");
    r.update(cx, |r, cx| r.refresh(cx));
    settle(cx, &r);
    assert_eq!(value(cx, &r), Some(3));
}

#[gpui::test]
fn activation_skips_a_resource_fresher_than_its_policy_and_refresh_never_skips(
    cx: &mut TestAppContext,
) {
    let _dir = crate::boot(cx);
    let fresh = Duration::from_secs(30);
    let policy = Policy {
        fresh_for: Some(fresh),
        poll: None,
    };
    let (r, ..) = counter(cx, policy);
    let held = interest(cx, &r);
    let activate = |cx: &mut TestAppContext| {
        let before = value(cx, &r);
        cx.update(invalidate::activated);
        settle(cx, &r);
        value(cx, &r) != before
    };
    cx.executor().advance_clock(fresh - Duration::from_secs(1));
    assert!(!activate(cx));
    cx.update(|cx| held.refresh(cx));
    settle(cx, &r);
    assert_eq!(value(cx, &r), Some(2), "a refresh does not skip");
    cx.executor().advance_clock(fresh);
    assert!(activate(cx));
    assert_eq!(value(cx, &r), Some(3));
    drop(held);
    cx.executor().advance_clock(fresh);
    assert!(!activate(cx), "nothing holds it");
}

#[gpui::test]
fn activation_queues_a_reload_when_a_stale_resource_is_loading(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let (r, ..) = counter(
        cx,
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: None,
        },
    );
    let held = interest(cx, &r);
    cx.update(|cx| {
        held.refresh(cx);
        invalidate::activated(cx);
    });
    settle(cx, &r);
    assert_eq!(value(cx, &r), Some(3));
}

#[gpui::test]
fn a_poll_ticks_while_an_interest_is_held_and_the_window_shows(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: Some((Duration::from_secs(5), |_| true)),
    };
    let (r, n, _) = counter(cx, policy);
    let held = interest(cx, &r);
    assert!(advance(cx, &r, 5));
    cx.update(|cx| invalidate::set_visible(cx, false));
    assert!(!advance(cx, &r, 5), "the window is hidden");
    cx.update(|cx| invalidate::set_visible(cx, true));
    assert!(advance(cx, &r, 5));
    drop(held);
    assert!(!advance(cx, &r, 5), "a dropped interest stops its poll");
    assert!(!advance(cx, &r, 5));
    assert_eq!(n.load(SeqCst), 3);
    let _held = interest(cx, &r);
    assert!(advance(cx, &r, 5), "a new interest polls again");
}

#[gpui::test]
fn holding_false_pauses_polling_while_keeping_the_value(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: Some((Duration::from_secs(5), |_| true)),
    };
    let (r, n, _) = counter(cx, policy);
    let mut held = interest(cx, &r);
    assert_eq!(value(cx, &r), Some(1));
    cx.update(|cx| held.hold(false, cx));
    for _ in 0..3 {
        assert!(!advance(cx, &r, 5), "paused interest must not poll");
    }
    assert_eq!(n.load(SeqCst), 1);
    assert_eq!(value(cx, &r), Some(1));
    cx.update(|cx| held.hold(true, cx));
    cx.read(|cx| {
        assert_eq!(
            held.known(cx),
            Known::Is(&1, None),
            "returning view keeps its last value immediately"
        )
    });
    settle(cx, &r);
    assert_eq!(n.load(SeqCst), 2);
    assert_eq!(value(cx, &r), Some(2));
    assert!(advance(cx, &r, 5), "resumed interest polls again");
}

#[gpui::test]
fn holding_true_skips_reload_for_static_resources_until_needed(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let (r, n, fail) = counter(cx, policy);
    let mut held = interest(cx, &r);
    assert_eq!(n.load(SeqCst), 1);

    cx.update(|cx| held.hold(false, cx));
    cx.update(|cx| held.hold(true, cx));
    settle(cx, &r);
    assert_eq!(n.load(SeqCst), 1);
    assert_eq!(value(cx, &r), Some(1));

    fail.store(true, SeqCst);
    cx.update(|cx| held.refresh(cx));
    settle(cx, &r);
    fail.store(false, SeqCst);
    cx.update(|cx| held.hold(false, cx));
    cx.update(|cx| held.hold(true, cx));
    settle(cx, &r);
    assert_eq!(n.load(SeqCst), 2);
    assert_eq!(value(cx, &r), Some(2));

    r.update(cx, |r, _| {
        r.policy.fresh_for = Some(Duration::from_secs(30))
    });
    cx.update(|cx| held.hold(false, cx));
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.update(|cx| held.hold(true, cx));
    settle(cx, &r);
    assert_eq!(n.load(SeqCst), 2);
    cx.update(|cx| held.hold(false, cx));
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.update(|cx| held.hold(true, cx));
    settle(cx, &r);
    assert_eq!(n.load(SeqCst), 3);

    r.update(cx, |r, _| {
        r.policy.fresh_for = None;
        r.on.push(On::Plugins);
    });
    cx.update(|cx| held.hold(false, cx));
    cx.update(|cx| held.hold(true, cx));
    settle(cx, &r);
    assert_eq!(n.load(SeqCst), 4);
}

#[gpui::test]
fn a_failed_refresh_keeps_the_last_value_and_the_error_beside_it(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let (r, _, fail) = counter(cx, policy);
    let held = interest(cx, &r);
    fail.store(true, SeqCst);
    cx.update(|cx| held.refresh(cx));
    settle(cx, &r);
    let got = r.read_with(cx, |r, _| (r.value, r.error.clone()));
    assert_eq!(got, (Some(1), Some("down".into())));
    fail.store(false, SeqCst);
    cx.update(|cx| held.refresh(cx));
    settle(cx, &r);
    let got = r.read_with(cx, |r, _| (r.value, r.error.clone()));
    assert_eq!(got, (Some(2), None));
}

#[gpui::test]
fn what_is_known_is_reading_failed_or_a_value(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let (r, _, fail) = counter(cx, policy);
    fail.store(true, SeqCst);
    let held = cx.update(|cx| Interest::new(r.clone(), cx));
    let check = |cx: &TestAppContext, want: Known<'_, usize>| {
        cx.read(|cx| {
            assert_eq!(r.read(cx).known(), want);
            assert_eq!(held.known(cx), want);
        });
    };
    check(cx, Known::Reading);
    settle(cx, &r);
    check(cx, Known::Failed("down"));

    fail.store(false, SeqCst);
    cx.update(|cx| held.refresh(cx));
    check(cx, Known::Failed("down"));
    settle(cx, &r);
    check(cx, Known::Is(&1, None));

    fail.store(true, SeqCst);
    cx.update(|cx| held.refresh(cx));
    settle(cx, &r);
    check(cx, Known::Is(&1, Some("down")));

    let late = cx.update(|cx| Interest::new(r.clone(), cx));
    cx.read(|cx| assert_eq!(late.known(cx), Known::Reading));
}

#[gpui::test]
fn named_view_resources_share_while_held_and_release_their_value(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let make = |cx: &mut App| {
        named_for_view(
            cx,
            Scope::local("workspace".into()),
            "file".into(),
            Policy {
                fresh_for: None,
                poll: None,
            },
            vec![],
            |_, _| Task::ready(Ok(1)),
        )
    };
    let first = cx.update(make);
    let held = interest(cx, &first);
    assert_eq!(cx.update(make), first);
    settle(cx, &first);
    assert_eq!(value(cx, &first), Some(1));
    let weak = first.downgrade();
    drop(first);
    assert!(weak.upgrade().is_some());
    drop(held);
    assert!(weak.upgrade().is_none());
    assert_ne!(cx.update(make).entity_id(), weak.entity_id());
}

#[gpui::test]
fn resetting_a_held_resource_discards_the_cache_and_in_flight_load(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let (r, ..) = counter(
        cx,
        Policy {
            fresh_for: None,
            poll: None,
        },
    );
    let on = On::MrRemote("/r".into());
    r.update(cx, |r, _| r.on.push(on.clone()));
    let _held = interest(cx, &r);
    settle(cx, &r);
    assert_eq!(value(cx, &r), Some(1));

    let seen = Rc::new(std::cell::RefCell::new(vec![]));
    let log = seen.clone();
    let _watch =
        cx.update(|cx| cx.observe(&r, move |r, cx| log.borrow_mut().push(r.read(cx).value)));
    cx.update(|cx| {
        r.update(cx, |r, cx| r.refresh(cx));
        input(cx, Input::Reset(on));
        assert!(r.read(cx).value.is_none());
    });
    settle(cx, &r);
    assert!(!seen.borrow().contains(&Some(2)));
    assert_eq!(value(cx, &r), Some(3));
}

#[gpui::test]
fn a_discarded_in_flight_load_does_not_satisfy_an_interest_before_its_reload(
    cx: &mut TestAppContext,
) {
    let _dir = crate::boot(cx);
    let counter = Rc::new(Cell::new(1));
    let n = counter.clone();
    let r = cx.update(|cx| {
        named(
            cx,
            Scope::local("ws".into()),
            "discarded".into(),
            Policy {
                fresh_for: None,
                poll: None,
            },
            vec![On::Plugins],
            move |_, _| Task::ready(Ok(n.get())),
        )
    });
    let (first, late) = cx.update(|cx| {
        let first = Interest::new(r.clone(), cx);
        let late = Interest::new(r.clone(), cx);
        counter.set(2);
        input(cx, Input::Machine(&Machine::Local, &[On::Plugins].into()));
        (first, late)
    });
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    let (first_due, late_due) = (first.due, late.due);
    let _watch = cx.update(|cx| {
        cx.observe(&r, move |r, cx| {
            let r = r.read(cx);
            log.borrow_mut()
                .push((r.value, r.applied >= first_due, r.applied >= late_due));
        })
    });
    settle(cx, &r);
    assert!(
        !seen
            .borrow()
            .iter()
            .any(|(v, f, l)| v.is_none() && (*f || *l)),
        "{:?}",
        seen.borrow()
    );
    assert_eq!(
        cx.read(|cx| first.loaded(cx).and_then(|r| r.value)),
        Some(2)
    );
    assert_eq!(cx.read(|cx| late.loaded(cx).and_then(|r| r.value)), Some(2));
}

#[gpui::test]
fn changes_that_never_stop_keep_no_value_from_being_shown(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let loads = Rc::new(Cell::new(0));
    let n = loads.clone();
    let r = cx.update(|cx| {
        let policy = Policy {
            fresh_for: None,
            poll: None,
        };
        let on = vec![On::Status("/same".into())];
        let scope = Scope::local("a".into());
        named(cx, scope, "busy".into(), policy, on, move |_, _| {
            n.set(n.get() + 1);
            Task::ready(Ok(n.get()))
        })
    });
    let shown = Rc::new(std::cell::RefCell::new(vec![]));
    let (log, left) = (shown.clone(), Cell::new(5));
    // A change comes during each of the first loads, as when an agent keeps writing.
    let _watch = cx.update(|cx| {
        cx.observe(&r, move |r, cx| {
            log.borrow_mut().push(r.read(cx).value);
            if r.read(cx).loading() && left.get() > 0 {
                left.set(left.get() - 1);
                let changes = [On::Status("/same".into())].into();
                input(cx, Input::Scoped(&ScopeId::local("a".into()), &changes));
            }
        })
    });
    let _held = cx.update(|cx| Interest::new(r.clone(), cx));
    settle(cx, &r);
    assert_eq!(value(cx, &r), Some(loads.get()), "the last is shown");
    assert!(shown.borrow().contains(&Some(2)), "{:?}", shown.borrow());
}

#[gpui::test]
fn a_load_that_fails_after_an_edit_does_not_tell_of_it(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let (r, _, fail) = counter(cx, policy);
    let _held = interest(cx, &r);
    fail.store(true, SeqCst);
    r.update(cx, |r, cx| {
        r.refresh(cx);
        r.edit(|v| *v = 10, cx);
    });
    settle(cx, &r);
    r.read_with(cx, |r, _| {
        assert_eq!((r.value, &r.error), (Some(10), &None))
    });
}
