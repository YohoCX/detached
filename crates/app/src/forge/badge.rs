use std::collections::{HashMap, HashSet};

use detached_core::types::{Pipeline, PipelineStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};

use super::{Pipelines, color, glyph, name};
use crate::actions::{self, Group, Registration};
use crate::dock;
use crate::ui::key_hints::HintClick;
use crate::ui::{self, radius, space, theme};
use kernel::calls::ScopeId;
use kernel::forge;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

fn severity(s: &PipelineStatus) -> Option<u8> {
    match s {
        PipelineStatus::Failed => Some(3),
        PipelineStatus::Running => Some(2),
        PipelineStatus::Pending => Some(1),
        PipelineStatus::Success => Some(0),
        _ => None,
    }
}

/// The worst/active pipeline across all session repos; a click opens Pipelines on that repo.
pub struct PipelineBadge {
    scope: ScopeId,
    repos: Vec<String>,
    latest: HashMap<String, Interest<Vec<Pipeline>>>,
    _run: Registration,
    _subscriptions: Vec<Subscription>,
}

impl PipelineBadge {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let run = actions::register(
            cx,
            "pipeline.run",
            "Run Pipeline…",
            Group::Vcs,
            |window, cx| {
                let target = dock::active_repo(cx);
                if let Some(view) = dock::open_view::<Pipelines>("pipelines", window, cx) {
                    view.update(cx, |p, cx| p.open_run_for(target, window, cx));
                }
            },
        );
        let subscriptions = vec![Workspace::observe(cx, |this, cx| {
            this.sync(cx);
            cx.notify();
        })];
        let mut this = PipelineBadge {
            scope: Workspace::get(cx).scope().id().clone(),
            repos: Vec::new(),
            latest: HashMap::new(),
            _run: run,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repos: Vec<String> = w
            .session_repos()
            .iter()
            .filter(|r| {
                Repo::get(cx, &r.path)
                    .and_then(Repo::status)
                    .is_some_and(|st| st.upstream.is_some())
            })
            .map(|r| r.path.clone())
            .collect();
        let scope_changed = scope.id() != &self.scope;
        if !scope_changed && repos == self.repos {
            return;
        }
        if scope_changed {
            self.latest.clear();
        }
        self.scope = scope.id().clone();
        self.repos = repos;
        let active: HashSet<&str> = self.repos.iter().map(String::as_str).collect();
        self.latest.retain(|r, _| active.contains(r.as_str()));
        for repo in &self.repos {
            self.latest.entry(repo.clone()).or_insert_with(|| {
                let list = forge::pipelines(cx, scope.clone(), repo, None, false);
                Interest::shared_view(list, cx)
            });
        }
    }
}

impl Render for PipelineBadge {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries: Vec<(&str, &Pipeline, Option<&str>, u8)> = self
            .repos
            .iter()
            .filter_map(|repo| {
                let resource = self.latest.get(repo)?.read(cx);
                let p = resource.value.as_ref()?.first()?;
                let rank = severity(&p.status)?;
                Some((repo.as_str(), p, resource.error.as_deref(), rank))
            })
            .collect();
        let w = Workspace::get(cx);
        let current = w.session_current();
        let Some(&(target_repo, p, stale, _)) = entries.iter().max_by(|a, b| {
            a.3.cmp(&b.3)
                .then_with(|| (Some(a.0) == current).cmp(&(Some(b.0) == current)))
                .then_with(|| a.1.created.cmp(&b.1.created))
        }) else {
            return div().hidden().into_any_element();
        };
        let t = theme(cx);
        let (glyph, status) = (glyph(&p.status), name(&p.status));
        let label = if stale.is_some() {
            format!("{status} · stale")
        } else {
            status.clone()
        };
        let tip = if w.session_repos().len() >= 2 {
            entries
                .iter()
                .map(|(repo, p, err, _)| {
                    let repo_name = w.name_of(repo);
                    let st = name(&p.status);
                    match err {
                        Some(error) => format!(
                            "{repo_name}: Last known pipeline #{}: {st}. Could not refresh: {error}",
                            p.id
                        ),
                        None => format!("{repo_name}: Pipeline #{}: {st}", p.id),
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            stale.map_or_else(
                || format!("Pipeline #{}: {status}", p.id),
                |error| {
                    format!(
                        "Last known pipeline #{}: {status}. Could not refresh: {error}",
                        p.id
                    )
                },
            )
        };
        let text_color = if p.status == PipelineStatus::Success && stale.is_none() {
            t.muted
        } else {
            t.fg
        };
        let target = target_repo.to_string();
        ui::pressable("pipeline.badge")
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{glyph}{label}"))
            .aria_description(tip.clone())
            .tab_index(0)
            .gap(space::SM)
            .h(ui::theme::control::height())
            .px(space::MD)
            .rounded(radius::WIDGET)
            .whitespace_nowrap()
            .hover(|s| s.bg(t.hover))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_hint_click(move |_, window, cx| {
                if let Some(view) = dock::open_view::<Pipelines>("pipelines", window, cx) {
                    let repo = target.clone();
                    view.update(cx, |p, cx| p.show_repo(repo, cx));
                }
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .size(ui::theme::control::ICON)
                    .items_center()
                    .justify_center()
                    .text_color(color(&p.status, cx))
                    .child(glyph)
                    .when(stale.is_some(), |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .right_0()
                                .size(space::XS)
                                .rounded_full()
                                .bg(t.warning),
                        )
                    }),
            )
            .child(div().text_color(text_color).child(status))
            .into_any_element()
    }
}
