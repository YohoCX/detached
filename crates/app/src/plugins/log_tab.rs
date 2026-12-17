use std::ops::Range;

use detached_core::plugins::{Plugin, Scope as PluginScope};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClipboardItem, Context, FontWeight, InteractiveElement,
    IntoElement, ListHorizontalSizingBehavior, ParentElement, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, uniform_list,
};
use kernel::calls::Scope;
use kernel::resource::Interest;
use ui::key_hints::HintClick;
use ui::theme::{mono, space};
use ui::{self, page, text, theme};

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
        let row = cx.processor(|this, range: Range<usize>, _, cx| {
            let fg = theme(cx).fg;
            range
                .map(|ix| {
                    let line = this.lines[ix].clone();
                    div()
                        .id(("plugin.log.line", ix))
                        .test_support()
                        .aria_label(line.clone())
                        .h(ui::theme::rail::meta_row())
                        .px(space::XL)
                        .text_color(fg)
                        .whitespace_nowrap()
                        .child(line)
                })
                .collect::<Vec<_>>()
        });
        uniform_list("plugin.log.lines", self.lines.len(), row)
            .track_scroll(&self.scroll)
            .with_width_from_item(Some(self.widest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .flex_1()
            .min_h_0()
            .bg(theme(cx).code)
            .font_family(mono(cx))
            .text_size(text::small())
            .line_height(ui::theme::rail::meta_row())
            .into_any_element()
    }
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
        let t = theme(cx);
        let is_dev = self.plugin(cx).is_some_and(|p| p.dev);
        let title = self.title(cx);
        let scope_label = match self.plugin_scope {
            PluginScope::Global => "Global",
            PluginScope::Workspace(_) => "Workspace",
        };
        let error = self.log.as_ref().and_then(|l| l.read(cx).error.clone());
        let copy_text = self.raw.clone();
        let has_text = !self.raw.is_empty();

        let header = div()
            .id("plugin.log.header")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .h(ui::theme::forge::bar())
            .px(space::XL)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .min_w_0()
                    .child(
                        div()
                            .id("plugin.log.title")
                            .test_support()
                            .aria_label(title.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .child(page::tag("plugin.log.scope", scope_label, cx))
                    .when(is_dev, |d| {
                        d.child(
                            ui::badge("DEV", t.wait, cx)
                                .id("plugin.log.dev")
                                .aria_label("DEV")
                                .test_support(),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .when(self.stick, |d| {
                        d.child(
                            div()
                                .id("plugin.log.following")
                                .test_support()
                                .aria_label("Following")
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child("Following"),
                        )
                    })
                    .when(!self.stick, |d| {
                        d.child(
                            ui::quiet_button("plugin.log.follow", "Follow", cx)
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.stick = true;
                                    this.scroll.scroll_to_bottom();
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        ui::quiet_button("plugin.log.refresh", "Refresh", cx)
                            .test_support()
                            .tab_index(0)
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                if let Some(log) = &this.log {
                                    log.refresh(cx);
                                }
                            })),
                    )
                    .child(
                        ui::disabled(
                            ui::quiet_button("plugin.log.copy", "Copy", cx)
                                .role(Role::Button)
                                .when(!has_text, |b| b.opacity(0.5))
                                .when(has_text, |b| {
                                    b.tab_index(0).on_hint_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_text.clone(),
                                        ));
                                    })
                                }),
                            !has_text,
                        )
                        .test_support(),
                    ),
            );

        let body = if let Some(err) = error {
            div()
                .p(space::XL)
                .child(page::error("plugin.log.error", err, cx))
                .into_any_element()
        } else if self.lines.is_empty() {
            div()
                .id("plugin.log.empty")
                .test_support()
                .aria_label("No log entries yet.")
                .flex_1()
                .p(space::XL)
                .bg(t.code)
                .text_color(t.muted)
                .child(SharedString::from("No log entries yet."))
                .into_any_element()
        } else {
            self.lines_el(cx)
        };

        div()
            .id("plugin.log")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(body)
    }
}
