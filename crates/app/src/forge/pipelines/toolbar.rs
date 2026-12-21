use detached_core::types::RepoInfo;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::super::{color, glyph};
use super::{BranchFilter, Pipelines, StatusFilter, status_word};
use crate::repos::{self, RepoScope};
use kernel::forge;
use kernel::repo::Repo;
use kernel::ui_state;
use ui::key_hints::HintClick;
use ui::{self, DrawnMenu, Edge, Icon, radius, text, theme};

impl Pipelines {
    fn toggle_projects(&mut self, cx: &mut Context<Self>) {
        self.projects_open = !self.projects_open;
        ui_state::set("pipelines.projects.open", self.projects_open, cx);
        cx.notify();
    }

    pub(super) fn projects_col(
        &self,
        repos: &[RepoInfo],
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let total_running: usize = repos
            .iter()
            .map(|r| {
                self.project_lists
                    .get(&r.path)
                    .and_then(|l| l.read(cx).value.as_ref())
                    .map_or(0, |list| {
                        list.iter().filter(|p| forge::active(&p.status)).count()
                    })
            })
            .sum();
        let all_on = self.repo_scope.is_all();
        let active_single = self.picked_repo(cx);
        let all_label = if total_running > 0 {
            format!("All projects · {total_running} running")
        } else {
            "All projects".to_string()
        };
        let all_row = ui::pressable("pipelines.project.all")
            .test_support()
            .role(Role::ListItem)
            .aria_selected(all_on)
            .aria_label(all_label)
            .w_full()
            .justify_between()
            .gap(ui::space::XS)
            .px(ui::space::SM)
            .py(ui::space::XS)
            .rounded(radius::ITEM)
            .text_size(text::small())
            .bg(if all_on { t.selected } else { t.panel })
            .when(!all_on, |d| d.hover(|s| s.bg(t.hover)))
            .on_hint_click(cx.listener(|this, _, _, cx| this.set_repo_scope(RepoScope::All, cx)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("All projects"),
            )
            .when(total_running > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(ui::space::XS)
                        .rounded(radius::BADGE)
                        .bg(t.accent.opacity(0.16))
                        .text_size(text::label())
                        .text_color(t.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(total_running.to_string()),
                )
            });

        let mut active_rows = Vec::new();
        let mut empty_repos = Vec::new();
        for (i, repo) in repos.iter().enumerate() {
            let on = !all_on && active_single.as_deref() == Some(repo.path.as_str());
            let empty = self
                .project_lists
                .get(&repo.path)
                .and_then(|l| l.read(cx).value.as_ref())
                .is_some_and(Vec::is_empty);
            if empty && !on {
                empty_repos.push((i, repo));
            } else {
                active_rows.push(self.project_row(i, repo, on, cx));
            }
        }
        let empty_toggle = (!empty_repos.is_empty()).then(|| {
            let label = format!("{} without pipelines", empty_repos.len());
            ui::pressable("pipelines.projects.empty")
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .w_full()
                .gap(ui::space::XS)
                .px(ui::space::SM)
                .py(ui::space::XS)
                .rounded(radius::ITEM)
                .text_size(text::label())
                .text_color(t.muted)
                .hover(|s| s.bg(t.hover).text_color(t.fg))
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.show_empty_projects = !this.show_empty_projects;
                    cx.notify();
                }))
                .child(if self.show_empty_projects {
                    Icon::Down.size(theme::control::CHEVRON)
                } else {
                    Icon::Chevron.size(theme::control::CHEVRON)
                })
                .child(div().min_w_0().truncate().child(label))
        });
        let folded_rows = self.show_empty_projects.then(|| {
            empty_repos
                .into_iter()
                .map(|(i, repo)| self.project_row(i, repo, false, cx))
        });

        ui::pane("pipelines.projects", Edge::Right, 180., 120., 320.)
            .named("Projects divider")
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .id("pipelines.projects")
                    .test_support()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(ui::space::XS)
                    .gap(ui::space::XXS)
                    .child(all_row)
                    .children(active_rows)
                    .children(empty_toggle)
                    .children(folded_rows.into_iter().flatten()),
            )
    }

    fn project_row(
        &self,
        i: usize,
        repo: &RepoInfo,
        on: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let list = self
            .project_lists
            .get(&repo.path)
            .and_then(|l| l.read(cx).value.as_ref());
        let latest = list.and_then(|l| l.first());
        let running = list.map_or(0, |l| l.iter().filter(|p| forge::active(&p.status)).count());
        let status_desc = match latest {
            Some(p) => format!("{} {}", glyph(&p.status), status_word(&p.status)),
            None => "No pipelines".to_string(),
        };
        let aria = if running > 0 {
            format!("{} · {status_desc} · {running} running", repo.name)
        } else {
            format!("{} · {status_desc}", repo.name)
        };
        let path = repo.path.clone();
        let tip = aria.clone();
        ui::pressable(("pipelines.project", i))
            .test_support()
            .role(Role::ListItem)
            .aria_selected(on)
            .aria_label(aria)
            .w_full()
            .gap(ui::space::SM)
            .px(ui::space::SM)
            .py(ui::space::XS)
            .rounded(radius::ITEM)
            .bg(if on { t.selected } else { t.panel })
            .when(!on, |d| d.hover(|s| s.bg(t.hover)))
            .tooltip(ui::tooltip::for_text(tip))
            .on_hint_click(cx.listener(move |this, _, _, cx| {
                this.set_repo_scope(RepoScope::Pinned(path.clone()), cx);
            }))
            .child(ui::dot(latest.map_or(t.muted, |p| color(&p.status, cx))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .font_weight(FontWeight::MEDIUM)
                    .child(repo.name.clone()),
            )
            .when(running > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(ui::space::XS)
                        .rounded(radius::BADGE)
                        .bg(t.accent.opacity(0.16))
                        .text_size(text::label())
                        .text_color(t.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(running.to_string()),
                )
            })
    }

    fn branch_picker(&self, repo: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let picked = match &self.branch_filter {
            BranchFilter::Branch(b) => Some(b.clone()),
            _ => None,
        };
        let label: SharedString = picked
            .clone()
            .unwrap_or_else(|| "Branch".to_string())
            .into();
        let mut names = self.branches.get(repo).cloned().unwrap_or_default();
        if let Some((list, _)) = self.lists.get(repo)
            && let Some(pipelines) = &list.read(cx).value
        {
            for p in pipelines {
                if !p.ref_.is_empty() && !names.iter().any(|b| b == &p.ref_) {
                    names.push(p.ref_.clone());
                }
            }
        }
        let this = cx.weak_entity();
        let mut menu = DrawnMenu::default()
            .item("All branches", {
                let this = this.clone();
                move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.set_branch_filter(BranchFilter::All, cx);
                    })
                    .ok();
                }
            })
            .checked(matches!(self.branch_filter, BranchFilter::All));
        if !names.is_empty() {
            menu = menu.separator();
        }
        for name in names {
            let checked = picked.as_deref() == Some(name.as_str());
            let this = this.clone();
            let chosen = name.clone();
            menu = menu
                .item(name, move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.set_branch_filter(BranchFilter::Branch(chosen.clone()), cx);
                    })
                    .ok();
                })
                .checked(checked);
        }
        let tip = label.clone();
        let trigger = ui::pressable_shrink("pipelines.branch")
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .h(ui::theme::segment::height())
            .max_w(theme::forge::branch_max())
            .px(ui::space::SM)
            .gap(ui::space::XS)
            .rounded(radius::ITEM)
            .bg(if picked.is_some() { t.selected } else { t.card })
            .text_size(text::small())
            .font_weight(FontWeight::MEDIUM)
            .text_color(if picked.is_some() { t.fg } else { t.muted })
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .tooltip(ui::tooltip::for_text(tip))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(label.clone().test_text(label)),
            )
            .child(Icon::Down.size(theme::control::CHEVRON));
        menu.button("pipelines.branch.menu", trigger, window, cx)
            .into_any_element()
    }

    pub(super) fn bar(
        &self,
        note: Option<String>,
        off: bool,
        has_projects: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let scope_opts = [(Some(false), "Current"), (Some(true), "All")];
        let status_opts = [
            (StatusFilter::All, "All"),
            (StatusFilter::Running, "Running"),
            (StatusFilter::Failed, "Failed"),
        ];
        let note = note.unwrap_or_default();
        let tip = note.clone();
        let this = cx.weak_entity();
        let projects_toggle = has_projects.then(|| {
            let label = if self.projects_open {
                "Hide projects"
            } else {
                "Show projects"
            };
            ui::titled(
                ui::icon_button(
                    "pipelines.projects.toggle",
                    Icon::PanelLeft.size(theme::control::SMALL_ICON),
                    cx,
                ),
                label,
            )
            .test_support()
            .on_hint_click(cx.listener(|this, _, _, cx| this.toggle_projects(cx)))
        });
        let inline_picker = ((self.embedded || (has_projects && !self.projects_open))
            && self.fixed.is_none())
        .then(|| {
            let this = this.clone();
            repos::repo_picker(
                "pipelines.repo",
                &self.repo_scope,
                true,
                move |scope, _, cx| {
                    this.update(cx, |this, cx| this.set_repo_scope(scope, cx))
                        .ok();
                },
                window,
                cx,
            )
        });
        let single = self.single_repo().map(String::from);
        let branch_picker = (self.mr.is_none())
            .then(|| single.as_deref().map(|r| self.branch_picker(r, window, cx)))
            .flatten();
        let current_branch = single.as_deref().and_then(|repo| {
            Repo::get_in(cx, self.scope.id(), repo)
                .and_then(Repo::status)
                .and_then(|s| s.branch.clone())
        });
        let scope_value = match self.branch_filter {
            BranchFilter::Current => Some(false),
            BranchFilter::All => Some(true),
            BranchFilter::Branch(_) => None,
        };
        let scope_this = cx.weak_entity();
        let status_this = cx.weak_entity();
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .border_b_1()
            .border_color(t.line)
            .text_size(text::small())
            .children(projects_toggle)
            .children(inline_picker.flatten())
            .when(self.mr.is_none(), |d| {
                d.child(ui::segmented(
                    "pipelines.scope",
                    &scope_opts,
                    scope_value,
                    move |all, _, cx| {
                        let next = match all {
                            Some(true) => BranchFilter::All,
                            _ => BranchFilter::Current,
                        };
                        scope_this
                            .update(cx, |this, cx| this.set_branch_filter(next, cx))
                            .ok();
                    },
                    cx,
                ))
                .children(branch_picker)
                .child(ui::segmented(
                    "pipelines.status",
                    &status_opts,
                    self.status_filter,
                    move |status, _, cx| {
                        status_this
                            .update(cx, |this, cx| {
                                if this.status_filter != status {
                                    this.status_filter = status;
                                    this.reset_list();
                                    this.prefetch_visible_jobs(cx);
                                    cx.notify();
                                }
                            })
                            .ok();
                    },
                    cx,
                ))
            })
            .child(
                div()
                    .id("pipelines.note")
                    .test_support()
                    .aria_label(note.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.error)
                    .when(!note.is_empty(), |d| d.tooltip(ui::tooltip::for_text(tip)))
                    .child(note),
            )
            .when(self.mr.is_none() && !self.read_only, |d| {
                d.children(self.bar_run_buttons(single, current_branch, off, cx))
            })
            .child(
                ui::icon_button("pipelines.refresh", Icon::Refresh, cx)
                    .test_support()
                    .tooltip(ui::tooltip::for_text("Refresh"))
                    .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
    }

    fn bar_run_buttons(
        &self,
        single: Option<String>,
        current_branch: Option<String>,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let off = off || self.busy;
        let mut out = Vec::with_capacity(2);
        if let Some((repo, branch)) = single.zip(current_branch) {
            let label = format!("▶ Run {branch}");
            let btn = ui::primary_button("pipelines.runCurrent", label.clone(), cx)
                .aria_label(label)
                .when(off, |b| b.opacity(0.5))
                .when(!off, |b| {
                    let (repo, branch) = (repo.clone(), branch.clone());
                    b.on_hint_click(cx.listener(move |this, _, window, cx| {
                        this.quick_run(repo.clone(), branch.clone(), window, cx);
                    }))
                });
            out.push(ui::disabled(btn, off).test_support().into_any_element());
        }
        let run = ui::button("pipelines.run", "Run…", cx)
            .when(off, |b| b.opacity(0.5))
            .when(!off, |b| {
                b.on_hint_click(cx.listener(|this, _, window, cx| {
                    let target = this.picked_repo(cx);
                    this.open_run_for(target, window, cx);
                }))
            });
        out.push(ui::disabled(run, off).test_support().into_any_element());
        out
    }
}
