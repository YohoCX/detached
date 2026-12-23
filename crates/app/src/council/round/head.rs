//! The head of a round: its mode, subject, state and counts, then its facts.

use super::*;
use detached_core::council::Participant;
use detached_core::council::record::{End, Gate, Of};

pub(super) fn participant_label(p: &Participant) -> String {
    format!(
        "{} · {} · {}{}{}",
        p.name,
        if p.degraded { "degraded" } else { "done" },
        if p.actual_model.is_empty() {
            "model unavailable"
        } else {
            &p.actual_model
        },
        if p.actual_model != p.requested_model && !p.requested_model.is_empty() {
            format!(" (actual; requested {})", p.requested_model)
        } else {
            String::new()
        },
        if p.cause.is_empty() {
            String::new()
        } else {
            format!(" · {}", p.cause)
        }
    )
}

impl RunView {
    /// The round's band: its mode, subject, state, counts and the view switch, then its facts.
    pub(super) fn band(&self, run: &Run, record: Option<&State>, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let live = self.live.as_ref().map(|(p, ..)| p.read(cx));
        let started = record.and_then(|s| s.started.as_ref());
        let title = started.map_or(run.task.clone(), |s| {
            let mut mode = s.mode.replace('-', " ");
            if let Some(c) = mode.get_mut(..1) {
                c.make_ascii_uppercase();
            }
            mode
        });
        let subject = started.map(|s| &s.subject);
        let chips = subject.filter(|s| matches!(s.of, Of::Branch | Of::Mr { .. }));
        let (state, ink) = match (live.map(|p| &p.phase), record) {
            (Some(live::Phase::Failed(_)), _) => ("Failed", t.error),
            (Some(live::Phase::Preparing | live::Phase::Running | live::Phase::Ending), _) => {
                ("Running", t.accent)
            }
            (_, Some(s)) => match &s.ended {
                None => ("Interrupted", t.warning),
                Some(End::Done {
                    gate: Some(Gate::Ship),
                }) => ("Ship", t.success),
                Some(End::Done {
                    gate: Some(Gate::Block),
                }) => ("Do not ship", t.error),
                Some(End::Done {
                    gate: Some(Gate::Incomplete),
                }) => ("Incomplete", t.warning),
                Some(End::Done { gate: None }) => ("Done", t.success),
                Some(End::Cancelled) => ("Cancelled", t.muted),
                Some(End::Failed { .. }) => ("Failed", t.error),
                Some(End::Interrupted) => ("Interrupted", t.warning),
            },
            (_, None) => ("Done", t.success),
        };
        let ms = match record {
            Some(s) if s.at > 0 => {
                let to = match s.ended {
                    Some(_) => s.last,
                    None => detached_core::council::record::now(),
                };
                (to - s.at).max(0) as u64
            }
            _ => run.duration_ms,
        };
        let duration = (ms > 0).then(|| format!("{}m {:02}s", ms / 60_000, ms / 1000 % 60));
        let tokens = live.map_or(run.tokens, |p| p.tokens(cx));
        let at = subject.map(|s| format!("at {}", ui::fmt::short_sha(&s.head_sha, 8)));
        let all = run.participants.len();
        let reported = run.participants.iter().filter(|p| !p.degraded).count();
        let facts: Vec<String> = [
            Some(run.round.clone()),
            at,
            (!run.profile.is_empty()).then(|| run.profile.clone()),
            duration,
            Some(format!("{} tokens", ui::fmt::tokens(tokens))),
        ]
        .into_iter()
        .flatten()
        .collect();
        let reported_text = SharedString::from(format!("{reported}/{all} reported"));
        let reported_tip = SharedString::from(
            run.participants
                .iter()
                .map(participant_label)
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let chip = |id: &'static str, b: &str| {
            let text = SharedString::from(b.to_string());
            let tip = text.clone();
            div()
                .id(id)
                .min_w_0()
                .truncate()
                .px(space::SM)
                .rounded(theme::radius::KBD)
                .bg(t.selected_inactive)
                .font_family(theme::mono(cx))
                .text_size(text::small())
                .tooltip(ui::tooltip::for_text(tip))
                .child(text)
        };
        let title_tip = SharedString::from(title.clone());
        let view = cx.entity().downgrade();
        let modes = ui::segmented(
            "council.modes",
            &[(0usize, "Flow"), (1, "Timeline"), (2, "Findings")],
            self.mode,
            move |mode, _, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.mode = mode;
                    kernel::ui_state::set("council.mode", mode, cx);
                    cx.notify();
                });
            },
            cx,
        )
        .flex_none()
        .test_support();
        ui::band(div(), cx)
            .id("council.header")
            .test_support()
            .flex()
            .flex_col()
            .flex_none()
            .justify_center()
            .gap(space::XXS)
            .min_h(theme::council::header_min())
            .px(space::LG)
            .py(space::SM)
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .gap(space::MD)
                            .child(
                                div()
                                    .id("council.title")
                                    .test_support()
                                    .min_w_0()
                                    .max_w(theme::council::title_max())
                                    .truncate()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tooltip(ui::tooltip::for_text(title_tip))
                                    .child(title),
                            )
                            .children(chips.map(|s| {
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .items_center()
                                    .gap(space::XS)
                                    .child(chip("council.branch", &s.branch))
                                    .child(div().flex_none().text_color(t.muted).child("→"))
                                    .child(chip("council.base", &s.base))
                            }))
                            .child(
                                div()
                                    .id("council.state")
                                    .test_support()
                                    .aria_label(state)
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::SM)
                                    .text_size(text::small())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(ink)
                                    .child(ui::dot(ink))
                                    .child(state),
                            )
                            .child(div().flex_none().child(count_badges(run.counts(), cx))),
                    )
                    .child(modes),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(space::XS)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(div().min_w_0().truncate().child(facts.join(" · ")))
                    .when(all > 0, |d| {
                        let tip = reported_tip.clone();
                        d.child(div().flex_none().child("·")).child(
                            div()
                                .id("council.reported")
                                .test_support()
                                .flex_none()
                                .aria_label(reported_text.clone())
                                .aria_description(reported_tip)
                                .tooltip(ui::tooltip::for_text(tip))
                                .child(reported_text),
                        )
                    }),
            )
            .into_any_element()
    }
}
