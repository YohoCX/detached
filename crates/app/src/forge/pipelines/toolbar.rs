use detached_core::types::Branches;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    Window, div,
};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::basis::{Icon, row, title};
use kit::controls::{button, icon_button, segmented};
use kit::tokens::{space, width};

use super::{BranchFilter, Pipelines, StatusFilter};
use crate::repos::{self, Chosen, branch_pick, short_names};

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
        trigger.on_click(cx.listener(|this, _, window, cx| this.choose_branch(window, cx)))
    }

    /// Asks for the branch to show the runs of; those of tags and requests are known by the runs.
    fn choose_branch(&self, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.single_repo().and_then(|repo| self.lists.get(repo));
        let runs = list.map(|(list, _)| list.resource().clone());
        let names = move |b: &Branches, cx: &App| {
            let mut names = short_names(b);
            let runs = runs.as_ref().and_then(|runs| runs.read(cx).value.as_ref());
            for run in runs.into_iter().flatten() {
                if !run.ref_.is_empty() && !names.contains(&run.ref_) {
                    names.push(run.ref_.clone());
                }
            }
            names
        };
        let this = cx.entity();
        let on_pick = move |to: Chosen, _: &mut Window, cx: &mut App| {
            let filter = match to {
                Chosen::Own(0) => BranchFilter::Current,
                Chosen::Own(_) => BranchFilter::All,
                to => BranchFilter::Branch(to.name()),
            };
            this.update(cx, |this, cx| this.set_branch_filter(filter, cx));
        };
        let here = match &self.branch_filter {
            BranchFilter::Current => Chosen::Own(0),
            BranchFilter::All => Chosen::Own(1),
            BranchFilter::Branch(name) => Chosen::Branch(name.clone()),
        };
        branch_pick("Pipelines of", &self.scope, self.single_repo(), names)
            .own(["Current branch", "All branches"])
            .here(here)
            .open(on_pick, window, cx);
    }
}
