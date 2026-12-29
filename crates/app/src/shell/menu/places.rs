//! The pages in the menu, of the app and of its plugins, and those behind More.

use detached_core::plugins::{Plugin, State};
use gpui_kit::{AnyElement, App, IntoElement, ParentElement, SharedString, Styled, Window, div};
use kit::basis::{Icon, On, column, initial, row};
use kit::controls::{item, menu, row_button};
use kit::patterns::{ListRow, list_row};
use kit::tokens::space;

use super::order::Shelf;
use super::{action_row, customize, order};
use crate::pages::{self, Badge, PageSpec};
use crate::shell::Shell;
use crate::{actions, plugins, sessions};

const MORE: &str = "menu.more";

/// What the menu says of a page.
pub(super) struct Entry {
    pub id: SharedString,
    pub title: SharedString,
    /// The plugin and the title, for a tab of one.
    tip: Option<SharedString>,
    icon: AnyElement,
    badge: Option<Badge>,
    picked: bool,
    open: fn(&str, &mut Window, &mut App),
}

pub(super) struct Entries {
    pub home: Option<Entry>,
    pub shown: Vec<Entry>,
    pub behind: Vec<Entry>,
    pub off: Vec<Entry>,
}

impl Entry {
    fn page(page: PageSpec, open: &pages::Page, cx: &App) -> Self {
        let inside = matches!(
            (open.id.as_ref(), page.id.as_ref()),
            (pages::REPOSITORY, pages::REPOSITORIES)
                | (pages::MERGE_REQUEST, pages::MERGE_REQUESTS)
        );
        let picked = page.id == open.id || inside;
        // From a mission that is read there, back to the list.
        let list = picked && page.id == pages::HISTORY;
        Self {
            picked,
            id: page.id,
            title: page.title,
            tip: None,
            icon: page.icon.into_any_element(),
            badge: page.badge.and_then(|badge| badge(cx)),
            open: match list {
                true => |_, w, cx| sessions::open_archive(w, cx),
                false => pages::open,
            },
        }
    }

    pub fn row(self) -> ListRow {
        let row = list_row(SharedString::from(format!("page.{}", self.id)), self.title)
            .on(On::Ground)
            .leading(self.icon)
            .picked(self.picked);
        match self.tip {
            Some(tip) => row.tip(tip),
            None => row,
        }
    }

    /// The row that opens it; `kept` says where its right click can put it.
    fn opens(mut self, kept: Option<bool>) -> impl IntoElement {
        let (id, open, badge) = (self.id.clone(), self.open, self.badge.take());
        let anchor = kit::basis::anchor(format!("page.{id}"));
        let row = match badge {
            Some(Badge::Count(n)) => self.row().aside(n.to_string()),
            Some(Badge::State(tone, words)) => self.row().trailing(kit::controls::dot(tone, words)),
            None => self.row(),
        };
        let page = id.clone();
        let row = row
            .on_click(move |_, w, cx| {
                open(&page, w, cx);
                super::super::hide_narrow_menu(w, cx);
            })
            .right_click(move |_| {
                let put = |name: &'static str, word: &'static str, shelf| {
                    let id = id.clone();
                    item(name, word).on_click(move |_, cx| order::put(&id, shelf, cx))
                };
                let kept = kept.map(|kept| match kept {
                    true => put("keep", "Move to More", Shelf::More),
                    false => put("keep", "Keep in the menu", Shelf::Menu),
                });
                let hide = kept.is_some().then(|| put("hide", "Hide", Shelf::Off));
                let customize = item("customize", "Customize menu")
                    .on_click(|w, cx| actions::dispatch(w, cx, "menu.customize"));
                (kept.into_iter().chain(hide))
                    .chain([customize])
                    .fold(menu(), kit::controls::Menu::item)
            });
        div().relative().child(row).child(anchor)
    }
}

fn tabs(plugin: &Plugin) -> Vec<String> {
    let (id, tabs) = (&plugin.manifest.id, &plugin.manifest.tabs);
    tabs.iter()
        .map(|tab| format!("plugin.{id}.{}", tab.id))
        .collect()
}

impl Shell {
    fn plugins_on<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Plugin> + use<'a> {
        let plugins = self.plugins.1.read(cx).value.as_deref().unwrap_or_default();
        (plugins.iter()).filter(|p| p.state == State::On && !p.shadowed)
    }

    fn entries(&self, order: &[String], window: &Window, cx: &App) -> Entries {
        let open = pages::current(window, cx);
        let pages = pages::listed(cx).into_iter();
        let mut all: Vec<_> = pages.map(|page| Entry::page(page, &open, cx)).collect();
        for plugin in self.plugins_on(cx) {
            let tabs = tabs(plugin).into_iter().zip(&plugin.manifest.tabs);
            all.extend(tabs.map(|(id, tab)| Entry {
                id: id.into(),
                title: tab.title.clone().into(),
                tip: Some(format!("{} · {}", plugin.manifest.name, tab.title).into()),
                icon: match plugins::icon(tab) {
                    Some(icon) => icon.into_any_element(),
                    None => initial(&plugin.manifest.name, cx).into_any_element(),
                },
                badge: None,
                picked: false,
                open: |id, w, cx| actions::dispatch(w, cx, id),
            }));
        }
        let mut take = |id: &str| {
            let at = all.iter().position(|entry| entry.id == id)?;
            Some(all.remove(at))
        };
        let home = take(pages::TODAY);
        let shown = order.iter().filter_map(|id| take(id)).collect();
        let (off, behind) = all.into_iter().partition(|e| order::is_off(&e.id, cx));
        Entries {
            home,
            shown,
            behind,
            off,
        }
    }

    pub(super) fn places(&self, window: &Window, cx: &App) -> AnyElement {
        let order = order::get(cx);
        let entries = self.entries(&order, window, cx);
        if let Some(focus) = &self.customizing {
            return customize::draw(entries, focus, cx).into_any_element();
        }
        let mut behind = entries.behind;
        let unfolded = kernel::ui_state::get(MORE, cx).unwrap_or(false);
        let word = if unfolded { "Less" } else { "More" };
        let fold = (!behind.is_empty()).then(|| {
            let fold = list_row("menu.more", word)
                .leading(Icon::More)
                .on(On::Ground)
                .on_click(move |_, _, cx| {
                    kernel::ui_state::set(MORE, !unfolded, cx);
                    cx.refresh_windows();
                });
            let anchor = kit::basis::anchor("menu.more");
            div().relative().child(fold).child(anchor)
        });
        let customize = (unfolded && fold.is_some()).then(|| {
            action_row(
                "menu.customize",
                "Customize menu",
                Icon::Sliders,
                |w, cx| actions::dispatch(w, cx, "menu.customize"),
            )
        });
        // The open page stays in sight behind a folded More.
        behind.retain(|entry| unfolded || entry.picked);
        column()
            .gap_0()
            .children(entries.home.map(|home| home.opens(None)))
            .children(entries.shown.into_iter().map(|e| e.opens(Some(true))))
            .children(behind.into_iter().map(|e| e.opens(Some(false))))
            .children(customize)
            .children(fold)
            .children(self.offer(&order, cx))
            .into_any_element()
    }

    /// The first plugin turned on since the last look, with no tab in the menu yet.
    fn offer(&self, order: &[String], cx: &App) -> Option<impl IntoElement + use<>> {
        let (plugin, tabs) = self
            .plugins_on(cx)
            .map(|p| (p, tabs(p)))
            .find(|(_, tabs)| {
                let known = |tab: &String| order.contains(tab) || order::is_met(tab, cx);
                !tabs.is_empty() && !tabs.iter().any(known)
            })?;
        let titles: Vec<_> = plugin
            .manifest
            .tabs
            .iter()
            .map(|t| t.title.as_str())
            .collect();
        let words = format!("{} added {}", plugin.manifest.name, titles.join(", "));
        let kept = tabs.clone();
        let keep = move |_: &mut Window, cx: &mut App| {
            kept.iter().for_each(|tab| order::put(tab, Shelf::Menu, cx));
        };
        let close = move |_: &mut Window, cx: &mut App| order::meet(&tabs, cx);
        let ends = row()
            .gap(space::XS)
            .child(row_button(
                "menu.offer.keep",
                Icon::Plus,
                "Keep in the menu",
                keep,
                cx,
            ))
            .child(row_button(
                "menu.offer.close",
                Icon::Close,
                "Dismiss",
                close,
                cx,
            ));
        let line = list_row("menu.offer", words.clone()).on(On::Ground);
        Some(line.tone(kit::Tone::Faint).tip(words).trailing(ends))
    }

    /// Takes the plugins that are on at the first look for known.
    pub(in crate::shell) fn meet_plugins(&self, cx: &mut App) {
        if !order::knows_plugins(cx) && self.plugins.1.read(cx).value.is_some() {
            let known: Vec<_> = self.plugins_on(cx).flat_map(tabs).collect();
            order::meet(&known, cx);
        }
    }
}
