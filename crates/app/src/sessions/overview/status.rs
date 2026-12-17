use std::collections::HashMap;

use detached_core::sessions::tasks::Task;
use detached_core::types::{InProgress, RepoInfo};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::repo::Repo;
use kernel::session::plan_loop::{StepState, StepView};
use kernel::workspace::Workspace;

use super::{activity::MonitoredRepo, checkouts::branch_label, screens};
use crate::{forge, util};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{control, mono, room as room_size};
use ui::{self, Icon, Signal, radius, space, text, theme};

struct RepoWarning {
    ix: usize,
    label: String,
    signal: Signal,
    tip_lines: Vec<String>,
    project_repo: String,
    member: Option<String>,
}

pub(super) fn compact_block(
    repos: &[RepoInfo],
    monitors: &HashMap<String, MonitoredRepo>,
    tasks: &[Task],
    plans: &[StepView],
    cx: &App,
) -> Option<AnyElement> {
    if repos.is_empty() {
        return None;
    }
    let t = theme(cx);
    let w = Workspace::get(cx);
    let set = w.sessions().iter().find(|s| s.id == w.session_id());
    let mr_needed = needs_mr_upstream(tasks, plans);

    let mut branches = Vec::with_capacity(repos.len());
    let mut repo_tips: Vec<(String, Vec<String>)> = Vec::with_capacity(repos.len());
    let mut warnings: Vec<RepoWarning> = Vec::new();
    let mut single_repo: Option<(String, Option<String>)> = None;
    let mut any_fail = false;

    for (ix, repo) in repos.iter().enumerate() {
        let status = Repo::get(cx, &repo.path).and_then(|r| r.status.as_ref());
        let member_branch = set
            .and_then(|s| s.members.iter().find(|m| m.path == repo.path))
            .and_then(|m| m.branch.as_deref());
        let branch_opt = status
            .and_then(|s| s.as_ref().ok())
            .and_then(|s| s.branch.as_deref())
            .or(member_branch);
        branches.push(branch_opt.map(str::to_owned));

        let branch = match status {
            Some(Ok(s)) => branch_label(s),
            Some(Err(_)) => "Status unavailable".into(),
            None => member_branch.unwrap_or("Loading…").to_owned(),
        };

        let mut problems = Vec::new();
        let mut severe = false;
        let mut details = Vec::new();

        match status {
            Some(Ok(s)) => {
                let conflicts = s.changes.iter().filter(|c| c.conflicted).count();
                if conflicts > 0 {
                    severe = true;
                    let text = util::count_label(conflicts, "conflict", "conflicts");
                    problems.push(text.clone());
                    details.push(text);
                } else if let Some(op) = &s.in_progress {
                    let text = in_progress_label(op);
                    problems.push(text.to_owned());
                    details.push(text.to_owned());
                } else if !s.changes.is_empty() {
                    let repo_key = w.path_key(&repo.path);
                    let dirty_blocks = plans.iter().any(|p| {
                        w.path_key(&p.repo) == repo_key
                            && matches!(p.state, StepState::Paused(_) | StepState::Checking)
                    });
                    if dirty_blocks {
                        problems.push("dirty tree blocks loop".into());
                    }
                    details.push(format!("{} changed", s.changes.len()));
                } else {
                    details.push("clean".into());
                }

                match s.upstream.as_deref() {
                    Some(r) if s.upstream_gone => {
                        problems.push("upstream gone".into());
                        details.push(format!("Upstream {r} · gone"));
                    }
                    Some(r) if s.head.is_some() => {
                        details.push(format!("Upstream {r} · ↑{} ↓{}", s.ahead, s.behind));
                    }
                    Some(r) => details.push(format!("Upstream {r}")),
                    None => {
                        if mr_needed {
                            problems.push("no upstream".into());
                        }
                        details.push("No upstream".into());
                    }
                }
            }
            Some(Err(err)) => {
                severe = true;
                problems.push("status unavailable".into());
                details.push(format!("Status unavailable: {err}"));
            }
            None => details.push("Loading status…".into()),
        }

        if let Some(monitor) = monitors.get(&repo.path) {
            match monitor.base(cx).map(|r| (&r.error, &r.value)) {
                Some((Some(e), _)) => {
                    problems.push("base unavailable".into());
                    details.push(format!("Base unavailable: {e}"));
                }
                Some((None, Some(b))) => match &b.comparison {
                    Ok(c) => {
                        if c.behind > 0 {
                            problems.push(format!("↓{} behind {}", c.behind, b.reference));
                        }
                        details.push(format!("Base {} · ↑{} ↓{}", b.reference, c.ahead, c.behind));
                    }
                    Err(e) => {
                        problems.push("base unavailable".into());
                        details.push(format!(
                            "Base {} · comparison unavailable: {e}",
                            b.reference
                        ));
                    }
                },
                _ => {}
            }
            if let Some(Some(mr)) = monitor.mr(cx) {
                let state = if mr.draft { "Draft" } else { "Open" };
                details.push(format!(
                    "{} · {state} · {}",
                    forge::number(mr),
                    util::first_line(forge::bare_title(mr))
                ));
            } else if let Some(e) = monitor.mr_lookup(cx).and_then(|r| r.error.as_ref()) {
                details.push(format!("MR: {e}"));
            }
            if let Some(r) = monitor.latest(cx) {
                if let Some(e) = &r.error {
                    details.push(format!("Pipeline: {e}"));
                } else if let Some(p) = r.value.as_ref().and_then(|list| list.first()) {
                    details.push(format!("Pipeline #{} · {}", p.id, forge::name(&p.status)));
                }
            }
        }

        let header = format!("{} · {branch}", repo.name);
        let member = set
            .and_then(|s| s.members.iter().find(|m| m.path == repo.path))
            .map(|m| m.repo.clone());
        let project_repo = member.clone().unwrap_or_else(|| {
            repo.worktree_of
                .clone()
                .unwrap_or_else(|| repo.path.clone())
        });
        if repos.len() == 1 {
            single_repo = Some((project_repo.clone(), member.clone()));
        }
        if !problems.is_empty() {
            any_fail |= severe;
            let signal = if severe { Signal::Fail } else { Signal::Wait };
            let mut tip_lines = Vec::with_capacity(details.len() + 1);
            tip_lines.push(header.clone());
            tip_lines.extend(details.iter().cloned());
            warnings.push(RepoWarning {
                ix,
                label: format!("{} · {}", repo.name, problems.join(" · ")),
                signal,
                tip_lines,
                project_repo,
                member,
            });
        }
        repo_tips.push((header, details));
    }

    let shared = branches
        .first()
        .and_then(|first| first.as_deref())
        .filter(|b| !b.is_empty())
        .filter(|b| branches.iter().all(|other| other.as_deref() == Some(*b)));
    let count = util::count_label(repos.len(), "repo", "repos");
    let summary_label = match shared {
        Some(branch) => format!("{count} · {branch}"),
        None => count,
    };
    let summary_signal = if any_fail {
        Signal::Fail
    } else if !warnings.is_empty() {
        Signal::Wait
    } else {
        Signal::Neutral
    };

    let summary_row = ui::pressable("overview.repositories")
        .test_support()
        .role(Role::Button)
        .tab_index(0)
        .aria_label(summary_label.clone())
        .w_full()
        .min_w_0()
        .h(room_size::row())
        .gap(space::SM)
        .px(space::XS)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover))
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .tooltip(move |w, cx| {
            let items = repo_tips.clone();
            Tooltip::element(move |_, cx| {
                let t = theme(cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .children(items.iter().map(|(head, lines)| {
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_family(mono(cx))
                                    .text_size(text::small())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(head.clone().test_text(head.clone())),
                            )
                            .children(lines.iter().map(|line| {
                                div()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(line.clone().test_text(line.clone()))
                            }))
                    }))
            })
            .build(w, cx)
        })
        .on_hint_click(|_, w, cx| screens::open_changes(w, cx))
        .when_some(single_repo, |d, (project_repo, member)| {
            d.on_context_menu(move |_| repo_context_menu(project_repo.clone(), member.clone()))
        })
        .child(div().flex_none().child(ui::signal_dot(summary_signal, cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(summary_label),
        )
        .child(
            div()
                .flex_none()
                .text_color(t.muted)
                .child(Icon::Chevron.size(control::SMALL_ICON)),
        );

    let warning_rows =
        warnings.into_iter().map(|warning| {
            let RepoWarning {
                ix,
                label,
                signal,
                tip_lines,
                project_repo,
                member,
            } = warning;
            let color = if signal == Signal::Fail {
                t.fail
            } else {
                t.wait
            };
            ui::pressable(("overview.repo.warning", ix))
                .test_support()
                .role(Role::Button)
                .tab_index(0)
                .aria_label(label.clone())
                .w_full()
                .min_w_0()
                .gap(space::XS)
                .px(space::XS)
                .py(space::XXS)
                .rounded(radius::ITEM)
                .hover(|s| s.bg(t.hover))
                .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                .on_context_menu(move |_| repo_context_menu(project_repo.clone(), member.clone()))
                .tooltip(move |w, cx| {
                    let lines = tip_lines.clone();
                    Tooltip::element(move |_, cx| {
                        let t = theme(cx);
                        div().flex().flex_col().gap(space::XXS).children(
                            lines.iter().enumerate().map(|(i, line)| {
                                let d = div()
                                    .text_size(if i == 0 { text::small() } else { text::label() })
                                    .text_color(if i == 0 { t.fg } else { t.muted })
                                    .child(line.clone().test_text(line.clone()));
                                if i == 0 {
                                    d.font_weight(FontWeight::SEMIBOLD)
                                } else {
                                    d
                                }
                            }),
                        )
                    })
                    .build(w, cx)
                })
                .on_hint_click(|_, w, cx| screens::open_changes(w, cx))
                .child(div().flex_none().child(ui::signal_dot(signal, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::label())
                        .text_color(color)
                        .child(label),
                )
        });

    Some(
        div()
            .id("room.repos")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(summary_row)
            .children(warning_rows)
            .into_any_element(),
    )
}

fn repo_context_menu(project_repo: String, member: Option<String>) -> ui::Menu {
    let menu = ui::Menu::default().item("Project settings…", move |_, cx| {
        crate::settings::open_project(cx, project_repo.clone());
    });
    match member {
        Some(repo) => menu
            .separator()
            .item("Remove from session…", move |window, cx| {
                crate::sessions::provision::remove_member(repo.clone(), window, cx)
            }),
        None => menu,
    }
}

fn in_progress_label(op: &InProgress) -> &'static str {
    match op {
        InProgress::Merge => "Merge in progress",
        InProgress::Rebase => "Rebase in progress",
        InProgress::CherryPick => "Cherry-pick in progress",
        InProgress::Revert => "Revert in progress",
        InProgress::Bisect => "Bisect in progress",
    }
}

fn needs_mr_upstream(tasks: &[Task], plans: &[StepView]) -> bool {
    tasks
        .iter()
        .filter(|t| !t.done)
        .any(|t| mentions_mr(&t.title))
        || plans
            .iter()
            .filter(|p| !matches!(p.state, StepState::Settled(_)))
            .any(|p| mentions_mr(&p.step.item))
}

fn mentions_mr(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("merge request")
        || lower.contains("pull request")
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| matches!(w, "mr" | "pr"))
}

#[cfg(test)]
mod tests {
    use super::mentions_mr;

    #[test]
    fn detects_mr_step_titles() {
        assert!(mentions_mr("MR to dev per repo"));
        assert!(mentions_mr("Open a pull request"));
        assert!(mentions_mr("Create PR for web"));
        assert!(!mentions_mr("Format markdown"));
        assert!(!mentions_mr("Update prompt copy"));
    }
}
