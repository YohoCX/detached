//! Which pages stand in the menu after Home, and in what order: one for all workspaces.

use gpui_kit::App;
use kernel::ui_state;

use crate::pages::{self, Place};

const ORDER: &str = "menu.order";
/// The pages kept out of More, saved by versions without an order.
const KEPT: &str = "menu.kept";
/// The tabs of plugins that were offered a place, or needed no offer.
const MET: &str = "menu.met";

/// The ids in the menu; those whose page is not here now keep their place.
pub(super) fn get(cx: &App) -> Vec<String> {
    ui_state::get(ORDER, cx).unwrap_or_else(|| usual(cx))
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

fn set(ids: Vec<String>, cx: &mut App) {
    ui_state::set(ORDER, ids, cx);
    ui_state::remove(KEPT, cx);
    cx.refresh_windows();
}

/// Puts `id` at the menu's end, or behind More.
pub(super) fn put(id: &str, on: bool, cx: &mut App) {
    let mut ids = get(cx);
    ids.retain(|i| i != id);
    if on {
        ids.push(id.into());
    }
    if id.starts_with("plugin.") {
        meet(&[id.into()], cx);
    }
    set(ids, cx);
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
    set(ids, cx);
}

pub(super) fn reset(cx: &mut App) {
    ui_state::remove(ORDER, cx);
    ui_state::remove(KEPT, cx);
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
            icon: Icon::Today,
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
            put("docs", false, cx);
            assert_eq!(get(cx), ["repositories", "history", "plugin.pg.dbs"]);
            assert!(ui_state::value(KEPT, cx).is_none());
            reset(cx);
            assert_eq!(get(cx), ["repositories", "history"]);
        });
    }

    #[gpui_kit::test]
    fn an_arranged_menu_takes_no_page_of_a_later_version(cx: &mut TestAppContext) {
        cx.update(|cx| {
            pages(cx);
            page("boards", Place::Menu(30), cx);
            assert_eq!(get(cx), ["repositories", "boards", "history"]);
            move_to("history", "repositories", cx);
            page("later", Place::Menu(15), cx);
            assert_eq!(get(cx), ["history", "repositories", "boards"]);
        });
    }

    #[gpui_kit::test]
    fn a_row_moves_around_those_whose_plugin_is_away(cx: &mut TestAppContext) {
        cx.update(|cx| {
            pages(cx);
            put("plugin.away.tab", true, cx);
            put("issues", true, cx);
            move_to("issues", "history", cx);
            move_to("repositories", "issues", cx);
            let want = ["issues", "repositories", "history", "plugin.away.tab"];
            assert_eq!(get(cx), want);
            move_to("docs", "issues", cx);
            assert_eq!(get(cx), want, "what is not in the menu does not move");
        });
    }
}
