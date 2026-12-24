//! The repositories in their own folders: those with something to do, and the way to all of them.

use detached_core::sessions::MAIN;
use gpui_kit::{App, Context, ParentElement, Styled, Window};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::basis::{Icon, row};
use kit::controls::{Button, button};
use kit::patterns::{ListRow, Section, list_row, section};
use kit::tokens::space;

use super::page::Today;
use crate::{actions, chat, repos, sessions, terminal};

/// Opens a tool on all repositories, which belong to no mission.
fn on_all(
    id: &'static str,
    word: &'static str,
    icon: Icon,
    open: fn(&mut Window, &mut App),
) -> Button {
    button(id, word)
        .quiet()
        .icon(icon)
        .on_click(move |_, window, cx| {
            sessions::enter(MAIN, window, cx);
            open(window, cx);
        })
}

fn open_terminal(window: &mut Window, cx: &mut App) {
    if !terminal::is_open(cx) {
        actions::dispatch(window, cx, "panel.terminal");
    }
}

impl Today {
    /// Nothing without repositories.
    pub(super) fn repositories(&self, cx: &mut Context<Self>) -> Option<Section> {
        let mains = Workspace::get(cx).repos().iter();
        let mains: Vec<_> = mains.filter(|r| r.worktree_of.is_none()).cloned().collect();
        if mains.is_empty() {
            return None;
        }
        let (mut rows, mut done) = (vec![], vec![]);
        for (at, repo) in mains.iter().enumerate() {
            let Some(status) = Repo::get(cx, &repo.path).and_then(|r| r.status.as_ref()) else {
                continue;
            };
            let open = |path: String, w: &mut Window, cx: &mut App| repos::open(&path, w, cx);
            let row = sessions::checkout(at, repo, open, cx);
            match status {
                Ok(status) if !sessions::has_work(status) => done.push(row),
                _ => rows.push(row),
            }
        }
        if !done.is_empty() {
            rows.push(self.up_to_date(done.len(), cx));
        }
        if self.shows_done {
            rows.extend(done.into_iter().map(|row| row.branch(1, None)));
        }
        let mut behind = repos::behind(cx);
        behind.retain(|path| mains.iter().any(|r| r.path == *path));
        let acts = row()
            .gap(space::XS)
            .children(repos::pull_all(behind, cx))
            .child(on_all(
                "today.changes",
                "Changes",
                Icon::Changes,
                sessions::show_changes,
            ))
            .child(on_all(
                "today.terminal",
                "Terminal",
                Icon::Terminal,
                open_terminal,
            ))
            .child(on_all("today.chat", "New chat", Icon::Chat, |_, cx| {
                chat::new_session_chat(cx)
            }));
        Some(
            section("today.repositories", "Repositories")
                .action(acts)
                .rows(rows),
        )
    }

    fn up_to_date(&self, count: usize, cx: &mut Context<Self>) -> ListRow {
        let this = cx.entity();
        let show = move |on: bool, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.shows_done = on;
                cx.notify();
            });
        };
        let (shown, click) = (self.shows_done, show.clone());
        list_row("today.done", format!("{count} up to date"))
            .branch(0, Some(shown))
            .on_fold(move |open, _, cx| show(open, cx))
            .on_click(move |_, _, cx| click(!shown, cx))
    }
}
