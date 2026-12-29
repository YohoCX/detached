//! Archiving a mission and bringing it back.

use detached_core::sessions::{Member, Stage};
use gpui_kit::{Context, Div, ParentElement, Styled};
use kernel::workspace::Workspace;
use kit::basis::column;
use kit::controls::Button;
use kit::tokens::space;

use super::super::{Manage, Management, Sheet};
use super::quiet;

impl Sheet {
    pub(super) fn management(&self, m: &Management, cx: &Context<Self>) -> Div {
        let d = column().gap(space::MD);
        match &m.mode {
            Manage::Archive(_) => d.child(quiet(
                "What works in it has to stop first. Nothing of it is lost.",
            )),
            Manage::Resume {
                members, recreate, ..
            } => {
                let gone = |m: &&Member| !m.state.usable() && m.stage != Stage::Pending;
                let lines: Vec<_> = members
                    .iter()
                    .filter(gone)
                    .map(|member| {
                        let name = Workspace::get(cx).name_of_in(m.scope.id(), &member.repo);
                        let branch = member.branch.as_deref().unwrap_or("its branch");
                        quiet(format!("{name}: its worktree is made again from {branch}."))
                    })
                    .collect();
                if lines.is_empty() && *recreate {
                    d.child(quiet("Its worktrees are made again."))
                } else {
                    d.children(lines)
                }
            }
        }
    }

    pub(super) fn manage_button(&self, m: &Management, cx: &Context<Self>) -> Button {
        let (id, label) = match &m.mode {
            Manage::Archive(_) => ("sessions.archive.confirm", "Archive"),
            Manage::Resume { .. } => ("sessions.resume.confirm", "Bring back"),
        };
        let act = self.act(id, label, Self::commit_manage, cx);
        act.disabled(self.busy).main()
    }
}
