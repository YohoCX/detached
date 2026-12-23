//! The Commits tab: the request's commits, and the picked one beside them.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use kernel::calls::MrComparison;
use ui::key_hints::HintClick;
use ui::{self, Edge, theme};

use super::super::{note, now};
use super::{MrPage, muted};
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

    pub(super) fn commits(
        &self,
        r: &MrComparison,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let rows = r.commits.iter().enumerate().map(|(i, c)| {
            let on = self.commit.as_ref().is_some_and(|x| x.0 == c.sha);
            let (sha, at) = (c.sha.clone(), when(c.time));
            let short = ui::fmt::short_sha(&c.sha, 8).to_string();
            ui::row(("commit", i), on, cx)
                .test_support()
                .aria_label(format!("{short} {}", c.subject))
                .aria_selected(on)
                .h(ui::theme::control::height())
                .mx(ui::space::SM)
                .whitespace_nowrap()
                .on_hint_click(cx.listener(move |this, _, _, cx| this.select(sha.clone(), cx)))
                .child(muted(short, cx).font_family(theme::mono(cx)))
                .child(div().flex_1().min_w_0().truncate().child(c.subject.clone()))
                .child(muted(c.author.clone(), cx).max_w(px(100.)).truncate())
                .child(
                    muted(ago(c.time, now()), cx)
                        .id("ago")
                        .tooltip(ui::tooltip::for_text(at)),
                )
        });
        let rows: Vec<_> = rows.collect();
        let list = match rows.is_empty() {
            true => note("mr.no_commits", "No commits", t.muted),
            false => div()
                .id("mr.commits")
                .flex_1()
                .min_w_0()
                .py(ui::space::SM)
                .overflow_y_scroll()
                .children(rows)
                .into_any_element(),
        };
        let side = match &self.commit {
            Some((_, details)) => details.clone().into_any_element(),
            None => note("mr.no_commit", "Select a commit", t.muted),
        };
        div().flex().size_full().child(list).child(
            ui::pane("mr.side", Edge::Left, 420., 260., 1000.)
                .named("Merge request details divider")
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(t.line)
                .child(side),
        )
    }
}
