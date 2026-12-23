//! The tabs of the tools, and what stands in place of a tab that cannot be shown.

use std::sync::Arc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::dock::{Panel, PanelEvent, PanelInfo, PanelState, PanelView};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::FluentBuilder,
};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, space, theme};

use super::{DocKind, DocTab, close_doc, current_area, doc, open, panes};
use crate::pages::Badge;
use crate::panel::{self, ToolSpec};

pub(super) struct Tab {
    app: ToolSpec,
    /// Built when first on screen: a hidden view would load and fetch for nobody.
    pub(super) view: Option<AnyView>,
}

impl Tab {
    pub fn new(app: ToolSpec, cx: &mut App) -> Entity<Tab> {
        cx.new(|_| Tab { app, view: None })
    }

    pub(super) fn mount(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(view) = &self.view {
            return view.clone();
        }
        let view = (self.app.view)(window, cx);
        self.view = Some(view.clone());
        view
    }
}

pub(super) struct ToolDocs;

fn tool(doc: &Doc, cx: &App) -> Option<ToolSpec> {
    let Doc::Tool { name, .. } = doc else {
        return None;
    };
    panel::tools(cx).into_iter().find(|a| a.name == name)
}

impl DocKind for ToolDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::Tool { tab, .. } => tab.clone().into(),
            _ => "doc.tool".into(),
        }
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        tool(doc, cx).map_or_else(
            || match doc {
                Doc::Tool { name, .. } => name.clone().into(),
                _ => "Unavailable tool".into(),
            },
            |app| app.title.into(),
        )
    }

    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let app = tool(doc, cx)?;
        Some(crate::keymap::tip(app.title, app.action?, cx).into())
    }

    fn says(&self, doc: &Doc, cx: &App) -> Option<Badge> {
        tool(doc, cx)?.badge?(cx)
    }

    fn view(&self, doc: &mut Doc, read_only: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let app = tool(doc, cx);
        if !read_only && let Some(app) = app {
            return Tab::new(app, cx).into();
        }
        let name = self.title(doc, None, cx);
        cx.new(|_| ToolStub {
            name,
            app,
            owner: None,
        })
        .into()
    }
    fn activated(&self, view: &AnyView, w: &mut Window, cx: &mut App) {
        if let Ok(tab) = view.clone().downcast::<Tab>()
            && let Some(shown) = tab.read(cx).app.shown
        {
            shown(w, cx);
        }
    }
    fn repo(&self, view: &AnyView, cx: &App) -> Option<String> {
        let tab = view.clone().downcast::<Tab>().ok()?;
        let tab = tab.read(cx);
        (tab.app.repo?)(tab.view.as_ref()?, cx)
    }
    fn all_repos(&self, view: &AnyView, cx: &App) -> bool {
        let Ok(tab) = view.clone().downcast::<Tab>() else {
            return false;
        };
        let tab = tab.read(cx);
        let (Some(repo), Some(view)) = (tab.app.repo, tab.view.as_ref()) else {
            return false;
        };
        repo(view, cx).is_none()
    }
}

pub(super) struct ToolStub {
    name: SharedString,
    app: Option<ToolSpec>,
    pub(super) owner: Option<WeakEntity<DocTab>>,
}

impl ToolStub {
    fn live_tool(&self, cx: &App) -> Option<&'static str> {
        let app = self.app?;
        let tab = self.owner.as_ref()?.upgrade()?;
        let w = Workspace::get(cx);
        (tab.read(cx).machine == w.scope().id().machine
            && tab.read(cx).workspace.as_deref() == w.id()
            && !w.session_tab_only()
            && w.scope().is_connected())
        .then_some(app.name)
    }
}

impl Render for ToolStub {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reason = if self.app.is_some() {
            "This tool works only in a live mission."
        } else {
            "This tool is unavailable in this build."
        };
        div()
            .id("dock.toolUnavailable")
            .test_support()
            .aria_label(format!("{}: {reason}", self.name))
            .p(space::XL)
            .flex()
            .flex_col()
            .items_start()
            .gap(space::MD)
            .child(self.name.clone())
            .child(div().text_color(theme(cx).muted).child(reason))
            .when_some(self.live_tool(cx), |d, name| {
                d.child(
                    ui::button("dock.tool.openLive", "Open in the mission", cx)
                        .role(Role::Button)
                        .aria_label("Open in the mission")
                        .test_support()
                        .tab_index(0)
                        .on_hint_click(cx.listener(move |this, _, w, cx| {
                            if this.live_tool(cx) == Some(name) {
                                open(name, w, cx);
                            }
                        })),
                )
            })
            .child(
                ui::quiet_button("dock.tool.close", "Close saved tab", cx)
                    .role(Role::Button)
                    .aria_label("Close saved tab")
                    .test_support()
                    .tab_index(0)
                    .on_hint_click(cx.listener(|this, _, w, cx| {
                        if let Some(tab) = this.owner.as_ref().and_then(WeakEntity::upgrade) {
                            close_doc(tab, w, cx);
                        }
                    })),
            )
    }
}

impl Render for Tab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.mount(window, cx);
        div().flex().flex_col().size_full().min_h_0().child(view)
    }
}

/// A saved panel this build does not have; it saves back what it was given.
pub(super) struct Missing {
    state: PanelState,
    name: &'static str,
    focus: FocusHandle,
}

impl Missing {
    pub(super) fn title(&self) -> SharedString {
        if self.name == doc::NAME
            && let PanelInfo::Panel(v) = &self.state.info
            && let Some(doc) = v.get("doc").and_then(serde_json::Value::as_object)
            && let Some((kind, data)) = doc.iter().next()
        {
            return data
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(kind)
                .to_string()
                .into();
        }
        self.name.into()
    }
}

impl EventEmitter<PanelEvent> for Missing {}

impl Focusable for Missing {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Missing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = SharedString::from(format!("“{}” is not in this build", self.title()));
        let missing = cx.weak_entity();
        div()
            .id("dock.missing")
            .test_support()
            .aria_label(text.clone())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap(space::MD)
            .p(space::XL)
            .text_color(theme(cx).muted)
            .child(text)
            .child(
                ui::quiet_button("dock.missing.close", "Close saved tab", cx)
                    .role(Role::Button)
                    .aria_label("Close saved tab")
                    .test_support()
                    .tab_index(0)
                    .on_hint_click(move |_, window, cx| {
                        if let Some(area) = current_area(cx)
                            && let Some(missing) = missing.upgrade()
                        {
                            let id = missing.panel_id(cx);
                            panes::confirm_close(area, vec![id], None, window, cx);
                        }
                    }),
            )
    }
}

impl Panel for Missing {
    fn panel_name(&self) -> &'static str {
        self.name
    }

    fn dump(&self, _: &App) -> PanelState {
        self.state.clone()
    }
}

pub(super) fn missing(state: &PanelState, cx: &mut App) -> Arc<dyn PanelView> {
    // Leaked once per unknown name in a saved layout: `panel_name` is `&'static`.
    let name = Box::leak(state.panel_name.clone().into_boxed_str());
    let state = state.clone();
    Arc::new(cx.new(|cx| Missing {
        state,
        name,
        focus: cx.focus_handle(),
    }))
}
