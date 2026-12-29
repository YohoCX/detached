//! What a plugin's tab shows: its rows, the one picked beside them, or its terminal.

use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::doc::Doc;
use kernel::resource::Known;
use kit::basis::{Icon, column, divider, row, scroll, tiny};
use kit::controls::{Button, MenuButton, button, icon_button};
use kit::patterns::{banner, empty};
use kit::tokens::{HAIR, height, space};
use kit::{Tone, colors};

use super::View;
use super::rows::{cell_text, row_label, row_url, table_cell};
use crate::repos::RepoScope;

impl View {
    fn picker(&self, cx: &Context<Self>) -> Option<MenuButton> {
        if self.readonly {
            return None;
        }
        let scope = if self.cwd().is_empty() {
            RepoScope::Follow
        } else {
            RepoScope::Pinned(self.cwd().to_owned())
        };
        let this = cx.weak_entity();
        let pick = move |next, window: &mut Window, cx: &mut App| {
            let RepoScope::Pinned(cwd) = next else {
                return;
            };
            let Some(view) = this.upgrade() else {
                return;
            };
            let mut doc = view.read(cx).doc.clone();
            if let Doc::Plugin { cwd: at, .. } = &mut doc {
                if *at == cwd {
                    return;
                }
                *at = cwd;
            }
            super::set_view_doc(view.entity_id(), doc, window, cx);
        };
        crate::repos::repo_menu("plugin.repo", &scope, false, pick, cx)
    }

    /// Why the tab has nothing to show, and where its plugin is turned on.
    fn missing(&self, cx: &Context<Self>) -> AnyElement {
        let list = self.list.read(cx);
        let refused = || {
            let mut plugins = list.value.as_ref()?.iter();
            let plugin = plugins.find(|p| !p.shadowed && p.manifest.id == self.plugin)?;
            plugin.require_on().err().map(|e| e.to_string())
        };
        let why = list.error.clone().or_else(refused);
        let why = why.unwrap_or_else(|| match list.loading() {
            true => "Reading the plugin…".into(),
            false => "This tab's plugin is not here.".into(),
        });
        empty(why)
            .button(
                button("plugin.manage", "Manage plugins")
                    .on_click(|_, _, cx| crate::settings::open(cx, "plugins")),
            )
            .into_any_element()
    }

    fn reload(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .current
            .as_ref()
            .is_some_and(|(_, tab)| tab.tui.is_some())
        {
            return self.restart_tui(window, cx);
        }
        if let Some(rows) = &self.rows_res {
            rows.update(cx, |rows, cx| rows.refresh(cx));
        }
        self.list.refresh(cx);
    }

    fn acts(&self, cx: &Context<Self>) -> Vec<Button> {
        let Some((_, tab)) = &self.current else {
            return vec![];
        };
        let picked = self.selected(cx);
        let rows = self.rows_res.as_ref().map(|r| r.read(cx).known());
        let no_row = picked.is_none().then_some(match rows {
            Some(Known::Reading) => "Refreshing rows…",
            Some(Known::Failed(_)) => "Rows could not be read",
            Some(Known::Is(..)) | None => "Select a row first",
        });
        let refresh = icon_button("plugin.refresh", Icon::Refresh, "Refresh")
            .disabled(self.busy)
            .on_click(cx.listener(Self::reload));
        let own = tab.actions.iter().map(|action| {
            let id = action.id.clone();
            let name = SharedString::from(format!("plugin.action.{id}"));
            button(name, action.title.clone())
                .disabled(self.busy)
                .grey(action.needs_row().then_some(no_row).flatten())
                .on_click(cx.listener(move |v, _: &ClickEvent, window, cx| v.act(&id, window, cx)))
        });
        let open = tab.url.as_deref().map(|field| {
            let button = button("plugin.row.open", "Open in browser").quiet();
            match picked {
                Some(row) => match row_url(row, field) {
                    Some(url) => button
                        .tip(format!("Open {url}"))
                        .on_click(move |_, _, cx| crate::util::open_link(&url, cx)),
                    None => button.grey(Some("This row has no link")),
                },
                None => button.grey(no_row),
            }
        });
        let copy = |words| icon_button("plugin.row.copy", Icon::Copy, words);
        let copy = match picked.map(|row| row_label(row, &tab.columns)) {
            Some(text) => copy(format!("Copy selected row: {text}")).on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            }),
            None => copy("Copy selected row".into()).grey(no_row),
        };
        std::iter::once(refresh)
            .chain(own)
            .chain(open)
            .chain([copy])
            .collect()
    }

    fn table(&self, count: usize, columns: &[(String, String)], cx: &Context<Self>) -> Div {
        let heads = columns
            .iter()
            .map(|(_, title)| table_cell(tiny(title.clone()).dim()));
        column()
            .flex_1()
            .min_h_0()
            .gap(space::XS)
            .child(
                row()
                    .flex_none()
                    .h(height::row())
                    .gap(space::MD)
                    .px(space::ROW)
                    .children(heads),
            )
            .child(divider(cx))
            .child(self.rows_list(count, cx))
    }

    /// The picked row's longer text; none when the tab shows none.
    fn detail(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let field = self.current.as_ref()?.1.detail.clone()?;
        let body = self.selected(cx).map(|row| {
            let value = row.get(&field).filter(|v| !v.is_null());
            value.map(cell_text).unwrap_or_default()
        });
        Some(match body {
            Some(body) if !body.trim().is_empty() => {
                self.sync_detail(&body, cx);
                let text = self.detail_md.as_ref().map(|(_, md)| md.clone());
                div().children(text).into_any_element()
            }
            Some(_) => empty("This row has no details.").into_any_element(),
            None => empty("Select a row to see its details.").into_any_element(),
        })
    }

    fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.readonly {
            return empty("A plugin does not run in an archived tab.").into_any_element();
        }
        if self.current.is_none() {
            return self.missing(cx);
        }
        let detail = self.detail(cx);
        let failed = |e: &str, cx: &Context<Self>| {
            let again = button("plugin.again", "Try again").on_click(cx.listener(Self::reload));
            banner("plugin.failed", e.to_owned())
                .tone(Tone::Bad)
                .button(again)
                .into_any_element()
        };
        let (Some((_, tab)), Some(rows)) = (&self.current, &self.rows_res) else {
            if self.ended
                && let Some((_, tab)) = &self.current
            {
                let again = button("plugin.restart", "Start again")
                    .on_click(cx.listener(|v, _, window, cx| v.restart_tui(window, cx)));
                return empty(format!("{} has ended", tab.title))
                    .button(again)
                    .into_any_element();
            }
            return match &self.error {
                Some(error) => failed(error, cx),
                None => empty("Starting…").into_any_element(),
            };
        };
        let (count, error) = match rows.read(cx).known() {
            Known::Reading => return empty("Reading the rows…").into_any_element(),
            Known::Failed(error) => return failed(error, cx),
            Known::Is(rows, error) => (rows.len(), error.map(str::to_owned)),
        };
        let table = self.table(count, &tab.columns, cx);
        let content = match detail {
            None => table.into_any_element(),
            Some(detail) => {
                let beside = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .pl(space::MD)
                    .border_l(HAIR)
                    .border_color(colors(cx).line)
                    .child(scroll("plugin.detail", detail));
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(space::MD)
                    .child(table)
                    .child(beside)
                    .into_any_element()
            }
        };
        match error {
            Some(error) => column()
                .flex_1()
                .min_h_0()
                .gap(space::XS)
                .child(div().flex_none().w_full().child(failed(&error, cx)))
                .child(content)
                .into_any_element(),
            None => content,
        }
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picker = self.picker(cx);
        let page = column().size_full().min_h_0();
        // Wraps, for a plugin has as many actions as it likes.
        let head = |head: Div| head.flex_none().flex_wrap().px(space::XS);
        if let Some(terminal) = &self.terminal {
            return page
                .when_some(picker, |d, picker| d.child(head(row()).child(picker)))
                .child(div().flex_1().min_h_0().child(terminal.clone()));
        }
        let acts = match self.rows_res.is_some() {
            true => self.acts(cx),
            false => vec![],
        };
        page.when(picker.is_some() || !acts.is_empty(), |d| {
            d.child(head(row()).children(picker).children(acts))
        })
        .child(self.body(cx))
    }
}
