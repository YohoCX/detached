//! The Commits tab: the request's commits, and the picked one beside them.

use gpui_kit::{AnyElement, AppContext, Context, ParentElement, Styled, div};
use kernel::calls::MrComparison;
use kit::basis::tiny;
use kit::patterns::list_row;

use super::super::now;
use super::{MrPage, Refs, words};
use crate::history::CommitDetails;
use crate::util::{ago, when};

impl MrPage {
    pub(super) fn select(&mut self, sha: String, cx: &mut Context<Self>) {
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.list, cx);
                    this.select(sha.clone(), cx);
                }))
        });
        let at = (self.commit.as_ref())
            .and_then(|(sha, _)| r.commits.iter().position(|c| c.sha == *sha))
            .unwrap_or(0);
        let go = |this: &mut Self, to: usize, cx: &mut Context<Self>| {
            if let Refs::Ready(r) = &this.refs
                && let Some(commit) = r.commits.get(to)
            {
                this.select(commit.sha.clone(), cx);
            }
        };
        let side = self.commit.as_ref().map(|(_, details)| details.clone());
        let side = div().size_full().children(side);
        self.beside("mr.commits", (div(), rows.collect()), (at, go), side, cx)
    }
}
