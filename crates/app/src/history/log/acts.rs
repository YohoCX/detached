//! What can be done with a commit of the log.

use gpui_kit::{ClipboardItem, Context, ScrollStrategy, Window};
use kernel::calls::CommitComparison;
use kit::controls::{Menu, item, menu};

use super::Log;
use crate::history::Pick;
use crate::repos::{self, CheckoutTarget};

/// What an item of the menu does with the repo and the row's SHA.
type Act = fn(&mut Log, &str, &str, &mut Window, &mut Context<Log>);

impl Log {
    /// The selected row nearest to where the arrows start.
    pub(super) fn lit(&self) -> Option<usize> {
        if self.sel.is_empty() {
            return None;
        }
        let anchor = self.anchor();
        if self
            .rows
            .get(anchor)
            .is_some_and(|r| self.sel.contains(&r.sha))
        {
            return Some(anchor);
        }
        #[cfg(test)]
        super::SCANS.with(|n| n.set(n.get() + 1));
        let picked = (0..self.rows.len()).filter(|i| self.sel.contains(&self.rows[*i].sha));
        picked.min_by_key(|i| i.abs_diff(anchor))
    }

    pub(super) fn keyboard_menu(&mut self, cx: &mut Context<Self>) -> Menu {
        let Some(lit) = self.lit() else {
            return menu();
        };
        self.scroll.scroll_to_item(lit, ScrollStrategy::Nearest);
        let sha = self.rows[lit].sha.clone();
        self.menu(&sha, cx)
    }

    pub(super) fn menu(&mut self, sha: &str, cx: &mut Context<Self>) -> Menu {
        let (Some(repo), Some(i)) = (self.filters.repo.clone(), self.index(sha)) else {
            return menu();
        };
        if !self.sel.contains(sha) {
            self.choose(i, Pick::One, false, cx);
        }
        let sha = sha.to_string();
        let scope = self.scope.id().clone();
        let log = cx.weak_entity();
        let act = move |id: &'static str, name: &'static str, f: Act| {
            let (log, repo, sha) = (log.clone(), repo.clone(), sha.clone());
            let scope = scope.clone();
            item(id, name).on_click(move |window, cx| {
                log.update(cx, |this, cx| {
                    if this.scope.id() == &scope && this.filters.repo.as_ref() == Some(&repo) {
                        f(this, &repo, &sha, window, cx);
                    }
                })
                .ok();
            })
        };
        let all = menu().item(act(
            "log.compare",
            "Compare with the working tree",
            Self::compare,
        ));
        let all = match self.sel.len() {
            2 => all.item(act(
                "log.compareBoth",
                "Compare the two",
                Self::compare_selected,
            )),
            _ => all,
        };
        all.item(act("log.browse", "Open in browser", Self::browse))
            .item(act("log.copy", "Copy hash", Self::copy))
            .line()
            .item(act(
                "log.newBranch",
                "New branch from here…",
                Self::new_branch,
            ))
            .item(act("log.check", "Checkout", Self::checkout))
    }

    fn copy(&mut self, _: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(sha.into()));
        kernel::activity::say(format!("Copied {}", kit::fmt::short_sha(sha, 8)), false, cx);
    }

    fn new_branch(&mut self, repo: &str, sha: &str, window: &mut Window, cx: &mut Context<Self>) {
        repos::branches::new_branch_at(repo, sha, window, cx);
    }

    fn checkout(&mut self, repo: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        repos::checkout_in(
            cx,
            &self.scope,
            repo,
            CheckoutTarget::Rev { sha: sha.into() },
        )
        .detach();
    }

    fn compare(&mut self, _: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.index(sha) {
            self.choose(i, Pick::One, true, cx);
        }
    }

    fn compare_selected(&mut self, _: &str, _: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.sel.len() == 2 {
            self.comparison = CommitComparison::Between;
            self.show(cx);
        }
    }

    fn browse(&mut self, repo: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        let url = self.scope.commit_url(cx, repo.into(), sha.into());
        kernel::spawn(cx, async move |cx| {
            let url = url.await;
            cx.update(|cx| match url {
                Ok(Some(url)) => crate::util::open_link(&url, cx),
                Ok(None) => {
                    kernel::activity::say("No web page is known for this repository", true, cx)
                }
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            })
        })
        .detach();
    }
}
