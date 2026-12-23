//! Archiving and resuming a mission, and what becomes of its worktrees.

use detached_core::git::worktree::Cleanup;
use detached_core::sessions::{Member, Stage};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Context, Div, ParentElement, SharedString, Styled};
use kernel::calls::EditSession;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, spinner_in};
use kit::controls::{Button, button, dot};
use kit::patterns::{Banner, ListRow, list_row};
use kit::tokens::{ICON_SMALL, space};

use super::super::{Dialog, Manage, Management, Sheet};
use super::{quiet, warning};
use crate::util::folder_name;

type Tree = (Member, Result<Cleanup, String>);

impl Management {
    /// The trees asked about.
    fn trees(&self) -> impl Iterator<Item = &Tree> {
        let only = match &self.mode {
            Manage::Cleanup(only) => only.as_ref(),
            _ => None,
        };
        (self.rows.iter()).filter(move |(m, _)| only.is_none_or(|repo| *repo == m.repo))
    }

    fn clean(&self) -> usize {
        let clean = |(_, p): &&Tree| p.as_ref().is_ok_and(Cleanup::clean);
        self.trees().filter(clean).count()
    }

    /// The one whose changes are thrown away.
    fn discarded(&self) -> Option<&Tree> {
        let repo = self.confirm.as_ref()?;
        self.rows.iter().find(|(m, _)| m.repo == *repo)
    }
}

impl Sheet {
    pub(super) fn management(&self, m: &Management, cx: &Context<Self>) -> Div {
        let d = column().gap(space::MD);
        match &m.mode {
            Manage::Archive => d.child(quiet(format!(
                "Hides {}. Keeps its worktrees, changes, branches, chats and tabs.",
                m.set.name
            ))),
            Manage::Resume(_) => {
                let gone = |m: &&Member| !m.state.usable() && m.stage != Stage::Pending;
                d.children(m.set.members.iter().filter(gone).map(|m| {
                    let name = folder_name(Workspace::get(cx).name_of(&m.repo));
                    let branch = m.branch.as_deref().unwrap_or("its branch");
                    quiet(format!("{name}: its worktree is made again from {branch}."))
                }))
            }
            Manage::Cleanup(only) => match m.discarded() {
                Some((member, preview)) => {
                    let what = preview.as_ref();
                    let what = what.map_or_else(|_| "worktree contents".into(), cleanup_text);
                    d.child(warning(
                        "sessions.remove.discard",
                        format!(
                            "Discards {what} in {}. Uncommitted files cannot be recovered.",
                            member.path
                        ),
                    ))
                }
                None => self.cleanup(d, m, only.as_deref(), cx),
            },
        }
    }

    fn cleanup(&self, d: Div, m: &Management, only: Option<&str>, cx: &Context<Self>) -> Div {
        let loading = self.loading.is_some();
        let goes = only.map(|repo| {
            let repo = Workspace::get(cx).name_of(repo);
            quiet(format!(
                "Remove {repo} from {} and keep its branch.",
                m.set.name
            ))
        });
        let looks = loading.then(|| {
            row()
                .child(spinner_in(ICON_SMALL, Tone::Runs.color(cx)))
                .child(quiet("Looking for changes…"))
        });
        let removed = m.set.members.iter().filter(|m| m.stage == Stage::Removed);
        let removed = removed.enumerate().map(|(i, member)| {
            list_row(("sessions.cleanup.removed", i), folder_name(&member.path))
                .leading(dot(Tone::Good, "Removed"))
                .aside("removed")
                .tip(member.path.clone())
        });
        let rows = column()
            .gap_0()
            .children(
                m.trees()
                    .enumerate()
                    .map(|(i, tree)| self.tree(i, m, tree, cx)),
            )
            .children(removed);
        let keep = only.filter(|_| !loading && m.set.archived.is_none());
        d.children(goes)
            .children(looks)
            .child(rows)
            .children(keep.map(|repo| row().child(self.keep_tree(m, repo, cx))))
            .when(
                m.clean() == 0 && m.trees().next().is_some() && !loading,
                |d| d.child(quiet("None is clean.")),
            )
            .child(quiet(
                "A kept branch does not bring back an uncommitted file.",
            ))
    }

    fn tree(&self, i: usize, m: &Management, (member, preview): &Tree, cx: &Context<Self>) -> Div {
        let last = m.set.members.iter().find(|m| m.repo == member.repo);
        let failed = last.and_then(|m| m.error.clone());
        let gone = last.is_some_and(|m| m.state.is_gone());
        let name = Workspace::get(cx).name_of(&member.repo);
        let line = list_row(("sessions.cleanup.tree", i), folder_name(name))
            .leading(Icon::Repo.size(ICON_SMALL));
        let (line, trouble) = match preview {
            Ok(p) => {
                let forced = !p.locked && !p.detached && (!p.clean() || failed.is_some());
                let line = stays(line, member, p);
                let line = match forced {
                    true => line.trailing(self.force(i, member.repo.clone(), cx)),
                    false => line,
                };
                (line, blocks(i, p))
            }
            Err(_) if gone => (line.aside("already removed").tip(member.path.clone()), None),
            Err(e) => {
                let trouble = warning(("sessions.cleanup.error", i), e.clone());
                (line.tip(member.path.clone()), Some(trouble))
            }
        };
        let failed = failed.map(|e| warning(("sessions.cleanup.result", i), e));
        column()
            .gap(space::XS)
            .child(line)
            .children(trouble)
            .children(failed)
    }

    fn force(&self, i: usize, repo: String, cx: &Context<Self>) -> Button {
        button(("sessions.force", i), "Remove anyway…")
            .bad()
            .disabled(self.busy)
            .on_click(cx.listener(move |s, _, _, cx| {
                if let Some(Dialog::Manage(m)) = &mut s.dialog {
                    m.confirm = Some(repo.clone());
                }
                cx.notify();
            }))
    }

    fn keep_tree(&self, m: &Management, repo: &str, cx: &Context<Self>) -> Button {
        let gone = |m: &Member| m.repo == repo && m.state.is_gone();
        let label = match m.set.members.iter().any(gone) {
            true => "Take out of the mission",
            false => "Keep the worktree, take it out of the mission",
        };
        let (scope, set, repo) = (m.scope.clone(), m.set.clone(), repo.to_owned());
        button("sessions.drop", label)
            .disabled(self.busy)
            .on_click(cx.listener(move |s, _, window, cx| {
                if !s.refuse(&scope, &set, Some(std::slice::from_ref(&repo)), cx) {
                    let (id, repo) = (set.id.clone(), repo.clone());
                    s.commit(scope.clone(), EditSession::Drop { id, repo }, window, cx);
                }
            }))
    }

    pub(super) fn manage_button(&self, m: &Management, cx: &Context<Self>) -> Button {
        let act = |id: &'static str, label: SharedString| {
            self.act(id, label, Self::commit_manage, cx)
                .disabled(self.busy)
        };
        match &m.mode {
            Manage::Archive => act("sessions.archive.confirm", "Archive".into()).main(),
            Manage::Resume(_) => act("sessions.resume.confirm", "Bring back".into()).main(),
            Manage::Cleanup(_) if m.discarded().is_some() => act(
                "sessions.remove.discard.confirm",
                "Discard and remove".into(),
            )
            .bad(),
            Manage::Cleanup(_) => {
                let clean = m.clean();
                let label = match clean {
                    0 => "Remove clean worktrees".into(),
                    1 => "Remove 1 clean worktree".into(),
                    n => format!("Remove {n} clean worktrees"),
                };
                act("sessions.remove.clean", label.into())
                    .bad()
                    .disabled(self.busy || clean == 0)
            }
        }
    }
}

/// What is in the tree and whether it goes.
fn stays(line: ListRow, member: &Member, p: &Cleanup) -> ListRow {
    let teardown = match &p.teardown {
        Ok(Some(script)) => format!(", then runs {script}"),
        Ok(None) => String::new(),
        Err(e) => format!(", {e}"),
    };
    let under = format!("{}{teardown}", cleanup_text(p));
    let tip = format!("{}\n{under}", member.path);
    let end = match p.clean() {
        true => "goes, its branch stays",
        false => "stays",
    };
    line.under(under).tip(tip).aside(end)
}

fn blocks(i: usize, p: &Cleanup) -> Option<Banner> {
    match (p.locked, p.detached) {
        (true, _) => Some(warning(
            ("sessions.locked", i),
            "Locked. git worktree unlock frees it.",
        )),
        (_, true) => Some(warning(
            ("sessions.detached", i),
            "Detached HEAD. Check out a branch before removing it.",
        )),
        _ => None,
    }
}

pub(in crate::sessions) fn cleanup_text(p: &Cleanup) -> String {
    let files = |n: usize, what| format!("{n} {what} file{}", if n == 1 { "" } else { "s" });
    let mut parts = vec![];
    if p.locked {
        parts.push("locked".into());
    }
    if p.changes > 0 {
        parts.push(files(p.changes, "changed"));
    }
    if p.untracked > 0 {
        parts.push(files(p.untracked, "untracked"));
    }
    if p.detached {
        parts.push("detached HEAD".into());
    }
    if p.submodules {
        parts.push("has submodules".into());
    }
    if !p.ignored_repos.is_empty() {
        parts.push(format!(
            "ignored repositories ({})",
            p.ignored_repos.join(", ")
        ));
    }
    if parts.is_empty() {
        parts.push("clean".into());
    }
    let ignored: Vec<&str> = (p.ignored.iter())
        .filter(|e| !p.ignored_repos.contains(e))
        .map(String::as_str)
        .collect();
    if !ignored.is_empty() {
        let n = ignored.len();
        let unit = if n == 1 { "path" } else { "paths" };
        if n <= 3 {
            parts.push(format!("{n} ignored {unit} ({})", ignored.join(", ")));
        } else {
            parts.push(format!("{n} ignored {unit}"));
        }
    }
    parts.join(" · ")
}
