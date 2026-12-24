use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    Window, div,
};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::basis::{Icon, row, title};
use kit::controls::{button, icon_button, item, menu, menu_button, segmented};
use kit::tokens::{space, width};

use super::{BranchFilter, Pipelines, StatusFilter};
use crate::repos;

const STATUSES: [(StatusFilter, &str); 3] = [
    (StatusFilter::All, "All"),
    (StatusFilter::Running, "Running"),
    (StatusFilter::Failed, "Failed"),
];

impl Pipelines {
    pub(super) fn head(&self, off: bool, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let picker = self.fixed.is_none().then(|| {
            repos::repo_controls(
                "pipelines.repo",
                "pipelines.all",
                &self.repo_scope,
                true,
                move |next, _, cx| {
                    entity.update(cx, |this, cx| this.set_repo_scope(next, cx));
                },
                cx,
            )
        });
        let picker = (picker.flatten()).filter(|_| !off || Workspace::get(cx).repos().len() > 1);
        let refresh = (!off).then(|| {
            icon_button("pipelines.refresh", Icon::Refresh, "Refresh")
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
        });
        let run = (!off && !self.read_only).then(|| {
            button("pipelines.run", "Run…")
                .main()
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, window, cx| this.open_run_for(None, window, cx)))
        });
        row()
            .gap(space::MD)
            .child(div().flex_1().min_w_0().child(title("Pipelines")))
            .child(
                row()
                    .flex_none()
                    .gap(space::XS)
                    .children(picker)
                    .children(refresh)
                    .children(run),
            )
    }

    pub(super) fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let picked = STATUSES
            .iter()
            .position(|(s, _)| *s == self.status_filter)
            .unwrap_or(0);
        let this = cx.weak_entity();
        let status = div()
            .id("pipelines.status")
            .test_support()
            .flex_none()
            .child(
                segmented("pipelines.status.group", "Status", STATUSES.map(|s| s.1))
                    .picked(picked)
                    .on_pick(move |ix, _, cx| {
                        if let Some((filter, _)) = STATUSES.get(ix).copied() {
                            this.update(cx, |this, cx| this.set_status_filter(filter, cx))
                                .ok();
                        }
                    }),
            );
        row()
            .id("pipelines.toolbar")
            .test_support()
            .w_full()
            .flex_wrap()
            .justify_between()
            .gap(space::XS)
            .child(status)
            .child(self.branch_menu(cx))
    }

    fn branch_names(&self, cx: &App) -> Vec<String> {
        let single = self.single_repo();
        let mut names = single
            .and_then(|r| self.branches.get(r))
            .cloned()
            .unwrap_or_default();
        if let Some(repo) = single
            && let Some((list, _)) = self.lists.get(repo)
            && let Some(pipelines) = &list.read(cx).value
        {
            for p in pipelines {
                if !p.ref_.is_empty() && !names.iter().any(|b| b == &p.ref_) {
                    names.push(p.ref_.clone());
                }
            }
        }
        names
    }

    fn branch_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current_branch = self.single_repo().and_then(|repo| {
            Repo::get_in(cx, self.scope.id(), repo)
                .and_then(Repo::status)
                .and_then(|s| s.branch.clone())
        });
        let (label, tip): (SharedString, SharedString) = match &self.branch_filter {
            BranchFilter::Current => (
                "Current branch".into(),
                match current_branch {
                    Some(b) => format!("Current branch: {b}").into(),
                    None => "Current branch".into(),
                },
            ),
            BranchFilter::All => ("All branches".into(), "All branches".into()),
            BranchFilter::Branch(b) => (b.clone().into(), b.clone().into()),
        };
        let trigger = button("pipelines.branch", label)
            .quiet()
            .shrinks(width::tag())
            .opens()
            .tip(tip);
        let this = cx.weak_entity();
        menu_button(trigger, move |cx| {
            let (filter, names) = this
                .upgrade()
                .map(|e| {
                    let this = e.read(cx);
                    (this.branch_filter.clone(), this.branch_names(cx))
                })
                .unwrap_or((BranchFilter::Current, Vec::new()));
            let pick = |to: BranchFilter| {
                let this = this.clone();
                move |_: &mut Window, cx: &mut App| {
                    let to = to.clone();
                    this.update(cx, |this, cx| this.set_branch_filter(to, cx))
                        .ok();
                }
            };
            let mut m = menu()
                .search_over(8)
                .item(
                    item(("option", 0usize), "Current branch")
                        .checked(matches!(filter, BranchFilter::Current))
                        .on_click(pick(BranchFilter::Current)),
                )
                .item(
                    item(("option", 1usize), "All branches")
                        .checked(matches!(filter, BranchFilter::All))
                        .on_click(pick(BranchFilter::All)),
                );
            if !names.is_empty() {
                m = m.line();
                for (i, name) in names.iter().enumerate() {
                    let on = matches!(&filter, BranchFilter::Branch(b) if b == name);
                    m = m.item(
                        item(("option", i + 2), name.clone())
                            .checked(on)
                            .on_click(pick(BranchFilter::Branch(name.clone()))),
                    );
                }
            }
            m
        })
    }
}
