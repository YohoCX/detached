//! A row of a list: what it is, a short line under it, and what can be done with it.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement,
    MouseButton, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder,
};

use crate::Tone;
use crate::basis::{Icon, On, column, edgeless, glint, lifted, row, small, tiny};
use crate::controls::{Button, ring_inside};
use crate::theme::colors;
use crate::tokens::{ICON, height, radius, space};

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
}

pub fn list_row(id: impl Into<ElementId>, title: impl Into<SharedString>) -> ListRow {
    ListRow {
        id: id.into(),
        title: title.into(),
        under: None,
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
    }
}

impl ListRow {
    /// A short line under the title.
    pub fn under(mut self, line: impl Into<SharedString>) -> Self {
        self.under = Some(line.into());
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
    (div().flex_none().size(ICON))
        .ml(space::MD * branch.depth as f32)
        .children(icon)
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
        let pointed = self.on.pointed(c);
        let ground = if self.picked {
            self.on.picked(c)
        } else {
            pointed
        };
        let name = match self.unread {
            true => format!("{}, unread", self.title).into(),
            false => self.title.clone(),
        };
        let title = match self.unread {
            true => small(self.title).strong(),
            false => small(self.title),
        };
        let words = column()
            .flex_1()
            .gap_0()
            .child(title)
            .children(self.under.clone().map(|u| tiny(u).dim()));
        let actions = (!self.actions.is_empty()).then(|| {
            row()
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .gap_0()
                .pl(space::SM)
                .rounded(radius::SM)
                .bg(ground)
                .opacity(if held { 1. } else { 0. })
                .group_hover("row", |s| s.opacity(1.))
                // A press on an action is not one on the row.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(
                    self.actions
                        .into_iter()
                        .map(|a| a.size(height::row()).tab_stop(held)),
                )
        });
        Base::new(self.id)
            .role(match self.branch {
                Some(_) => Role::TreeItem,
                None => Role::ListItem,
            })
            .accessibility_label(name)
            .aria_selected(self.picked)
            .when_some(self.under, |b, u| b.aria_description(u))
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
            .min_h(height::row())
            .px(space::SM)
            .py(space::XS / 2.)
            .gap(space::ICON)
            .rounded(radius::SM)
            .text_left()
            .map(edgeless)
            .when(self.picked, |b| match self.on {
                On::Ground => lifted(b, ground, 1., c),
                _ => b.bg(ground).shadow(vec![glint(0.06)]),
            })
            .when(acts, |b| b.cursor_pointer().hover(move |s| s.bg(ground)))
            .focus_visible(|s| ring_inside(s, c))
            .when(ringed, |b| ring_inside(b, c).aria_active_descendant())
            .children(self.branch.as_ref().map(fold))
            .children(self.leading.map(|l| div().flex_none().child(l)))
            .child(words)
            .children(self.aside.map(|a| {
                let quiet = if self.picked { Tone::Dim } else { Tone::Faint };
                div().flex_none().child(tiny(a).tone(quiet))
            }))
            .children(self.trailing.map(|t| div().flex_none().child(t)))
            .children(actions)
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
