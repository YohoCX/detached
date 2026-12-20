//! Live runs: the start form in `form`, a run's header, participants and kept branches in its
//! tab, and a line per run in the status bar.

mod form;

pub(super) use form::Form;
pub use form::{Prefill, open_form};

use detached_core::council::mode::Stage;
use detached_core::council::record::State;
use detached_core::council::run::Start;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, ClickEvent, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Task, WeakEntity, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::{CouncilAction, CouncilRef, Scope};
use kernel::council::live::{self, Council, Phase, Status};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use ui::key_hints::HintClick;
use ui::theme::{GAP, text};
use ui::{self, Edge, space, theme};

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

fn status_summary(p: &Council, cx: &App) -> String {
    let mut stage = p.state.stage.map_or("preparing".into(), |s| {
        let name = format!("{s:?}").to_lowercase();
        let (done, total) = stage_counts(p, s);
        match total {
            0 => name,
            _ => format!("{name} {done}/{total}"),
        }
    });
    if p.offline.is_some() {
        stage.push_str(" · offline");
    } else if let Some(reason) = &p.state.paused {
        stage.push_str(&format!(" · paused: {reason}"));
    }
    if remote_stale(p, cx) {
        stage.push_str(" · stale");
    }
    let w = Workspace::get(cx);
    if w.session_repos().len() >= 2 || w.repos().len() >= 2 {
        format!("{} · {}: {stage}", w.name_of(&p.repo), p.title())
    } else {
        format!("{}: {stage}", p.title())
    }
}

/// "Review `feature/x`: verify 3/7, 2.1M".
pub fn line(p: &Council, cx: &App) -> String {
    format!(
        "{}, {}",
        status_summary(p, cx),
        ui::fmt::tokens(p.tokens(cx))
    )
}

/// A live run's stage rail with Cancel, its limits, and Resume or how it ended.
pub(super) fn header(council: &Entity<Council>, cx: &App) -> AnyElement {
    let t = theme(cx);
    let p = council.read(cx);
    let mut head = div()
        .id("council.live")
        .test_support()
        .flex()
        .flex_col()
        .gap(space::SM)
        .child(
            div()
                .flex()
                .gap(GAP)
                .items_center()
                .child(
                    div()
                        .id("council.rail")
                        .test_support()
                        .aria_label(rail(p))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.muted)
                        .child(rail(p)),
                )
                .when(p.phase == Phase::Running, |d| {
                    let council = council.clone();
                    d.child(
                        ui::button("council.cancel", "Cancel", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| act(&council, CouncilAction::Stop, cx)),
                    )
                }),
        );
    if let Phase::Failed(e) = &p.phase {
        head = head.child(
            div()
                .id("council.failed")
                .test_support()
                .aria_label(e.clone())
                .text_color(t.error)
                .child(e.clone()),
        );
    }
    if let Some(reason) = &p.state.paused {
        let offline = p.offline.is_some();
        let council = council.clone();
        head = head.child(
            div()
                .id("council.paused")
                .test_support()
                .aria_label(reason.clone())
                .flex()
                .gap(GAP)
                .items_center()
                .text_color(t.warning)
                .child(div().flex_1().child(reason.clone()))
                .when(!offline, |d| {
                    d.child(
                        ui::button("council.resume", "Resume", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                act(&council, CouncilAction::Resume, cx)
                            }),
                    )
                }),
        );
    }
    if p.phase == Phase::Ended
        && let Some(end) = &p.state.ended
    {
        let text = format!("Ended: {}", live::ended(end));
        head = head.child(
            div()
                .id("council.ended")
                .test_support()
                .aria_label(text.clone())
                .child(text),
        );
    }
    head.into_any_element()
}

/// The participants of a live run, each with its state, activity, findings, tokens and attempt.
pub(super) fn participants(council: &Entity<Council>, cx: &App) -> AnyElement {
    let t = theme(cx);
    let p = council.read(cx);
    let now = cx.background_executor().now();
    let rows = p.live.iter().enumerate().map(|(i, l)| {
        let recorded = p.state.participants.iter().find(|x| x.name == l.name);
        let quiet = now.saturating_duration_since(l.last).as_secs();
        let (state, color) = match l.status {
            Status::Queued => ("queued".to_string(), t.muted),
            Status::Running if quiet >= 60 => {
                (format!("quiet {}:{:02}", quiet / 60, quiet % 60), t.warning)
            }
            Status::Running if l.attempt > 1 => {
                (format!("attempt {}, resumed", l.attempt), t.accent)
            }
            Status::Running => ("running".into(), t.accent),
            Status::Retrying => (format!("retrying after attempt {}", l.attempt), t.warning),
            Status::Done => ("done".into(), t.success),
            Status::Degraded => (
                format!("degraded: {}", recorded.map_or("", |r| r.cause.as_str())),
                t.error,
            ),
        };
        let raised = recorded.map_or(0, |r| r.raised);
        let tokens = recorded.map_or(0, |r| r.tokens);
        let actual = recorded
            .and_then(|r| r.actual.as_deref())
            .filter(|m| *m != l.model.as_str())
            .map(|m| format!("{m} (requested {})", l.model));
        let model = actual.as_deref().unwrap_or(&l.model);
        let label = format!(
            "{} · {model} · {state} · {raised} found · {} · attempt {}",
            l.name,
            ui::fmt::tokens(tokens),
            l.attempt
        );
        let activity = recorded
            .map(|r| r.activity.clone())
            .filter(|a| !a.is_empty());
        let detail = activity.clone().or_else(|| match (raised, tokens) {
            (0, 0) => None,
            (0, n) => Some(ui::fmt::tokens(n)),
            (r, 0) => Some(format!("{r} found")),
            (r, n) => Some(format!("{r} found · {}", ui::fmt::tokens(n))),
        });
        let tip = SharedString::from(match &activity {
            Some(a) => format!("{label}\n{a}"),
            None => label.clone(),
        });
        let (council, name) = (council.clone(), l.name.clone());
        div()
            .id(("council.participant.live", i))
            .test_support()
            .aria_label(label)
            .aria_description(tip.clone())
            .flex()
            .flex_none()
            .h(theme::room::row())
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .bg(t.header_bg)
            .rounded(theme::radius::ITEM)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(ui::dot(color))
            .child(
                div()
                    .max_w(theme::control::repo_chip_max())
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(l.name.clone().test_text(l.name.clone())),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(color)
                    .child(state.clone().test_text(state)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .children(detail.map(|d| d.clone().test_text(d))),
            )
            .when(l.status == Status::Degraded, |d| {
                d.child(
                    ui::button(("council.retry", i), "Retry", cx)
                        .test_support()
                        .flex_none()
                        .h(theme::council::participant_line())
                        .px(space::SM)
                        .on_hint_click(move |_, _, cx| {
                            act(&council, CouncilAction::Retry(name.clone()), cx)
                        }),
                )
            })
    });
    let list = div()
        .id("council.participants")
        .test_support()
        .size_full()
        .flex()
        .flex_col()
        .gap(space::XS)
        .overflow_y_scroll()
        .when(p.offline.is_some(), |d| {
            d.child(
                div()
                    .text_color(t.warning)
                    .child(p.state.paused.clone().unwrap_or_default()),
            )
        })
        .children(rows);
    ui::pane("council.participants", Edge::Right, 260., 180., 440.)
        .named("Participants divider")
        .child(list)
        .into_any_element()
}

/// Kept finder branches with Merge and Discard, and Close for a run its app left mid-way.
pub(super) fn record_actions<V: 'static>(
    [repo, task, round]: [&str; 3],
    state: &State,
    live: bool,
    confirm: Option<&str>,
    edit: Option<(&Scope, WeakEntity<V>)>,
    set_confirm: fn(&mut V, Option<String>),
    cx: &App,
) -> Option<AnyElement> {
    let interrupted = edit.is_some() && state.ended.is_none() && !live && state.started.is_some();
    if state.kept.is_empty() && !interrupted {
        return None;
    }
    let t = theme(cx);
    let mut out = div().flex().flex_col().gap(space::SM);
    let subject = state.started.as_ref().map(|s| s.subject.clone());
    for (i, (who, branch, dirty)) in state.kept.iter().enumerate() {
        let label = format!(
            "{who} kept {branch}{}",
            if *dirty { " · uncommitted edits" } else { "" }
        );
        let mut line = div()
            .id(("council.kept", i))
            .test_support()
            .aria_label(label.clone())
            .flex()
            .gap(GAP)
            .items_center()
            .child(div().flex_1().min_w_0().truncate().child(label));
        let Some((_, view)) = edit.as_ref().filter(|(s, _)| s.id().is_local()) else {
            out = out.child(line);
            continue;
        };
        let ids = (
            repo.to_string(),
            task.to_string(),
            round.to_string(),
            branch.clone(),
        );
        match subject.as_ref().filter(|s| !s.remote) {
            Some(s) => {
                let (ids, into) = (ids.clone(), s.branch.clone());
                line = line.child(
                    ui::button(("council.merge", i), "Merge", cx)
                        .test_support()
                        .on_hint_click(move |_, _, cx| {
                            let (r, t, n, b) = ids.clone();
                            report(live::merge(&r, &t, &n, &into, &b, cx), cx);
                        }),
                );
            }
            None => line = line.child(div().text_color(t.muted).child("Kept for you to push")),
        }
        let view = view.clone();
        let set = move |c: Option<String>| {
            let view = view.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                view.update(cx, |v, cx| {
                    set_confirm(v, c.clone());
                    cx.notify();
                })
                .ok();
            }
        };
        line = match confirm == Some(branch.as_str()) {
            true => line.child(super::confirm(
                ("council.discard", i),
                "Discard",
                set(None),
                move |e, w, cx| {
                    let (r, t, n, b) = ids.clone();
                    report(live::discard(&r, &t, &n, &b, cx), cx);
                    set(None)(e, w, cx);
                },
                cx,
            )),
            false => line.child(
                ui::button(("council.discard", i), "Discard", cx)
                    .test_support()
                    .on_hint_click(set(Some(branch.clone()))),
            ),
        };
        out = out.child(line);
    }
    if let Some((scope, _)) = edit
        && state.ended.is_none()
        && !live
        && state.started.is_some()
    {
        let scope = scope.clone();
        let id = CouncilRef {
            repo: repo.into(),
            task: task.into(),
            run: round.into(),
        };
        out = out.child(
            div()
                .flex()
                .gap(GAP)
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_color(t.warning)
                        .child("Interrupted: its app went away mid-run"),
                )
                .child(
                    ui::button("council.close", "Close", cx)
                        .test_support()
                        .on_hint_click(move |_, _, cx| {
                            let done = current_route(&scope, cx).council_action(
                                cx,
                                id.clone(),
                                CouncilAction::CloseInterrupted,
                            );
                            report(done, cx);
                        }),
                ),
        );
    }
    Some(out.into_any_element())
}

/// One line per live run in the status bar, with Cancel; a click opens the run.
pub fn status(cx: &App) -> Vec<AnyElement> {
    let t = theme(cx);
    let runs = live::all(cx)
        .into_iter()
        .filter(|p| matches!(p.read(cx).phase, Phase::Preparing | Phase::Running));
    runs.enumerate()
        .map(|(i, council)| {
            let p = council.read(cx);
            let doc = Doc::Council {
                repo: p.repo.clone(),
                task: p.task.clone(),
                round: p.run.clone(),
            };
            let summary = status_summary(p, cx);
            let warn = p.offline.is_some() || p.state.paused.is_some() || remote_stale(p, cx);
            let count = ui::fmt::tokens(p.tokens(cx));
            let label = SharedString::from(format!("{summary}, {count}"));
            let tip = label.clone();
            let cancel = council.clone();
            div()
                .id(("status.council", i))
                .test_support()
                .aria_label(label)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .flex()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(space::XS)
                .max_w(theme::council::status_max())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(if warn { t.warning } else { t.fg })
                        .child(summary),
                )
                .child(
                    ui::metric(count, theme::council::tokens_min(), cx)
                        .id(("status.council.tokens", i))
                        .test_support()
                        .text_right()
                        .text_color(t.muted),
                )
                .child(
                    ui::titled(
                        ui::icon_button(
                            ("status.council.cancel", i),
                            ui::Icon::Close.size(theme::control::SMALL_ICON),
                            cx,
                        )
                        .h(theme::council::status_button())
                        .min_w(theme::council::status_button()),
                        "Cancel run",
                    )
                    .test_support()
                    .on_hint_click(move |_, _, cx| act(&cancel, CouncilAction::Stop, cx)),
                )
                .on_hint_click(move |_, _, cx| {
                    Workspace::global(cx).update(cx, |w, cx| w.show(doc.clone(), cx))
                })
                .into_any_element()
        })
        .collect()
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
