use std::rc::Rc;

use super::super::{DocTab, hooks, panes};
use super::{Group, Label, Preview, estimate, measured};
use crate::actions;
use crate::keymap::act_item;
use crate::pages::Badge;
use crate::panel::{self, Shelf};
use gpui_kit::base::dock::{NodeId, PanelId, TabGroupContext};
use gpui_kit::base::{ElementExt, ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Axis, Div, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use kit::basis::{Icon, ring_inside, row, small, target, walks};
use kit::colors;
use kit::controls::{Menu, context_menu, cross, dot, icon_button, item, menu, menu_button, tip};
use kit::tokens::{DOT, ICON_SMALL, height, space, width};

type TabAction = Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) struct TabMeta {
    pub ids: Vec<PanelId>,
    pub can_close: Vec<bool>,
    /// An icon says what they are.
    pub tools: Vec<bool>,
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
    pub tools: &'a [bool],
    pub active: usize,
    pub focused: bool,
    pub sole: bool,
    pub icons: bool,
    pub open_max: Option<f32>,
}

struct TabLook {
    on: bool,
    inline_close: bool,
    preview: bool,
    icon_only: bool,
    max_w: Option<f32>,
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
                .is_some_and(|d| doc_icon(&d.read(cx).doc).is_some())
        })
        .collect();
    let tool = |(l, closable): (&Label, &bool)| {
        let doc = l.doc.as_ref().map(|d| &d.read(cx).doc);
        !closable || matches!(doc, Some(kernel::doc::Doc::Tool { .. }))
    };
    let says = labels.iter().map(|l| l.doc.as_ref()?.read(cx).says(cx));
    TabMeta {
        says: says.collect(),
        tools: labels.iter().zip(&can_close).map(tool).collect(),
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
    ) -> (AnyElement, FocusHandle) {
        let l = &strip.labels[ix];
        let (on, id, closable) = (strip.active == ix, strip.ids[ix], strip.can_close[ix]);
        let icon_only = strip.icons && strip.tools[ix] && !on;
        let max_w = (closable && !strip.sole && !icon_only)
            .then_some(strip.open_max)
            .flatten();
        let node = strip.group.node();
        let preview = l.doc.as_ref().is_some_and(|d| !d.read(cx).keep);
        let (select, closed) = tab_actions(ix, strip);
        let inline_close = closable && (on || l.unsaved);
        let trailing =
            (closable && !icon_only).then(|| tab_trailing(l, inline_close, closed.clone(), cx));
        let targets = close_targets(ix, strip.ids, strip.can_close);
        let copy_path = tab_copy_path(l.doc.as_ref(), cx);
        let tab_focus = tab_focus_handle(id, copy_path.as_deref(), window, cx);
        let fit = self.1.clone();
        let drag_fit = fit.clone();
        let drag_title = l.title.clone();
        let cache_key = (id, l.title.clone(), inline_close, l.unsaved);
        let (pressed, key_select, menu_select, menu_closed) = (
            select.clone(),
            select.clone(),
            select.clone(),
            closed.clone(),
        );
        let kept = l.doc.clone();
        let tool = l
            .doc
            .as_ref()
            .and_then(|tab| addable(&tab.read(cx).doc, cx));
        let ring = colors(cx).run;
        let icon = tab_icon(l, badge.is_some(), icon_only, cx);
        let look = TabLook {
            on,
            inline_close,
            preview,
            icon_only,
            max_w,
        };

        let face = tab_shell(l, strip, look, cx)
            .track_focus(&tab_focus)
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if !e.keystroke.modifiers.modified()
                    && matches!(e.keystroke.key.as_str(), "enter" | "space")
                {
                    cx.stop_propagation();
                    super::rename::commit(window, cx);
                    key_select(window, cx);
                }
            })
            // On press: a click that slips past GPUI's 2px drag threshold is never a click.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| pressed(window, cx))
            .on_click(move |e, window, cx| {
                // A tab click may not move focus, so it ends a terminal's rename here.
                super::rename::commit(window, cx);
                select(window, cx);
                if let (2, Some(d)) = (e.click_count(), &kept) {
                    d.update(cx, |d, cx| d.keep(cx));
                }
            })
            .on_drag(panes::Drag { id, node }, move |_, _, _, cx| {
                drag_fit.drop.set(None);
                cx.new(|_| Preview(drag_title.clone()))
            })
            .when(closable, |d| {
                d.on_mouse_down(MouseButton::Middle, move |_, window, cx| closed(window, cx))
            })
            .drag_over::<panes::Drag>(move |d, _, _, _| d.border_l_1().border_color(ring))
            .on_drop(move |drag: &panes::Drag, w, cx| {
                panes::drop_tab(drag, node, Some(ix), None, w, cx)
            })
            .children(badge)
            .children(icon.map(|icon| div().flex_none().child(icon.size(ICON_SMALL))))
            .when(!icon_only, |d| {
                d.child(
                    div()
                        .min_w_0()
                        .when(max_w.is_some(), |d| d.flex_1().overflow_hidden())
                        .max_w(width::tag())
                        .child(small(l.title.clone()).strong()),
                )
            })
            .children(tab_says(says, icon_only))
            .when(!closable && l.unsaved, |d| d.child(dirty(cx)))
            .children(trailing)
            .when(!strip.sole && !icon_only && max_w.is_none(), |d| {
                d.on_prepaint(move |b, window, _| {
                    measured(&fit.tabs, cache_key.clone(), b.size.width, window);
                })
            });
        let make = move |cx: &mut App| {
            tab_context_menu(
                &targets,
                copy_path.as_deref(),
                tool,
                &menu_select,
                &menu_closed,
                cx,
            )
        };
        let el = context_menu(l.id.clone(), face, make)
            .map(|d| match strip.sole {
                true => d.flex_shrink(1.),
                false => d.flex_none(),
            })
            .into_any_element();
        (el, tab_focus)
    }

    pub(super) fn tab_strip(
        &self,
        strip: &TabStrip<'_>,
        tabs: Vec<(usize, AnyElement, FocusHandle)>,
        end: AnyElement,
        more: Option<AnyElement>,
        window: &Window,
    ) -> Div {
        let node = strip.group.node();
        let fit = self.1.clone();
        let (mut indices, mut items, mut focuses) = (Vec::new(), Vec::new(), Vec::new());
        for (ix, el, focus) in tabs {
            indices.push(ix);
            items.push(el);
            focuses.push(focus);
        }
        let at = focuses
            .iter()
            .position(|f| f.is_focused(window))
            .or_else(|| indices.iter().position(|&ix| ix == strip.active))
            .unwrap_or(0);
        let area = row()
            .flex_1()
            .h_full()
            .gap(space::XS)
            .overflow_hidden()
            .children(items)
            .child(end);
        let area = match indices.len() > 1 {
            true => {
                let group = strip.group.clone();
                walks(
                    area,
                    Axis::Horizontal,
                    at,
                    indices.len(),
                    move |to, window, cx| {
                        super::rename::commit(window, cx);
                        group.select_tab(indices[to], window, cx);
                        panes::click(node, window, cx);
                        focuses[to].focus(window, cx);
                    },
                )
            }
            false => area,
        };
        row()
            .flex_1()
            .h_full()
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
    look: TabLook,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let TabLook {
        on,
        inline_close,
        preview,
        icon_only,
        max_w,
    } = look;
    let c = colors(cx);
    let hover_tip = l
        .tip
        .clone()
        .or_else(|| (icon_only || max_w.is_some()).then(|| l.title.clone()));
    row()
        .id(l.id.clone())
        .test_support()
        .role(Role::Tab)
        .aria_toggled(on.into())
        .aria_selected(on && strip.focused)
        .aria_label(l.marked())
        .focus_visible(|s| ring_inside(s, c))
        .group("tab")
        .when(strip.sole || max_w.is_some(), |d| d.overflow_hidden())
        .when_some(max_w, |d, w| d.max_w(px(w)))
        .relative()
        .gap(space::ICON)
        .map(|d| {
            if icon_only {
                d.justify_center().px(space::XS).min_w(height::control())
            } else {
                d.pl(space::TAB)
                    .pr(if inline_close { space::XS } else { space::TAB })
            }
        })
        .h(height::control())
        .rounded_full()
        .when(preview, |d| d.italic())
        .when_some(hover_tip, |d, words| {
            d.aria_description(words.clone()).tooltip(tip(words))
        })
        .map(|d| match (on, strip.focused) {
            (true, true) => d.bg(c.sel).text_color(c.t1),
            (true, false) => d.bg(c.hov).text_color(c.t2).hover(|s| s.text_color(c.t1)),
            (false, _) => d.text_color(c.t2).hover(|s| s.bg(c.hov).text_color(c.t1)),
        })
        .child(target(None, Some(l.title.clone())))
}

/// The mark of what is not saved.
fn dirty(cx: &App) -> impl IntoElement + use<> {
    div()
        .id("tab.dirty")
        .test_support()
        .flex_none()
        .size(DOT)
        .rounded_full()
        .bg(colors(cx).t2)
}

fn tab_trailing(l: &Label, inline: bool, closed: TabAction, cx: &App) -> AnyElement {
    let name = format!("Close {}", l.title);
    let cross = cross("tab.close", name, move |window, cx| closed(window, cx), cx)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    if !inline {
        // Over the end of the tab under the pointer, so that the others keep no room for it.
        let c = colors(cx);
        return row()
            .absolute()
            .top_0()
            .bottom_0()
            .right(space::XS)
            .pl(space::XS)
            .bg(c.pane.blend(c.hov))
            .rounded_full()
            .invisible()
            .group_hover("tab", |s| s.visible())
            .child(cross)
            .into_any_element();
    }
    let mark = l.unsaved.then(|| {
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .group_hover("tab", |s| s.invisible())
            .child(dirty(cx))
    });
    let cross = cross.when(l.unsaved, |b| {
        b.invisible().group_hover("tab", |s| s.visible())
    });
    (div().relative().flex_none())
        .children(mark)
        .child(cross)
        .into_any_element()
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
        kernel::doc::Doc::File(loc) => Some(crate::util::checkout_path(&loc.repo, &loc.path)),
        kernel::doc::Doc::Diff(diff) => Some(crate::util::checkout_path(&diff.repo, &diff.path)),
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
    tool: Option<&'static str>,
    select: &TabAction,
    closed: &TabAction,
    cx: &App,
) -> Menu {
    let closed = closed.clone();
    let close = item("tab.close", "Close");
    let close = close.grey((!targets.closable).then_some("it stays"));
    let many = |id, label, ids: &[PanelId]| {
        let own = ids.to_vec();
        let close = move |w: &mut Window, cx: &mut App| panes::close_panels(own.clone(), w, cx);
        let none = ids.is_empty().then_some("no others");
        item(id, label).grey(none).on_click(close)
    };
    let (select, show) = (select.clone(), select.clone());
    let below = item("tab.below", "Second tool under this one").on_click(move |w, cx| {
        select(w, cx);
        actions::dispatch(w, cx, "pane.splitDown");
    });
    let mut all = menu()
        .item(close.on_click(move |w, cx| closed(w, cx)))
        .item(many("tab.closeOthers", "Close the others", &targets.others))
        .item(many(
            "tab.closeRight",
            "Close those to the right",
            &targets.to_right,
        ))
        .item(many("tab.closeAll", "Close all", &targets.all))
        .line()
        .item(below);
    if let Some(tool) = tool {
        let kept = panel::is_kept(tool, cx);
        let keep = item("tab.keep", "Keep in every mission").checked(kept);
        all = all.item(keep.on_click(move |w, cx| {
            panel::keep(tool, !kept, cx);
            w.refresh();
        }));
    }
    let Some(path) = copy_path else {
        return all;
    };
    let find = act_item("find.here", "Find", cx).on_click(move |w, cx| {
        show(w, cx);
        kit::find::when_drawn(w, |w, cx| actions::dispatch(w, cx, "find.here"));
    });
    hooks::path_items(all.line().item(find), path, cx)
}

fn tab_icon(l: &Label, has_badge: bool, icon_only: bool, cx: &App) -> Option<Icon> {
    // A busy chat's state stands in its icon's place.
    let icon = l
        .doc
        .as_ref()
        .map(|tab| &tab.read(cx).doc)
        .filter(|doc| !has_badge || !matches!(doc, kernel::doc::Doc::Chat { .. }))
        .and_then(|doc| match icon_only {
            true => standing_icon(doc, cx).or_else(|| doc_icon(doc)),
            false => doc_icon(doc),
        });
    if icon_only {
        icon.or(Some(Icon::PanelRight))
    } else {
        icon
    }
}

fn tab_says(says: Option<Badge>, icon_only: bool) -> Option<AnyElement> {
    says.filter(|s| !icon_only || matches!(s, Badge::State(..)))
        .map(|says| match says {
            Badge::Count(n) => small(n.to_string()).faint().into_any_element(),
            Badge::State(tone, words) => div()
                .id("tab.state")
                .test_support()
                .aria_label(words.clone())
                .flex_none()
                .child(dot(tone, words))
                .into_any_element(),
        })
}

fn standing_icon(doc: &kernel::doc::Doc, cx: &App) -> Option<Icon> {
    match doc {
        kernel::doc::Doc::SessionOverview => Some(Icon::Overview),
        kernel::doc::Doc::Tool { name, .. } => panel::tools(cx)
            .into_iter()
            .find(|t| t.name == *name)
            .map(|t| t.icon),
        _ => None,
    }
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
    cx: &App,
) -> AnyElement {
    let rows: Vec<_> = hidden
        .iter()
        .map(|&ix| {
            let doc = labels[ix].doc.clone();
            let closable = doc.filter(|d| gpui_kit::base::dock::Panel::closable(d.read(cx), cx));
            (ids[ix], labels[ix].marked(), closable)
        })
        .collect();
    let name = kit::fmt::count(hidden.len(), "more tab", "more tabs");
    let button = icon_button(("tabs.more", node.as_u64() as usize), Icon::More, name);
    let list = menu_button(button, move |_| {
        let rows = rows.iter().cloned().enumerate();
        rows.fold(menu(), |all, (ix, (id, title, closable))| {
            let row = item(("tabs.hidden", ix), title).on_click(move |window, cx| {
                if let Some(a) = super::super::current_area(cx) {
                    a.update(cx, |a, cx| super::super::reveal(a, id, window, cx));
                }
            });
            all.item(match closable {
                Some(d) => row.on_close(move |w, cx| super::super::close_doc(d.clone(), w, cx)),
                None => row,
            })
        })
    });
    div().flex_none().child(list).into_any_element()
}
