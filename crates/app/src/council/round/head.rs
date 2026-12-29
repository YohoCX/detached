//! The head of a round: its mode, subject, state and counts, then what it shows.

use detached_core::backend::effort_label;
use detached_core::council::Participant;
use detached_core::council::record::{
    Ending, Of, Participant as RecordParticipant, Status, Subject,
};
use detached_core::said::Warning;
use kit::basis::{heading, tiny};
use kit::controls::{dot, icon_button, item, menu, menu_button, segmented, select, tip};

use super::super::finding::{ended, ending, found};
use super::super::live::waits;
use super::*;

fn record_participant_label(
    p: &RecordParticipant,
    runs: bool,
    council: Option<&live::Council>,
    cx: &App,
) -> String {
    let rests = || {
        let council = council?;
        let l = council.live.iter().find(|l| l.name == p.name)?;
        waits(council, l, cx)
    };
    let state = match p.status {
        Status::Queued | Status::Running if !runs => "did not finish".into(),
        Status::Queued => "queued".into(),
        Status::Running => rests().unwrap_or_else(|| "running".into()),
        Status::Done => "done".into(),
        Status::Degraded => "failed".into(),
    };
    let model = match p.actual.as_deref().unwrap_or(&p.model) {
        "" => "model unavailable",
        model => model,
    };
    let mut label = format!("{} · {state} · {model}", p.name);
    if !p.effort.is_empty() {
        label.push_str(&format!(" · {}", effort_label(&p.effort)));
    }
    if let Some(actual) = &p.actual
        && actual != &p.model
        && !p.model.is_empty()
    {
        label.push_str(&format!(" (actual; requested {})", p.model));
    }
    if !p.cause.is_empty() {
        label.push_str(&format!(" · {}", p.cause));
    }
    label
}

const MODES: [(usize, &str); 3] = [
    (FINDINGS, "Findings"),
    (TIMELINE, "Timeline"),
    (FLOW, "Flow"),
];
const FILTERS: [(Filter, &str); 3] = [
    (Filter::All, "All"),
    (Filter::Open, "Open"),
    (Filter::Verified, "Verified"),
];

pub(super) fn participant_label(p: &Participant) -> String {
    let state = if p.degraded { "failed" } else { "done" };
    let model = match p.actual_model.as_str() {
        "" => "model unavailable",
        model => model,
    };
    let mut label = format!("{} · {state} · {model}", p.name);
    if p.actual_model != p.requested_model && !p.requested_model.is_empty() {
        label.push_str(&format!(" (actual; requested {})", p.requested_model));
    }
    if !p.cause.is_empty() {
        label.push_str(&format!(" · {}", p.cause));
    }
    label
}

fn lasted(run: &Run, record: Option<&State>, runs: bool) -> Option<String> {
    let ms = match record.filter(|s| s.at > 0) {
        Some(s) => {
            let to = match runs {
                true => detached_core::council::record::now(),
                false => s.last,
            };
            (to - s.at).max(0) as u64
        }
        None => run.duration_ms,
    };
    (ms > 0).then(|| kit::fmt::took_ms(ms))
}

pub(super) fn issue_title(number: u64, title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        format!("#{number}")
    } else {
        format!("#{number} {title}")
    }
}

fn subject_line(subject: &Subject) -> Option<AnyElement> {
    match &subject.of {
        Of::Branch | Of::Mr { .. } => {
            let end = |id: &'static str, branch: &str| {
                div()
                    .id(id)
                    .test_support()
                    .min_w_0()
                    .tooltip(tip(branch.to_owned()))
                    .child(tiny(branch.to_owned()).dim())
            };
            Some(
                row()
                    .min_w_0()
                    .gap(space::XS)
                    .child(end("council.branch", &subject.branch))
                    .child(tiny("→").faint())
                    .child(end("council.base", &subject.base))
                    .into_any_element(),
            )
        }
        Of::Issue { number, title, .. } => {
            let text = issue_title(*number, title);
            Some(
                div()
                    .id("council.subject")
                    .test_support()
                    .aria_label(text.clone())
                    .min_w_0()
                    .tooltip(tip(text.clone()))
                    .child(tiny(text).dim())
                    .into_any_element(),
            )
        }
        Of::Document { path } => (!path.is_empty()).then(|| {
            div()
                .id("council.subject")
                .test_support()
                .aria_label(path.clone())
                .min_w_0()
                .tooltip(tip(path.clone()))
                .child(tiny(path.clone()).dim().elides_middle())
                .into_any_element()
        }),
        Of::Question { text } => {
            let text = text.trim();
            (!text.is_empty()).then(|| {
                div()
                    .id("council.subject")
                    .test_support()
                    .aria_label(text.to_owned())
                    .min_w_0()
                    .child(tiny(text.to_owned()).dim().wraps())
                    .into_any_element()
            })
        }
    }
}

impl RunView {
    fn state(&self, run: &Run, record: Option<&State>, cx: &App) -> (&'static str, Tone) {
        use live::Phase;
        match (self.live.as_ref().map(|(p, ..)| &p.read(cx).phase), record) {
            (Some(Phase::Failed(_)), _) => ("Failed", Tone::Bad),
            (Some(Phase::Running), Some(s)) if s.paused.is_some() => ("Paused", Tone::Waits),
            (Some(Phase::Preparing | Phase::Running | Phase::Ending), _) => ("Running", Tone::Runs),
            _ => ended(ending(run, record, false).unwrap_or(Ending::Interrupted)),
        }
    }

    pub(super) fn head(&self, run: &Run, record: Option<&State>, cx: &Context<Self>) -> AnyElement {
        let started = record.and_then(|s| s.started.as_ref());
        let title = started.map_or(run.task.clone(), |s| mode_name(&s.mode));
        let (state, tone) = self.state(run, record, cx);
        let name = row()
            .min_w_0()
            .child(
                div()
                    .id("council.title")
                    .test_support()
                    .min_w_0()
                    .tooltip(tip(title.clone()))
                    .child(heading(title)),
            )
            .child(
                div()
                    .id("council.state")
                    .test_support()
                    .aria_label(state)
                    .flex_none()
                    .child(dot(tone, state).worded()),
            );
        column()
            .id("council.header")
            .test_support()
            .flex_none()
            .min_w_0()
            .gap(space::XS)
            .px(space::SM)
            .py(space::SM)
            .child(
                row()
                    .justify_between()
                    .child(name)
                    .child(self.more(run, cx)),
            )
            .children(started.and_then(|s| subject_line(&s.subject)))
            .child(self.facts(run, record, cx))
            .child(self.modes(cx))
            .into_any_element()
    }

    fn facts(&self, run: &Run, record: Option<&State>, cx: &App) -> impl IntoElement + use<> {
        let started = record.and_then(|s| s.started.as_ref());
        let at = started.map(|s| format!("at {}", kit::fmt::short_sha(&s.subject.head_sha, 8)));
        let live = self.live.as_ref().map(|(p, ..)| p.read(cx));
        let runs = self.is_running(cx);
        let tokens = live.map_or(run.tokens, |p| p.tokens(cx));
        let join = |facts: &[Option<String>]| {
            let facts: Vec<_> = facts.iter().flatten().map(String::as_str).collect();
            facts.join(" · ")
        };
        let facts = join(&[
            found(run.counts(), record, ending(run, record, runs)),
            lasted(run, record, runs),
            Some(format!("{} tokens", kit::fmt::tokens(tokens))),
        ]);
        let which = join(&[
            Some(run.round.clone()),
            at,
            (!run.profile.is_empty()).then(|| run.profile.clone()),
        ]);
        let (done, all, who) = match record {
            Some(s) => (
                s.participants
                    .iter()
                    .filter(|p| p.status == Status::Done)
                    .count(),
                s.participants.len(),
                s.participants
                    .iter()
                    .map(|p| record_participant_label(p, runs, live, cx))
                    .collect::<Vec<_>>(),
            ),
            None => (
                run.participants.iter().filter(|p| !p.degraded).count(),
                run.participants.len(),
                run.participants.iter().map(participant_label).collect(),
            ),
        };
        let reported = (all > 0).then(|| {
            let words = SharedString::from(format!("{done}/{all} reported"));
            let who = SharedString::from(who.join("\n"));
            div()
                .id("council.reported")
                .test_support()
                .flex_none()
                .aria_label(words.clone())
                .aria_description(who.clone())
                .tooltip(tip(who))
                .child(tiny(format!("· {words}")).faint())
        });
        row()
            .min_w_0()
            .gap(space::XS)
            .child(
                div()
                    .id("council.facts")
                    .min_w_0()
                    .tooltip(tip(format!("{facts}\n{which}")))
                    .child(tiny(facts).faint()),
            )
            .children(reported)
    }

    fn modes(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let modes = segmented("council.modes", "What to show", MODES.map(|(_, name)| name))
            .picked(MODES.iter().position(|(m, _)| *m == self.mode).unwrap_or(0))
            .on_pick(move |n, _, cx| view.update(cx, |v, cx| v.set_mode(MODES[n].0, cx)));
        let view = cx.entity();
        let filter = self.shows_findings(cx).then(|| {
            let names = FILTERS.map(|(_, name)| name);
            select("council.findings.filter", "Which findings", names)
                .picked(FILTERS.iter().position(|(f, _)| *f == self.filter))
                .on_pick(move |n, window, cx| {
                    view.update(cx, |v, cx| v.set_filter(FILTERS[n].0, window, cx));
                })
        });
        row()
            .flex_wrap()
            .justify_between()
            .pt(space::XS)
            .child(modes)
            .children(filter)
    }

    /// The other rounds of the task, the statistics, and any trust note.
    fn more(&self, run: &Run, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let repo = self.repo.clone();
        let notes = run.warnings.iter().filter_map(|w| match w {
            Warning::Note(words) => Some(words.clone()),
            _ => None,
        });
        let notes: Vec<_> = notes.collect();
        let more = icon_button("council.more", Icon::More, "More of this Council");
        menu_button(more, move |_| {
            let (view, repo) = (view.clone(), repo.clone());
            let mut m = menu()
                .item(item("council.more.rounds", "Rounds of this task").on_click(
                    move |window, cx| {
                        let v = view.read(cx);
                        let doc = Doc::CouncilTask {
                            repo: v.repo.clone(),
                            task: v.task.clone(),
                        };
                        view.update(cx, |v, cx| v.show(doc, window, cx));
                    },
                ))
                .item(item("council.more.stats", "Statistics of roles").on_click(
                    move |window, cx| {
                        crate::usage::open_council(repo.clone(), window, cx);
                    },
                ));
            if !notes.is_empty() {
                m = m.line();
            }
            (notes.iter().enumerate()).fold(m, |m, (n, note)| {
                m.item(item(("council.more.trust", n), note.clone()).disabled(true))
            })
        })
    }
}
