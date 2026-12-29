//! What is done to a branch from the list of them.

use std::collections::BTreeSet;

use detached_core::error::Result;
use detached_core::sessions::acceptance::{Action, Outcome, Row, Selection};
use detached_core::types::{DeleteResult, RemoteBranch};
use futures::channel::mpsc;
use futures::future::select;
use futures::{FutureExt, StreamExt};
use gpui_kit::{App, AsyncApp, Entity, EntityId, Window};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult, Scope};
use kernel::invalidate;
use kernel::remote::{LinkState, Remote, SILENCE};
use kernel::workset::acceptance;

use super::sheets;
use super::state::{Branch, BranchState};
use crate::repos::CheckoutTarget;
use crate::repos::api::checkout_in;
use crate::{pages, window};

pub(super) fn checkout_branch(state: &Entity<BranchState>, b: &Branch, cx: &mut App) {
    let (scope, repo) = {
        let s = state.read(cx);
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    let target = match b {
        Branch::Local(b) => CheckoutTarget::Local {
            name: b.name.clone(),
        },
        Branch::Remote(b, _) => CheckoutTarget::Remote {
            remote: b.remote.clone(),
            name: b.name.clone(),
        },
    };
    checkout_in(cx, &scope, &repo, target).detach();
}

/// How the work of `row` goes into its local target branch, where it can: forward, or on top of
/// it where that has moved.
pub(crate) fn lands(row: &Row) -> Option<(Selection, Action)> {
    let action = match (row.can_merge(), row.can_rebase()) {
        (true, _) => Action::Merge,
        (_, true) => Action::Rebase,
        _ => return None,
    };
    Some((row.selection()?, action))
}

/// Re-reads the target before landing so a moved target rebases instead of failing.
async fn refresh_land(
    scope: &Scope,
    id: &str,
    work: Vec<(Selection, Action)>,
    cx: &mut AsyncApp,
) -> Vec<(Selection, Action)> {
    let preview = cx.update(|cx| scope.preview_acceptance(cx, id.to_owned()));
    let Ok(rows) = preview.await else {
        return work;
    };
    work.into_iter()
        .map(|(picked, how)| {
            let row = rows
                .iter()
                .find(|r| r.repo == picked.repo && r.checkout == picked.checkout);
            if let Some((sel, act)) = row.and_then(lands)
                && sel.commit == picked.commit
                && sel.target == picked.target
            {
                (sel, act)
            } else {
                (picked, how)
            }
        })
        .collect()
}

/// Sends that work of the mission `id` on its way and says how it went; the kernel itself tells
/// what failed.
pub(crate) fn land(scope: &Scope, id: &str, work: Vec<(Selection, Action)>, cx: &App) {
    let (scope, id) = (scope.clone(), id.to_owned());
    kernel::spawn(cx, async move |cx| {
        let work = refresh_land(&scope, &id, work, cx).await;
        let batches = [Action::Merge, Action::Rebase].map(|action| {
            let of = work.iter().filter(|(_, how)| *how == action);
            let rows: Vec<_> = of.map(|(picked, _)| picked.clone()).collect();
            (rows, action)
        });
        let mut said = BTreeSet::new();
        // One after the other: a mission runs one batch at a time.
        for (rows, action) in batches {
            if rows.is_empty() {
                continue;
            }
            let run = cx.update(|cx| acceptance::run(cx, scope.id(), &id));
            let (before_ended, before) =
                run.read_with(cx, |run, _| (run.ended, run.results.clone()));
            let done =
                cx.update(|cx| scope.accept_session(cx, id.clone(), rows.clone(), action.clone()));
            if let Err(e) = done.await {
                cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
                break;
            }
            match wait_land(&scope, &run, (&rows, &action), (before_ended, &before), cx).await {
                Ok(ended) => {
                    said.extend(ended.iter().filter_map(|(of, _, out)| landed(of, out)));
                }
                Err(why) => {
                    cx.update(|cx| kernel::activity::say(why, true, cx));
                    break;
                }
            }
        }
        cx.update(|cx| {
            for words in said {
                kernel::activity::say(words, false, cx);
            }
        });
    })
    .detach();
}

/// Waits for a batch's results, ignoring entries that stood before it started. Ends with an error
/// if the other machine stays disconnected or silent for `SILENCE`.
async fn wait_land(
    scope: &Scope,
    run: &Entity<acceptance::Run>,
    (rows, action): (&[Selection], &Action),
    (before_ended, before): (u64, &[(Selection, Action, Outcome)]),
    cx: &mut AsyncApp,
) -> std::result::Result<Vec<(Selection, Action, Outcome)>, String> {
    let here = scope.id().is_local();
    let (came, mut comes) = mpsc::unbounded();
    let wake = came.clone();
    let remote = cx.update(|cx| Remote::get(scope.id(), cx));
    let _watch = cx.update(|cx| {
        let mut subs = vec![cx.observe(run, move |_, _| {
            came.unbounded_send(()).ok();
        })];
        if let Some(remote) = &remote {
            subs.push(cx.observe(remote, move |_, _| {
                wake.unbounded_send(()).ok();
            }));
        }
        subs
    });
    let mut disconnected = None;
    let mut quiet = None;
    loop {
        let (done, results, online, gone) = cx.update(|cx| {
            let run = run.read(cx);
            let matching = |entry: &&(Selection, Action, Outcome)| {
                rows.contains(&entry.0) && entry.1 == *action
            };
            let fresh: Vec<_> = run
                .results
                .iter()
                .filter(matching)
                .filter(|entry| !before.contains(entry))
                .cloned()
                .collect();
            let finished =
                run.ended > before_ended || fresh.len() >= rows.len() || (here && !run.running);
            let picked = if run.ended > before_ended {
                run.results.iter().filter(matching).cloned().collect()
            } else {
                fresh
            };
            let (online, gone) = if here {
                (true, false)
            } else {
                match Remote::get(scope.id(), cx) {
                    Some(r) => match r.read(cx).state() {
                        LinkState::Online => (true, false),
                        LinkState::Refused(_) | LinkState::Incompatible { .. } => (false, true),
                        _ => (false, false),
                    },
                    None => (false, true),
                }
            };
            (finished, picked, online, gone)
        });
        if done {
            return Ok(results);
        }
        let now = cx.background_executor().now();
        let since = if online {
            disconnected = None;
            *quiet.get_or_insert(now)
        } else {
            *disconnected.get_or_insert(now)
        };
        if gone || now.saturating_duration_since(since) >= SILENCE {
            let what = match action {
                Action::Merge => "merge",
                Action::Rebase => "rebase",
                _ => "landing",
            };
            let why = match online {
                false => format!("The other machine disconnected before the {what} finished."),
                true => format!("The other machine did not confirm the {what} in time."),
            };
            return Err(why);
        }
        let left = SILENCE.saturating_sub(now.saturating_duration_since(since));
        let late = cx.background_executor().timer(left).fuse();
        select(comes.next(), late).await;
    }
}

fn landed(picked: &Selection, out: &Outcome) -> Option<String> {
    let (name, into) = (&picked.commit.branch, picked.target.as_deref()?);
    match out {
        Outcome::Merged => Some(format!("Merged {name} into {into}")),
        Outcome::Rebased { .. } => Some(format!(
            "{name} is on top of {into} now. Run its check again, then merge it"
        )),
        _ => None,
    }
}

pub(super) fn run_edit(
    state: &Entity<BranchState>,
    edit: BranchEdit,
    then: impl FnOnce(Result<BranchResult>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (scope, repo) = {
        let s = state.read(cx);
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    if state.read(cx).busy {
        let st = state.clone();
        let next = Box::new(move |window: &mut Window, cx: &mut App| {
            run_edit(&st, edit, then, window, cx);
        });
        return state.update(cx, |s, _| s.next.push_back(next));
    }
    state.update(cx, |s, cx| {
        s.busy = true;
        cx.notify();
    });
    let (state, done) = (state.clone(), scope.edit_branch(cx, repo.clone(), edit));
    let scope_id = scope.id().clone();
    crate::spawn_window(window, cx, async move |cx| {
        let done = done.await;
        let app: &mut AsyncApp = cx;
        app.update(|cx| {
            state.update(cx, |s, cx| {
                s.busy = false;
                s.refresh(cx);
                cx.notify();
            });
            if !scope_id.is_local() {
                invalidate::status_in(cx, &scope_id, &repo).detach();
            }
        });
        let why = done.as_ref().err().map(|e| e.to_string());
        let told = cx.update(|window, cx| {
            then(done, window, cx);
            if let Some(next) = state.update(cx, |s, _| s.next.pop_front()) {
                next(window, cx);
            }
        });
        if let (Err(_), Some(why)) = (told, why) {
            let app: &mut AsyncApp = cx;
            app.update(|cx| kernel::activity::say(why, true, cx));
        }
    })
    .detach();
}

/// Where the person is: the sheet and the page.
type At = (Option<EntityId>, pages::Page);

fn at(window: &Window, cx: &App) -> At {
    (window::sheet_in(window, cx), pages::current(window, cx))
}

/// Asks whether to delete `name` all the same; somewhere else than `from` only says that it stays.
fn stays(
    name: &str,
    from: &At,
    ask: impl FnOnce(&mut Window, &mut App),
    window: &mut Window,
    cx: &mut App,
) {
    let (sheet, page) = at(window, cx);
    if (sheet.is_none() || sheet == from.0) && page == from.1 {
        return ask(window, cx);
    }
    let why = format!("{name} was not deleted: it is not fully merged");
    kernel::activity::say(why, true, cx);
}

pub(super) fn delete_local(
    state: Entity<BranchState>,
    name: String,
    force: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let st = state.clone();
    let from = at(window, cx);
    run_edit(
        &state,
        BranchEdit::Delete {
            name: name.clone(),
            force,
        },
        move |r, window, cx| match r {
            Ok(BranchResult::Deleted(DeleteResult::NotMerged { commits })) => {
                let on = name.clone();
                let ask = |window: &mut Window, cx: &mut App| {
                    sheets::not_merged(st, name, commits, window, cx);
                };
                stays(&on, &from, ask, window, cx);
            }
            Ok(BranchResult::Deleted(DeleteResult::Deleted)) => {
                kernel::activity::say(format!("Deleted branch {name}"), false, cx);
            }
            Ok(_) => {}
            Err(e) => notify_error(format!("{name} was not deleted"), e.to_string(), cx),
        },
        window,
        cx,
    );
}

fn notify_error(title: impl Into<String>, details: String, cx: &mut App) {
    let n = Notice {
        level: Level::Error,
        title: title.into(),
        body: Some(detached_core::git::error_summary(&details)),
        ..Notice::default()
    };
    Activity::global(cx).update(cx, |a, cx| a.notify_with_details(n, Some(details), cx));
}

pub(super) fn set_upstream(
    state: &Entity<BranchState>,
    branch: String,
    upstream: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    run_edit(
        state,
        BranchEdit::SetUpstream { branch, upstream },
        move |done, _, cx| {
            if let Err(e) = done {
                notify_error("The tracking branch did not change", e.to_string(), cx);
            }
        },
        window,
        cx,
    );
}

pub(super) fn delete_remote(
    state: &Entity<BranchState>,
    b: RemoteBranch,
    asks: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let (scope, repo) = {
        let s = state.read(cx);
        (s.scope.clone(), s.repo.clone())
    };
    let Some(repo) = repo else {
        return;
    };
    let (remote, name) = (b.remote.clone(), b.name.clone());
    let full = format!("{remote}/{name}");
    let activity = Activity::global(cx);
    let done = scope.edit_branch(cx, repo, BranchEdit::DeleteRemote { remote, name, asks });
    let (state, from) = (state.downgrade(), at(window, cx));
    crate::spawn_window(window, cx, async move |cx| {
        let done = done.await;
        state.update(cx, |s, cx| s.refresh(cx)).ok();
        if let Ok(BranchResult::Deleted(DeleteResult::NotMerged { commits })) = done {
            let ask = |window: &mut Window, cx: &mut App| {
                if let Some(state) = state.upgrade() {
                    sheets::remote_not_merged(state, b, commits, window, cx);
                }
            };
            _ = cx.update(|window, cx| stays(&full, &from, ask, window, cx));
            return;
        }
        activity.update(cx, |a, cx| match done {
            Ok(_) => a.say(format!("Deleted {full} on the remote"), false, cx),
            Err(e) => {
                let details = e.to_string();
                let n = Notice {
                    level: Level::Error,
                    title: format!("Delete of {full} failed"),
                    body: Some(detached_core::git::error_summary(&details)),
                    ..Notice::default()
                };
                a.notify_with_details(n, Some(details), cx);
            }
        })
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use detached_core::processes::gate::Status;
    use detached_core::sessions::ComparisonBase;
    use detached_core::sessions::acceptance::{Commit, Merge};
    use gpui_kit::{Task, TestAppContext};
    use kernel::calls::Pipe;
    use kernel::workspace::Workspace;

    use super::*;

    fn selection(repo: &str, branch: &str) -> Selection {
        Row {
            repo: repo.into(),
            checkout: format!("{repo}-wt"),
            base: ComparisonBase::Unavailable("none".into()),
            commit: Ok(Commit {
                branch: branch.into(),
                sha: "abc1234".into(),
                ahead: Ok(1),
                clean: true,
            }),
            gate: Ok(Status::Unconfigured),
            gate_log: None,
            target: Ok("main".into()),
            behind: None,
            merge: Ok(Merge::FastForward {
                head: "0000000".into(),
                tree: None,
            }),
            staged: Ok(None),
            merged: false,
            loose: false,
            barred: None,
        }
        .selection()
        .unwrap()
    }

    fn wait_for(cx: &mut TestAppContext, done: impl Fn(&App) -> bool) {
        cx.executor().allow_parking();
        let limit = Instant::now() + detached_core::testutil::scaled(Duration::from_secs(10));
        while !cx.read(&done) {
            assert!(Instant::now() < limit, "timed out waiting for remote state");
            cx.run_until_parked();
            let tick = cx.executor().timer(Duration::from_millis(5));
            cx.foreground_executor().block_test(tick);
        }
    }

    #[gpui_kit::test]
    fn wait_land_ignores_stale_failure_on_retry_and_stops_on_disconnect(cx: &mut TestAppContext) {
        let Sandbox {
            dir: _client_dir,
            state: client_state,
        } = Sandbox::new();
        let Sandbox {
            dir: _host_dir,
            state: host_state,
        } = Sandbox::new();
        let mut host = cx.new_app();
        host.update(|cx| kernel::init(Arc::new(host_state), cx));
        cx.update(|cx| kernel::init(Arc::new(client_state), cx));
        let ws = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());

        let up = Rc::new(Cell::new(true));
        let (tx, mut rx) = mpsc::unbounded::<Pipe>();
        let served: Rc<RefCell<Vec<Task<Result<()>>>>> = Rc::default();
        let served_ref = served.clone();
        host.update(|cx| {
            kernel::spawn(cx, async move |cx| {
                while let Some(pipe) = rx.next().await {
                    let task = cx.update(|cx| kernel::calls::serve_local(cx, pipe));
                    served_ref.borrow_mut().push(task);
                }
            })
            .detach();
        });
        let up_dial = up.clone();
        let remote = cx.update(|cx| {
            let tx = tx.clone();
            Remote::connect(
                "home".into(),
                ws,
                move || {
                    let res = if up_dial.get() {
                        let (client, server) = Pipe::pair();
                        tx.unbounded_send(server)
                            .map(|_| client)
                            .map_err(|_| detached_core::error::Error::Other("closed".into()))
                    } else {
                        Err(detached_core::error::Error::Other("line cut".into()))
                    };
                    std::future::ready(res)
                },
                cx,
            )
        });
        wait_for(cx, |cx| *remote.read(cx).state() == LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let run = cx.update(|cx| acceptance::run(cx, scope.id(), "m1"));
        let sel = selection("/r/api", "feat");
        let stale = (sel.clone(), Action::Merge, Outcome::Failed("dirty".into()));

        // Stale failure on an older host (`ended == 0`) must not resolve the retry early.
        run.update(cx, |r, cx| {
            r.results.push(stale.clone());
            cx.notify();
        });
        let before = vec![stale];
        let (scope1, run1, sel1) = (scope.clone(), run.clone(), sel.clone());
        let wait = cx.update(|cx| {
            kernel::spawn_or(
                cx,
                || Err("closed".into()),
                async move |cx| {
                    wait_land(&scope1, &run1, (&[sel1], &Action::Merge), (0, &before), cx).await
                },
            )
        });
        cx.run_until_parked();
        assert!(!wait.is_ready(), "stale failure must not resolve retry");

        run.update(cx, |r, cx| {
            r.results = vec![(sel.clone(), Action::Merge, Outcome::Merged)];
            cx.notify();
        });
        let got = cx.foreground_executor().block_test(wait).unwrap();
        assert_eq!(got, vec![(sel.clone(), Action::Merge, Outcome::Merged)]);

        // Disconnect stops the wait with a notice after SILENCE instead of hanging.
        let before2 = got;
        let (scope2, run2, sel2) = (scope.clone(), run.clone(), selection("/r/web", "feat"));
        let wait = cx.update(|cx| {
            kernel::spawn_or(
                cx,
                || Err("closed".into()),
                async move |cx| {
                    wait_land(&scope2, &run2, (&[sel2], &Action::Merge), (0, &before2), cx).await
                },
            )
        });
        cx.run_until_parked();
        assert!(!wait.is_ready());
        up.set(false);
        served.borrow_mut().clear();
        wait_for(cx, |cx| *remote.read(cx).state() != LinkState::Online);
        cx.run_until_parked();
        cx.executor().advance_clock(SILENCE);
        cx.run_until_parked();
        let err = cx.foreground_executor().block_test(wait).unwrap_err();
        assert!(err.contains("disconnected"), "{err}");
    }
}
