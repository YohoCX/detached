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

/// The current branch's latest pipeline; a click opens Pipelines. It also runs `pipeline.run`.
pub struct PipelineBadge {
    scope: ScopeId,
    repo: Option<String>,
    latest: Option<Interest<Vec<Pipeline>>>,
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
            repo: None,
            latest: None,
            _run: run,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let repo = Workspace::get(cx)
            .session_current()
            .filter(|r| {
                Repo::get(cx, r)
                    .and_then(Repo::status)
                    .is_some_and(|st| st.upstream.is_some())
            })
            .map(String::from);
        if scope.id() != &self.scope || repo != self.repo {
            self.scope = scope.id().clone();
            self.repo = repo;
            self.latest = self.repo.as_ref().map(|repo| {
                Interest::shared_view(forge::pipelines(cx, scope, repo, None, false), cx)
            });
        }
    }
}

impl Render for PipelineBadge {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let latest = self.latest.as_ref().map(|l| l.read(cx));
        let Some(p) = latest.and_then(|l| l.value.as_ref()?.first()) else {
            return div().hidden().into_any_element();
        };
        if !matches!(
            p.status,
            PipelineStatus::Failed
                | PipelineStatus::Running
                | PipelineStatus::Pending
                | PipelineStatus::Success
        ) {
            return div().hidden().into_any_element();
        }
        let t = theme(cx);
        let (glyph, status) = (glyph(&p.status), name(&p.status));
        let stale = latest.and_then(|resource| resource.error.as_ref());
        let label = if stale.is_some() {
            format!("{status} · stale")
        } else {
            status.to_string()
        };
        let tip = stale.map_or_else(
            || format!("Pipeline #{}: {status}", p.id),
            |error| {
                format!(
                    "Last known pipeline #{}: {status}. Could not refresh: {error}",
                    p.id
                )
            },
        );
        let text_color = if p.status == PipelineStatus::Success && stale.is_none() {
            t.muted
        } else {
            t.fg
        };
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
            .on_hint_click(|_, window, cx| dock::open("pipelines", window, cx))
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
