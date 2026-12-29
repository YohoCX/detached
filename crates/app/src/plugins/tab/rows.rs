use detached_core::plugins::Row;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Div, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Role, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use kit::basis::{column, list, small, target};
use kit::colors;
use kit::controls::tip;
use kit::markdown::{Markdown, Options};
use kit::patterns::empty;
use kit::tokens::{height, radius, space};

use super::View;

/// The letters of a cell that may not fit it, so that its row says all in a tip.
const LONG: usize = 24;

impl View {
    /// Its place while the row there is still equal, else the first equal row.
    fn selected_in(&self, rows: &[Row]) -> Option<usize> {
        let (ix, row) = self.selected.as_ref()?;
        (rows.get(*ix) == Some(row))
            .then_some(*ix)
            .or_else(|| rows.iter().position(|r| r == row))
    }

    pub(super) fn selected(&self, cx: &App) -> Option<&Row> {
        let rows = self.rows_res.as_ref()?.read(cx);
        let list = rows
            .value
            .as_ref()
            .filter(|_| rows.error.is_none() && !rows.loading())?;
        self.selected_in(list)?;
        self.selected.as_ref().map(|(_, row)| row)
    }

    pub(super) fn selected_for_display(&self, cx: &App) -> Option<&Row> {
        let rows = self.rows_res.as_ref()?.read(cx);
        let list = rows.value.as_ref().filter(|_| rows.error.is_none())?;
        self.selected_in(list)?;
        self.selected.as_ref().map(|(_, row)| row)
    }

    pub(super) fn sync_detail(&mut self, body: &str, cx: &mut Context<Self>) {
        if self.detail_md.as_ref().is_none_or(|(k, _)| k != body) {
            let opts = Options {
                breaks: true,
                escape_html: true,
                ..Options::default()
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
            crate::util::open_link(&url, cx);
            return true;
        }
        if notify_missing {
            kernel::activity::say("This row has no link", false, cx);
        }
        false
    }

    pub(super) fn open_selected_url(&self, notify_missing: bool, cx: &mut App) -> bool {
        let Some(row) = self.selected(cx) else {
            if notify_missing {
                kernel::activity::say("Select a row first", false, cx);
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
                let at = self.selected_in(rows);
                let step = if e.keystroke.key == "down" { 1 } else { -1 };
                let last = rows.len() as isize - 1;
                let next = at.map_or(0, |i| (i as isize + step).clamp(0, last)) as usize;
                self.selected = Some((next, rows[next].clone()));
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

    pub(super) fn rows_list(&self, count: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let rows = list("plugin.rows.list", count, move |ix, _, cx| {
            div().children(this.update(cx, |v, cx| v.row(ix, cx)))
        });
        column()
            .id("plugin.rows")
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .role(Role::List)
            .aria_label("Plugin rows")
            .flex_1()
            .min_h_0()
            .gap_0()
            .map(|d| match count {
                0 => d.child(empty("Nothing here now.")),
                _ => d.child(rows.track(&self.scroll)),
            })
    }

    fn row(&self, ix: usize, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (_, tab) = self.current.as_ref()?;
        let rows = self.rows_res.as_ref()?.read(cx).value.as_ref()?;
        let row = rows.get(ix)?;
        let label = row_label(row, &tab.columns);
        let picked = self.selected_in(rows) == Some(ix);
        let c = colors(cx);
        let over = if picked { c.sel } else { c.hov };
        let (pressed, entered) = (row.clone(), row.clone());
        let cells = tab.columns.iter().map(|(key, _)| {
            let text = row.get(key).map(cell_text).unwrap_or_default();
            text.replace(['\r', '\n'], " ")
        });
        let cells: Vec<_> = cells.collect();
        let cut = cells.iter().any(|text| text.chars().count() > LONG);
        let line = kit::basis::row()
            .id(SharedString::from(format!("plugin.row.{ix}")))
            .test_support()
            .role(Role::ListItem)
            .aria_label(label.clone())
            .aria_selected(picked)
            .tab_index(0)
            .when(cut, |d| d.tooltip(tip(label.clone())))
            .relative()
            .w_full()
            .h(height::row())
            .gap(space::MD)
            .px(space::ROW)
            .rounded(radius::ROW)
            .cursor_pointer()
            .when(picked, |d| d.bg(c.sel))
            .focus_visible(|d| d.bg(over))
            .hover(|d| d.bg(over))
            .child(target(None, Some(label.into())))
            .on_click(cx.listener(move |v, _, window, cx| {
                v.selected = Some((ix, pressed.clone()));
                window.focus(&v.focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(move |v, e: &KeyDownEvent, _, cx| {
                if !e.keystroke.modifiers.modified() && e.keystroke.key == "enter" {
                    v.selected = Some((ix, entered.clone()));
                    if v.open_row_url(&entered, false, cx) {
                        cx.stop_propagation();
                    }
                    cx.notify();
                }
            }))
            .children(cells.into_iter().map(|text| table_cell(small(text))));
        Some(line)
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

pub(super) fn table_cell(text: impl IntoElement) -> Div {
    div().flex_1().min_w_0().child(text)
}

pub(super) fn cell_text(value: &serde_json::Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}
