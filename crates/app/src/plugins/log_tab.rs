use std::ops::Range;

use detached_core::plugins::{Plugin, Scope as PluginScope};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, ClipboardItem, Context, Div,
    InteractiveElement, IntoElement, ListHorizontalSizingBehavior, ParentElement, Pixels, Render,
    Stateful, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder, uniform_list,
};
use kernel::calls::Scope;
use kernel::resource::Interest;
use kit::basis::{Icon, column, row, small, tiny};
use kit::controls::{button, icon_button, tag};
use kit::patterns::{banner, empty};
use kit::tokens::{height, radius, space, text};
use kit::{Tone, colors, theme};

pub(super) struct LogView {
    plugin_scope: PluginScope,
    plugin_id: String,
    list: Interest<Vec<Plugin>>,
    log: Option<Interest<String>>,
    lines: Vec<String>,
    widest: usize,
    raw: String,
    scroll: UniformListScrollHandle,
    stick: bool,
    offset: Pixels,
    _sub: Option<Subscription>,
}

pub(super) fn view(
    scope: Scope,
    plugin_scope: PluginScope,
    plugin_id: String,
    cx: &mut App,
) -> AnyView {
    cx.new(|cx| {
        let list = Interest::shared_view(kernel::plugins::list(cx, scope.clone()), cx);
        let log_res = kernel::plugins::log(cx, scope, plugin_scope.clone(), plugin_id.clone());
        let log = Interest::view(log_res.clone(), cx);
        let sub = cx.observe(&log_res, |this: &mut LogView, _, cx| {
            this.sync(cx);
        });
        let mut view = LogView {
            plugin_scope,
            plugin_id,
            list,
            log: Some(log),
            lines: vec![],
            widest: 0,
            raw: String::new(),
            scroll: UniformListScrollHandle::new(),
            stick: true,
            offset: Pixels::ZERO,
            _sub: Some(sub),
        };
        view.sync(cx);
        view
    })
    .into()
}

impl LogView {
    pub(super) fn title(&self, cx: &App) -> String {
        let name = self
            .plugin(cx)
            .filter(|p| !p.manifest.name.is_empty())
            .map_or(self.plugin_id.as_str(), |p| p.manifest.name.as_str());
        format!("{name} · Logs")
    }

    pub(super) fn detach(&mut self) {
        self.log = None;
        self._sub = None;
    }

    fn plugin<'a>(&self, cx: &'a App) -> Option<&'a Plugin> {
        self.list
            .read(cx)
            .value
            .as_deref()?
            .iter()
            .find(|p| p.scope == self.plugin_scope && p.manifest.id == self.plugin_id)
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(log) = &self.log else {
            return;
        };
        let Some(text) = log.read(cx).value.as_ref() else {
            return;
        };
        if *text == self.raw {
            return;
        }
        self.raw = text.clone();
        self.lines = text.lines().map(str::to_owned).collect();
        self.widest = self
            .lines
            .iter()
            .enumerate()
            .max_by_key(|(_, line)| line.len())
            .map_or(0, |(i, _)| i);
        if self.stick && !self.lines.is_empty() {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn lines_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let row = cx.processor(|this, range: Range<usize>, _, _| {
            range
                .map(|ix| {
                    let line = this.lines[ix].clone();
                    div()
                        .id(("plugin.log.line", ix))
                        .test_support()
                        .aria_label(line.clone())
                        .h(height::line())
                        .whitespace_nowrap()
                        .child(line)
                })
                .collect::<Vec<_>>()
        });
        let lines = uniform_list("plugin.log.lines", self.lines.len(), row)
            .track_scroll(&self.scroll)
            .with_width_from_item(Some(self.widest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .flex_1()
            .min_h_0()
            .font_family(theme(cx).mono.clone())
            .text_size(text::code())
            .line_height(height::line());
        let c = colors(cx);
        column()
            .flex_1()
            .min_h_0()
            .p(space::SM)
            .rounded(radius::ROW)
            .bg(c.code)
            .text_color(c.t1)
            .overflow_hidden()
            .child(lines)
            .into_any_element()
    }

    fn head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let title = self.title(cx);
        let whose = match self.plugin_scope {
            PluginScope::Global => "Every workspace",
            PluginScope::Workspace(_) => "This workspace",
        };
        let named = row()
            .flex_1()
            .child(
                div()
                    .id("plugin.log.title")
                    .test_support()
                    .aria_label(title.clone())
                    .min_w_0()
                    .child(small(title).strong()),
            )
            .child(said("plugin.log.scope", whose).child(small(whose).faint()))
            .when(self.plugin(cx).is_some_and(|p| p.dev), |d| {
                d.child(said("plugin.log.dev", "In development").child(tag("In development")))
            });
        let follow = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.stick = true;
            this.scroll.scroll_to_bottom();
            cx.notify();
        });
        let refresh = cx.listener(|this, _: &ClickEvent, _, cx| {
            if let Some(log) = &this.log {
                log.refresh(cx);
            }
        });
        let text = self.raw.clone();
        row()
            .id("plugin.log.header")
            .test_support()
            .flex_none()
            .w_full()
            .min_h(height::control())
            .px(space::ROW)
            .child(named)
            .child(match self.stick {
                true => said("plugin.log.following", "Following")
                    .child(tiny("Following").dim())
                    .into_any_element(),
                false => button("plugin.log.follow", "Follow")
                    .quiet()
                    .on_click(follow)
                    .into_any_element(),
            })
            .child(icon_button("plugin.log.refresh", Icon::Refresh, "Refresh").on_click(refresh))
            .child(
                icon_button("plugin.log.copy", Icon::Copy, "Copy the log")
                    .disabled(text.is_empty())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }),
            )
    }
}

/// Words that keep their width.
fn said(id: &'static str, words: &'static str) -> ObservedElement<Stateful<Div>> {
    div().id(id).test_support().flex_none().aria_label(words)
}

impl Render for LogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (at, max) = {
            let s = self.scroll.0.borrow();
            (s.base_handle.offset().y, s.base_handle.max_offset().y)
        };
        if at != self.offset {
            (self.offset, self.stick) = (at, -at >= max - space::XS);
        }
        let error = self.log.as_ref().and_then(|l| l.read(cx).error.clone());
        let body = if let Some(error) = error {
            banner("plugin.log.error", error)
                .tone(Tone::Bad)
                .into_any_element()
        } else if self.lines.is_empty() {
            empty("Nothing in the log yet.")
                .id("plugin.log.empty")
                .into_any_element()
        } else {
            self.lines_el(cx)
        };
        column()
            .id("plugin.log")
            .test_support()
            .size_full()
            .child(self.head(cx))
            .child(body)
    }
}
