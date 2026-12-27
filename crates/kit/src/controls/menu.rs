//! A menu: rows that act, at a button or at the pointer, over everything and wholly in the window.

mod anywhere;
mod open;
mod rows;

use std::rc::Rc;

use gpui_kit::base::actions::SelectDown;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, Modifiers, MouseButton, ParentElement, Pixels, Point, Refineable,
    RenderOnce, SharedString, StyleRefinement, Styled, Window, div, prelude::FluentBuilder,
};

use super::Button;
use crate::basis::{Icon, KEYS};
pub use anywhere::{menu_layer, show_menu};
use open::Opener;
pub use open::Spot;
pub(super) use open::{Place, afloat, behind};

type Act = Rc<dyn Fn(&mut Window, &mut App)>;
type Show = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(crate) type Make = Rc<dyn Fn(&mut App) -> Menu>;

#[derive(Clone)]
pub struct Item {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    keys: Option<SharedString>,
    about: Option<SharedString>,
    place: Option<SharedString>,
    checked: Option<bool>,
    danger: bool,
    disabled: bool,
    why: Option<SharedString>,
    indent: bool,
    inside: Option<Rc<Menu>>,
    on_click: Option<Act>,
    on_close: Option<Act>,
}

pub fn item(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Item {
    Item {
        id: id.into(),
        label: label.into(),
        icon: None,
        keys: None,
        about: None,
        place: None,
        checked: None,
        danger: false,
        disabled: false,
        why: None,
        indent: false,
        inside: None,
        on_click: None,
        on_close: None,
    }
}

impl Item {
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The chord that does the same, as the keymap writes it.
    pub fn keys(mut self, chord: impl Into<SharedString>) -> Self {
        self.keys = Some(chord.into());
        self
    }

    /// A few dim words after its name, in the same row.
    pub fn about(mut self, words: impl Into<SharedString>) -> Self {
        self.about = Some(words.into());
        self
    }

    /// Where it is, dim after its name.
    pub fn place(mut self, place: impl Into<SharedString>) -> Self {
        self.place = Some(place.into());
        self
    }

    /// One that is on or off, or one of several.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// It takes something away.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Off for a reason, which stands on a second line.
    pub fn off(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.why = why.map(Into::into);
        self.disabled = self.why.is_some();
        self
    }

    /// Off for a reason told in a word or two beside its name.
    pub fn grey(self, why: Option<impl Into<SharedString>>) -> Self {
        match why {
            Some(why) => self.place(why).disabled(true),
            None => self,
        }
    }

    pub fn indent(mut self) -> Self {
        self.indent = true;
        self
    }

    /// It opens a menu beside it.
    pub fn inside(mut self, menu: Menu) -> Self {
        self.inside = Some(Rc::new(menu));
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// What it names can be closed from here, by a × at its end.
    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }
}

#[derive(Clone)]
enum Row {
    Group(SharedString),
    Line,
    Item(Item),
}

#[derive(Default)]
pub struct Menu {
    rows: Vec<Row>,
    search_over: Option<usize>,
}

pub fn menu() -> Menu {
    Menu::default()
}

impl Menu {
    pub fn item(mut self, item: Item) -> Self {
        self.rows.push(Row::Item(item));
        self
    }

    /// The name of the items after it.
    pub fn group(mut self, name: impl Into<SharedString>) -> Self {
        self.rows.push(Row::Group(name.into()));
        self
    }

    /// Parts what comes from what is above, if anything is.
    pub fn line(mut self) -> Self {
        if !matches!(self.rows.last(), None | Some(Row::Line)) {
            self.rows.push(Row::Line);
        }
        self
    }

    /// Shows a search field when the menu has more than `count` items.
    pub fn search_over(mut self, count: usize) -> Self {
        self.search_over = Some(count);
        self
    }
}

/// `button` with a menu under it.
pub fn menu_button(button: Button, make: impl Fn(&mut App) -> Menu + 'static) -> MenuButton {
    MenuButton {
        button,
        make: Rc::new(make),
    }
}

#[derive(IntoElement)]
pub struct MenuButton {
    button: Button,
    make: Make,
}

impl RenderOnce for MenuButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        under(
            self.button.id().clone(),
            self.make,
            window,
            cx,
            |open, show, _| self.button.expanded(open).on_click(show),
        )
    }
}

/// `draw`'s trigger over the place its menu opens at; Down opens it too. `draw` gets whether it is
/// open and what opens it.
pub(crate) fn under<E: IntoElement>(
    id: ElementId,
    make: Make,
    window: &mut Window,
    cx: &mut App,
    draw: impl FnOnce(bool, Show, &App) -> E,
) -> Div {
    let opener = Opener::of(id, window, cx);
    Opener::renew(&opener, &make, cx);
    let show = {
        let opener = opener.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            let menu = make(cx);
            opener.update(cx, |o, cx| o.show(menu, Place::Under, window, cx));
        })
    };
    let by_key = show.clone();
    let open = opener.read(cx).depth() > 0;
    div()
        .relative()
        .flex()
        .flex_none()
        .key_context(KEYS)
        .on_action(move |_: &SelectDown, window, cx| by_key(window, cx))
        .child(draw(
            open,
            Box::new(move |_, window, cx| show(window, cx)),
            cx,
        ))
        .children(Opener::drawn(&opener, window, cx))
}

/// Whether the key opens a menu: the menu key, or Shift+F10.
pub fn asks(e: &KeyDownEvent) -> bool {
    let key = &e.keystroke;
    match key.key.as_str() {
        "menu" => !key.modifiers.modified(),
        "f10" => key.modifiers == Modifiers::shift(),
        _ => false,
    }
}

/// `list`, which has the keyboard for its lines, with the menu of the one it is at. The menu opens
/// under `spot`, which that line sets as it is drawn.
pub fn line_menu<E: InteractiveElement + ParentElement>(
    id: impl Into<ElementId>,
    list: E,
    spot: Spot,
    make: impl Fn(&mut App) -> Menu + 'static,
    window: &mut Window,
    cx: &mut App,
) -> E {
    let opener = Opener::of(id.into(), window, cx);
    let drawn = Opener::drawn(&opener, window, cx);
    list.on_key_down(move |e: &KeyDownEvent, window, cx| {
        if asks(e) {
            cx.stop_propagation();
            let (menu, place) = (make(cx), Place::UnderLine(spot.clone()));
            opener.update(cx, |o, cx| o.show(menu, place, window, cx));
        }
    })
    .children(drawn)
}

/// `place` with a menu at the pointer on a right click, or under it from the keyboard.
pub fn context_menu(
    id: impl Into<ElementId>,
    place: impl IntoElement,
    make: impl Fn(&mut App) -> Menu + 'static,
) -> ContextMenu {
    ContextMenu {
        id: id.into(),
        place: place.into_any_element(),
        make: Rc::new(make),
        opener: None,
        focus: None,
        style: StyleRefinement::default(),
    }
}

#[derive(IntoElement)]
pub struct ContextMenu {
    id: ElementId,
    place: AnyElement,
    make: Make,
    opener: Option<Entity<Opener>>,
    focus: Option<FocusHandle>,
    style: StyleRefinement,
}

impl ContextMenu {
    /// Holds the keyboard inside it while the menu is open.
    pub(super) fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// Shares its menu with a button inside its place.
    pub(crate) fn shared(mut self, with: &Shared) -> Self {
        self.opener = Some(with.opener.clone());
        self
    }
}

impl Styled for ContextMenu {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let opener = self.opener;
        let opener = opener.unwrap_or_else(|| Opener::of(self.id, window, cx));
        Opener::renew(&opener, &self.make, cx);
        let (at_pointer, by_key) = (opener.clone(), opener.clone());
        let (make, make_by_key) = (self.make.clone(), self.make);
        let drawn = Opener::drawn(&opener, window, cx);
        let mut base = div().relative().min_w_0();
        base.style().refine(&self.style);
        base.on_mouse_down(MouseButton::Right, move |e, window, cx| {
            cx.stop_propagation();
            let (menu, at) = (make(cx), Place::At(e.position));
            at_pointer.update(cx, |o, cx| o.show(menu, at, window, cx));
        })
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            if asks(e) {
                cx.stop_propagation();
                let menu = make_by_key(cx);
                by_key.update(cx, |o, cx| o.show(menu, Place::Under, window, cx));
            }
        })
        .child(self.place)
        .children(drawn.map(|menu| {
            div()
                .when_some(self.focus, |d, f| d.track_focus(&f))
                .child(menu)
        }))
    }
}

/// The menu of a `context_menu`, for a button inside its place.
#[derive(Clone)]
pub(crate) struct Shared {
    opener: Entity<Opener>,
    make: Make,
}

impl Shared {
    pub fn of(id: ElementId, make: Make, window: &mut Window, cx: &mut App) -> Self {
        Self {
            opener: Opener::of(id, window, cx),
            make,
        }
    }

    /// The menu when it is open, for a place that is no `context_menu`.
    pub fn drawn(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        Opener::drawn(&self.opener, window, cx).map(IntoElement::into_any_element)
    }

    pub fn is_open(&self, cx: &App) -> bool {
        self.opener.read(cx).depth() > 0
    }

    pub fn at(&self, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let menu = (self.make)(cx);
        (self.opener).update(cx, |o, cx| o.show(menu, Place::At(at), window, cx));
    }
}

#[cfg(test)]
mod tests;
