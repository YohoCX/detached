//! The one button, in three looks: the main act of a place, an ordinary one, a quiet one.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, BoxShadow, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, point,
    prelude::FluentBuilder, px,
};

use super::tip;
use crate::basis::{Icon, glint, glossy, lifted, lit, shade, small, spinner};
use crate::theme::{Colors, colors};
use crate::tokens::{RING, height, radius, space};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Main,
    Plain,
    Quiet,
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    bare: bool,
    size: Option<Pixels>,
    look: Look,
    tip: Option<SharedString>,
    picked: bool,
    busy: bool,
    disabled: bool,
    expanded: Option<bool>,
    tab_stop: bool,
    on_click: Option<Click>,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        icon: None,
        bare: false,
        size: None,
        look: Look::Plain,
        tip: None,
        picked: false,
        busy: false,
        disabled: false,
        expanded: None,
        tab_stop: true,
        on_click: None,
    }
}

/// A quiet square button. Its name is read out and comes up under the pointer.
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

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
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

    /// Its act is running: a ring turns in it and it takes no clicks.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn id(&self) -> &ElementId {
        &self.id
    }

    /// It opens a menu, which is open now or not.
    pub(crate) fn expanded(mut self, open: bool) -> Self {
        self.expanded = Some(open);
        self
    }

    /// For a place lower than a button.
    pub(crate) fn size(mut self, size: Pixels) -> Self {
        self.size = Some(size);
        self
    }

    pub(crate) fn tab_stop(mut self, stop: bool) -> Self {
        self.tab_stop = stop;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

/// The ring around what has the keyboard, outside its edge.
pub(crate) fn ring<S: Styled>(place: S, c: Colors) -> S {
    rung(place, c, false)
}

/// The same inside the edge, for what stands in a scrolling place that would cut it.
pub(crate) fn ring_inside<S: Styled>(place: S, c: Colors) -> S {
    rung(place, c, true)
}

fn rung<S: Styled>(place: S, c: Colors, inset: bool) -> S {
    let line = |width, color| BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: width,
        inset,
    };
    place.shadow(vec![
        line(RING * 1.5, c.runs.opacity(0.3)),
        line(RING / 2., c.runs),
    ])
}

pub(crate) fn brighter(color: Hsla, by: f32) -> Hsla {
    Hsla {
        l: (color.l + by).clamp(0., 1.),
        ..color
    }
}

/// The shadow inside what is held down.
pub(crate) fn pressed() -> BoxShadow {
    BoxShadow {
        inset: true,
        ..shade(gpui_kit::black().opacity(0.35), 2., 4.)
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let off = self.disabled || self.busy;
        let look = match self.look {
            Look::Main if self.disabled => Look::Plain,
            look => look,
        };
        let ink = match look {
            Look::Main => c.on_main,
            Look::Quiet if !self.picked => c.dim,
            _ => c.ink,
        };
        let over = move |up: f32| match look {
            Look::Main => lit(brighter(c.main, up), 0.035),
            Look::Plain => lit(brighter(c.face(), up / 2.), 0.012),
            Look::Quiet => c.fill.into(),
        };
        let size = self.size.unwrap_or_else(height::control);
        let iconed = self.busy || self.icon.is_some();
        let lead = if self.busy {
            Some(spinner(ink).into_any_element())
        } else {
            self.icon.map(IntoElement::into_any_element)
        };
        Base::new(self.id)
            .accessibility_label(self.label.clone())
            .disabled(off)
            .selected(self.picked)
            .tab_stop(self.tab_stop)
            .when_some(self.expanded, |b, open| b.aria_expanded(open))
            .flex_none()
            .h(size)
            .rounded(radius::SM)
            .text_color(ink)
            .map(|b| match look {
                Look::Main => glossy(b, c.main, c),
                Look::Plain => lifted(b, c.face(), 1., c),
                Look::Quiet if self.picked => b.bg(c.fill).shadow(vec![glint(0.06)]),
                Look::Quiet => b,
            })
            .when(self.disabled, |b| b.opacity(0.5))
            .when(!off, |b| {
                b.cursor_pointer()
                    .hover(|s| {
                        s.bg(over(0.04))
                            .text_color(if look == Look::Quiet { c.ink } else { ink })
                    })
                    .active(move |s| s.bg(over(-0.05)).shadow(vec![pressed()]))
            })
            .focus_visible(|s| ring(s, c))
            .map(|b| {
                if self.bare {
                    b.w(size)
                } else {
                    // A drawing has air of its own around it.
                    b.px(space::WORDS)
                        .gap(space::XS)
                        .when(iconed, |b| b.pl(space::SM))
                }
            })
            .children(lead.map(|l| div().flex().flex_none().child(l)))
            .when(!self.bare, |b| {
                let label = small(self.label);
                b.child(if look == Look::Main {
                    label.strong()
                } else {
                    label
                })
            })
            .when_some(self.tip, |b, t| b.tooltip(tip(t)))
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
