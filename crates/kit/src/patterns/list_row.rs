//! A row of a list: what it is, a short line under it, and what can be done with it.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement,
    MouseButton, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder,
};

use crate::Tone;
use crate::basis::{Icon, On, column, fills, ring_inside, row, small, tiny, unfocused};
use crate::controls::Button;
use crate::theme::colors;
use crate::tokens::{CHEVRON, height, radius, space};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How a row takes the keyboard.
pub(super) enum Hold {
    /// By itself.
    Own,
    /// With the focus of its group, when it is the row the group is at.
    Group(Option<FocusHandle>),
    /// Not at all: the group keeps the focus and rings the row it is at.
    Ringed(bool),
}

/// Where a row is in a tree, and whether it is open, if it can be.
struct Branch {
    depth: usize,
    open: Option<bool>,
}

#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    title: SharedString,
    under: Option<SharedString>,
    folder: Option<SharedString>,
    leading: Option<AnyElement>,
    aside: Option<SharedString>,
    trailing: Option<AnyElement>,
    actions: Vec<Button>,
    picked: bool,
    unread: bool,
    on: On,
    branch: Option<Branch>,
    hold: Hold,
    on_click: Option<Click>,
    beside_text: bool,
}

pub fn list_row(id: impl Into<ElementId>, title: impl Into<SharedString>) -> ListRow {
    ListRow {
        id: id.into(),
        title: title.into(),
        under: None,
        folder: None,
        leading: None,
        aside: None,
        trailing: None,
        actions: Vec::new(),
        picked: false,
        unread: false,
        on: On::Sheet,
        branch: None,
        hold: Hold::Own,
        on_click: None,
        beside_text: false,
    }
}

impl ListRow {
    /// A short line under the title.
    pub fn under(mut self, line: impl Into<SharedString>) -> Self {
        self.under = Some(line.into());
        self
    }

    /// Where a file is, dim before its name.
    pub fn folder(mut self, folder: impl Into<SharedString>) -> Self {
        self.folder = Some(folder.into());
        self
    }

    pub fn leading(mut self, mark: impl IntoElement) -> Self {
        self.leading = Some(mark.into_any_element());
        self
    }

    /// A time or a short state: it keeps its width, and the title gives way.
    pub fn trailing(mut self, end: impl IntoElement) -> Self {
        self.trailing = Some(end.into_any_element());
        self
    }

    /// Comes up over the row's end under the pointer or with the keyboard.
    pub fn action(mut self, action: Button) -> Self {
        self.actions.push(action);
        self
    }

    pub fn picked(mut self, picked: bool) -> Self {
        self.picked = picked;
        self
    }

    pub fn unread(mut self, unread: bool) -> Self {
        self.unread = unread;
        self
    }

    /// A time or a count at the end, quieter than the row.
    pub fn aside(mut self, aside: impl Into<SharedString>) -> Self {
        self.aside = Some(aside.into());
        self
    }

    pub fn on(mut self, on: On) -> Self {
        self.on = on;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Something is typed beside it: a press leaves the keyboard there.
    pub fn beside_text(mut self) -> Self {
        self.beside_text = true;
        self
    }

    pub(super) fn is_picked(&self) -> bool {
        self.picked
    }

    pub(super) fn hold(mut self, hold: Hold) -> Self {
        self.hold = hold;
        self
    }

    pub(super) fn branch(mut self, depth: usize, open: Option<bool>) -> Self {
        self.branch = Some(Branch { depth, open });
        self
    }
}

/// The room before a row of a tree, and its fold.
fn fold(branch: &Branch) -> impl IntoElement + use<> {
    let icon = match branch.open {
        Some(true) => Some(Icon::Down),
        Some(false) => Some(Icon::Chevron),
        None => None,
    };
    (div().flex_none().size(CHEVRON))
        .ml(space::MD * branch.depth as f32)
        .children(icon.map(|i| i.size(CHEVRON)))
}

impl RenderOnce for ListRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let acts = self.on_click.is_some();
        let (focus, ringed) = match self.hold {
            Hold::Own if acts => {
                let own =
                    window.use_keyed_state((self.id.clone(), "own"), cx, |_, cx| cx.focus_handle());
                (Some(own.read(cx).clone()), false)
            }
            Hold::Own => (None, false),
            Hold::Group(focus) => (focus, false),
            Hold::Ringed(ringed) => (None, ringed),
        };
        let held = ringed
            || focus
                .as_ref()
                .is_some_and(|f| f.contains_focused(window, cx));
        let (fill, over) = fills(self.picked, c);
        let place = self.folder.clone().unwrap_or_default();
        let unread = if self.unread { ", unread" } else { "" };
        let name = format!("{place}{}{unread}", self.title);
        let quiet = self.on == On::Ground && !self.picked && !self.unread;
        let title = small(self.title).tone(if quiet { Tone::Dim } else { Tone::Ink });
        let title = match self.unread && self.on != On::Ground {
            true => title.strong(),
            false => title,
        };
        // The folder gives way first.
        let title = match self.folder {
            Some(folder) => div()
                .flex()
                .min_w_0()
                .child(small(folder).faint().keeps_end())
                .child(div().flex_none().max_w_full().child(title)),
            None => div().w_full().min_w_0().child(title),
        };
        let words = column()
            .flex_1()
            .gap_0()
            .child(title)
            .children(self.under.clone().map(|u| tiny(u).dim()));
        let room = height::control() * self.actions.len() as f32;
        let acting = !self.actions.is_empty();
        let actions = acting.then(|| {
            row()
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .gap_0()
                .opacity(if held { 1. } else { 0. })
                .group_hover("row", |s| s.opacity(1.))
                // A press on an action is not one on the row.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(self.actions.into_iter().map(|a| a.tab_stop(held)))
        });
        let aside = self.aside.map(|a| {
            let quiet = if self.picked { Tone::Dim } else { Tone::Faint };
            tiny(a).tone(quiet)
        });
        // The actions take the place of what is there.
        let end = row()
            .flex_none()
            .children(aside)
            .children(self.trailing)
            .when(acting, |d| {
                d.opacity(if held { 0. } else { 1. })
                    .group_hover("row", |s| s.opacity(0.))
            });
        let end = row()
            .relative()
            .flex_none()
            .justify_end()
            .min_w(room)
            .when(acting, |d| d.min_h(height::control()))
            .child(end)
            .children(actions);
        Base::new(self.id)
            .role(match self.branch {
                Some(_) => Role::TreeItem,
                None => Role::ListItem,
            })
            .accessibility_label(name)
            .aria_selected(self.picked)
            .when_some(self.under, |b, u| b.py(space::XS).aria_description(u))
            .when_some(self.branch.as_ref(), |b, at| {
                b.aria_level(at.depth + 1)
                    .when_some(at.open, |b, open| b.aria_expanded(open))
            })
            .focusable(focus.is_some())
            .when_some(focus, |b, f| b.track_focus(&f))
            .group("row")
            .relative()
            .flex_none()
            .w_full()
            .min_w_0()
            .min_h(self.on.height())
            .px(space::SM)
            .gap(space::ROW)
            .rounded(radius::ROW)
            .text_left()
            .when_some(fill, |b, fill| b.bg(fill))
            .when(acts, |b| b.cursor_pointer().hover(move |s| s.bg(over)))
            .focus_visible(|s| ring_inside(s, c))
            .when(ringed, |b| ring_inside(b, c).aria_active_descendant())
            .children(self.branch.as_ref().map(fold))
            .children(
                self.leading
                    .map(|l| div().flex_none().text_color(c.t3).child(l)),
            )
            .child(words)
            .child(end)
            .when(self.beside_text, unfocused)
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
