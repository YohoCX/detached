//! Per-repository acceptance table row: derived cell text, columns, extras and run outcomes.

use detached_core::git::error_summary;
use detached_core::processes::gate::Status;
use detached_core::sessions::ComparisonBase;
use detached_core::sessions::acceptance::{Action, Merge, Outcome, Row};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::workspace::Workspace;

use super::super::{data, readiness};
use super::{COL_WEIGHTS, Current, Review, cell, draft_controls};
use ui::key_hints::HintClick;
use ui::theme::mono;
use ui::{self, Signal, space, text};

pub(super) struct RowDisplay<'a> {
    commit: String,
    gate: &'a str,
    gate_signal: Signal,
    result: (String, Signal),
}

impl<'a> RowDisplay<'a> {
    pub(super) fn new(row: &'a Row, merge_known: bool) -> Self {
        let no_base = matches!(row.base, ComparisonBase::Unavailable(_));
        let commit = match &row.commit {
            Ok(c) => match c.ahead {
                Ok(ahead) => format!("{} ↑{ahead}", ui::fmt::short_sha(&c.sha, 7)),
                Err(_) => ui::fmt::short_sha(&c.sha, 7).to_owned(),
            },
            Err(e) => e.clone(),
        };
        let (gate, gate_signal) = match &row.gate {
            Ok(Status::Unconfigured) => ("No check configured", Signal::Neutral),
            Ok(Status::Needed) => ("Check required", Signal::Wait),
            Ok(Status::Passed) => ("Passed", Signal::Ready),
            Ok(Status::Failed(_)) => ("Failed", Signal::Fail),
            Err(_) if readiness::needs_sharing(row) => {
                ("check.toml needs acceptance", Signal::Fail)
            }
            Err(e) if row.commit.is_ok() && !no_base => (e.as_str(), Signal::Fail),
            Err(_) => ("Unavailable", Signal::Neutral),
        };
        let result = match &row.merge {
            Ok(Merge::NoCommits) => ("No commits ahead".into(), Signal::Neutral),
            Ok(Merge::AlreadyMerged) => ("Already merged".into(), Signal::Neutral),
            Ok(Merge::FastForward { .. }) if !merge_known => {
                ("Merge availability unknown".into(), Signal::Neutral)
            }
            Ok(Merge::FastForward { .. }) if !readiness::can_merge(row) => {
                ("Merge blocked by check".into(), Signal::Wait)
            }
            Ok(Merge::FastForward { .. }) => (
                format!(
                    "Fast-forward to {}",
                    row.target.as_deref().unwrap_or_default()
                ),
                Signal::Ready,
            ),
            Ok(Merge::Rebase { head, .. }) => (
                format!(
                    "Rebase onto {} · {}",
                    row.target.as_deref().unwrap_or_default(),
                    ui::fmt::short_sha(head, 7)
                ),
                Signal::Wait,
            ),
            Err(_) if no_base => ("Needs a base".into(), Signal::Neutral),
            Err(e) if row.commit.is_ok() => (e.clone(), Signal::Fail),
            Err(_) => ("Unavailable".into(), Signal::Neutral),
        };
        Self {
            commit,
            gate,
            gate_signal,
            result,
        }
    }
}

pub(super) fn columns(row: &Row, i: usize, display: &RowDisplay<'_>, cx: &App) -> Div {
    let council = data::council_status(cx, &row.checkout);
    let repo_name = Workspace::get(cx).name_of(&row.repo).to_owned();
    let tip = repo_name.clone();
    div()
        .flex()
        .items_center()
        .gap(space::LG)
        .child(
            div()
                .id(("review.repoName", i))
                .flex_1()
                .flex_grow(COL_WEIGHTS[0])
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .child(repo_name),
        )
        .child(base_cell(row, i, cx))
        .child(cell(
            ("review.commit", i),
            display.commit.clone(),
            None,
            true,
            COL_WEIGHTS[2],
            cx,
        ))
        .child(cell(
            ("review.gate", i),
            display.gate.into(),
            Some(display.gate_signal),
            false,
            COL_WEIGHTS[3],
            cx,
        ))
        .child(cell(
            ("review.council", i),
            council.0,
            Some(council.1),
            false,
            COL_WEIGHTS[4],
            cx,
        ))
        .child(cell(
            ("review.result", i),
            display.result.0.clone(),
            Some(display.result.1),
            false,
            COL_WEIGHTS[5],
            cx,
        ))
}

fn base_cell(row: &Row, i: usize, cx: &App) -> AnyElement {
    match &row.base {
        ComparisonBase::Selected {
            reference,
            sha: Ok(sha),
        } => {
            let sha = ui::fmt::short_sha(sha, 7);
            let tip = format!("{reference} @ {sha}");
            div()
                .id(("review.base", i))
                .test_support()
                .aria_label(tip.clone())
                .flex()
                .flex_1()
                .flex_grow(COL_WEIGHTS[1])
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .gap(space::XS)
                .font_family(mono(cx))
                .text_size(text::small())
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .child(div().min_w_0().truncate().child(reference.clone()))
                .child(div().flex_none().child(format!("@ {sha}")))
                .into_any_element()
        }
        ComparisonBase::Selected { sha: Err(e), .. } | ComparisonBase::Unavailable(e) => cell(
            ("review.base", i),
            e.clone(),
            Some(Signal::Wait),
            false,
            COL_WEIGHTS[1],
            cx,
        )
        .into_any_element(),
    }
}

pub(super) fn extras(
    current: &Current,
    row: &Row,
    i: usize,
    display: &RowDisplay<'_>,
    allow_check: bool,
    cx: &Context<Review>,
) -> Option<Div> {
    let steps = readiness::next_steps(row)
        .into_iter()
        .filter(|step| *step != display.result.0 && step != display.gate && *step != display.commit)
        .collect::<Vec<_>>()
        .join(" · ");
    let note = match &row.gate {
        Ok(Status::Failed(e)) if !e.is_empty() => Some(e.clone()),
        _ => None,
    };
    let results = outcomes(current, row, i, cx);
    let check = (allow_check && row.can_check())
        .then(|| row.selection())
        .flatten()
        .map(|selection| {
            ui::quiet_button(("review.check", i), "Run check", cx)
                .test_support()
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    if let Some(current) = &this.current {
                        Review::start(current, vec![selection.clone()], Action::Check, cx);
                    }
                }))
        });
    let extra = draft_controls(current, row, i, cx);
    let more = !steps.is_empty()
        || note.is_some()
        || check.is_some()
        || extra.is_some()
        || !results.is_empty();
    more.then(|| {
        div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .when(!steps.is_empty(), |d| {
                d.child(
                    div()
                        .id(("review.nextSteps", i))
                        .test_support()
                        .aria_label(steps.clone())
                        .text_size(text::small())
                        .child(steps),
                )
            })
            .when_some(note, |d, note| {
                d.child(div().text_size(text::small()).child(note))
            })
            .children(extra)
            .when_some(check, |d, check| d.child(div().child(check)))
            .when(allow_check && readiness::needs_sharing(row), |d| {
                let checkout = row.checkout.clone();
                d.child(
                    div().child(
                        ui::quiet_button(("review.sharing", i), "Open check.toml in Sharing", cx)
                            .test_support()
                            .tab_index(0)
                            .on_hint_click(move |_, _, cx| {
                                crate::settings::open_sharing_check(checkout.clone(), cx);
                            }),
                    ),
                )
            })
            .children(results)
    })
}

fn outcomes(current: &Current, row: &Row, i: usize, cx: &App) -> Vec<Div> {
    let run = current.run.read(cx);
    run.results
        .iter()
        .filter(|(saved, _, outcome)| {
            saved.checkout == row.checkout
                && (matches!(outcome, Outcome::Failed(_))
                    || row.commit.as_ref().is_ok_and(|c| {
                        c.sha == saved.commit.sha
                            || matches!(outcome, Outcome::Rebased { sha } if *sha == c.sha)
                    }))
        })
        .filter_map(|(_, _, outcome)| {
            let (message, signal) = match outcome {
                Outcome::Merged => return None,
                Outcome::Rebased { .. } if matches!(row.gate, Ok(Status::Needed)) => (
                    "Run the check on the rebased commit before accepting.".into(),
                    Signal::Wait,
                ),
                Outcome::Rebased { .. } => return None,
                Outcome::Checked { passed, summary } => {
                    if !matches!(row.gate, Ok(Status::Needed)) {
                        return None;
                    }
                    if *passed {
                        (
                            "Check passed, but the checkout or definition changed.".into(),
                            Signal::Wait,
                        )
                    } else {
                        (format!("Check failed · {summary}"), Signal::Fail)
                    }
                }
                Outcome::Published(Ok(mr)) => {
                    let url = mr.web_url.clone();
                    let symbol = match mr.provider {
                        detached_core::types::Provider::Github
                        | detached_core::types::Provider::GithubEnterprise => "#",
                        _ => "!",
                    };
                    return Some(
                        div().child(
                            ui::quiet_button(
                                ("review.mr", i),
                                format!("Open {symbol}{}", mr.number),
                                cx,
                            )
                            .test_support()
                            .on_hint_click(move |_, _, cx| crate::util::open_link(&url, cx)),
                        ),
                    );
                }
                Outcome::Published(Err(e)) => (
                    format!("Pushed · MR failed · {}", error_summary(e)),
                    Signal::Fail,
                ),
                Outcome::Failed(e) => (error_summary(e), Signal::Fail),
            };
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .text_size(text::small())
                    .child(ui::signal_dot(signal, cx))
                    .child(message),
            )
        })
        .collect()
}
