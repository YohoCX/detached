//! Live runs: the start form in `form`, a run's header, participants and kept branches in its
//! tab, and a line per run in the status bar.

mod form;

pub(super) use form::Form;
pub use form::{Prefill, open_form};

use detached_core::council::mode::Stage;
use detached_core::council::record::{Participant, State};
use detached_core::council::run::Start;
use gpui_kit::{Task, WeakEntity};
use kernel::calls::{CouncilAction, CouncilRef, Scope};
use kernel::council::live::{self, Council, Live, Phase, Status};
use kit::basis::{small, tiny};
use kit::controls::dot;
use kit::patterns::{ListRow, banner, list_row, section};

use super::*;

pub(super) fn start(
    scope: &Scope,
    start: Start,
    cx: &App,
) -> Task<detached_core::error::Result<()>> {
    let started = current_route(scope, cx).start_council(cx, start);
    let id = scope.id().clone();
    let session = Workspace::get(cx).session_id_in(&id).to_owned();
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let CouncilRef { repo, task, run } = started.await?;
            cx.update(|cx| {
                Workspace::global(cx).update(cx, |w, cx| {
                    if w.scope().id() == &id && w.session_id() == session {
                        w.show(
                            Doc::Council {
                                repo,
                                task,
                                round: run,
                            },
                            cx,
                        );
                    }
                });
            });
            Ok(())
        },
    )
}

pub(super) fn current_route<'a>(scope: &'a Scope, cx: &'a App) -> &'a Scope {
    Workspace::get(cx).scope_in(scope.id()).unwrap_or(scope)
}

fn act(run: &Entity<Council>, action: CouncilAction, cx: &mut App) {
    let run = run.read(cx);
    if let Some(scope) = Workspace::get(cx).scope_in(run.scope()) {
        let t = scope.council_action(cx, run.id(), action);
        report(t, cx);
    }
}

pub(crate) fn stage_counts(p: &Council, s: Stage) -> (usize, usize) {
    let (done, all) = p.state.reported(s);
    let queued = p.live.iter().filter(|l| l.stage == s).count();
    (done, all.max(queued))
}

fn remote_stale(p: &Council, cx: &App) -> bool {
    !p.scope().is_local()
        && kernel::remote::Remote::get(p.scope(), cx)
            .is_none_or(|r| r.read(cx).state() != &kernel::remote::LinkState::Online)
}

/// "find 2/2 · merge · verify 1/3": each stage of the mode, with who reported.
fn rail(p: &Council) -> String {
    let now = p.state.stage;
    let part = |s: Stage| {
        let name = format!("{s:?}").to_lowercase();
        let (done, all) = stage_counts(p, s);
        let mark = if Some(s) == now { "▸ " } else { "" };
        match all {
            0 => format!("{mark}{name}"),
            _ => format!("{mark}{name} {done}/{all}"),
        }
    };
    p.graph
        .iter()
        .map(|s| part(*s))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A live run's stages with Cancel, its limits, and Resume or how it ended.
pub(super) fn header(council: &Entity<Council>, cx: &App) -> AnyElement {
    let p = council.read(cx);
    let mut stages = rail(p);
    if remote_stale(p, cx) {
        stages.push_str(" · stale");
    }
    let does = |b: Button, action: CouncilAction| {
        let council = council.clone();
        b.on_click(move |_, _, cx| act(&council, action.clone(), cx))
    };
    let cancel = (p.phase == Phase::Running).then(|| {
        does(
            button("council.cancel", "Cancel").quiet(),
            CouncilAction::Stop,
        )
    });
    let rail = row()
        .min_w_0()
        .px(space::SM)
        .child(
            div()
                .id("council.rail")
                .test_support()
                .aria_label(stages.clone())
                .tooltip(kit::controls::tip(stages.clone()))
                .flex_1()
                .min_w_0()
                .child(small(stages).dim()),
        )
        .children(cancel);
    let failed = match &p.phase {
        Phase::Failed(e) => Some(banner("council.failed", e.clone()).tone(Tone::Bad)),
        _ => None,
    };
    let paused = p.state.paused.as_ref().map(|reason| {
        let asks = banner("council.paused", reason.clone()).tone(Tone::Waits);
        match p.offline {
            Some(_) => asks,
            None => asks.button(does(
                button("council.resume", "Resume").main(),
                CouncilAction::Resume,
            )),
        }
    });
    let ended = p.state.ended.as_ref().filter(|_| p.phase == Phase::Ended);
    let ended = ended.map(|end| {
        let words = format!("Ended: {}", live::ended(end));
        div()
            .id("council.ended")
            .test_support()
            .aria_label(words.clone())
            .px(space::SM)
            .child(small(words).dim())
    });
    column()
        .id("council.live")
        .test_support()
        .min_w_0()
        .gap(space::SM)
        .child(rail)
        .children(failed)
        .children(paused)
        .children(ended)
        .into_any_element()
}

fn standing(l: &Live, recorded: Option<&Participant>, quiet: u64) -> (String, Tone) {
    match l.status {
        Status::Queued => ("queued".into(), Tone::Dim),
        Status::Running if quiet >= 60 => (
            format!("quiet {}:{:02}", quiet / 60, quiet % 60),
            Tone::Waits,
        ),
        Status::Running if l.attempt > 1 => (format!("attempt {}, resumed", l.attempt), Tone::Runs),
        Status::Running => ("running".into(), Tone::Runs),
        Status::Retrying => (format!("retrying after attempt {}", l.attempt), Tone::Waits),
        Status::Done => ("done".into(), Tone::Good),
        Status::Degraded => {
            let cause = recorded.map_or("", |r| r.cause.as_str());
            (format!("degraded: {cause}"), Tone::Bad)
        }
    }
}

fn participant(council: &Entity<Council>, i: usize, l: &Live, cx: &App) -> ListRow {
    let p = council.read(cx);
    let recorded = p.state.participants.iter().find(|x| x.name == l.name);
    let now = cx.background_executor().now();
    let quiet = now.saturating_duration_since(l.last).as_secs();
    let (state, tone) = standing(l, recorded, quiet);
    let raised = recorded.map_or(0, |r| r.raised);
    let tokens = recorded.map_or(0, |r| r.tokens);
    let actual = recorded
        .and_then(|r| r.actual.as_deref())
        .filter(|m| *m != l.model.as_str())
        .map(|m| format!("{m} (requested {})", l.model));
    let label = format!(
        "{} · {} · {state} · {raised} found · {} · attempt {}",
        l.name,
        actual.as_deref().unwrap_or(&l.model),
        ui::fmt::tokens(tokens),
        l.attempt
    );
    let activity = recorded.map(|r| r.activity.as_str());
    let activity = activity.filter(|a| !a.is_empty());
    let tip = match activity {
        Some(a) => format!("{label}\n{a}"),
        None => label.clone(),
    };
    let did = match (raised, tokens) {
        (0, 0) => String::new(),
        (0, n) => ui::fmt::tokens(n),
        (r, 0) => format!("{r} found"),
        (r, n) => format!("{r} found · {}", ui::fmt::tokens(n)),
    };
    let word = match l.status {
        Status::Degraded => "degraded".into(),
        _ => state.clone(),
    };
    let word = tiny(word).tone(if tone == Tone::Good { Tone::Dim } else { tone });
    let did = activity.map_or(did, String::from);
    let facts = row()
        .flex_1()
        .min_w_0()
        .justify_end()
        .child(div().flex_none().child(word))
        .child(div().min_w_0().child(tiny(did).faint()));
    let line = list_row(("council.participant.live", i), l.name.clone())
        .says(label)
        .tip(tip)
        .leading(dot(tone, state))
        .facts(facts);
    if l.status != Status::Degraded {
        return line;
    }
    let (council, name) = (council.clone(), l.name.clone());
    line.trailing(
        button(("council.retry", i), "Retry").on_click(move |_, _, cx| {
            act(&council, CouncilAction::Retry(name.clone()), cx);
        }),
    )
}

/// The participants of a live run, a line each.
pub(super) fn participants(
    council: &Entity<Council>,
    folded: bool,
    fold: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let live = &council.read(cx).live;
    let rows = live.iter().enumerate();
    section("council.participants", "Participants")
        .count(live.len())
        .folded(folded)
        .on_fold(fold)
        .rows(rows.map(|(i, l)| participant(council, i, l, cx)))
        .into_any_element()
}

/// Kept finder branches with Take it and Throw away, and Close for a run its app left mid-way.
pub(super) fn record_actions<V: 'static>(
    [repo, task, round]: [&str; 3],
    state: &State,
    live: bool,
    confirm: Option<&str>,
    edit: Option<(&Scope, WeakEntity<V>)>,
    set_confirm: fn(&mut V, Option<String>),
) -> Option<AnyElement> {
    let id = CouncilRef {
        repo: repo.into(),
        task: task.into(),
        run: round.into(),
    };
    let subject = state.started.as_ref().map(|s| &s.subject);
    let left = subject.is_some() && state.ended.is_none() && !live;
    let left = edit.as_ref().filter(|_| left).map(|(scope, _)| {
        let (scope, id) = ((*scope).clone(), id.clone());
        let close = button("council.close", "Close").on_click(move |_, _, cx| {
            let route = current_route(&scope, cx);
            let closed = route.council_action(cx, id.clone(), CouncilAction::CloseInterrupted);
            report(closed, cx);
        });
        banner(
            "council.interrupted",
            "Interrupted: the app went away mid-run.",
        )
        .tone(Tone::Waits)
        .button(close)
    });
    if state.kept.is_empty() && left.is_none() {
        return None;
    }
    let kept = state
        .kept
        .iter()
        .enumerate()
        .map(|(i, (who, branch, dirty))| {
            let edits = if *dirty { " · uncommitted edits" } else { "" };
            let label = format!("{who} kept {branch}{edits}");
            let line = column()
                .id(("council.kept", i))
                .test_support()
                .aria_label(label.clone())
                .gap(space::XS)
                .px(space::SM)
                .child(small(label).wraps());
            let here = edit.as_ref().filter(|(s, _)| s.id().is_local());
            let Some((_, view)) = here else {
                return line;
            };
            let into = subject.filter(|s| !s.remote).map(|s| s.branch.clone());
            let note = into.is_none().then(|| tiny("Kept for you to push.").dim());
            let take = into.map(|into| {
                let (id, branch) = (id.clone(), branch.clone());
                button(("council.merge", i), "Take it").on_click(move |_, _, cx| {
                    let CouncilRef { repo, task, run } = &id;
                    report(live::merge(repo, task, run, &into, &branch, cx), cx);
                })
            });
            let view = view.clone();
            let set = move |to: Option<String>| {
                let view = view.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    _ = view.update(cx, |v, cx| {
                        set_confirm(v, to.clone());
                        cx.notify();
                    });
                }
            };
            let away = ("council.discard", i);
            let away = match confirm == Some(branch.as_str()) {
                true => {
                    let (id, branch, done) = (id.clone(), branch.clone(), set(None));
                    let sure = move |e: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let CouncilRef { repo, task, run } = &id;
                        report(live::discard(repo, task, run, &branch, cx), cx);
                        done(e, window, cx);
                    };
                    super::confirm(away, "Throw away", set(None), sure).into()
                }
                false => vec![
                    button(away, "Throw away")
                        .quiet()
                        .on_click(set(Some(branch.clone()))),
                ],
            };
            line.children(note)
                .child(row().gap(space::XS).children(take).children(away))
        });
    Some(
        column()
            .gap(space::SM)
            .children(kept)
            .children(left)
            .into_any_element(),
    )
}

/// Keeps a view drawn while runs are active, notifying once more when the last one ends.
pub use live::ticking;

/// Runs `t` and shows its error in the status message.
pub(super) fn report(t: Task<detached_core::error::Result<()>>, cx: &mut App) {
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = t.await {
            cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
        }
    })
    .detach();
}
