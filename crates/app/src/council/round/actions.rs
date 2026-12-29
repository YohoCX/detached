//! What can be done with a finding: a Fix, a dismissal with its reason, a deferral.

use detached_core::council::record::Disposition;
use detached_core::council::track;
use gpui_kit::ClipboardItem;
use kernel::calls::{CouncilAction, CouncilRef};
use kit::controls::{FieldEvent, button, field};
use kit::input::Escape;

use super::*;

impl RunView {
    fn dispose(
        &mut self,
        id: &str,
        disposition: Disposition,
        reason: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = CouncilRef {
            repo: self.repo.clone(),
            task: self.task.clone(),
            run: self.round.clone(),
        };
        let action = CouncilAction::Dispose {
            finding: id.into(),
            disposition,
            reason,
        };
        let route = super::super::live::current_route(&self.scope, cx);
        let done = route.council_action(cx, run, action);
        let id = id.to_owned();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            _ = this.update_in(cx, |this, window, cx| match done {
                Ok(()) if this.reason.as_ref().is_some_and(|r| r.finding == id) => {
                    this.cancel_dismiss(window, cx);
                }
                Ok(()) => {}
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            });
        })
        .detach();
    }

    /// Whether `id` takes a Fix now, and its card, when selected, is not already on its way.
    pub(super) fn can_fix(&self, id: &str, cx: &App) -> bool {
        if self.read_only {
            return false;
        }
        let idle = self.fixes.get(id).is_none_or(|(c, _)| c.read(cx).idle());
        let task = (self.rounds.read(cx).value.as_ref()).and_then(|r| r.tasks.get(&self.task));
        let ids = [&*self.repo, &self.task, &self.round, id];
        idle && (self.record(cx))
            .is_some_and(|s| super::super::fix::fixable(&self.scope, ids, s, task, cx))
    }

    pub(super) fn open_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.as_deref()
            && self.can_fix(id, cx)
            && let Some((card, _)) = self.fixes.get(id)
        {
            card.update(cx, |card, cx| card.open(window, cx));
        }
    }

    pub(super) fn ask_reason(
        &mut self,
        finding: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let words = cx.new(|cx| FieldState::new(window, cx).placeholder("Why dismiss it?"));
        words.update(cx, |s, cx| s.focus(window, cx));
        let _events = cx.subscribe_in(&words, window, |v, _, e: &FieldEvent, window, cx| {
            if matches!(e, FieldEvent::PressEnter { .. }) {
                v.confirm_dismiss(window, cx);
            }
        });
        self.reason = Some(Reason {
            finding,
            words,
            _events,
        });
        cx.notify();
    }

    fn confirm_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reason) = &self.reason {
            let (id, why) = (reason.finding.clone(), reason.words.read(cx).value());
            let why = Some(why.to_string());
            self.dispose(&id, Disposition::Dismissed, why, window, cx);
        }
    }

    fn cancel_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reason.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Fix it, Dismiss and Defer, or Reopen; the reason of a dismissal while it is written.
    pub(super) fn actions(&self, f: &Finding, cx: &Context<Self>) -> Option<AnyElement> {
        let (_, fate) = self.mark(&f.id, cx).filter(|_| !self.read_only)?;
        if let Some(reason) = self.reason.as_ref().filter(|r| r.finding == f.id) {
            return Some(self.reason_form(&reason.words, cx));
        }
        let set = |to: Disposition| {
            let id = f.id.clone();
            cx.listener(move |v: &mut Self, _: &gpui_kit::ClickEvent, window, cx| {
                v.dispose(&id, to, None, window, cx)
            })
        };
        let acts = row().gap(space::XS);
        let acts = match fate {
            Fate::Open | Fate::FixReady => {
                let verified = self.record(cx)?.found(&f.id)?.verdict.is_some();
                let id = f.id.clone();
                let fix = self.can_fix(&f.id, cx).then(|| {
                    button("council.fix", "Fix it")
                        .main()
                        .on_click(cx.listener(|v, _, window, cx| v.open_fix(window, cx)))
                });
                let dismiss = button("council.dismiss", "Dismiss").on_click(
                    cx.listener(move |v, _, window, cx| v.ask_reason(id.clone(), window, cx)),
                );
                let defer = verified.then(|| {
                    button("council.defer", "Defer")
                        .quiet()
                        .on_click(set(Disposition::Deferred))
                });
                acts.children(fix).child(dismiss).children(defer)
            }
            Fate::Dismissed(_) | Fate::Deferred => {
                let row = matches!(fate, Fate::Deferred).then(|| track::techdebt(f, &self.round));
                let copy = row.map(|text| {
                    button("council.defer.copy", "Copy for TECHDEBT.md")
                        .quiet()
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            kernel::activity::say("Copied a docs/TECHDEBT.md row", false, cx);
                        })
                });
                let reopen = button("council.reopen", "Reopen").on_click(set(Disposition::Open));
                acts.child(reopen).children(copy)
            }
            Fate::Fixed => return None,
        };
        Some(acts.into_any_element())
    }

    fn reason_form(&self, words: &Entity<FieldState>, cx: &Context<Self>) -> AnyElement {
        column()
            .gap(space::SM)
            .capture_action(cx.listener(|v, _: &Escape, window, cx| {
                v.cancel_dismiss(window, cx);
                cx.stop_propagation();
            }))
            .child(field("council.reason", words, "Why it is dismissed"))
            .child(
                row()
                    .gap(space::XS)
                    .child(
                        button("council.dismiss.confirm", "Dismiss")
                            .main()
                            .on_click(
                                cx.listener(|v, _, window, cx| v.confirm_dismiss(window, cx)),
                            ),
                    )
                    .child(
                        button("council.dismiss.cancel", "Cancel")
                            .quiet()
                            .on_click(cx.listener(|v, _, window, cx| v.cancel_dismiss(window, cx))),
                    ),
            )
            .into_any_element()
    }
}
