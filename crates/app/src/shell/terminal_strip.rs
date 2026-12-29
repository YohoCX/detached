//! The terminal strip under the chat: its tabs and up to two shells, side by side where both can
//! be read.

use gpui_kit::{
    AnyElement, App, Axis, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, relative,
};
use kit::TestSupportExt;
use kit::basis::{Icon, column, ring_inside, row, small, target, walks};
use kit::controls::{
    Item, Menu, button, context_menu, cross, icon_button, item, menu, menu_button, tip,
};
use kit::frame::split;
use kit::patterns::{follow, movable};
use kit::theme::colors;
use kit::tokens::{height, space, terminal as term_size, width};

use crate::keymap;
use crate::sizes;
use crate::terminal::{self, StripTab};
use crate::util::folder_name;

const SPLIT_WIDTH: &str = "size.terminal.split";
const UNDER_HEIGHT: &str = "size.terminal.under";

/// The strip `wide` across.
pub(super) fn strip(wide: Pixels, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let (tabs, shown, beside) = terminal::strip_tabs(cx);
    if tabs.is_empty() || !terminal::is_open(cx) {
        return None;
    }
    let scroll = follow("terminal.tabs".into(), shown, window, cx);
    let bar = bar(&tabs, shown, &scroll, window, cx);
    let body = body(&tabs, shown, beside, wide, cx);
    Some(
        column()
            .id("terminal.strip")
            .test_support()
            .size_full()
            .min_h_0()
            .min_w_0()
            .gap_0()
            .child(bar)
            .child(div().flex_1().min_h_0().min_w_0().child(body))
            .into_any_element(),
    )
}

fn bar(
    tabs: &[Entity<StripTab>],
    shown: usize,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let focused = terminal::strip_focused(cx);
    let (mut tab_els, mut focuses, mut renaming) = (Vec::new(), Vec::new(), false);
    for (ix, tab) in tabs.iter().enumerate() {
        let (el, focus, is_renaming) =
            tab_item(ix, tab, (ix == shown, focused, tabs.len() > 1), window, cx);
        tab_els.push(el);
        focuses.push(focus);
        renaming |= is_renaming;
    }
    let at = focuses
        .iter()
        .position(|f| f.is_focused(window))
        .unwrap_or(shown);
    let list = row()
        .id("terminal.tabs")
        .test_support()
        .role(Role::TabList)
        .min_w_0()
        .gap(space::XS)
        .overflow_x_scroll()
        .track_scroll(scroll)
        .children(tab_els);
    let list = match !renaming && tabs.len() > 1 {
        true => walks(list, Axis::Horizontal, at, tabs.len(), move |to, w, cx| {
            pick(to, w, cx);
            focuses[to].focus(w, cx);
        }),
        false => list,
    };
    let is_split = terminal::is_split(cx);
    let expanded = terminal::is_expanded(cx);
    let expand_tip = if expanded {
        "Restore terminal size"
    } else {
        "Expand terminal"
    };
    row()
        .id("terminal.strip.bar")
        .test_support()
        .flex_none()
        .h(height::code_head())
        .px(space::SM)
        .gap(space::XS)
        .child(list)
        .child(new_button(cx))
        .child(div().flex_1())
        .child(
            button("terminal.split.toggle", "Split")
                .quiet()
                .toggles(is_split)
                .on_click(|_, w, cx| terminal::open_split(w, cx)),
        )
        .child(
            icon_button("terminal.hide", Icon::Minus, "Hide terminal")
                .on_click(|_, w, cx| terminal::hide_strip(w, cx)),
        )
        .child(
            icon_button("terminal.expand", Icon::Square, expand_tip)
                .toggles(expanded)
                .on_click(|_, w, cx| terminal::toggle_expanded(w, cx)),
        )
}

fn new_button(cx: &App) -> AnyElement {
    let plus = icon_button("terminal.new", Icon::Plus, "New terminal");
    let host = terminal::remote_host(cx);
    if host.is_none() && terminal::checkouts(cx).len() < 2 {
        let open = plus.on_click(|_, w, cx| terminal::open_new(w, cx));
        return open.into_any_element();
    }
    menu_button(plus, move |cx| new_menu(host.as_ref(), cx)).into_any_element()
}

/// The folder of all the repositories here and each of them, on `host` when they are there.
fn new_menu(host: Option<&(String, bool)>, cx: &App) -> Menu {
    let offline = host.is_some_and(|(_, online)| !online);
    let open = |row: Item, icon: Icon, path: String| {
        row.icon(icon)
            .grey(offline.then_some("not connected"))
            .on_click(move |w, cx| terminal::open_tab(path.clone(), w, cx))
    };
    let repos = terminal::checkouts(cx);
    let all = (repos.len() > 1)
        .then(|| terminal::common_folder(&repos))
        .flatten();
    let all = all.map(|path| {
        let row = item("terminal.folder", "All repositories").place(folder_name(&path).to_owned());
        open(row, Icon::Folder, path)
    });
    let each = repos.iter().enumerate().map(|(at, repo)| {
        let row = item(("terminal.repo", at), repo.name.clone());
        open(row, Icon::Repo, repo.path.clone())
    });
    let bare = repos.is_empty().then(|| {
        item("terminal.bare", "New terminal")
            .icon(Icon::Terminal)
            .grey(offline.then_some("not connected"))
            .on_click(terminal::open_new)
    });
    let there = match host {
        Some((name, _)) => menu().group(format!("On {name}")),
        None => menu(),
    };
    let rows = all.into_iter().chain(each).chain(bare);
    let there = rows.fold(there, Menu::item);
    if host.is_none() {
        return there;
    }
    let local = item("terminal.local", "Local terminal")
        .icon(Icon::Terminal)
        .keys(keymap::keys_for("panel.terminalLocal", cx))
        .on_click(terminal::open_local);
    there.line().item(local)
}

fn tab_item(
    ix: usize,
    tab: &Entity<StripTab>,
    (on, focused, has_others): (bool, bool, bool),
    window: &mut Window,
    cx: &mut App,
) -> (AnyElement, FocusHandle, bool) {
    let t = tab.read(cx);
    let id = t.id();
    let title = t.title(cx);
    let hover_tip = t.tip(cx).unwrap_or_else(|| title.clone());
    let badge = t.badge(cx);
    let renaming = terminal::rename_input(Some(tab), cx);
    let is_renaming = renaming.is_some();
    let tab_focus = window
        .use_keyed_state(
            SharedString::from(format!("terminal.tab.focus.{id}")),
            cx,
            |_, cx| cx.focus_handle().tab_index(0).tab_stop(true),
        )
        .read(cx)
        .clone();
    let c = colors(cx);
    let close_tab = tab.clone();
    let mid_tab = tab.clone();
    let dbl_tab = tab.clone();
    let menu_tab = tab.clone();
    let close_btn = cross(
        "tab.close",
        format!("Close {title}"),
        move |w, cx| terminal::close_strip_tab(close_tab.clone(), w, cx),
        cx,
    )
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    let face = row()
        .id(id.clone())
        .test_support()
        .track_focus(&tab_focus)
        .role(Role::Tab)
        .aria_toggled(on.into())
        .aria_selected(on && focused)
        .aria_label(title.clone())
        .aria_description(hover_tip.clone())
        .tooltip(tip(hover_tip))
        .focus_visible(|s| ring_inside(s, c))
        .group("tab")
        .relative()
        .max_w_full()
        .h(height::control())
        .pl(space::TAB)
        .pr(space::XS)
        .gap(space::ICON)
        .rounded_full()
        .cursor_pointer()
        .map(|d| match (on, focused) {
            (true, true) => d.bg(c.sel).text_color(c.t1),
            (true, false) => d.bg(c.hov).text_color(c.t2).hover(|s| s.text_color(c.t1)),
            (false, _) => d.text_color(c.t2).hover(|s| s.bg(c.hov).text_color(c.t1)),
        })
        .when(!is_renaming, |d| {
            d.on_key_down(move |e: &KeyDownEvent, w, cx| {
                if !e.keystroke.modifiers.modified()
                    && matches!(e.keystroke.key.as_str(), "enter" | "space")
                {
                    cx.stop_propagation();
                    pick(ix, w, cx);
                }
            })
            .on_click(move |e, w, cx| {
                pick(ix, w, cx);
                if e.click_count() == 2 {
                    terminal::start_rename(dbl_tab.clone(), w, cx);
                }
            })
        })
        .on_mouse_down(MouseButton::Middle, move |_, w, cx| {
            terminal::close_strip_tab(mid_tab.clone(), w, cx);
        })
        .child(target(None, Some(title.clone())))
        .children(badge)
        .child(match renaming {
            Some(input) => terminal::render_rename_input(&input),
            None => div()
                .min_w_0()
                .max_w(width::tag())
                .child(small(title.clone()).strong())
                .into_any_element(),
        })
        .child(close_btn);
    let face = context_menu(id, face, move |cx| tab_menu(&menu_tab, ix, has_others, cx))
        .flex_none()
        .max_w_full();
    if is_renaming {
        return (face.into_any_element(), tab_focus, true);
    }
    let (place, what) = (("terminal.place", ix), (tab.clone(), title));
    let drop = move |from: &Entity<StripTab>, w: &mut Window, cx: &mut App| {
        terminal::move_strip_tab(from, ix, w, cx);
    };
    let el = movable(place, Axis::Horizontal, ix, what, face, drop)
        .flex_none()
        .max_w_full()
        // A click that slips becomes a drag and is never a click.
        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
            pick(ix, w, cx);
            // Else the window takes the keyboard back from a shell that is only being opened.
            w.prevent_default();
        })
        .into_any_element();
    (el, tab_focus, false)
}

fn pick(ix: usize, window: &mut Window, cx: &mut App) {
    terminal::commit_rename(window, cx);
    terminal::select_strip(ix, window, cx);
}

fn tab_menu(tab: &Entity<StripTab>, ix: usize, has_others: bool, cx: &App) -> Menu {
    let (rename, close, others) = (tab.clone(), tab.clone(), tab.clone());
    let path = terminal::strip_folder(tab, cx).map(|path| {
        item("tab.copyPath", "Copy folder path").on_click(crate::util::copy_path(&path))
    });
    path.into_iter()
        .fold(menu(), Menu::item)
        .item(item("tab.rename", "Rename").on_click(move |w, cx| {
            terminal::select_strip(ix, w, cx);
            terminal::start_rename(rename.clone(), w, cx);
        }))
        .line()
        .item(
            item("tab.close", "Close")
                .on_click(move |w, cx| terminal::close_strip_tab(close.clone(), w, cx)),
        )
        .item(
            item("tab.closeOthers", "Close the others")
                .grey((!has_others).then_some("no others"))
                .on_click(move |w, cx| terminal::close_other_strip(&others, w, cx)),
        )
}

fn body(
    tabs: &[Entity<StripTab>],
    shown: usize,
    beside: Option<usize>,
    wide: Pixels,
    cx: &App,
) -> AnyElement {
    let pane = |ix: usize| {
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .capture_any_mouse_down(move |_, _, cx| terminal::click_strip(ix, cx))
            .child(tabs[ix].clone())
    };
    let Some(other) = beside.filter(|&b| b < tabs.len() && b != shown) else {
        return pane(shown).into_any_element();
    };
    let (first, second) = (shown.min(other), shown.max(other));
    let below = wide < term_size::SPLIT_DEFAULT * 2.;
    let key = if below { UNDER_HEIGHT } else { SPLIT_WIDTH };
    let size = sizes::size(key, relative(0.5), cx);
    let both = split(
        "terminal.beside",
        size,
        pane(first),
        pane(second),
        sizes::keep(key),
    );
    if below { both.below() } else { both }.into_any_element()
}
