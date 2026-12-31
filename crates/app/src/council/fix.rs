//! A finding's Fix on its card: the brief to see and edit first, the Fix's commits and re-check,
//! Take it once the re-check passed, and Throw away; on an untrusted subject, the two offers.

mod view;

use detached_core::council::record::{self, State};
use detached_core::council::run::Preview;
use gpui_kit::{FocusHandle, Focusable, Task};
use kernel::calls::{FindingRef, FixAction, Scope};
use kernel::council::fixes::{self, Phase};
use kernel::council::live;
use kit::controls::AreaState;

use super::*;

/// What stands in place of Take it where the branch belongs to a merge request.
pub(crate) const KEPT: &str = "Its branch is kept for you to push.";

pub(crate) fn take_it(id: impl Into<ElementId>) -> Button {
    button(id, "Take it").main()
}

pub(crate) fn throw_away(
    id: impl Into<ElementId>,
    branch: &str,
    act: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Button {
    let says =
        format!("Its worktree goes with what is not committed in it. The branch {branch} stays.");
    asks_first(id, "Throw away", ["Throw away this fix?".into(), says], act)
}

pub(crate) fn act_on_fix(scope: &Scope, finding: FindingRef, action: FixAction, cx: &mut App) {
    let route = super::live::current_route(scope, cx);
    super::live::report(route.fix_action(cx, finding, action), cx);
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

pub(super) struct FixCard {
    scope: Scope,
    _fixes: Subscription,
    _councils: Subscription,
    repo: String,
    task: String,
    round: String,
    finding: String,
    rounds: Interest<Rounds>,
    text: Option<Entity<AreaState>>,
    /// The brief is open to be changed.
    edits: bool,
    preview: Option<Preview>,
    error: Option<(Step, String)>,
    focus: FocusHandle,
    /// Gets the keyboard back when the form closes.
    back: FocusHandle,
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
        back: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        FixCard {
            rounds: Interest::view(rounds, cx),
            scope,
            _fixes: fixes::observe_runs(cx),
            _councils: live::observe_runs(cx),
            repo: repo.into(),
            task: task.into(),
            round: round.into(),
            finding: finding.into(),
            text: None,
            edits: false,
            preview: None,
            error: None,
            focus: cx.focus_handle().tab_stop(true),
            back,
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

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request(Step::Preview, true, window, cx);
    }

    fn request(&mut self, step: Step, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let route = super::live::current_route(&self.scope, cx);
        let ids = self.ids().into();
        let task = match step {
            Step::Preview => {
                self.preview = None;
                if !self.edits {
                    self.text = None;
                }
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
        if focus {
            window.focus(&self.focus, cx);
        }
        cx.notify();
        self._tasks.retain(|t| !t.is_ready());
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |v, window, cx| {
                v.pending = None;
                match result {
                    Ok(Some((pv, brief))) => {
                        let text = v.text.get_or_insert_with(|| {
                            cx.new(|cx| {
                                AreaState::new(window, cx)
                                    .auto_grow(4, 14)
                                    .default_value(brief)
                            })
                        });
                        if v.edits && v.focus.is_focused(window) {
                            window.focus(&text.read(cx).focus_handle(cx), cx);
                        }
                        v.preview = Some(pv);
                    }
                    Ok(None) => match step {
                        Step::Accept => v.request(Step::Preview, false, window, cx),
                        Step::Start => {
                            (v.text, v.edits) = (None, false);
                            v.preview = None;
                            if v.focus.is_focused(window) {
                                window.focus(&v.back, cx);
                            }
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
        if !self.edits {
            self.text = None;
        }
        window.focus(&self.back, cx);
        cx.notify();
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = &self.text {
            self.edits = true;
            window.focus(&text.read(cx).focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn act(&self, action: FixAction, cx: &mut App) {
        act_on_fix(&self.scope, self.ids().into(), action, cx);
    }
}
