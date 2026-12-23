//! Settings: what one is and a line about it at the left, what changes it at the right.

use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
};

type Observed = ObservedElement<Stateful<Div>>;

use crate::Tone;
use crate::basis::{column, heading, row, small, title};
use crate::controls::Button;
use crate::tokens::{height, space, width};

/// The letters of room its words have at least; a control that leaves less goes under them.
const WORDS: usize = 20;

#[derive(IntoElement)]
pub struct Setting {
    id: ElementId,
    name: SharedString,
    lead: Option<AnyElement>,
    about: Option<(ElementId, SharedString)>,
    tone: Tone,
    controls: Vec<AnyElement>,
    under: Vec<AnyElement>,
}

pub fn setting(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Setting {
    Setting {
        id: id.into(),
        name: name.into(),
        lead: None,
        about: None,
        tone: Tone::Dim,
        controls: Vec::new(),
        under: Vec::new(),
    }
}

impl Setting {
    /// A mark before the name.
    pub fn lead(mut self, mark: impl IntoElement) -> Self {
        self.lead = Some(mark.into_any_element());
        self
    }

    pub fn about(self, line: impl Into<SharedString>) -> Self {
        self.says("about", line)
    }

    /// The line about it is news, found by an `id` of its own.
    pub fn says(mut self, id: impl Into<ElementId>, line: impl Into<SharedString>) -> Self {
        self.about = Some((id.into(), line.into()));
        self
    }

    /// The line about it says something other than what it is.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.controls.push(control.into_any_element());
        self
    }

    /// What opens under the row and belongs to it.
    pub fn under(mut self, part: impl IntoElement) -> Self {
        self.under.push(part.into_any_element());
        self
    }
}

impl RenderOnce for Setting {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let words = column()
            .flex_grow(1.)
            .flex_basis(width::letters(WORDS))
            .gap(space::XS / 2.)
            .child(small(self.name.clone()))
            .children(self.about.map(|(id, line)| said(id, line, self.tone)));
        let line = row()
            .flex_1()
            .flex_wrap()
            .gap_x(space::MD)
            .gap_y(space::XS)
            .child(words)
            .child(row().flex_none().max_w_full().children(self.controls));
        let line = row()
            .min_h(height::bar())
            .gap(space::MD)
            .children(self.lead.map(|l| div().flex_none().child(l)))
            .child(line);
        column()
            .id(self.id)
            .test_support()
            .role(Role::Group)
            .aria_label(self.name)
            .w_full()
            .py(space::XS)
            .child(line)
            .children(self.under)
    }
}

/// A small line that says how something went, read out as it changes.
pub fn said(id: impl Into<ElementId>, line: impl Into<SharedString>, tone: Tone) -> Observed {
    let line = line.into();
    div()
        .id(id)
        .test_support()
        .role(if tone == Tone::Bad {
            Role::Alert
        } else {
            Role::Status
        })
        .aria_label(line.clone())
        .min_w_0()
        .child(small(line).tone(tone).wraps())
}

/// A number between the buttons that take from it and add to it.
pub fn stepper(
    id: impl Into<ElementId>,
    value: impl Into<SharedString>,
    less: Button,
    more: Button,
) -> impl IntoElement {
    let value = value.into();
    let shown = div()
        .id(id)
        .test_support()
        .aria_label(value.clone())
        .flex_none()
        .min_w(width::letters(5))
        .flex()
        .justify_center()
        .child(small(value));
    row().child(less).child(shown).child(more)
}

/// A page of settings: its name with what can be done at the right, over its groups. It does not
/// scroll itself.
pub fn settings_page(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    actions: impl IntoIterator<Item = Button>,
) -> Observed {
    let name = name.into();
    let head = row()
        .min_h(height::control())
        .gap(space::LG)
        .child(div().flex_1().min_w_0().child(title(name.clone())))
        .child(row().flex_none().children(actions));
    column()
        .id(id)
        .test_support()
        .aria_label(name)
        .w_full()
        .gap(space::XL)
        .child(head)
}

/// Settings that belong together, apart from others by space.
#[derive(IntoElement)]
pub struct Settings {
    title: Option<SharedString>,
    about: Option<SharedString>,
    action: Option<Button>,
    rows: Vec<AnyElement>,
}

pub fn settings() -> Settings {
    Settings {
        title: None,
        about: None,
        action: None,
        rows: Vec::new(),
    }
}

impl Settings {
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn about(mut self, line: impl Into<SharedString>) -> Self {
        self.about = Some(line.into());
        self
    }

    pub fn action(mut self, action: Button) -> Self {
        self.action = Some(action);
        self
    }
}

impl ParentElement for Settings {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.rows.extend(elements);
    }
}

impl RenderOnce for Settings {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let head = self.title.map(|title| {
            let words = column()
                .flex_1()
                .gap(space::XS / 2.)
                .child(heading(title))
                .children(self.about.map(|a| small(a).dim().wraps()));
            row().pb(space::XS).child(words).children(self.action)
        });
        column()
            .w_full()
            .gap(space::XS / 2.)
            .children(head)
            .children(self.rows)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;
    use crate::controls::{segmented, toggle};
    use crate::stage::stage;

    #[gpui_kit::test]
    fn a_long_line_wraps_beside_the_control_and_never_under_it(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            div().w(gpui_kit::px(320.)).child(
                settings().title("Alerts").child(
                    setting("alerts", "Tell me")
                        .about(
                            "A line that is much longer than the room there is beside the switch",
                        )
                        .control(toggle("on", "Tell me")),
                ),
            )
        });
        cx.update(|w, _| {
            let (line, switch) = (w.find("alerts").bounds(), w.find("on").bounds());
            assert!(switch.right() <= line.right() && line.contains(&switch.origin));
            assert!(line.size.height > switch.size.height * 2.);
        });
    }

    #[gpui_kit::test]
    fn a_wide_control_goes_under_the_words(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            div()
                .w(gpui_kit::px(280.))
                .child(setting("mode", "Mode").control(segmented(
                    "modes",
                    "Mode",
                    ["System", "Light", "Dark"],
                )))
        });
        cx.update(|w, _| {
            let (row, last) = (w.find("mode").bounds(), w.find(("option", 2usize)).bounds());
            assert!(last.right() <= row.right() && last.bottom() <= row.bottom());
            assert!(last.center().y > row.center().y);
        });
    }
}
