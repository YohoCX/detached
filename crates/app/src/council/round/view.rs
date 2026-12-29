//! A round as it is drawn.

use gpui_kit::base::ElementExt;
use kit::basis::{scroll, tiny};
use kit::controls::button;
use kit::patterns::{banner, empty, list_row};
use kit::tokens::width;

use detached_core::council::Participant;
use detached_core::said::Warning;

use super::head::participant_label;
use super::*;

/// From this width the code has two sides.
const SPLIT: usize = 100;
/// From this width the picked finding stands beside the list.
const BESIDE: usize = 125;
const LIST: usize = 45;

fn participant_dot(p: &Participant) -> (Tone, &'static str) {
    match p.degraded {
        true => (Tone::Bad, "Failed"),
        false => (Tone::Dim, "Note"),
    }
}

impl RunView {
    /// Too narrow for the place of a finding beside its title.
    pub(super) fn narrow(&self) -> bool {
        self.width < width::letters(70)
    }

    /// How wide the list is with the picked finding beside it; none where it opens under its row.
    /// An outcome's text needs the whole width.
    pub(super) fn beside(&self, cx: &App) -> Option<Pixels> {
        let outcome = self.record(cx).is_some_and(super::super::outcome::has);
        (self.width >= width::letters(BESIDE) && !outcome).then(|| width::letters(LIST))
    }

    /// What there is to know before the findings: how a live run goes, what waits, what came out.
    fn about(&self, run: &Run, record: Option<&State>, cx: &mut Context<Self>) -> AnyElement {
        let error = self.rounds.read(cx).error.clone();
        let ended = !self.is_running(cx) && record.is_none_or(|s| s.ended.is_some());
        let compare = ended
            .then(|| self.track(cx).and_then(|t| t.compare(&self.round)))
            .flatten();
        let live = self.live.as_ref().map(|(p, ..)| p.clone());
        let record_actions = record.and_then(|state| {
            let edit = (!self.read_only).then_some(&self.scope);
            super::super::live::record_actions(
                [&self.repo, &self.task, &self.round],
                state,
                live.is_some(),
                edit,
            )
        });
        let troubled = run.participants.iter().filter(|_| live.is_none());
        let troubled = troubled.filter(|p| p.degraded || !p.cause.is_empty());
        let troubled = troubled.enumerate().map(|(i, p)| {
            let (tone, word) = participant_dot(p);
            let label = participant_label(p);
            list_row(("council.participant", i), mode_name(&p.name))
                .says(label.clone())
                .tip(label)
                .leading(kit::controls::dot(tone, word))
                .aside(p.cause.clone())
        });
        let outcome = (self.mode == FINDINGS)
            .then(|| record.and_then(|s| super::super::outcome::render(s, run)))
            .flatten();
        let parts = column()
            .gap(space::SM)
            .children(error.map(|e| banner("council.stale", e).tone(Tone::Bad)))
            .children(live.as_ref().map(|p| super::super::live::header(p, cx)))
            .children(record_actions)
            .children(compare.map(|c| {
                div()
                    .id("council.compare")
                    .test_support()
                    .aria_label(c.clone())
                    .px(space::SM)
                    .child(tiny(c).dim().wraps())
            }))
            .children(live.as_ref().map(|p| {
                let view = cx.entity();
                let fold = move |folded, _: &mut Window, cx: &mut App| {
                    view.update(cx, |v, cx| {
                        v.who_folded = Some(folded);
                        cx.notify();
                    });
                };
                super::super::live::participants(p, self.who_folded, fold, cx)
            }))
            .child(column().gap_0().children(troubled))
            .children(
                run.warnings
                    .iter()
                    .filter(|w| match w {
                        // A live round says it in its header, beside Go on.
                        Warning::Paused(_) => live.is_none(),
                        Warning::Note(_) => false,
                        Warning::Other(_) => true,
                    })
                    .map(|w| {
                        div()
                            .px(space::SM)
                            .child(tiny(w.to_string()).tone(Tone::Waits).wraps())
                    }),
            )
            .children(outcome);
        parts.pb(space::SM).into_any_element()
    }

    fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(run) = self.run(cx) else {
            let rounds = self.rounds.read(cx);
            let Some(error) = rounds.error.clone() else {
                return empty(match rounds.loading() {
                    true => "Loading the round…",
                    false => "This round is not here any more.",
                })
                .into_any_element();
            };
            let retry = button("council.retry.load", "Retry")
                .on_click(cx.listener(|v, _, _, cx| v.rounds.refresh(cx)));
            return empty(error).button(retry).into_any_element();
        };
        let record = self.record(cx).cloned();
        if self.selected.is_none()
            && (!self.folded || self.beside(cx).is_some())
            && self.mode == FINDINGS
            && let Some(f) = self.visible_findings(&run, cx).first()
        {
            self.select(f, cx);
            self.bring = false;
        }
        let head = self.head(&run, record.as_ref(), cx);
        let about = self.about(&run, record.as_ref(), cx);
        let chart = match self.mode {
            FLOW => Some(super::super::flow::render(&run, self.flow_selection, cx)),
            TIMELINE => Some(super::super::timeline::render(
                &run,
                self.timeline_events,
                cx,
            )),
            _ => None,
        };
        let body = match self.shows_findings(cx) {
            true => self.findings(&run, about, cx),
            false => {
                scroll("council.scroll", column().child(about).children(chart)).into_any_element()
            }
        };
        column()
            .size_full()
            .min_h_0()
            .gap(space::XS)
            .child(head)
            .child(
                div()
                    .id("council.content")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(body),
            )
            .into_any_element()
    }
}

impl Render for RunView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.read_only {
            let run = live::find_in(self.scope.id(), cx, &self.repo, &self.task, &self.round);
            if run.as_ref() != self.live.as_ref().map(|(p, ..)| p) {
                self.live = run.map(|p| Self::attach_live(p, cx));
            }
            let of = [&*self.repo, &*self.task, &*self.round];
            let ended = self.record(cx).is_some_and(|s| s.ended.is_some());
            let waits = kernel::waiting::Waiting::get(cx).has_council(
                self.scope.id(),
                &self.repo,
                &self.task,
                &self.round,
            );
            if !ended || !waits {
                self.read = false;
            } else if !self.read && self.scope.is_connected() && window.is_window_active() {
                super::super::read(&self.scope, of, cx);
                self.read = true;
            }
        }
        self.sync_selection(cx);
        let room = self.width - self.beside(cx).unwrap_or_default();
        let split = room >= width::letters(SPLIT);
        self.patch.update(cx, |p, cx| p.split(split, cx));
        let body = self.body(cx);
        let view = cx.entity();
        column()
            .id("council.run")
            .test_support()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .gap_0()
            .px(space::XS)
            .on_prepaint(move |bounds, _, cx| {
                if view.read(cx).width != bounds.size.width {
                    let view = view.clone();
                    cx.defer(move |cx| {
                        view.update(cx, |v, cx| {
                            v.width = bounds.size.width;
                            cx.notify();
                        })
                    });
                }
            })
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn participant_dot_pairs_tone_and_label() {
        let failed = Participant {
            degraded: true,
            cause: "timed out".into(),
            ..Participant::default()
        };
        let noted = Participant {
            degraded: false,
            cause: "retried once".into(),
            ..Participant::default()
        };
        assert_eq!(participant_dot(&failed), (Tone::Bad, "Failed"));
        assert_eq!(participant_dot(&noted), (Tone::Dim, "Note"));
    }
}
