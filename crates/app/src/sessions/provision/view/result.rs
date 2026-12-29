//! How the worktrees of a mission came out, and what can be done where one did not.

use detached_core::said::Step;
use detached_core::sessions::{Member, MemberState, Stage, Workset};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Context, Div, Entity, ParentElement, Styled, Window};
use kernel::calls::{RunWorkset, Scope};
use kernel::doc::Doc;
use kernel::workset::Change;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{code, column, row, spinner_in, tiny};
use kit::controls::{Button, FieldState, button, dot};
use kit::patterns::{ListRow, list_row, named};
use kit::tokens::{ICON_SMALL, space};

use super::super::{Sheet, drop_members_now};
use super::{progress, quiet, warning};
use crate::sessions::away::archive_now;
use crate::settings;

fn whole(m: &Member) -> bool {
    m.state.usable() && m.stage == Stage::Ready
}

impl Sheet {
    pub(super) fn outcome(&self, scope: &Scope, set: &Workset, cx: &Context<Self>) -> Div {
        let (all, there) = (
            set.members.len(),
            set.members.iter().filter(|m| m.state.usable()).count(),
        );
        let says = match set.members.iter().all(whole) {
            true => Some(format!("{} is ready.", set.name)),
            false => {
                (there < all).then(|| format!("{there} of {all} repositories have worktrees."))
            }
        };
        let members = set.members.iter().enumerate();
        column()
            .gap(space::MD)
            .children(says.filter(|_| !self.busy).map(quiet))
            .children(members.map(|(i, m)| self.member(i, m, scope, set, cx)))
    }

    /// For a mission that has no worktrees where it should.
    pub(super) fn archive_button(
        &self,
        scope: &Scope,
        set: &Workset,
        cx: &Context<Self>,
    ) -> Option<Button> {
        let whole = set.archived.is_some() || set.members.iter().all(|m| m.state.usable());
        let (scope, set) = (scope.clone(), set.clone());
        (!whole).then(|| {
            button("sessions.result.archive", "Archive the mission")
                .disabled(self.busy)
                .on_click(cx.listener(move |s, _, window, cx| {
                    s.close(cx);
                    archive_now(scope.clone(), set.clone(), window, cx);
                }))
        })
    }

    fn member(
        &self,
        i: usize,
        m: &Member,
        scope: &Scope,
        set: &Workset,
        cx: &Context<Self>,
    ) -> Div {
        let op = self.current_op(cx).filter(|op| op.repo == m.repo);
        let steps = m.steps.iter().map(|step| {
            let tone = match step {
                Step::FetchFailed(_) => Tone::Waits,
                Step::Other(_) => Tone::Dim,
            };
            tiny(step.to_string()).tone(tone).wraps()
        });
        let error = m.error.as_deref().map(|e| {
            let (words, log) = e.split_once('\n').unwrap_or((e, ""));
            let log = (!log.trim().is_empty()).then(|| code(log.to_owned()).dim().wraps());
            column()
                .w_full()
                .child(warning(("sessions.result.error", i), words.to_owned()))
                .children(log)
        });
        let state = self.state(i, m, op.is_some(), scope, cx);
        let acts = (!self.busy && !whole(m)).then(|| self.repair(i, m, scope, set, cx));
        let below = column()
            .pl(space::SM + ICON_SMALL + space::ROW)
            .items_start()
            .gap(space::XS)
            .children(steps)
            .children(op.map(progress));
        column()
            .gap(space::XS)
            .child(state)
            .child(below.children(error).children(acts))
    }

    fn state(
        &self,
        i: usize,
        m: &Member,
        runs: bool,
        scope: &Scope,
        cx: &Context<Self>,
    ) -> ListRow {
        let name = Workspace::get(cx).name_of_in(scope.id(), &m.repo);
        let label = match &m.branch {
            Some(branch) => format!("{name} · {branch}"),
            None => name.to_owned(),
        };
        let line = list_row(("sessions.result.repo", i), label)
            .aside(m.state.label().to_lowercase())
            .tip(m.path.clone());
        match (runs, whole(m), m.error.is_some()) {
            (true, ..) => line.leading(spinner_in(ICON_SMALL, Tone::Runs.color(cx))),
            (_, true, _) => line.leading(dot(Tone::Good, "Ready")),
            (.., true) => line.leading(dot(Tone::Bad, "Failed")),
            _ => line.leading(dot(Tone::Dim, "Not yet")),
        }
    }

    fn repair(
        &self,
        i: usize,
        m: &Member,
        scope: &Scope,
        set: &Workset,
        cx: &Context<Self>,
    ) -> Div {
        let input = self
            .retries
            .get(&m.repo)
            .filter(|_| m.stage == Stage::Pending);
        let other =
            input.map(|input| named(("sessions.retry.branch", i), "Another branch name", input));
        // Nothing is to be made for these: the worktree is there, or belongs to another.
        let made = matches!(m.state, MemberState::Conflict | MemberState::Unavailable);
        let retry = (!made).then(|| self.retry(i, m, input.cloned(), scope, set, cx));
        let acts = row().flex_wrap().gap(space::SM).children(retry);
        let acts = match m.state.usable() {
            true => acts
                .when(scope.id().is_local(), |d| {
                    d.child(terminal(i, m, scope, set, cx))
                })
                .child(remove(i, m, scope, set, cx)),
            false if set.archived.is_none() || m.state.is_gone() => {
                acts.child(drop_out(i, m, scope, set, cx))
            }
            false => acts,
        };
        column().w_full().children(other).child(acts)
    }

    fn retry(
        &self,
        i: usize,
        m: &Member,
        input: Option<Entity<FieldState>>,
        scope: &Scope,
        set: &Workset,
        cx: &Context<Self>,
    ) -> Button {
        let label = match m.stage {
            Stage::Install => "Retry install",
            Stage::Copy | Stage::Adding => "Retry copy",
            Stage::Pending => "Create",
            _ => "Create it again",
        };
        let (scope, id, repo) = (scope.clone(), set.id.clone(), m.repo.clone());
        let again = move |s: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let branch = input
                .as_ref()
                .map(|input| input.read(cx).value().to_string());
            let run = RunWorkset::Change {
                id: id.clone(),
                repos: vec![repo.clone()],
                action: Change::Provision(branch),
            };
            s.run(scope.clone(), run, window, cx);
        };
        button(("sessions.retry", i), label)
            .on_click(cx.listener(move |s, _, window, cx| again(s, window, cx)))
    }
}

fn terminal(i: usize, m: &Member, scope: &Scope, set: &Workset, cx: &Context<Sheet>) -> Button {
    let (path, scope, id) = (m.path.clone(), scope.clone(), set.id.clone());
    button(("sessions.term", i), "Terminal there")
        .quiet()
        .on_click(cx.listener(move |s, _, _, cx| {
            s.close(cx);
            let (scope, doc) = (scope.id().clone(), Doc::terminal(0, path.clone()));
            Workspace::global(cx).update(cx, |w, cx| {
                w.show_in_scope(scope, id.clone(), doc, false, cx);
            });
        }))
}

fn remove(i: usize, m: &Member, scope: &Scope, set: &Workset, cx: &Context<Sheet>) -> Button {
    let (scope, set, repo) = (scope.clone(), set.clone(), m.repo.clone());
    button(("sessions.removeFailed", i), "Remove this worktree")
        .bad()
        .on_click(cx.listener(move |s, _, window, cx| {
            s.close(cx);
            settings::take_out(scope.clone(), &set, repo.clone(), window, cx);
        }))
}

fn drop_out(i: usize, m: &Member, scope: &Scope, set: &Workset, cx: &Context<Sheet>) -> Button {
    let (scope, id, repo) = (scope.clone(), set.id.clone(), m.repo.clone());
    button(("sessions.result.drop", i), "Take out of the mission")
        .quiet()
        .on_click(cx.listener(move |s, _, _, cx| {
            s.close(cx);
            drop_members_now(scope.clone(), id.clone(), vec![repo.clone()], cx);
        }))
}
