use std::ops::Range;

use detached_core::plugins::Row;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Role,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, uniform_list,
};
use render::{Markdown, MarkdownOptions};

use super::{View, row_tooltip};
use ui::key_hints::HintClick;
use ui::{self, space, theme};

impl View {
    pub(super) fn selected(&self, cx: &App) -> Option<&Row> {
        let row = self.selected.as_ref()?;
        let rows = self.rows_res.as_ref()?.read(cx);
        (rows.error.is_none() && !rows.loading() && rows.value.as_ref()?.contains(row))
            .then_some(row)
    }

    pub(super) fn selected_for_display(&self, cx: &App) -> Option<&Row> {
        let row = self.selected.as_ref()?;
        let rows = self.rows_res.as_ref()?.read(cx);
        (rows.error.is_none() && rows.value.as_ref()?.contains(row)).then_some(row)
    }

    pub(super) fn sync_detail(&mut self, body: &str, cx: &mut Context<Self>) {
        if self.detail_md.as_ref().is_none_or(|(k, _)| k != body) {
            let opts = MarkdownOptions {
                breaks: true,
                escape_html: true,
                ..MarkdownOptions::default()
            };
            let md = cx.new(|cx| Markdown::new(body.to_owned(), opts, cx));
            self.detail_md = Some((body.to_owned(), md));
        }
    }

    fn open_row_url(&self, row: &Row, notify_missing: bool, cx: &mut App) -> bool {
        let Some(field) = self
            .current
            .as_ref()
            .and_then(|(_, tab)| tab.url.as_deref())
        else {
            return false;
        };
        if let Some(url) = row_url(row, field) {
            cx.open_url(&url);
            return true;
        }
        if notify_missing {
            super::super::say("Selected row has no http(s) URL".into(), false, cx);
        }
        false
    }

    pub(super) fn open_selected_url(&self, notify_missing: bool, cx: &mut App) -> bool {
        let Some(row) = self.selected(cx) else {
            if notify_missing {
                super::super::say("Select a row first".into(), false, cx);
            }
            return false;
        };
        self.open_row_url(row, notify_missing, cx)
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        match e.keystroke.key.as_str() {
            "down" | "up" => {
                let Some(rows) = self
                    .rows_res
                    .as_ref()
                    .and_then(|r| r.read(cx).value.as_ref())
                else {
                    return;
                };
                if rows.is_empty() {
                    return;
                }
                let at = self
                    .selected
                    .as_ref()
                    .and_then(|sel| rows.iter().position(|r| r == sel));
                let step = if e.keystroke.key == "down" { 1 } else { -1 };
                let last = rows.len() as isize - 1;
                let next = at.map_or(0, |i| (i as isize + step).clamp(0, last)) as usize;
                self.selected = Some(rows[next].clone());
                self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                if !self.focus.is_focused(window) {
                    window.focus(&self.focus, cx);
                }
                cx.stop_propagation();
                cx.notify();
            }
            "enter" if self.open_selected_url(false, cx) => {
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(super) fn rows_list(
        &self,
        row_count: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let list = (row_count > 0).then(|| {
            uniform_list(
                "plugin.rows.list",
                row_count,
                cx.processor(|v, range: Range<usize>, _, cx| {
                    let Some((_, tab)) = &v.current else {
                        return Vec::new();
                    };
                    let columns = tab.columns.clone();
                    let (start, slice) = v
                        .rows_res
                        .as_ref()
                        .and_then(|res| res.read(cx).value.as_ref())
                        .map(|all| {
                            let start = range.start.min(all.len());
                            let end = range.end.min(all.len());
                            (start, all[start..end].to_vec())
                        })
                        .unwrap_or_default();
                    let t = theme(cx);
                    let color = t.selected;
                    let hover = t.hover;
                    slice
                        .into_iter()
                        .enumerate()
                        .map(|(offset, row)| {
                            let i = start + offset;
                            let click_value = row.clone();
                            let enter_value = row.clone();
                            let label = row_label(&row, &columns);
                            let selected = v.selected.as_ref() == Some(&row);
                            let tip = SharedString::from(label.clone());
                            ui::pressable(SharedString::from(format!("plugin.row.{i}")))
                                .test_support()
                                .role(Role::ListItem)
                                .aria_label(label)
                                .aria_selected(selected)
                                .tab_index(0)
                                .tooltip(move |window, cx| row_tooltip(tip.clone(), window, cx))
                                .w_full()
                                .h(theme::control::height())
                                .gap(space::MD)
                                .px(space::SM)
                                .when(selected, |d| d.bg(color))
                                .focus_visible(|d| d.bg(hover))
                                .hover(|d| d.bg(hover))
                                .on_hint_click(cx.listener(move |v, _, window, cx| {
                                    v.selected = Some(click_value.clone());
                                    window.focus(&v.focus, cx);
                                    cx.notify();
                                }))
                                .on_key_down(cx.listener(move |v, e: &KeyDownEvent, _, cx| {
                                    if !e.keystroke.modifiers.modified()
                                        && e.keystroke.key == "enter"
                                    {
                                        v.selected = Some(enter_value.clone());
                                        if v.open_row_url(&enter_value, false, cx) {
                                            cx.stop_propagation();
                                        }
                                        cx.notify();
                                    }
                                }))
                                .children(columns.iter().map(|(key, _)| {
                                    table_cell(row.get(key).map(cell_text).unwrap_or_default())
                                }))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
        });
        div()
            .id("plugin.rows")
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .role(Role::List)
            .aria_label("Plugin rows")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .children(list)
            .when(row_count == 0, |d| d.child("No rows"))
    }
}

pub(super) fn row_url(row: &Row, field: &str) -> Option<String> {
    let url = row.get(field)?.as_str()?.trim();
    (url.starts_with("https://") || url.starts_with("http://")).then(|| url.to_owned())
}

pub(super) fn row_label(row: &Row, columns: &[(String, String)]) -> String {
    let primary = if columns.iter().any(|(key, _)| key == "id") {
        None
    } else {
        row.get("id")
            .map(|value| format!("ID {}", cell_text(value)))
    };
    primary
        .into_iter()
        .chain(columns.iter().filter_map(|(key, heading)| {
            row.get(key)
                .map(|value| format!("{heading} {}", cell_text(value)))
        }))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(super) fn table_cell(text: String) -> gpui_kit::Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .child(text.replace(['\r', '\n'], " "))
}

pub(super) fn cell_text(value: &serde_json::Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}
