//! The Commits tab: the request's commits, and the picked one beside them.

use gpui_kit::{AnyElement, AppContext, Context, IntoElement, ParentElement, Styled};
use kernel::calls::MrComparison;
use kit::basis::{column, tiny};
use kit::patterns::list_row;

use super::super::now;
use super::{MrPage, words};
use crate::history::CommitDetails;
use crate::util::{ago, when};

impl MrPage {
    fn select(&mut self, sha: String, cx: &mut Context<Self>) {
        let (repo, shas) = (self.repo.clone(), vec![sha.clone()]);
        let scope = self.scope.clone();
        let details = cx.new(|cx| CommitDetails::in_scope(scope, repo, shas, false, cx));
        self.commit = Some((sha, details));
        cx.notify();
    }

    pub(super) fn commits(&self, r: &MrComparison, cx: &mut Context<Self>) -> AnyElement {
        if r.commits.is_empty() {
            return words("mr.no_commits", "It has no commits.");
        }
        let rows = r.commits.iter().enumerate().map(|(i, c)| {
            let sha = c.sha.clone();
            let short = kit::fmt::short_sha(&c.sha, 8);
            list_row(("commit", i), c.subject.clone())
                .says(format!("{short} {}", c.subject))
                .tip(format!("{short} · {} · {}", c.author, when(c.time)))
                .aside(c.author.clone())
                .trailing(tiny(ago(c.time, now())).faint())
                .picked(self.commit.as_ref().is_some_and(|x| x.0 == c.sha))
                .on_click(cx.listener(move |this, _, _, cx| this.select(sha.clone(), cx)))
        });
        let list = column().gap_0().children(rows);
        let side = match &self.commit {
            Some((_, details)) => details.clone().into_any_element(),
            None => words("mr.no_commit", "Pick a commit to see what it changed."),
        };
        self.beside("mr.commits", (list, r.commits.len()), side, cx)
    }
}
