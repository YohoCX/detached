use std::rc::Rc;

use super::super::{DocTab, hooks, panes};
use super::{Group, Label, Preview, estimate, measured};
use crate::actions;
use crate::pages::Badge;
use crate::panel::{self, Shelf};
use gpui_kit::base::dock::{NodeId, PanelId, TabGroupContext};
use gpui_kit::base::{ElementExt, ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Div, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kit::basis::small;
use kit::controls::dot;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::{self, DrawnMenu, Icon, TAB_TITLE, radius, space, text, theme, theme::control::CHEVRON};

type TabAction = Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) struct TabMeta {
    pub ids: Vec<PanelId>,
    pub can_close: Vec<bool>,
    pub badges: Vec<Option<AnyElement>>,
    pub has_icon: Vec<bool>,
    /// What each says after its title.
    pub says: Vec<Option<Badge>>,
}

pub(super) struct TabStrip<'a> {
    pub group: &'a TabGroupContext,
    pub labels: &'a [Label],
    pub ids: &'a [PanelId],
    pub can_close: &'a [bool],
    pub active: usize,
    pub focused: bool,
    pub sole: bool,
}

struct CloseTargets {
    closable: bool,
    others: Vec<PanelId>,
    to_right: Vec<PanelId>,
    all: Vec<PanelId>,
}

pub(super) fn collect_meta(group: &TabGroupContext, labels: &[Label], cx: &App) -> TabMeta {
    let ids: Vec<_> = group.panels().iter().map(|p| p.panel_id(cx)).collect();
    let can_close: Vec<bool> = labels
        .iter()
        .zip(&ids)
        .map(|(l, id)| match &l.doc {
            Some(doc) => gpui_kit::base::dock::Panel::closable(doc.read(cx), cx),
            None => group.is_panel_closable(*id, cx),
        })
        .collect();
    let badges: Vec<Option<AnyElement>> = labels
        .iter()
        .map(|l| l.doc.as_ref().and_then(|d| d.read(cx).badge(cx)))
        .collect();
    let has_icon: Vec<bool> = labels
        .iter()
        .map(|l| {
            l.doc
                .as_ref()
                .is_some_and(|d| !matches!(d.read(cx).doc, kernel::doc::Doc::NewTab))
        })
        .collect();
    let says = labels.iter().map(|l| l.doc.as_ref()?.read(cx).says(cx));
    TabMeta {
        says: says.collect(),
        ids,
        can_close,
        badges,
        has_icon,
    }
}

impl Group {
    pub(super) fn tab_widths(
        &self,
        labels: &[Label],
        meta: &TabMeta,
        active: usize,
        window: &Window,
        cx: &App,
    ) -> Vec<f32> {
        (0..labels.len())
            .map(|ix| {
                if super::rename::active_input(labels[ix].doc.as_ref(), cx).is_some() {
                    return TAB_TITLE.as_f32() + 60.;
                }
                let inline_close = meta.can_close[ix] && (active == ix || labels[ix].unsaved);
                let key = (
                    meta.ids[ix],
                    labels[ix].title.clone(),
                    inline_close,
                    labels[ix].unsaved,
                );
                match self.1.tabs.borrow().get(&key) {
                    Some(w) => w.as_f32(),
                    None => estimate(
                        &labels[ix].title,
                        inline_close,
                        labels[ix].unsaved,
                        meta.has_icon[ix],
                        meta.badges[ix].is_some() || meta.says[ix].is_some(),
                        window,
                        cx,
                    ),
                }
            })
            .collect()
    }

    pub(super) fn tab_item(
        &self,
        ix: usize,
        strip: &TabStrip<'_>,
        (badge, says): (Option<AnyElement>, Option<Badge>),
        window: &mut Window,
        cx: &mut App,
    ) -> ObservedElement<Stateful<Div>> {
        let t = theme(cx);
        let l = &strip.labels[ix];
        let (on, id, closable) = (strip.active == ix, strip.ids[ix], strip.can_close[ix]);
        let node = strip.group.node();
        let preview = l.doc.as_ref().is_some_and(|d| !d.read(cx).keep);
        let (select, closed) = tab_actions(ix, strip);
        let inline_close = closable && (on || l.unsaved);
        let trailing = closable.then(|| tab_trailing(l.unsaved, inline_close, closed.clone(), cx));
        let targets = close_targets(ix, strip.ids, strip.can_close);
        let copy_path = tab_copy_path(l.doc.as_ref(), cx);
        let tab_focus = tab_focus_handle(id, copy_path.as_deref(), window, cx);
        let fit = self.1.clone();
        let drag_fit = fit.clone();
        let drag_title = l.title.clone();
        let cache_key = (id, l.title.clone(), inline_close, l.unsaved);
        let (pressed, menu_select, menu_closed) = (select.clone(), select.clone(), closed.clone());
        let kept = l.doc.clone();
        let renaming = super::rename::active_input(l.doc.as_ref(), cx);
        let is_renaming = renaming.is_some();
        let rename_doc = l
            .doc
            .clone()
            .filter(|d| super::rename::is_terminal_tab(d, cx));
        let tool = l
            .doc
            .as_ref()
            .and_then(|tab| addable(&tab.read(cx).doc, cx));
        let ring = t.selected_ring;
        // A busy chat's state stands in its icon's place.
        let icon = l
            .doc
            .as_ref()
            .map(|tab| &tab.read(cx).doc)
            .filter(|doc| badge.is_none() || !matches!(doc, kernel::doc::Doc::Chat { .. }))
            .and_then(doc_icon);

        tab_shell(l, strip, on, inline_close, preview, cx)
            .track_focus(&tab_focus)
            .when(!is_renaming, |d| {
                d
                    // On press: a click that slips past GPUI's 2px drag threshold is never a click.
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| pressed(window, cx))
                    .on_hint_click(move |e, window, cx| {
                        // A tab click may not move focus, so it ends a rename on another tab here.
                        super::rename::commit(window, cx);
                        select(window, cx);
                        if let (2, Some(d)) = (e.click_count(), &kept) {
                            if super::rename::is_terminal_tab(d, cx) {
                                super::rename::start(d.clone(), window, cx);
                            } else {
                                d.update(cx, |d, cx| d.keep(cx));
                            }
                        }
                    })
                    .on_drag(panes::Drag { id, node }, move |_, _, _, cx| {
                        drag_fit.drop.set(None);
                        cx.new(|_| Preview(drag_title.clone()))
                    })
            })
            .on_context_menu(move |cx| {
                tab_context_menu(
                    &targets,
                    copy_path.as_deref(),
                    rename_doc.clone(),
                    tool,
                    &menu_select,
                    &menu_closed,
                    cx,
                )
            })
            .when(closable, |d| {
                d.on_mouse_down(MouseButton::Middle, move |_, window, cx| closed(window, cx))
            })
            .drag_over::<panes::Drag>(move |d, _, _, _| d.border_l_1().border_color(ring))
            .on_drop(move |drag: &panes::Drag, w, cx| {
                panes::drop_tab(drag, node, Some(ix), None, w, cx)
            })
            .children(badge)
            .when_some(icon, |d, icon| {
                d.child(ui::icon_slot(icon.size(theme::control::ICON)))
            })
            .child(match renaming {
                Some(input) => super::rename::render_input(input, cx),
                None => div()
                    .min_w_0()
                    .max_w(TAB_TITLE)
                    .truncate()
                    .child(l.title.clone())
                    .into_any_element(),
            })
            .children(says.map(|says| {
                match says {
                    Badge::Count(n) => small(n.to_string()).faint().into_any_element(),
                    Badge::State(tone, words) => div()
                        .id("tab.state")
                        .test_support()
                        .aria_label(words.clone())
                        .flex_none()
                        .child(dot(tone, words))
                        .into_any_element(),
                }
            }))
            .when(!closable && l.unsaved, |d| {
                d.child(div().id("tab.dirty").test_support().flex_none().child("•"))
            })
            .children(trailing)
            .when(!strip.sole && !is_renaming, |d| {
                d.on_prepaint(move |b, window, _| {
                    measured(&fit.tabs, cache_key.clone(), b.size.width, window);
                })
            })
    }

    pub(super) fn tab_strip(
        &self,
        node: NodeId,
        count: usize,
        tabs: Vec<ObservedElement<Stateful<Div>>>,
        more: Option<AnyElement>,
    ) -> Div {
        let fit = self.1.clone();
        let area = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(space::XS)
            .overflow_hidden()
            .children(tabs)
            .child(
                div()
                    .id("tabs.end")
                    .flex_1()
                    .min_w_0()
                    .h(ui::theme::segment::height())
                    .on_drop(move |drag: &panes::Drag, w, cx| {
                        panes::drop_tab(drag, node, Some(count), None, w, cx)
                    }),
            );
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(space::XS)
            .child(area)
            .children(more)
            .on_prepaint(move |b, window, _| measured(&fit.room, node, b.size.width, window))
    }
}

/// What shows the tab and what closes it.
fn tab_actions(ix: usize, strip: &TabStrip<'_>) -> (TabAction, TabAction) {
    let id = strip.ids[ix];
    let group = strip.group.clone();
    let select = move |window: &mut Window, cx: &mut App| {
        group.select_tab(ix, window, cx);
        if let Some(a) = super::super::current_area(cx) {
            a.update(cx, |a, cx| super::super::reveal(a, id, window, cx));
        }
    };
    let (group, doc) = (strip.group.clone(), strip.labels[ix].doc.clone());
    let close = move |window: &mut Window, cx: &mut App| match &doc {
        Some(d) => super::super::close_doc(d.clone(), window, cx),
        None => group.close(id, window, cx),
    };
    (Rc::new(select), Rc::new(close))
}

fn tab_shell(
    l: &Label,
    strip: &TabStrip<'_>,
    on: bool,
    inline_close: bool,
    preview: bool,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    div()
        .id(l.id.clone())
        .test_support()
        .role(Role::Tab)
        .aria_toggled(on.into())
        .aria_selected(on && strip.focused)
        .aria_label(l.marked())
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .group("tab")
        .flex()
        .map(|d| match strip.sole {
            true => d
                .flex_shrink(1.)
                .min_w(ui::theme::control::tab_min())
                .overflow_hidden(),
            false => d.flex_none(),
        })
        .items_center()
        .gap(space::XS)
        .pl(ui::theme::segment::PAD)
        .pr(if inline_close {
            space::XS
        } else {
            ui::theme::segment::PAD
        })
        .h(ui::theme::segment::height())
        .rounded(radius::PILL)
        .text_size(text::small())
        .when(preview, |d| d.italic())
        .when_some(l.tip.clone(), |d, tip| {
            d.aria_description(tip.clone())
                .tooltip(ui::tooltip::for_text(tip))
        })
        .relative()
        .font_weight(FontWeight::MEDIUM)
        .map(|d| match (on, strip.focused) {
            (true, true) => d.bg(t.active_bg).text_color(t.fg),
            (true, false) => d
                .bg(t.tab_unfocused)
                .text_color(t.muted)
                .hover(|s| s.text_color(t.fg)),
            (false, _) => d
                .text_color(t.muted)
                .hover(|s| s.bg(t.tab_unfocused).text_color(t.fg))
                .active(|s| s.bg(t.tab_active).text_color(t.fg)),
        })
}

fn tab_trailing(unsaved: bool, inline_close: bool, closed: TabAction, cx: &App) -> AnyElement {
    let t = theme(cx);
    let icon = div()
        .flex()
        .items_center()
        .justify_center()
        .when(unsaved, |d| {
            d.invisible().group_hover("tab", |s| s.visible())
        })
        .child(Icon::Close.size(CHEVRON));
    let btn = ui::icon_button("tab.close", icon, cx)
        .test_support()
        .relative()
        .size(space::XL)
        .min_w(space::XL)
        .px_0()
        .when(!inline_close, |b| b.tab_stop(false))
        .when(unsaved, |b| {
            b.child(
                div()
                    .id("tab.dirty")
                    .test_support()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .group_hover("tab", |s| s.invisible())
                    .child("•"),
            )
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_hint_click(move |_, window, cx| {
            cx.stop_propagation();
            closed(window, cx)
        });
    if inline_close {
        btn.into_any_element()
    } else {
        // Overlay on hover so inactive clean tabs do not reserve empty close width.
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right(space::XS)
            .flex()
            .items_center()
            .pl(space::XXS)
            .bg(t.on_panel(t.tab_unfocused))
            .rounded(radius::PILL)
            .invisible()
            .group_hover("tab", |s| s.visible())
            .child(btn)
            .into_any_element()
    }
}

fn close_targets(ix: usize, ids: &[PanelId], can_close: &[bool]) -> CloseTargets {
    let others = ids
        .iter()
        .enumerate()
        .filter(|&(j, _)| j != ix && can_close[j])
        .map(|(_, &pid)| pid)
        .collect();
    let to_right = ids
        .iter()
        .enumerate()
        .filter(|&(j, _)| j > ix && can_close[j])
        .map(|(_, &pid)| pid)
        .collect();
    let all = ids
        .iter()
        .enumerate()
        .filter(|&(j, _)| can_close[j])
        .map(|(_, &pid)| pid)
        .collect();
    CloseTargets {
        closable: can_close[ix],
        others,
        to_right,
        all,
    }
}

fn tab_copy_path(doc: Option<&Entity<DocTab>>, cx: &App) -> Option<String> {
    doc.and_then(|d| match &d.read(cx).doc {
        kernel::doc::Doc::File(loc) => Some(ui::menu::checkout_path(&loc.repo, &loc.path)),
        kernel::doc::Doc::Diff(diff) => Some(ui::menu::checkout_path(&diff.repo, &diff.path)),
        kernel::doc::Doc::Loose(path) => Some(path.clone()),
        _ => None,
    })
}

fn tab_focus_handle(
    id: PanelId,
    copy_path: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    let tab_focus = window
        .use_keyed_state(
            SharedString::from(format!("tab.focus.{id:?}")),
            cx,
            |_, cx| cx.focus_handle().tab_index(0).tab_stop(true),
        )
        .read(cx)
        .clone();
    if let Some(path) = copy_path
        && kernel::workspace::Workspace::get(cx)
            .scope()
            .id()
            .is_local()
    {
        hooks::bind_reveal(&tab_focus, std::path::PathBuf::from(path), cx);
    } else {
        hooks::unbind_reveal(&tab_focus, cx);
    }
    tab_focus
}

/// The name of the tool that `doc` is, when a mission may be without it.
fn addable(doc: &kernel::doc::Doc, cx: &App) -> Option<&'static str> {
    let kernel::doc::Doc::Tool { name, .. } = doc else {
        return None;
    };
    let tool = panel::tools(cx)
        .into_iter()
        .find(|tool| tool.name == *name)?;
    matches!(tool.shelf, Shelf::Add(_)).then_some(tool.name)
}

fn tab_context_menu(
    targets: &CloseTargets,
    copy_path: Option<&str>,
    rename_doc: Option<Entity<DocTab>>,
    tool: Option<&'static str>,
    select: &TabAction,
    closed: &TabAction,
    cx: &App,
) -> ui::Menu {
    let mut menu = ui::Menu::default();
    if let Some(tab) = rename_doc {
        let select = select.clone();
        menu = menu
            .item("Rename Tab", move |w, cx| {
                select(w, cx);
                super::rename::start(tab.clone(), w, cx);
            })
            .separator();
    }
    menu = menu
        .item_if(targets.closable, "Close", {
            let closed = closed.clone();
            move |w, cx| closed(w, cx)
        })
        .item_if(!targets.others.is_empty(), "Close Others", {
            let others = targets.others.clone();
            move |w, cx| panes::close_panels(others.clone(), w, cx)
        })
        .item_if(!targets.to_right.is_empty(), "Close Tabs to the Right", {
            let to_right = targets.to_right.clone();
            move |w, cx| panes::close_panels(to_right.clone(), w, cx)
        })
        .item_if(!targets.all.is_empty(), "Close All", {
            let all = targets.all.clone();
            move |w, cx| panes::close_panels(all.clone(), w, cx)
        })
        .separator()
        .item("Second tool under this one", {
            let select = select.clone();
            move |w, cx| {
                select(w, cx);
                actions::dispatch(w, cx, "pane.splitDown");
            }
        });
    if let Some(tool) = tool {
        let kept = panel::is_kept(tool, cx);
        let label = match kept {
            true => "Only in this mission",
            false => "Keep in every mission",
        };
        menu = menu.item(label, move |w, cx| {
            panel::keep(tool, !kept, cx);
            w.refresh();
        });
    }
    if let Some(path) = copy_path {
        menu = menu
            .separator()
            .item("Copy Path", ui::menu::copy_path(path));
        if kernel::workspace::Workspace::get(cx)
            .scope()
            .id()
            .is_local()
        {
            menu = hooks::add_reveal_item(menu, std::path::PathBuf::from(path), cx);
        }
    }
    menu
}

fn doc_icon(doc: &kernel::doc::Doc) -> Option<Icon> {
    Some(match doc {
        kernel::doc::Doc::Chat { .. } => Icon::Chat,
        kernel::doc::Doc::File(_) | kernel::doc::Doc::Loose(_) => Icon::File,
        kernel::doc::Doc::ExternalDoc { .. } => Icon::Book,
        kernel::doc::Doc::Diff(_) => Icon::Changes,
        kernel::doc::Doc::Mr { .. } => Icon::Mr,
        kernel::doc::Doc::Log { .. } => Icon::Branch,
        kernel::doc::Doc::Terminal { .. } | kernel::doc::Doc::Process { .. } => Icon::Terminal,
        _ => return None,
    })
}

pub(super) fn overflow_menu(
    hidden: &[usize],
    labels: &[Label],
    ids: &[PanelId],
    node: NodeId,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let menu = hidden.iter().fold(DrawnMenu::default(), |menu, &ix| {
        let id = ids[ix];
        let menu = menu.item(labels[ix].marked(), move |window, cx| {
            if let Some(a) = super::super::current_area(cx) {
                a.update(cx, |a, cx| super::super::reveal(a, id, window, cx));
            }
        });
        match labels[ix]
            .doc
            .clone()
            .filter(|d| gpui_kit::base::dock::Panel::closable(d.read(cx), cx))
        {
            Some(d) => menu.hint(
                ui::icon_button(("tabs.more.close", ix), Icon::Close.size(CHEVRON), cx)
                    .test_support()
                    .size(space::XL)
                    .min_w(space::XL)
                    .px_0()
                    .on_hint_click(move |_, window, cx| {
                        cx.stop_propagation();
                        super::super::close_doc(d.clone(), window, cx)
                    }),
            ),
            None => menu,
        }
    });
    let n = hidden.len();
    let trigger = ui::titled(
        ui::icon_button("tabs.more", Icon::More, cx)
            .h(ui::theme::segment::height())
            .min_w(ui::theme::segment::height())
            .px(space::XS),
        format!("{n} more tab{}", if n == 1 { "" } else { "s" }),
    )
    .test_support();
    menu.button(("tabs.more", node.as_u64() as usize), trigger, window, cx)
        .flex_none()
        .into_any_element()
}
