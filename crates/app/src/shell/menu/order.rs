//! Which pages stand in the menu after Home, and in what order: one for all workspaces.

use gpui_kit::App;
use kernel::ui_state;

use crate::pages::{self, Place};

const ORDER: &str = "menu.order";
/// The pages the person put behind More, and those taken out of the menu whole.
const BEHIND: &str = "menu.behind";
const OFF: &str = "menu.off";
/// The pages kept out of More, saved by versions without an order.
const KEPT: &str = "menu.kept";
/// The tabs of plugins that were offered a place, or needed no offer.
const MET: &str = "menu.met";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shelf {
    Menu,
    More,
    Off,
}

fn read(key: &str, cx: &App) -> Vec<String> {
    ui_state::get(key, cx).unwrap_or_default()
}

/// The ids in the menu; those whose page is not here now keep their place, and a page the person
/// never moved comes last.
pub(super) fn get(cx: &App) -> Vec<String> {
    let Some(mut ids) = ui_state::get::<Vec<String>>(ORDER, cx) else {
        return usual(cx);
    };
    let placed = [ids.clone(), behind(cx), read(OFF, cx)].concat();
    ids.extend(usual(cx).into_iter().filter(|id| !placed.contains(id)));
    ids
}

/// The pages the person put behind More. An order saved by 0.11.2 tells them by what it lacks,
/// save for Usage, which was not in the menu then.
fn behind(cx: &App) -> Vec<String> {
    let Some(ids) = ui_state::get::<Vec<String>>(ORDER, cx) else {
        return vec![];
    };
    ui_state::get(BEHIND, cx).unwrap_or_else(|| {
        let lacks = |id: &String| id != pages::USAGE && !ids.contains(id);
        usual(cx).into_iter().filter(lacks).collect()
    })
}

pub(super) fn is_off(id: &str, cx: &App) -> bool {
    ui_state::has(OFF, id, cx)
}

fn usual(cx: &App) -> Vec<String> {
    let kept: Vec<String> = ui_state::get(KEPT, cx).unwrap_or_default();
    let is_in = |page: &pages::PageSpec| match page.place {
        Place::Menu(_) => page.id != pages::TODAY,
        _ => kept.iter().any(|id| *id == page.id),
    };
    let pages = pages::listed(cx).into_iter().filter(is_in);
    let mut ids: Vec<_> = pages.map(|page| page.id.to_string()).collect();
    ids.extend(kept.into_iter().filter(|id| id.starts_with("plugin.")));
    ids
}

fn set(ids: Vec<String>, behind: Vec<String>, cx: &mut App) {
    ui_state::set(ORDER, ids, cx);
    ui_state::set(BEHIND, behind, cx);
    ui_state::remove(KEPT, cx);
    cx.refresh_windows();
}

/// Puts `id` at the end of the menu, behind More, or away from both.
pub(super) fn put(id: &str, shelf: Shelf, cx: &mut App) {
    let mut shelves = [get(cx), behind(cx), read(OFF, cx)];
    shelves.iter_mut().for_each(|ids| ids.retain(|i| i != id));
    shelves[shelf as usize].push(id.into());
    let [ids, behind, off] = shelves;
    ui_state::set(OFF, off, cx);
    if id.starts_with("plugin.") {
        meet(&[id.into()], cx);
    }
    set(ids, behind, cx);
}

/// Puts `id` where `on` stands: after it when it comes from above, before it from below.
pub(super) fn move_to(id: &str, on: &str, cx: &mut App) {
    let mut ids = get(cx);
    let at = |id| ids.iter().position(|i| i == id);
    let (Some(from), Some(to)) = (at(id), at(on)) else {
        return;
    };
    let id = ids.remove(from);
    ids.insert(to, id);
    set(ids, behind(cx), cx);
}

pub(super) fn reset(cx: &mut App) {
    for key in [ORDER, BEHIND, OFF, KEPT] {
        ui_state::remove(key, cx);
    }
    cx.refresh_windows();
}

/// Whether plugins were looked at before, so that another one is new.
pub(super) fn knows_plugins(cx: &App) -> bool {
    ui_state::value(MET, cx).is_some()
}

pub(super) fn is_met(tab: &str, cx: &App) -> bool {
    ui_state::has(MET, tab, cx)
}

pub(super) fn meet(tabs: &[String], cx: &mut App) {
    let mut met: Vec<String> = ui_state::get(MET, cx).unwrap_or_default();
    let new = tabs.iter().filter(|tab| !met.contains(tab));
    let new: Vec<_> = new.cloned().collect();
    met.extend(new);
    ui_state::set(MET, met, cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext, Empty, TestAppContext};
    use kit::basis::Icon;

    use super::*;
    use crate::pages::PageSpec;

    fn page(id: &'static str, place: Place, cx: &mut App) {
        let page = PageSpec {
            id: id.into(),
            title: id.into(),
            icon: Icon::Home,
            place,
            badge: None,
            view: |_, _, cx| cx.new(|_| Empty).into(),
            whole: false,
            floats: false,
        };
        pages::register(cx, page);
    }

    fn pages(cx: &mut App) {
        page(pages::TODAY, Place::Menu(10), cx);
        page("repositories", Place::Menu(20), cx);
        page("history", Place::Menu(40), cx);
        page("issues", Place::More(20), cx);
        page("docs", Place::More(60), cx);
    }

    #[gpui_kit::test]
    fn what_was_kept_before_is_taken_over_once(cx: &mut TestAppContext) {
        cx.update(|cx| {
            pages(cx);
            ui_state::set(KEPT, ["plugin.pg.dbs", "docs", "events"], cx);
            let before = ["repositories", "history", "docs", "plugin.pg.dbs"];
            assert_eq!(get(cx), before);
            put("docs", Shelf::More, cx);
            assert_eq!(get(cx), ["repositories", "history", "plugin.pg.dbs"]);
            assert!(ui_state::value(KEPT, cx).is_none());
            reset(cx);
            assert_eq!(get(cx), ["repositories", "history"]);
        });
    }

    #[gpui_kit::test]
    fn an_arranged_menu_takes_a_page_of_a_later_version_last(cx: &mut TestAppContext) {
        cx.update(|cx| {
            pages(cx);
            page("boards", Place::Menu(30), cx);
            assert_eq!(get(cx), ["repositories", "boards", "history"]);
            move_to("history", "repositories", cx);
            page("later", Place::Menu(15), cx);
            assert_eq!(get(cx), ["history", "repositories", "boards", "later"]);
            put("later", Shelf::More, cx);
            put("boards", Shelf::Off, cx);
            assert_eq!(get(cx), ["history", "repositories"]);
            assert!(is_off("boards", cx) && !is_off("later", cx));
            put("boards", Shelf::Menu, cx);
            assert_eq!(get(cx), ["history", "repositories", "boards"]);
            assert!(!is_off("boards", cx));
        });
    }

    #[gpui_kit::test]
    fn a_row_moves_around_those_whose_plugin_is_away(cx: &mut TestAppContext) {
        cx.update(|cx| {
            pages(cx);
            put("plugin.away.tab", Shelf::Menu, cx);
            put("issues", Shelf::Menu, cx);
            move_to("issues", "history", cx);
            move_to("repositories", "issues", cx);
            let want = ["issues", "repositories", "history", "plugin.away.tab"];
            assert_eq!(get(cx), want);
            move_to("docs", "issues", cx);
            assert_eq!(get(cx), want, "what is not in the menu does not move");
        });
    }
}
