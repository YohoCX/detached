use detached_core::types::RepoInfo;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
};
use kernel::repo::Repo;
use kernel::workspace::Workspace;

use super::{activity::MonitoredRepo, checkouts::branch_label};
use crate::{forge, util};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::segment;
use ui::{self, page::labeled, radius, space, text, theme};

pub(super) fn block(rows: Vec<AnyElement>, cx: &App) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .gap(space::SM)
        .child(super::section_label(
            "overview.repositories",
            "Repositories",
            cx,
        ))
        .children(rows)
}

pub(super) fn row(index: usize, repo: &RepoInfo, monitor: &MonitoredRepo, cx: &App) -> AnyElement {
    let t = theme(cx);
    let status = Repo::get(cx, &repo.path).and_then(|r| r.status.as_ref());
    let branch = match status {
        Some(Ok(s)) => branch_label(s),
        Some(Err(_)) => "Status unavailable".into(),
        None => "Loading status…".into(),
    };
    let (base, base_error) = match monitor.base(cx).map(|r| (&r.error, &r.value)) {
        Some((Some(e), _)) => ("Base unavailable".into(), Some(e.clone())),
        Some((None, Some(b))) => match &b.comparison {
            Ok(c) => (
                format!("Base {} · ↑{} ↓{}", b.reference, c.ahead, c.behind),
                None,
            ),
            Err(e) => (
                format!("Base {} · comparison unavailable", b.reference),
                Some(e.to_string()),
            ),
        },
        _ => ("Loading base…".into(), None),
    };
    let mr_error = monitor.mr_lookup(cx).and_then(|r| r.error.as_ref());
    let w = Workspace::get(cx);
    let member = (w.sessions().iter())
        .find(|s| s.id == w.session_id())
        .and_then(|s| s.members.iter().find(|m| m.path == repo.path))
        .map(|m| m.repo.clone());
    let upstream = status
        .and_then(|s| s.as_ref().ok())
        .map(|s| match s.upstream.as_deref() {
            Some(r) if s.upstream_gone => format!("Upstream {r} · gone"),
            Some(r) if s.head.is_some() => format!("Upstream {r} · ↑{} ↓{}", s.ahead, s.behind),
            Some(r) => format!("Upstream {r}"),
            None => "No upstream".into(),
        });
    let mr = monitor.mr(cx).map(|mr| {
        let path = repo.path.clone();
        if let Some(mr) = mr {
            let number = mr.number;
            let state = if mr.draft { "Draft" } else { "Open" };
            let label = format!(
                "{} · {state} · {}",
                forge::number(mr),
                util::first_line(forge::bare_title(mr))
            );
            let tip = label.clone();
            ui::pressable_shrink(("overview.repo.mr", index))
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .max_w_full()
                .px(space::XS)
                .py(space::XXS)
                .rounded(radius::ITEM)
                .text_color(t.fg)
                .font_weight(FontWeight::MEDIUM)
                .hover(|d| d.bg(t.hover))
                .child(div().min_w_0().truncate().child(label))
                .on_hint_click(move |_, w, cx| forge::show_mr(cx, w, path.clone(), number))
        } else {
            ui::quiet_button(("overview.repo.createMr", index), "Create MR", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Create MR")
                .h(segment::height())
                .on_hint_click(move |_, w, cx| forge::create_mr_for(path.clone(), w, cx))
        }
    });
    let repo_tip = repo.name.clone();
    let branch_tip = branch.clone();
    let base_tip = base_error.unwrap_or_else(|| base.clone());
    let pipeline = monitor.latest(cx).and_then(|r| {
        if let Some(e) = &r.error {
            let text = format!("Pipeline: {e}");
            let tip = text.clone();
            Some(
                labeled(("overview.repo.pipelineError", index), text)
                    .min_w_0()
                    .truncate()
                    .text_color(t.fail)
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .into_any_element(),
            )
        } else if let Some(p) = r.value.as_ref().and_then(|list| list.first()) {
            let label = format!("Pipeline #{} · {}", p.id, forge::name(&p.status));
            let tip = label.clone();
            Some(
                labeled(("overview.repo.pipeline", index), label)
                    .min_w_0()
                    .truncate()
                    .text_color(forge::color(&p.status, cx))
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .into_any_element(),
            )
        } else {
            None
        }
    });
    let mr_cell = div()
        .flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(space::XS)
        .children(mr)
        .when_some(mr_error, |d, e| {
            let text = format!("MR: {e}");
            let tip = text.clone();
            d.child(
                labeled(("overview.repo.mrError", index), text)
                    .min_w_0()
                    .truncate()
                    .text_color(t.fail)
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
            )
        });
    let project_repo = member.clone().unwrap_or_else(|| {
        repo.worktree_of
            .clone()
            .unwrap_or_else(|| repo.path.clone())
    });
    ui::card(div(), cx)
        .id(("overview.repo", index))
        .when(member.is_some(), |d| {
            d.tab_index(0)
                .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        })
        .on_context_menu(move |_| {
            let open_repo = project_repo.clone();
            let menu = ui::Menu::default().item("Project settings…", move |_, cx| {
                crate::settings::open_project(cx, open_repo.clone());
            });
            match member.clone() {
                Some(repo) => menu
                    .separator()
                    .item("Remove from session…", move |window, cx| {
                        crate::sessions::provision::remove_member(repo.clone(), window, cx)
                    }),
                None => menu,
            }
        })
        .flex()
        .flex_col()
        .min_w_0()
        .overflow_hidden()
        .gap(space::XS)
        .px(space::LG)
        .py(space::MD)
        .child(
            div()
                .flex()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(space::MD)
                .child(
                    labeled(("overview.repo.name", index), repo.name.clone())
                        .flex_initial()
                        .min_w_0()
                        .max_w(relative(0.5))
                        .truncate()
                        .text_size(text::body())
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(move |w, cx| Tooltip::new(repo_tip.clone()).build(w, cx)),
                )
                .child(
                    labeled(("overview.repo.branch", index), branch)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme::mono(cx))
                        .text_size(text::small())
                        .text_color(t.muted)
                        .tooltip(move |w, cx| Tooltip::new(branch_tip.clone()).build(w, cx)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(space::XS)
                .text_size(text::small())
                .text_color(t.muted)
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .overflow_hidden()
                        .items_center()
                        .gap(space::MD)
                        .child(
                            div().flex_1().min_w_0().overflow_hidden().child(
                                labeled(("overview.repo.base", index), base)
                                    .min_w_0()
                                    .truncate()
                                    .tooltip(move |w, cx| {
                                        let tip = base_tip.clone();
                                        Tooltip::element(move |_, _| {
                                            tip.clone().test_text(tip.clone())
                                        })
                                        .build(w, cx)
                                    }),
                            ),
                        )
                        .child(div().flex_1().min_w_0().overflow_hidden().when_some(
                            upstream,
                            |d, label| {
                                let tip = label.clone();
                                d.child(
                                    labeled(("overview.repo.upstream", index), label)
                                        .min_w_0()
                                        .truncate()
                                        .tooltip(move |w, cx| {
                                            Tooltip::new(tip.clone()).build(w, cx)
                                        }),
                                )
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .overflow_hidden()
                        .items_center()
                        .h(segment::height())
                        .gap(space::MD)
                        .child(mr_cell)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .children(pipeline),
                        ),
                ),
        )
        .into_any_element()
}
