//! The one button, in four looks: the main act of a place, an ordinary one, a quiet one, one that
//! takes something away.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement,
    Styled, Toggled, Window, div, prelude::FluentBuilder, transparent_black,
};

use super::tip;
use crate::basis::{Icon, edged, focus_of, long, ring, small, spinner_in, target, tiny, unfocused};
use crate::theme::{Colors, Tone, colors};
use crate::tokens::{
    CHEVRON, HAIR, ICON, ICON_SMALL, height, radius, space, text, window as window_width,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Main,
    Plain,
    Quiet,
    Bad,
    Search,
}

impl Look {
    /// At rest, under the pointer, and the words.
    fn colors(self, c: Colors) -> (Hsla, Hsla, Hsla) {
        match self {
            Look::Main => (c.pri, c.pri2, c.onpri),
            Look::Plain => (c.lift, c.lift2, c.t1),
            Look::Quiet => (transparent_black(), c.hov, c.t2),
            Look::Bad => (c.lift, c.lift2, c.bad),
            Look::Search => (c.lift, c.lift2, c.t2),
        }
    }
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Ignores the second click of a double one, which can fall on what comes next in its place.
pub(crate) fn once(
    f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |click, window, cx| {
        if click.click_count() < 2 {
            f(click, window, cx);
        }
    }
}

/// The side of a split button where its other half is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Joint {
    Left,
    Right,
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    opens: bool,
    aside: Option<SharedString>,
    bare: bool,
    wide: bool,
    most: Option<Pixels>,
    toggled: Option<Toggled>,
    look: Look,
    tone: Option<Tone>,
    joint: Option<Joint>,
    tip: Option<SharedString>,
    picked: bool,
    busy: bool,
    disabled: bool,
    expanded: Option<bool>,
    tab_stop: bool,
    focus: Option<FocusHandle>,
    on_click: Option<Click>,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        icon: None,
        opens: false,
        aside: None,
        bare: false,
        wide: false,
        most: None,
        toggled: None,
        look: Look::Plain,
        tone: None,
        joint: None,
        tip: None,
        picked: false,
        busy: false,
        disabled: false,
        expanded: None,
        tab_stop: true,
        focus: None,
        on_click: None,
    }
}

/// A quiet round button. Its name is read out and comes up under the pointer.
pub fn icon_button(id: impl Into<ElementId>, icon: Icon, name: impl Into<SharedString>) -> Button {
    let name = name.into();
    Button {
        icon: Some(icon),
        bare: true,
        look: Look::Quiet,
        tip: Some(name.clone()),
        ..button(id, name)
    }
}

/// Looks like a field and opens the search over everything, as `chord` does.
pub fn search_button(
    id: impl Into<ElementId>,
    words: impl Into<SharedString>,
    chord: &str,
    cx: &App,
) -> Button {
    Button {
        icon: Some(Icon::Search),
        look: Look::Search,
        ..button(id, words)
    }
    .aside(super::keys::chord(chord, cx))
}

impl Button {
    /// The main act of a place; there is one.
    pub fn main(mut self) -> Self {
        self.look = Look::Main;
        self
    }

    pub fn quiet(mut self) -> Self {
        self.look = Look::Quiet;
        self
    }

    /// With an edge, for an icon that is not quiet.
    pub fn plain(mut self) -> Self {
        self.look = Look::Plain;
        self
    }

    /// It takes something away.
    pub fn bad(mut self) -> Self {
        self.look = Look::Bad;
        self
    }

    pub(crate) fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// It opens a menu, and a chevron says so.
    pub fn opens(mut self) -> Self {
        self.opens = true;
        self
    }

    /// A fainter word after its own, which is never cut.
    pub fn aside(mut self, word: impl Into<SharedString>) -> Self {
        self.aside = Some(word.into());
        self
    }

    /// Fills the free width of its row.
    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    /// Its words are cut where they have no room and past `most`, for a name someone gave.
    pub fn shrinks(mut self, most: Pixels) -> Self {
        self.most = Some(most);
        self
    }

    /// Why it is off, or what it does beyond its label.
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    pub fn picked(mut self, picked: bool) -> Self {
        self.picked = picked;
        self
    }

    /// Each press turns something on or off.
    pub fn toggles(mut self, on: bool) -> Self {
        self.toggled = Some(on.into());
        self.picked(on)
    }

    /// Its act is running: a ring turns in it and it takes no clicks.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Off for a reason.
    pub fn grey(self, why: Option<impl Into<SharedString>>) -> Self {
        match why {
            Some(why) => self.tip(why).disabled(true),
            None => self,
        }
    }

    pub(crate) fn id(&self) -> &ElementId {
        &self.id
    }

    /// Its menu is open now or not.
    pub(crate) fn expanded(mut self, open: bool) -> Self {
        self.expanded = Some(open);
        self
    }

    /// How wide it is drawn.
    pub(crate) fn room(&self, window: &Window) -> Pixels {
        if self.bare {
            return height::control();
        }
        let mut style = window.text_style();
        style.font_weight = FontWeight::MEDIUM;
        let words = long(&self.label, text::small(), &style, window);
        let icon = self.icon.map_or(Pixels::ZERO, |_| ICON_SMALL + space::ICON);
        words + icon + space::WORDS * 2.
    }

    pub(super) fn joint(mut self, joint: Joint) -> Self {
        self.joint = Some(joint);
        self
    }

    /// In the look of `other`.
    pub(super) fn like(mut self, other: &Button) -> Self {
        self.look = other.look;
        self
    }

    pub(crate) fn tab_stop(mut self, stop: bool) -> Self {
        self.tab_stop = stop;
        self
    }

    /// So that whoever has `focus` can give it the keyboard.
    pub fn track(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    pub(crate) fn once(mut self) -> Self {
        self.on_click = self.on_click.map(|f| Box::new(once(f)) as Click);
        self
    }

    /// The icon, or the ring of a running act in its place.
    fn lead(&self, ink: Hsla) -> Option<AnyElement> {
        let size = if self.bare { ICON } else { ICON_SMALL };
        match self.busy {
            true => Some(spinner_in(size, ink).into_any_element()),
            false => self.icon.map(|i| match i {
                Icon::Down => i.size(CHEVRON).into_any_element(),
                _ => i.size(size).into_any_element(),
            }),
        }
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let off = self.disabled || self.busy;
        let (rest, over, ink) = self.look.colors(c);
        let quiet = self.look == Look::Quiet;
        let search = self.look == Look::Search;
        let (rest, over, ink) = match self.picked {
            true => (c.sel, c.sel, c.t1),
            false => (rest, over, ink),
        };
        let ink = self.tone.map_or(ink, |tone| tone.color(cx));
        let edge = matches!(self.look, Look::Plain | Look::Bad | Look::Search) && !self.picked;
        let pressed = if self.look == Look::Main {
            c.pri
        } else {
            c.sel
        };
        let size = height::control();
        let focus = (self.focus.clone()).unwrap_or_else(|| focus_of(&self.id, window, cx));
        let ring = ring(&focus, size / 2., window, cx);
        let lead = self.lead(ink);
        // The edge takes a pixel of the room beside the words.
        let beside = space::WORDS - if edge { HAIR } else { Pixels::ZERO };
        let name = match &self.aside {
            Some(aside) => format!("{} {aside}", self.label).into(),
            None => self.label.clone(),
        };
        let reached = !off && self.on_click.is_some();
        let reached = reached.then(|| target(None, Some(name.clone())));
        let says = self.tip.clone().filter(|tip| *tip != name);
        let says = says.or(self.busy.then(|| "Busy".into()));
        unfocused(Base::new(self.id))
            .accessibility_label(name)
            .when_some(says, |b, says| b.aria_description(says))
            .disabled(off)
            .selected(self.picked)
            .tab_stop(self.tab_stop)
            .track_focus(&focus)
            .when_some(self.expanded, |b, open| b.aria_expanded(open))
            .when_some(self.toggled, |b, on| b.aria_toggled(on))
            .map(|b| match (self.wide, self.most) {
                _ if search => b.w(window_width::search(window.viewport_size().width)),
                (true, _) => b.flex_1().min_w_0().justify_center(),
                (false, Some(most)) => b.flex_initial().min_w_0().max_w(most),
                (false, None) => b.flex_none(),
            })
            .h(size)
            .rounded_full()
            .map(|b| match self.joint {
                Some(Joint::Left) => b.rounded_l(radius::JOINT),
                Some(Joint::Right) => b.rounded_r(radius::JOINT),
                None => b,
            })
            .bg(rest)
            .text_color(ink)
            .when(edge, |b| edged(b, c.ring))
            .when(self.disabled, |b| b.opacity(0.45))
            .when(!off, |b| {
                let over_ink = if quiet && self.tone.is_none() {
                    c.t1
                } else {
                    ink
                };
                b.cursor_pointer()
                    .hover(move |s| s.bg(over).text_color(over_ink))
                    .active(|s| s.bg(pressed))
            })
            .map(|b| match self.bare {
                true => b.w(size),
                false => b.px(beside).gap(space::ICON),
            })
            .children(ring)
            .children(reached)
            .children(lead)
            .map(|b| match (self.bare, search) {
                (true, _) => b,
                (_, true) => b.child(div().flex_1().min_w_0().child(small(self.label))),
                _ => {
                    let label = small(self.label).strong();
                    b.child(match self.most.is_some() && self.tip.is_none() {
                        true => label.whole(),
                        false => label,
                    })
                }
            })
            .children(
                self.aside
                    .map(|word| div().flex_none().child(tiny(word).faint())),
            )
            .when(self.opens, |b| b.child(Icon::Down.size(CHEVRON)))
            // An open menu has the place of the tip.
            .when_some(self.tip.filter(|_| self.expanded != Some(true)), |b, t| {
                b.tooltip(tip(t))
            })
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
