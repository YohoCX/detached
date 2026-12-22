//! A round as it is drawn.

use super::head::participant_label;
use super::*;

impl Render for RunView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.read_only {
            let run = live::find_in(self.scope.id(), cx, &self.repo, &self.task, &self.round);
            if run.as_ref() != self.live.as_ref().map(|(p, ..)| p) {
                self.live = run.map(|p| Self::attach_live(p, cx));
            }
        }
        self.sync_selection(cx);
        let run = self.run(cx);
        let compare = self.track(cx).and_then(|t| t.compare(&self.round));
        let resource = self.rounds.read(cx);
        let error = resource.error.clone();
        let record = self.record(cx).cloned();
        let mut band = None;
        let mut content = div()
            .id("council.content")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .gap(space::SM);
        if let Some(run) = run {
            let has_findings = !run.findings.is_empty() || !run.set_aside.is_empty();
            let outcome = (record.as_ref())
                .and_then(|s| super::super::outcome::render(s, &run, !has_findings, cx));
            let show_findings = has_findings || outcome.is_none();
            if self.selected.is_none()
                && self.mode == 2
                && let Some(f) = self.visible_findings(&run, cx).first()
            {
                self.select(f, cx);
            }
            band = Some(self.band(&run, record.as_ref(), cx));
            let troubled: Vec<_> = if self.live.is_none() {
                run.participants
                    .iter()
                    .filter(|p| p.degraded || !p.cause.is_empty())
                    .collect()
            } else {
                Vec::new()
            };
            content = content
                .when_some(error, |d, e| {
                    d.child(
                        div()
                            .id("council.stale")
                            .test_support()
                            .aria_label(e.clone())
                            .text_color(theme(cx).error)
                            .child(e),
                    )
                })
                .when_some(compare, |d, c| {
                    d.child(
                        div()
                            .id("council.compare")
                            .test_support()
                            .aria_label(c.clone())
                            .flex_none()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .text_color(theme(cx).muted)
                            .child(c),
                    )
                })
                .when_some(self.live.as_ref(), |d, (p, ..)| {
                    d.child(super::super::live::header(p, cx))
                })
                .children(record.and_then(|state| {
                    let edit = (!self.read_only).then(|| (&self.scope, cx.weak_entity()));
                    super::super::live::record_actions(
                        [&self.repo, &self.task, &self.round],
                        &state,
                        self.live.is_some(),
                        self.confirm.as_deref(),
                        edit,
                        |v: &mut RunView, c| v.confirm = c,
                        cx,
                    )
                }))
                .when(!troubled.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .min_w_0()
                            .overflow_hidden()
                            .flex_wrap()
                            .gap(space::SM)
                            .children(troubled.into_iter().enumerate().map(|(i, p)| {
                                let label = participant_label(p);
                                let t = theme(cx);
                                let tip = SharedString::from(label.clone());
                                div()
                                    .id(("council.participant", i))
                                    .test_support()
                                    .aria_label(label)
                                    .tooltip(ui::tooltip::for_text(tip))
                                    .min_w_0()
                                    .max_w_full()
                                    .h(theme::segment::height())
                                    .px(space::MD)
                                    .flex()
                                    .items_center()
                                    .gap(space::SM)
                                    .rounded(theme::radius::PILL)
                                    .bg(t.hover)
                                    .text_size(text::small())
                                    .child(ui::dot(if p.degraded { t.warning } else { t.success }))
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(p.name.clone()),
                                    )
                                    .when(!p.cause.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(t.warning)
                                                .child(p.cause.clone()),
                                        )
                                    })
                            })),
                    )
                })
                .children(run.warnings.iter().map(|w| {
                    div()
                        .flex_none()
                        .min_w_0()
                        .truncate()
                        .text_color(theme(cx).warning)
                        .child(w.clone())
                }));
            content = content.child(match self.mode {
                0 | 1 => div()
                    .id("council.scroll")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    // The flow and timeline scroll sideways inside: each takes only its own axis.
                    .restrict_scroll_to_axis()
                    .child(if self.mode == 0 {
                        super::super::flow::render(&run, cx)
                    } else {
                        super::super::timeline::render(
                            &run,
                            self.timeline_events,
                            &self.timeline_toggle,
                            cx,
                        )
                    })
                    .into_any_element(),
                _ => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap(GAP)
                    .children(outcome)
                    .when(show_findings, |d| d.child(self.findings(&run, window, cx)))
                    .into_any_element(),
            });
        } else {
            content = content.child(error.unwrap_or_else(|| "Loading round…".into()));
        }
        div()
            .id("council.run")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .children(band)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(space::MD)
                    .p(space::SM)
                    .min_w_0()
                    .overflow_hidden()
                    .when_some(self.live.as_ref(), |d, (p, ..)| {
                        d.child(super::super::live::participants(p, cx))
                    })
                    .child(content),
            )
    }
}
