//! Live runs: the start form in `form`, a run's header, participants and kept branches in its
//! tab, and a line per run.

mod form;

pub use form::{Prefill, open_form};

use detached_core::council::mode::Stage;
use detached_core::council::record::{End, Ending, Participant, State};
use detached_core::council::run::Start;
use gpui_kit::Task;
use kernel::calls::{CouncilAction, CouncilRef, Scope};
use kernel::council::live::{self, Council, Live, Phase, Status};
use kit::basis::{small, tiny};
use kit::controls::dot;
use kit::fmt::count;
use kit::patterns::{ListRow, banner, list_row, section};

use super::*;

pub(super) fn start(
    scope: &Scope,
    start: Start,
    cx: &App,
) -> Task<detached_core::error::Result<CouncilRef>> {
    let started = current_route(scope, cx).start_council(cx, start);
    let id = scope.id().clone();
    let session = Workspace::get(cx).session_id_in(&id).to_owned();
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let started = started.await?;
            let CouncilRef { repo, task, run } = started.clone();
            cx.update(|cx| {
                Workspace::global(cx).update(cx, |w, cx| {
                    if w.view(cx).scope().id() == &id && w.view(cx).session_id() == session {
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
            Ok(started)
        },
    )
}

pub(super) fn current_route<'a>(scope: &'a Scope, cx: &'a App) -> &'a Scope {
    Workspace::get(cx).scope_in(scope.id()).unwrap_or(scope)
}

fn act(run: &Entity<Council>, action: CouncilAction, cx: &mut App) {
    let task = {
        let run = run.read(cx);
        Workspace::get(cx)
            .scope_in(run.scope())
            .map(|scope| scope.council_action(cx, run.id(), action))
    };
    match task {
        Some(task) => report(task, cx),
        None => kernel::activity::say("The machine is not connected", true, cx),
    }
}

fn offline(p: &Council, cx: &App) -> Option<&'static str> {
    let up = Workspace::get(cx)
        .scope_in(p.scope())
        .is_some_and(|s| s.is_connected());
    (!up).then_some("The machine is not connected")
}

/// Lets a paused Council go on.
pub(crate) fn go_on(id: impl Into<ElementId>, run: &Entity<Council>, cx: &App) -> Button {
    let off = offline(run.read(cx), cx);
    let button = button(id, "Go on").grey(off);
    let run = run.clone();
    button.on_click(move |_, _, cx| act(&run, CouncilAction::Resume, cx))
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

fn over(p: &Council) -> bool {
    matches!(p.phase, Phase::Ended | Phase::Failed(_))
}

/// What a run is at, in words.
fn rail(p: &Council) -> String {
    match &p.phase {
        Phase::Preparing => "Preparing…".into(),
        Phase::Running => at_work(p),
        Phase::Ending => "Finishing…".into(),
        Phase::Ended => live::ended(&p.state),
        Phase::Failed(_) => "Failed".into(),
    }
}

/// Who works in a running Council, who waits, and what comes after.
fn at_work(p: &Council) -> String {
    if council_paused(p) {
        return "Paused until you press Go on".into();
    }
    if p.state.paused.is_some() {
        return match p.resumes_at() {
            Some(at) => format!("Goes on by itself · {}", crate::util::when(at / 1000)),
            None => "Goes on by itself".into(),
        };
    }
    let those = |of: fn(&Status) -> bool| p.live.iter().filter(|l| of(&l.status)).count();
    let works = those(|s| *s == Status::Running);
    let waits = those(|s| matches!(s, Status::Queued | Status::Retrying));
    let working = || count(works, "reviewer at work", "reviewers at work");
    let mut words = match (works, waits) {
        (0, 0) => return "Putting the results together".into(),
        (0, n) => count(n, "reviewer waits", "reviewers wait") + " for a turn",
        (_, 0) => working(),
        (_, n) => format!("{}, {} for a turn", working(), count(n, "waits", "wait")),
    };
    if p.state.stage == Some(Stage::Find) && p.graph.contains(&Stage::Verify) {
        words.push_str(", then others check what they found");
    }
    words
}

/// A live run's stages with Cancel, its limits, and Go on or why it ended without a result.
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
    let cancel = matches!(p.phase, Phase::Preparing | Phase::Running).then(|| {
        does(
            button("council.cancel", "Cancel")
                .quiet()
                .grey(offline(p, cx)),
            CouncilAction::Stop,
        )
    });
    let rail = (!over(p)).then(|| {
        row()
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
            .children(cancel)
    });
    let failed = match &p.phase {
        Phase::Failed(e) => Some(banner("council.failed", e.clone()).tone(Tone::Bad)),
        _ => None,
    };
    let paused = p.state.paused.as_ref();
    let paused = paused.filter(|_| p.phase == Phase::Running).map(|reason| {
        let asks = banner("council.paused", reason.clone()).tone(Tone::Waits);
        match p.offline {
            Some(_) => asks,
            None => asks.button(go_on("council.resume", council, cx).main()),
        }
    });
    let ended = p.state.ending().filter(|_| p.phase == Phase::Ended);
    let ended = ended.and_then(|ending| match (ending, &p.state.ended) {
        (_, Some(End::Failed { reason })) => Some((reason.clone(), Tone::Bad)),
        (Ending::Failed, _) => Some(("No reviewer reported.".into(), Tone::Bad)),
        (Ending::Incomplete, _) => Some(("Not every reviewer reported.".into(), Tone::Waits)),
        _ => None,
    });
    let ended = ended.map(|(why, tone)| banner("council.ended", why).tone(tone));
    column()
        .id("council.live")
        .test_support()
        .min_w_0()
        .gap(space::SM)
        .children(rail)
        .children(failed)
        .children(paused)
        .children(ended)
        .into_any_element()
}

/// What `l` says while its agent rests in a paused run.
pub(super) fn waits(p: &Council, l: &Live, cx: &App) -> Option<String> {
    let rests = l.status == Status::Running && l.activity(cx).is_none();
    (rests && p.state.paused.is_some()).then(|| match p.resumes_at() {
        Some(at) => {
            let at = crate::util::at(at / 1000, crate::util::now());
            format!("waits until {at}")
        }
        None => "waits".into(),
    })
}

fn standing(l: &Live, recorded: Option<&Participant>, quiet: u64) -> (String, Tone) {
    match l.status {
        Status::Queued => ("queued".into(), Tone::Dim),
        Status::Running if quiet >= 60 => (
            format!("quiet {}", kit::fmt::took(Some(quiet))),
            Tone::Waits,
        ),
        Status::Running if l.attempt > 1 => (format!("attempt {}, resumed", l.attempt), Tone::Runs),
        Status::Running => ("running".into(), Tone::Runs),
        Status::Retrying => (format!("retrying after attempt {}", l.attempt), Tone::Waits),
        Status::Done => ("done".into(), Tone::Good),
        Status::Degraded => {
            let cause = recorded.map_or("", |r| r.cause.as_str());
            (format!("failed: {cause}"), Tone::Bad)
        }
    }
}

fn participant(council: &Entity<Council>, i: usize, l: &Live, cx: &App) -> ListRow {
    let p = council.read(cx);
    let recorded = p.state.participants.iter().find(|x| x.name == l.name);
    let now = cx.background_executor().now();
    let quiet = now.saturating_duration_since(l.last).as_secs();
    let (state, tone) = match l.status {
        Status::Queued | Status::Running | Status::Retrying if over(p) => {
            ("stopped".into(), Tone::Dim)
        }
        _ => match waits(p, l, cx) {
            Some(words) => (words, Tone::Waits),
            None => standing(l, recorded, quiet),
        },
    };
    let raised = recorded.map_or(0, |r| r.raised);
    let tokens = recorded.map_or(0, |r| r.tokens);
    let actual = recorded
        .and_then(|r| r.actual.as_deref())
        .filter(|m| *m != l.model.as_str())
        .map(|m| format!("{m} (requested {})", l.model));
    let label = format!(
        "{} · {} · {state} · {raised} found · {} tokens · attempt {}",
        mode_name(&l.name),
        actual.as_deref().unwrap_or(&l.model),
        kit::fmt::tokens(tokens),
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
        (0, n) => kit::fmt::tokens(n),
        (r, 0) => format!("{r} found"),
        (r, n) => format!("{r} found · {}", kit::fmt::tokens(n)),
    };
    let word = match l.status {
        Status::Degraded => "failed".into(),
        _ => state.clone(),
    };
    let word = tiny(word).tone(if tone == Tone::Good { Tone::Dim } else { tone });
    let cause = recorded.map(|r| r.cause.as_str());
    let cause = cause.filter(|c| l.status == Status::Degraded && !c.is_empty());
    let did = cause.or(activity).map_or(did, String::from);
    let facts = row()
        .child(div().flex_none().child(word))
        .child(tiny(did).faint());
    let line = list_row(("council.participant.live", i), mode_name(&l.name))
        .says(label)
        .tip(tip)
        .leading(dot(tone, state))
        .facts(facts);
    if !p.can_retry(l) {
        return line;
    }
    let off = offline(p, cx);
    let (council, name) = (council.clone(), l.name.clone());
    line.trailing(
        button(("council.retry", i), "Retry")
            .quiet()
            .grey(off)
            .on_click(move |_, _, cx| {
                act(&council, CouncilAction::Retry(name.clone()), cx);
            }),
    )
}

/// The participants of a live run, a line each; folded once it is over, unless one failed.
pub(super) fn participants(
    council: &Entity<Council>,
    folded: Option<bool>,
    fold: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let p = council.read(cx);
    let live = &p.live;
    let folded =
        folded.unwrap_or_else(|| over(p) && live.iter().all(|l| l.status != Status::Degraded));
    let rows = live.iter().enumerate();
    section("council.participants", "Participants")
        .count(live.len())
        .folded(folded)
        .on_fold(fold)
        .rows(rows.map(|(i, l)| participant(council, i, l, cx)))
        .into_any_element()
}

/// Kept finder branches with Take it and Throw away, and Close for a run its app left mid-way.
pub(super) fn record_actions(
    [repo, task, round]: [&str; 3],
    state: &State,
    live: bool,
    edit: Option<&Scope>,
) -> Option<AnyElement> {
    let id = CouncilRef {
        repo: repo.into(),
        task: task.into(),
        run: round.into(),
    };
    let subject = state.started.as_ref().map(|s| &s.subject);
    let left = subject.is_some() && state.ended.is_none() && !live;
    let left = edit.filter(|_| left).map(|scope| {
        let (scope, id) = (scope.clone(), id.clone());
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
            if !edit.is_some_and(|scope| scope.id().is_local()) {
                return line;
            }
            let into = subject.filter(|s| !s.remote).map(|s| s.branch.clone());
            let note = into.is_none().then(|| tiny("Kept for you to push.").dim());
            let take = into.map(|into| {
                let (id, branch) = (id.clone(), branch.clone());
                button(("council.merge", i), "Take it").on_click(move |_, _, cx| {
                    let CouncilRef { repo, task, run } = &id;
                    report(live::merge(repo, task, run, &into, &branch, cx), cx);
                })
            });
            let what = if *dirty {
                "commits and edits"
            } else {
                "commits"
            };
            let asks = [
                format!("Throw away {branch}?"),
                format!("The branch and its {what} are deleted for good."),
            ];
            let (id, branch) = (id.clone(), branch.clone());
            let away = move |_: &mut Window, cx: &mut App| {
                let CouncilRef { repo, task, run } = &id;
                report(live::discard(repo, task, run, &branch, cx), cx);
            };
            let away = asks_first(("council.discard", i), "Throw away", asks, away);
            line.children(note)
                .child(row().gap(space::XS).children(take).child(away))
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

/// Runs `t` and says its error.
pub(super) fn report<T: 'static>(t: Task<detached_core::error::Result<T>>, cx: &mut App) {
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = t.await {
            cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
        }
    })
    .detach();
}
