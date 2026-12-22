//! What can be done with a finding: a Fix, a dismissal with its reason, a deferral.

use super::*;
use detached_core::council::record::Disposition;
use detached_core::council::track;
use gpui_kit::ClipboardItem;
use gpui_kit::component::input::{Enter, Escape};
use kernel::calls::{CouncilAction, CouncilRef};
use ui::key_hints::HintClick;

impl RunView {
    pub(super) fn dispose(
        &mut self,
        id: &str,
        d: Disposition,
        why: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reason.take().is_some() {
            window.focus(&self.findings_focus, cx);
            cx.notify();
        }
        let run = CouncilRef {
            repo: self.repo.clone(),
            task: self.task.clone(),
            run: self.round.clone(),
        };
        let action = CouncilAction::Dispose {
            finding: id.into(),
            disposition: d,
            reason: why,
        };
        let t = super::super::live::current_route(&self.scope, cx).council_action(cx, run, action);
        super::super::live::report(t, cx);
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
            .is_some_and(|s| super::fix::fixable(&self.scope, ids, s, task, cx))
    }

    pub(super) fn open_finding_file(&self, f: &Finding, window: &mut Window, cx: &mut App) {
        if f.file.is_empty() {
            return;
        }
        let doc = Doc::File(kernel::doc::Location {
            repo: self.repo.clone(),
            rev: self
                .read_only
                .then(|| self.range.as_ref().map(|(_, head)| head.clone()))
                .flatten(),
            path: f.file.clone(),
            line: (f.line > 0).then_some(f.line),
            doc: None,
        });
        if self.read_only {
            crate::dock::open_archived(doc, window, cx);
        } else if Workspace::get(cx).scope().id() == self.scope.id() {
            Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
        }
    }

    pub(super) fn open_fix(&mut self, from_row: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.as_deref()
            && self.can_fix(id, cx)
            && let Some((c, _)) = self.fixes.get(id)
        {
            c.update(cx, |c, cx| c.open(from_row, window, cx));
        }
    }

    pub(super) fn ask_reason(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Why dismiss it?"));
        input.update(cx, |s, cx| s.focus(window, cx));
        self.reason = Some((id, input));
        cx.notify();
    }

    pub(super) fn confirm_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, input)) = self.reason.as_ref() {
            let (id, why) = (id.clone(), Some(input.read(cx).value().to_string()));
            self.dispose(&id, Disposition::Dismissed, why, window, cx);
        }
    }

    pub(super) fn cancel_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reason.take().is_some() {
            window.focus(&self.findings_focus, cx);
            cx.notify();
        }
    }

    /// The detail's action bar for a finding of a live run: its mark, then Fix…, Dismiss… with
    /// its reason and Defer, or Reopen.
    pub(super) fn actions(&self, f: &Finding, cx: &Context<Self>) -> Option<AnyElement> {
        let (text, fate) = self.mark(&f.id, cx)?;
        let verified = self.record(cx)?.found(&f.id)?.verdict.is_some();
        let id = f.id.clone();
        let mut row = div()
            .flex()
            .flex_wrap()
            .gap(space::SM)
            .items_center()
            .child(
                div()
                    .id("council.disposition")
                    .test_support()
                    .aria_label(text.clone())
                    .min_w_0()
                    .mr(space::XS)
                    .truncate()
                    .text_size(text::small())
                    .text_color(theme(cx).muted)
                    .child(text),
            );
        if self.read_only {
            return Some(row.into_any_element());
        }
        if self.can_fix(&f.id, cx)
            && let Some((card, _)) = self.fixes.get(&f.id)
        {
            row = row.child(
                ui::primary_button("council.fix", "Fix…", cx)
                    .test_support()
                    .track_focus(&card.read(cx).trigger)
                    .on_hint_click(cx.listener(|v, _, window, cx| v.open_fix(false, window, cx))),
            );
        }
        match fate {
            Fate::Open | Fate::FixReady => {
                let reason = (self.reason.as_ref()).filter(|(r, _)| *r == f.id);
                row = match reason {
                    Some((_, input)) => row
                        .child(
                            div()
                                .w(theme::graph::CHART)
                                .capture_action(cx.listener(|v, _: &Enter, window, cx| {
                                    v.confirm_dismiss(window, cx);
                                    cx.stop_propagation();
                                }))
                                .capture_action(cx.listener(|v, _: &Escape, window, cx| {
                                    v.cancel_dismiss(window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(ui::input(input, cx)),
                        )
                        .child(
                            ui::button("council.dismiss.confirm", "Dismiss", cx)
                                .test_support()
                                .on_hint_click(cx.listener(|v, _, window, cx| {
                                    v.confirm_dismiss(window, cx);
                                })),
                        )
                        .child(
                            ui::quiet_button("council.dismiss.cancel", "Cancel", cx)
                                .test_support()
                                .on_hint_click(cx.listener(|v, _, window, cx| {
                                    v.cancel_dismiss(window, cx);
                                })),
                        ),
                    None => row.child(
                        ui::button("council.dismiss", "Dismiss…", cx)
                            .test_support()
                            .on_hint_click(cx.listener(move |v, _, window, cx| {
                                v.ask_reason(id.clone(), window, cx)
                            })),
                    ),
                };
                if verified {
                    let id = f.id.clone();
                    row = row.child(
                        ui::button("council.defer", "Defer", cx)
                            .test_support()
                            .on_hint_click(cx.listener(move |v, _, window, cx| {
                                v.dispose(&id, Disposition::Deferred, None, window, cx);
                            })),
                    );
                }
            }
            Fate::Dismissed(_) | Fate::Deferred => {
                if matches!(fate, Fate::Deferred) {
                    let text = track::techdebt(f, &self.round);
                    row = row.child(
                        ui::button("council.defer.copy", "Copy TECHDEBT.md row", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                kernel::activity::say("Copied a docs/TECHDEBT.md row", false, cx);
                            }),
                    );
                }
                row = row.child(
                    ui::button("council.reopen", "Reopen", cx)
                        .test_support()
                        .on_hint_click(cx.listener(move |v, _, window, cx| {
                            v.dispose(&id, Disposition::Open, None, window, cx)
                        })),
                );
            }
            Fate::Fixed => {}
        }
        Some(row.into_any_element())
    }
}
