//! The terminal strip under the chat: tabs when more than one, up to two shells side by side.

use gpui_kit::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Role,
    ScrollHandle, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::TestSupportExt;
use kit::basis::{Icon, column, ring_inside, row, small, target};
use kit::controls::{Menu, button, context_menu, cross, icon_button, item, menu, menu_button, tip};
use kit::frame::split;
use kit::patterns::follow;
use kit::theme::colors;
use kit::tokens::{height, space, terminal as term_size, width};

use crate::keymap;
use crate::terminal::{self, StripTab};

const SPLIT_WIDTH: &str = "size.terminal.split";

pub(super) fn strip(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let (tabs, shown, beside) = terminal::strip_tabs(cx);
    if tabs.is_empty() || !terminal::is_open(cx) {
        return None;
    }
    let active = tabs.get(shown)?.clone();
    let several = tabs.len() > 1 || terminal::rename_input(Some(&active), cx).is_some();
    let scroll = several.then(|| follow("terminal.tabs".into(), shown, window, cx));
    let bar = bar(&tabs, shown, &active, scroll, cx);
    let body = body(&tabs, shown, beside, cx);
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
    active: &Entity<StripTab>,
    scroll: Option<ScrollHandle>,
    cx: &App,
) -> impl IntoElement + use<> {
    let focused = terminal::strip_focused(cx);
    let show_tabs = scroll.is_some();
    let sole_badge = (!show_tabs).then(|| active.read(cx).badge(cx)).flatten();
    let sole_path = (!show_tabs).then(|| terminal::strip_folder(active, cx));
    let tab_els: Vec<_> = if show_tabs {
        tabs.iter()
            .enumerate()
            .map(|(ix, tab)| tab_item(ix, tab, ix == shown, focused, tabs.len() > 1, cx))
            .collect()
    } else {
        vec![]
    };
    let is_split = terminal::is_split(cx);
    let expanded = terminal::is_expanded(cx);
    let close_tab = active.clone();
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
        .children(sole_badge)
        .when_some(scroll, |d, scroll| {
            d.child(
                row()
                    .id("terminal.tabs")
                    .test_support()
                    .role(Role::TabList)
                    .min_w_0()
                    .gap(space::XS)
                    .overflow_x_scroll()
                    .track_scroll(&scroll)
                    .children(tab_els),
            )
        })
        .children(sole_path.flatten().map(terminal::folder))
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
        .child(
            icon_button("terminal.close", Icon::Close, "Close terminal")
                .on_click(move |_, w, cx| terminal::close_strip_tab(close_tab.clone(), w, cx)),
        )
}

fn new_button(cx: &App) -> AnyElement {
    let plus = icon_button("terminal.new", Icon::Plus, "New terminal");
    let Some((name, online)) = terminal::remote_host(cx) else {
        return plus
            .on_click(|_, w, cx| terminal::open_new(w, cx))
            .into_any_element();
    };
    menu_button(plus, move |cx| {
        let remote = item("terminal.remote", format!("Terminal on {name}"))
            .icon(Icon::Terminal)
            .disabled(!online)
            .keys(keymap::chord_for("panel.terminal", cx))
            .on_click(|w, cx| {
                if Workspace::get(cx).session_repos().len() >= 2 {
                    crate::search::choose_checkout(
                        "Choose checkout for terminal",
                        terminal::open_tab,
                        w,
                        cx,
                    );
                } else {
                    terminal::open_current(None, w, cx);
                }
            });
        let local = item("terminal.local", "Local terminal")
            .icon(Icon::Terminal)
            .keys(keymap::chord_for("panel.terminalLocal", cx))
            .on_click(terminal::open_local);
        menu().item(remote).item(local)
    })
    .into_any_element()
}

fn tab_item(
    ix: usize,
    tab: &Entity<StripTab>,
    on: bool,
    focused: bool,
    has_others: bool,
    cx: &App,
) -> AnyElement {
    let t = tab.read(cx);
    let id = t.id();
    let title = t.title(cx);
    let hover_tip = t.tip(cx).unwrap_or_else(|| title.clone());
    let badge = t.badge(cx);
    let renaming = terminal::rename_input(Some(tab), cx);
    let is_renaming = renaming.is_some();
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
            d.on_click(move |e, w, cx| {
                terminal::commit_rename(w, cx);
                terminal::select_strip(ix, w, cx);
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
                .child(small(title).strong())
                .into_any_element(),
        })
        .child(close_btn);
    context_menu(id, face, move |cx| tab_menu(&menu_tab, ix, has_others, cx))
        .flex_none()
        .max_w_full()
        .into_any_element()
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
                .disabled(!has_others)
                .on_click(move |w, cx| terminal::close_other_strip(&others, w, cx)),
        )
}

fn body(tabs: &[Entity<StripTab>], shown: usize, beside: Option<usize>, cx: &App) -> AnyElement {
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
    let (left, right) = (shown.min(other), shown.max(other));
    let width = ui_state::get::<f32>(SPLIT_WIDTH, cx)
        .map(px)
        .unwrap_or(term_size::SPLIT_DEFAULT);
    split(
        "terminal.beside",
        width,
        pane(left),
        pane(right),
        |to, w, cx| {
            ui_state::set(SPLIT_WIDTH, to.as_f32(), cx);
            w.refresh();
        },
    )
    .least(term_size::PANE_LEAST, term_size::PANE_LEAST)
    .into_any_element()
}
