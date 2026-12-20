//! A finding's Fix on its card: the brief to see and edit first, the Fix's commits and re-check,
//! Merge once the re-check passed, and Discard; on an untrusted subject, the two offers instead.

use detached_core::council::record::{self, State};
use detached_core::council::run::Preview;
use gpui_kit::component::input::Escape;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::{AnyElement, ClickEvent, FocusHandle, Focusable, KeyDownEvent, Role, Task};
use kernel::calls::{FixAction, Scope};
use kernel::council::fixes::{self, Phase};
use kernel::council::live;
use kernel::doc::Location;

use super::*;
use ui::key_hints::HintClick;

#[derive(Clone, Copy, PartialEq)]
enum Sure {
    Merge,
    Discard,
}

#[derive(Clone, Copy)]
enum Step {
    Preview,
    Accept,
    Start,
}

/// Whether the finding takes a Fix now: verified, its subject trusted or not readable, and no Fix
/// of it making, working or kept.
pub(super) fn fixable(
    scope: &Scope,
    ids: [&str; 4],
    s: &State,
    task: Option<&kernel::council::Task>,
    cx: &App,
) -> bool {
    let phase = fixes::find_in(scope.id(), &ids.into(), cx).map(|f| f.read(cx).phase.clone());
    let kept = s.fixes.get(ids[3]).is_some_and(|f| !f.discarded);
    !kept
        && !matches!(phase, Some(Phase::Making | Phase::Working))
        && s.found(ids[3]).is_some_and(record::verified)
        && task.is_some_and(|k| k.unread.is_some() || k.trusted)
}

/// A card on the detail: `success` ringed once `ready`.
fn card(ready: bool, cx: &App) -> gpui_kit::Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_col()
        .gap(GAP)
        .p(space::LG)
        .rounded(theme::radius::FIELD)
        .bg(t.header_bg)
        .border_1()
        .border_color(if ready { t.success } else { t.header_bg })
}

pub(super) struct FixCard {
    scope: Scope,
    _fixes: Subscription,
    repo: String,
    task: String,
    round: String,
    finding: String,
    rounds: Interest<Rounds>,
    text: Option<Entity<TextareaState>>,
    preview: Option<Preview>,
    error: Option<(Step, String)>,
    focus: FocusHandle,
    pub(super) trigger: FocusHandle,
    pub(super) row_trigger: FocusHandle,
    return_focus: Option<FocusHandle>,
    /// The action waiting for its confirm.
    confirm: Option<Sure>,
    pending: Option<Step>,
    /// The live Fix it redraws with.
    watched: Option<(Entity<fixes::Fix>, Subscription)>,
    _tasks: Vec<Task<()>>,
}

impl FixCard {
    pub fn new(
        scope: Scope,
        [repo, task, round, finding]: [&str; 4],
        rounds: Entity<kernel::resource::Resource<Rounds>>,
        cx: &mut Context<Self>,
    ) -> Self {
        FixCard {
            rounds: Interest::view(rounds, cx),
            scope,
            _fixes: fixes::observe_runs(cx),
            repo: repo.into(),
            task: task.into(),
            round: round.into(),
            finding: finding.into(),
            text: None,
            preview: None,
            error: None,
            focus: cx.focus_handle().tab_stop(true),
            trigger: cx.focus_handle().tab_stop(true),
            row_trigger: cx.focus_handle().tab_stop(true),
            return_focus: None,
            confirm: None,
            pending: None,
            watched: None,
            _tasks: vec![],
        }
    }

    fn ids(&self) -> [&str; 4] {
        [&self.repo, &self.task, &self.round, &self.finding]
    }

    fn record(&self, cx: &App) -> Option<State> {
        if let Some(p) = live::find_in(self.scope.id(), cx, &self.repo, &self.task, &self.round) {
            return Some(p.read(cx).state.clone());
        }
        let rounds = self.rounds.read(cx).value.as_ref()?;
        rounds
            .records
            .get(&(self.task.clone(), self.round.clone()))
            .cloned()
    }

    pub fn idle(&self) -> bool {
        self.preview.is_none() && self.error.is_none() && self.pending.is_none()
    }

    pub fn open(&mut self, from_row: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.return_focus = Some(
            if from_row {
                &self.row_trigger
            } else {
                &self.trigger
            }
            .clone(),
        );
        self.request(Step::Preview, window, cx);
    }

    fn request(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let route = super::live::current_route(&self.scope, cx);
        let ids = self.ids().into();
        let task = match step {
            Step::Preview => {
                self.preview = None;
                let task = route.preview_fix(cx, ids);
                cx.spawn(async move |_, _| task.await.map(Some))
            }
            Step::Accept | Step::Start => {
                let Some(pv) = self.preview.clone().filter(|pv| pv.trust.trusted) else {
                    return;
                };
                let task = match step {
                    Step::Accept => route.accept_council(cx, pv),
                    Step::Start if pv.accepted => {
                        let Some(text) = &self.text else { return };
                        route.fix_action(
                            cx,
                            ids,
                            FixAction::Start {
                                preview: Box::new(pv),
                                brief: text.read(cx).value().to_string(),
                            },
                        )
                    }
                    _ => return,
                };
                cx.spawn(async move |_, _| task.await.map(|()| None))
            }
        };
        self.error = None;
        self.pending = Some(step);
        window.focus(&self.focus, cx);
        cx.notify();
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |v, window, cx| {
                v.pending = None;
                match result {
                    Ok(Some((pv, brief))) => {
                        let text = v.text.get_or_insert_with(|| {
                            let text = cx.new(|cx| TextareaState::new(window, cx).rows(4));
                            text.update(cx, |t, cx| t.set_value(brief, window, cx));
                            text
                        });
                        if v.focus.is_focused(window) {
                            window.focus(&text.read(cx).focus_handle(cx), cx);
                        }
                        v.preview = Some(pv);
                    }
                    Ok(None) => match step {
                        Step::Accept => v.request(Step::Preview, window, cx),
                        Step::Start => {
                            v.text = None;
                            v.preview = None;
                            v.return_focus = None;
                        }
                        Step::Preview => {}
                    },
                    Err(e) => v.error = Some((step, e.to_string())),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.preview = None;
        self.error = None;
        self.text = None;
        if let Some(trigger) = self.return_focus.take() {
            window.defer(cx, move |window, cx| window.focus(&trigger, cx));
        }
        cx.notify();
    }

    fn act(&self, action: FixAction, cx: &App) {
        let t =
            super::live::current_route(&self.scope, cx).fix_action(cx, self.ids().into(), action);
        kernel::spawn(cx, async move |cx| {
            let r = t.await;
            cx.update(|cx| {
                if let Err(e) = r {
                    let a = kernel::activity::Activity::global(cx);
                    a.update(cx, |a, cx| a.say(e.to_string(), true, cx));
                }
            });
        })
        .detach();
    }

    fn untrusted_note(&self, cx: &App) -> AnyElement {
        div()
            .id("council.fix.untrusted")
            .test_support()
            .text_color(theme(cx).muted)
            .child("Untrusted subject: no Fix")
            .into_any_element()
    }

    fn untrusted_actions(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let rounds = self.rounds.read(cx).value.as_ref();
        let marked = rounds
            .and_then(|r| r.tasks.get(&self.task))
            .is_some_and(|t| t.marked);
        let Some(f) = self
            .record(cx)
            .and_then(|s| s.found(&self.finding).cloned())
        else {
            return Vec::new();
        };
        let at = Location {
            repo: self.repo.clone(),
            rev: None,
            path: f.finding.file.clone(),
            line: Some(f.finding.line),
            doc: None,
        };
        let max = theme::control::action_button_max();
        let mut actions = Vec::new();
        if !marked {
            actions.push(
                ui::button_capped("council.fix.mark", "Mark the repo trusted", max, cx)
                    .test_support()
                    .on_hint_click(cx.listener(move |v, _, _, cx| {
                        v.act(FixAction::Trust, cx);
                    }))
                    .into_any_element(),
            );
        }
        actions.push(
            ui::button_capped("council.fix.yourself", "Fix it yourself", max, cx)
                .test_support()
                .on_hint_click(move |_, _, cx| {
                    let doc = Doc::File(at.clone());
                    Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
                })
                .into_any_element(),
        );
        actions
    }

    /// The two offers on an untrusted subject.
    fn untrusted(&self, cx: &Context<Self>) -> AnyElement {
        let actions = self.untrusted_actions(cx);
        if actions.is_empty() {
            return div().into_any_element();
        }
        div()
            .flex()
            .flex_wrap()
            .gap(GAP)
            .items_center()
            .child(self.untrusted_note(cx))
            .children(actions)
            .into_any_element()
    }

    /// The brief to edit, the trust at the head, and Start once its settings are accepted.
    fn form(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        if self.idle() {
            return None;
        }
        let shell = |body: gpui_kit::Div, footer: Option<AnyElement>| {
            div()
                .id("council.fix.form")
                .test_support()
                .track_focus(&self.focus)
                .capture_action(cx.listener(|v, _: &Escape, window, cx| {
                    if v.pending.is_none() {
                        v.close(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_key_down(cx.listener(|v, key: &KeyDownEvent, window, cx| {
                    if key.keystroke.key == "escape" && v.pending.is_none() {
                        v.close(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .flex()
                .flex_1()
                .flex_col()
                .min_h_0()
                .max_h_full()
                .overflow_hidden()
                .rounded(theme::radius::FIELD)
                .bg(t.header_bg)
                .border_1()
                .border_color(t.header_bg)
                .child(ui::pinned(body, footer, cx))
                .into_any_element()
        };
        let mut body = div().flex().flex_col().gap(GAP).p(space::LG);
        if let Some(text) = &self.text {
            body = body
                .child(
                    div()
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("The Fix's brief"),
                )
                .child(
                    div()
                        .id("council.fix.brief")
                        .test_support()
                        .aria_label(text.read(cx).value())
                        .child(
                            Textarea::new(text)
                                .disabled(self.pending.is_some())
                                .font_family(theme::mono(cx))
                                .text_size(text::small()),
                        ),
                );
        }
        if let Some(step) = self.pending {
            return Some(shell(
                body.child(match step {
                    Step::Preview => "Loading the Fix's brief…",
                    Step::Accept => "Accepting the Fix's settings…",
                    Step::Start => "Making the Fix's worktree…",
                }),
                None,
            ));
        }
        let max = theme::control::action_button_max();
        let footer_row = || {
            div()
                .flex()
                .items_center()
                .justify_end()
                .min_w_0()
                .gap(space::XS)
                .px(space::SM)
                .py(space::XS)
        };
        let cancel = ui::button_capped(
            "council.fix.cancel",
            if self.error.is_some() {
                "Close"
            } else {
                "Cancel"
            },
            max,
            cx,
        )
        .test_support()
        .on_hint_click(cx.listener(|v, _, window, cx| v.close(window, cx)));
        if let Some((step, error)) = &self.error {
            let step = *step;
            let footer = footer_row()
                .child(
                    ui::primary_button_capped("council.fix.retry", "Retry", max, cx)
                        .test_support()
                        .on_hint_click(
                            cx.listener(move |v, _, window, cx| v.request(step, window, cx)),
                        ),
                )
                .child(cancel)
                .into_any_element();
            return Some(shell(
                body.child(div().text_color(t.error).child(error.clone())),
                Some(footer),
            ));
        }
        let pv = self.preview.as_ref()?;
        if !pv.trust.trusted {
            return Some(shell(
                body.child(self.untrusted_note(cx)),
                Some(
                    footer_row()
                        .children(self.untrusted_actions(cx))
                        .child(cancel)
                        .into_any_element(),
                ),
            ));
        }
        let branch = &pv.subject.branch;
        let lands = match pv.subject.remote {
            true => format!(
                "It runs in its own worktree, on a branch kept for you to push to {branch}."
            ),
            false => format!("It runs in its own worktree and reaches {branch} only on Merge."),
        };
        body = body.child(
            div()
                .text_size(text::small())
                .text_color(t.muted)
                .child(lands),
        );
        let mut row = footer_row();
        if !pv.accepted {
            body = body
                .child(
                    div()
                        .text_color(t.warning)
                        .child("Its agent settings are not accepted:"),
                )
                .children(
                    pv.items
                        .iter()
                        .map(|i| div().text_size(text::small()).child(i.clone())),
                );
            row = row.child(
                ui::button_capped("council.fix.accept", "Accept these settings", max, cx)
                    .test_support()
                    .on_hint_click(
                        cx.listener(|v, _, window, cx| v.request(Step::Accept, window, cx)),
                    ),
            );
        } else {
            row = row.child(
                ui::primary_button_capped("council.fix.start", "Start the Fix", max, cx)
                    .test_support()
                    .on_hint_click(
                        cx.listener(|v, _, window, cx| v.request(Step::Start, window, cx)),
                    ),
            );
        }
        Some(shell(body, Some(row.child(cancel).into_any_element())))
    }
}

impl Render for FixCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let live_fix = fixes::find_in(self.scope.id(), &self.ids().into(), cx);
        if let Some(f) = &live_fix
            && self.watched.as_ref().is_none_or(|w| w.0 != *f)
        {
            self.watched = Some((f.clone(), cx.observe(f, |_, _, cx| cx.notify())));
        }
        let out = div()
            .id("council.fix.card")
            .test_support()
            .flex()
            .flex_col()
            .gap(GAP);
        let Some(s) = self.record(cx) else {
            return out;
        };
        let rounds = self.rounds.read(cx).value.as_ref();
        let task = rounds.and_then(|r| r.tasks.get(&self.task));
        let state = task.and_then(|k| k.fixing.get(&(self.round.clone(), self.finding.clone())));
        let fixing = s.fixes.get(&self.finding).filter(|f| !f.discarded);
        let phase = live_fix.as_ref().map(|f| f.read(cx).phase.clone());
        let busy = matches!(phase, Some(Phase::Making | Phase::Working));
        let Some(fixing) = fixing else {
            let mut out = out;
            if let Some(Phase::Failed(e)) = &phase
                && self.error.is_none()
            {
                let e = format!("The Fix failed: {e}");
                out = out.child(
                    div()
                        .id("council.fix.state")
                        .test_support()
                        .aria_label(e.clone())
                        .text_color(t.error)
                        .child(e),
                );
            }
            if let Some(form) = self.form(cx) {
                return out
                    .flex_1()
                    .min_h_0()
                    .max_h_full()
                    .overflow_hidden()
                    .child(form);
            }
            if busy {
                return out.child(
                    card(false, cx)
                        .flex_row()
                        .items_center()
                        .child(ui::spinner(t.accent))
                        .child("Making the Fix's worktree…"),
                );
            }
            if !s.found(&self.finding).is_some_and(record::verified) {
                return out;
            }
            if let Some(why) = task.and_then(|k| k.unread.clone()) {
                out = out.child(
                    div()
                        .id("council.fix.unread")
                        .test_support()
                        .aria_label(why.clone())
                        .text_color(t.warning)
                        .child(why),
                );
            } else if !task.is_some_and(|k| k.trusted) {
                return out.child(self.untrusted(cx));
            }
            return out;
        };
        let check = state.and_then(|s| s.check.as_ref());
        let council =
            check.and_then(|c| live::find_in(self.scope.id(), cx, &self.repo, &c.task, &c.run));
        let failed = council.as_ref().and_then(|p| match &p.read(cx).phase {
            live::Phase::Failed(e) => Some(e.clone()),
            _ => None,
        });
        let going =
            check.is_some_and(|c| c.passed.is_none() && failed.is_none() && council.is_some());
        let checking = going || matches!((&phase, check), (Some(Phase::Checking), None));
        let commits = state.map_or(&[][..], |s| &s.commits[..]);
        let passed = check.is_some_and(|c| c.passed == Some(true));
        let found = check
            .and_then(|c| {
                let runs = &rounds?.runs;
                runs.iter().find(|r| r.task == c.task && r.round == c.run)
            })
            .map_or(0, |r| r.findings.len());
        let (said, ink) = match (&phase, check) {
            (Some(Phase::Working), _) => ("working".to_string(), t.muted),
            (Some(Phase::Making), _) => ("making its worktree".into(), t.muted),
            (Some(Phase::Failed(e)), _) => (e.clone(), t.error),
            _ if let Some(e) = &failed => (format!("the re-check could not start: {e}"), t.error),
            _ if checking => ("re-check running…".into(), t.muted),
            _ if passed => ("re-check passed: fix ready".into(), t.success),
            (_, Some(c)) if c.passed == Some(false) => match found {
                0 => ("the re-check did not pass".into(), t.error),
                1 => ("re-check failed: 1 finding".into(), t.error),
                n => (format!("re-check failed: {n} findings"), t.error),
            },
            (_, Some(c)) if c.recorded => ("the re-check was interrupted".into(), t.warning),
            (_, Some(_)) => ("the re-check did not start".into(), t.warning),
            (Some(Phase::Ended(why)), None) => (why.clone(), t.muted),
            _ if commits.is_empty() => ("no commits".into(), t.muted),
            _ => ("not re-checked".into(), t.muted),
        };
        let merged = if fixing.merged { " · merged" } else { "" };
        let label = format!("Fix on {}: {said}{merged}", fixing.branch);
        let head = div()
            .id("council.fix.state")
            .test_support()
            .aria_label(label)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .when(busy || checking, |d| d.child(ui::spinner(t.accent)))
            .when(!busy && !checking && (passed || fixing.merged), |d| {
                d.child(
                    div()
                        .text_color(t.success)
                        .child(ui::Icon::Check.size(ui::theme::control::ICON)),
                )
            })
            .child("Fix on")
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(theme::mono(cx))
                    .text_size(text::small())
                    .child(fixing.branch.clone()),
            )
            .child(div().text_color(ink).child(format!("· {said}{merged}")));
        let mut out_card = card(passed, cx).child(head);
        out_card = out_card.children(commits.iter().enumerate().map(|(i, [sha, _, subject])| {
            let line = format!("{} {subject}", &sha[..sha.len().min(8)]);
            let (repo, sha) = (self.repo.clone(), sha.clone());
            div()
                .id(("council.fix.commit", i))
                .test_support()
                .role(Role::Button)
                .aria_label(line.clone())
                .tab_index(0)
                .cursor_pointer()
                .rounded(theme::radius::ITEM)
                .px(space::XS)
                .py(space::XXS)
                .text_size(text::small())
                .text_color(t.muted)
                .font_family(theme::mono(cx))
                .truncate()
                .hover(|s| s.bg(t.hover).text_color(t.fg))
                .on_hint_click(move |_, window, cx| {
                    crate::history::open_commit(&repo, &sha, window, cx);
                })
                .child(line)
        }));
        if let Some(hooks) = state.map(|s| &s.hooks).filter(|h| !h.is_empty()) {
            out_card = out_card
                .child(
                    div()
                        .id("council.fix.hooks")
                        .test_support()
                        .aria_label(hooks.clone())
                        .text_color(t.warning)
                        .child("It changes hook files, which the merge does not run:"),
                )
                .child(
                    div()
                        .text_size(text::small())
                        .font_family(theme::mono(cx))
                        .child(hooks.clone()),
                );
        }
        let ask = |sure: Option<Sure>| {
            cx.listener(move |v: &mut Self, _: &ClickEvent, _, cx| {
                v.confirm = sure;
                cx.notify();
            })
        };
        let mut row = div().flex().flex_wrap().gap(space::SM).items_center();
        let subject = s.started.as_ref().map(|s| s.subject.clone());
        let subject = subject.filter(|_| !busy && !checking && !commits.is_empty());
        let local = subject.as_ref().is_some_and(|s| !s.remote) && !fixing.merged;
        let merge = {
            let branch = fixing.branch.clone();
            let head = commits.first().map(|c| c[0].clone());
            move |v: &mut Self, force: bool, cx: &mut Context<Self>| {
                if let Some(head) = &head {
                    v.confirm = None;
                    v.act(
                        FixAction::Merge {
                            branch: branch.clone(),
                            head: head.clone(),
                            force,
                        },
                        cx,
                    );
                    cx.notify();
                }
            }
        };
        if local && passed {
            let merge = merge.clone();
            row = row.child(
                ui::primary_button("council.fix.merge", "Merge", cx)
                    .test_support()
                    .on_hint_click(cx.listener(move |v, _, _, cx| merge(v, false, cx))),
            );
        }
        if subject.as_ref().is_some_and(|s| s.remote) {
            row = row.child(
                div()
                    .id("council.fix.kept")
                    .test_support()
                    .text_color(t.muted)
                    .child(format!("{} is kept for you to push", fixing.branch)),
            );
        }
        if let Some(c) = check.filter(|c| c.recorded || council.is_some()) {
            let doc = Doc::Council {
                repo: self.repo.clone(),
                task: c.task.clone(),
                round: c.run.clone(),
            };
            row = row.child(
                ui::button("council.fix.open", "Open the re-check", cx)
                    .test_support()
                    .on_hint_click(move |_, _, cx| {
                        Workspace::global(cx).update(cx, |w, cx| w.show(doc.clone(), cx))
                    }),
            );
        }
        let settled = !checking && !passed && !matches!(phase, Some(Phase::Checking));
        if subject.is_some() && settled {
            let branch = fixing.branch.clone();
            let again = if check.is_some() {
                "Re-check again"
            } else {
                "Re-check"
            };
            row = row.child(
                ui::button("council.fix.recheck", again, cx)
                    .test_support()
                    .on_hint_click(cx.listener(move |v, _, _, cx| {
                        v.act(
                            FixAction::Recheck {
                                branch: branch.clone(),
                            },
                            cx,
                        );
                    })),
            );
        }
        if local && settled && check.is_some() {
            row = row.child(match self.confirm == Some(Sure::Merge) {
                true => super::confirm(
                    "council.fix.force",
                    "Merge anyway",
                    ask(None),
                    cx.listener(move |v, _, _, cx| merge(v, true, cx)),
                    cx,
                )
                .into_any_element(),
                false => ui::quiet_button("council.fix.force", "Merge anyway…", cx)
                    .test_support()
                    .on_hint_click(ask(Some(Sure::Merge)))
                    .into_any_element(),
            });
        }
        if !checking {
            let branch = fixing.branch.clone();
            let discard = cx.listener(move |v, _, _, cx| {
                v.confirm = None;
                v.act(
                    FixAction::Discard {
                        branch: branch.clone(),
                    },
                    cx,
                );
                cx.notify();
            });
            row = row.child(match self.confirm == Some(Sure::Discard) {
                true => super::confirm("council.fix.discard", "Discard", ask(None), discard, cx)
                    .into_any_element(),
                false => ui::button("council.fix.discard", "Discard", cx)
                    .test_support()
                    .on_hint_click(ask(Some(Sure::Discard)))
                    .into_any_element(),
            });
        }
        out.child(out_card.child(row))
    }
}
