//! The head of a round: its mode, subject, state and counts, then what it shows.

use detached_core::council::Participant;
use detached_core::council::record::{End, Gate, Of};
use kit::basis::{heading, tiny};
use kit::controls::{dot, icon_button, item, menu, menu_button, segmented, select, tip};

use super::*;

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
    let state = if p.degraded { "degraded" } else { "done" };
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

fn ended(end: Option<&End>) -> (&'static str, Tone) {
    match end {
        None | Some(End::Interrupted) => ("Interrupted", Tone::Waits),
        Some(End::Cancelled) => ("Cancelled", Tone::Dim),
        Some(End::Failed { .. }) => ("Failed", Tone::Bad),
        Some(End::Done { gate }) => match gate {
            None => ("Done", Tone::Good),
            Some(Gate::Ship) => ("Ship", Tone::Good),
            Some(Gate::Block) => ("Do not ship", Tone::Bad),
            Some(Gate::Incomplete) => ("Incomplete", Tone::Waits),
        },
    }
}

fn lasted(run: &Run, record: Option<&State>) -> Option<String> {
    let ms = match record.filter(|s| s.at > 0) {
        Some(s) => {
            let to = match s.ended {
                Some(_) => s.last,
                None => detached_core::council::record::now(),
            };
            (to - s.at).max(0) as u64
        }
        None => run.duration_ms,
    };
    (ms > 0).then(|| format!("{}m {:02}s", ms / 60_000, ms / 1000 % 60))
}

impl RunView {
    fn state(&self, record: Option<&State>, cx: &App) -> (&'static str, Tone) {
        use live::Phase;
        match (self.live.as_ref().map(|(p, ..)| &p.read(cx).phase), record) {
            (Some(Phase::Failed(_)), _) => ("Failed", Tone::Bad),
            (Some(Phase::Preparing | Phase::Running | Phase::Ending), _) => ("Running", Tone::Runs),
            (_, Some(s)) => ended(s.ended.as_ref()),
            (_, None) => ("Done", Tone::Good),
        }
    }

    pub(super) fn head(&self, run: &Run, record: Option<&State>, cx: &Context<Self>) -> AnyElement {
        let started = record.and_then(|s| s.started.as_ref());
        let title = started.map_or(run.task.clone(), |s| capital(&s.mode.replace('-', " ")));
        let (state, tone) = self.state(record, cx);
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
        let subject = started.map(|s| &s.subject);
        let subject = subject.filter(|s| matches!(s.of, Of::Branch | Of::Mr { .. }));
        column()
            .id("council.header")
            .test_support()
            .flex_none()
            .min_w_0()
            .gap(space::XS)
            .px(space::SM)
            .py(space::SM)
            .child(row().justify_between().child(name).child(self.more(cx)))
            .children(subject.map(|s| {
                let end = |id: &'static str, branch: &str| {
                    div()
                        .id(id)
                        .test_support()
                        .min_w_0()
                        .tooltip(tip(branch.to_owned()))
                        .child(tiny(branch.to_owned()).dim())
                };
                row()
                    .min_w_0()
                    .gap(space::XS)
                    .child(end("council.branch", &s.branch))
                    .child(tiny("→").faint())
                    .child(end("council.base", &s.base))
            }))
            .child(self.facts(run, record, cx))
            .child(self.modes(cx))
            .into_any_element()
    }

    fn facts(&self, run: &Run, record: Option<&State>, cx: &App) -> impl IntoElement + use<> {
        let started = record.and_then(|s| s.started.as_ref());
        let at = started.map(|s| format!("at {}", kit::fmt::short_sha(&s.subject.head_sha, 8)));
        let live = self.live.as_ref().map(|(p, ..)| p.read(cx));
        let tokens = live.map_or(run.tokens, |p| p.tokens(cx));
        let facts = [
            Some(super::super::finding::counted(run.counts())),
            Some(run.round.clone()),
            at,
            (!run.profile.is_empty()).then(|| run.profile.clone()),
            lasted(run, record),
            Some(format!("{} tokens", kit::fmt::tokens(tokens))),
        ];
        let facts = facts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let all = run.participants.len();
        let reported = (all > 0).then(|| {
            let done = run.participants.iter().filter(|p| !p.degraded).count();
            let words = SharedString::from(format!("{done}/{all} reported"));
            let who: Vec<_> = run.participants.iter().map(participant_label).collect();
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
                    .tooltip(tip(facts.clone()))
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

    /// The other rounds of the task, and the statistics.
    fn more(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let repo = self.repo.clone();
        let more = icon_button("council.more", Icon::More, "More of this Council");
        menu_button(more, move |_| {
            let (view, repo) = (view.clone(), repo.clone());
            menu()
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
                ))
        })
    }
}
