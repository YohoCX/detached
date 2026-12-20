//! Shared header repository picker (`repo_picker`) and muted `repo_chip` badge.

use std::rc::Rc;

use gpui_kit::base::{Popup, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, Div, ElementId, FontWeight, InteractiveElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};

use super::theme::{control, radius, space, text, theme};
use super::{DrawnMenu, Icon, pressable_shrink};

pub struct RepoOption {
    pub path: String,
    pub name: String,
    pub hint: Option<String>,
    pub checked: bool,
}

pub struct RepoPickerOptions {
    pub label: SharedString,
    pub read_only: bool,
    pub all_checked: Option<bool>,
    pub items: Vec<RepoOption>,
}

/// Header repo selector for views, driven by plain options.
pub fn repo_picker(
    id: impl Into<ElementId>,
    options: RepoPickerOptions,
    on_pick: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Popup {
    let id = id.into();
    let menu_id = SharedString::from(format!("{id}.menu"));
    let on_pick = Rc::new(on_pick);
    let mut menu = DrawnMenu::default();
    if let Some(all) = options.all_checked {
        let pick = on_pick.clone();
        menu = menu
            .item("All repos", move |w, cx| pick(None, w, cx))
            .checked(all)
            .separator();
    }
    for item in options.items {
        let path = item.path;
        let pick = on_pick.clone();
        menu = menu
            .item(item.name, move |w, cx| pick(Some(path.clone()), w, cx))
            .checked(item.checked);
        if let Some(hint) = item.hint {
            menu = menu.hint_text(hint);
        }
    }

    let t = theme(cx);
    let tip = options.label.clone();
    let trigger = pressable_shrink(id)
        .test_support()
        .role(Role::Button)
        .aria_label(options.label.clone())
        .h(control::height())
        .max_w(control::repo_picker_max())
        .px(space::MD)
        .gap(space::XS)
        .rounded(radius::ITEM)
        .bg(t.card)
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.fg)
        .hover(|s| s.bg(t.hover))
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .child(
            div().flex_none().text_color(t.muted).child(
                if options.read_only {
                    Icon::Book
                } else {
                    Icon::Repo
                }
                .size(control::SMALL_ICON),
            ),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(options.label.clone().test_text(options.label)),
        )
        .children(
            options
                .read_only
                .then(|| super::badge("Read only", t.muted, cx)),
        )
        .child(
            div()
                .flex_none()
                .text_color(t.muted)
                .child(Icon::Down.size(control::CHEVRON)),
        );

    menu.button(menu_id, trigger, window, cx)
}

/// Muted repository badge for aggregated rows.
pub fn repo_chip(name: impl Into<SharedString>, cx: &App) -> Div {
    let t = theme(cx);
    let name = name.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .max_w(control::repo_chip_max())
        .overflow_hidden()
        .px(space::SM)
        .py(space::XXS)
        .rounded(radius::BADGE)
        .bg(t.card)
        .text_color(t.muted)
        .text_size(text::label())
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(name.clone().test_text(name)),
        )
}
