//! Settings: what one is and a line about it at the left, what changes it at the right.

use std::collections::HashMap;

use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Div, ElementId, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Window, WindowId, div, prelude::FluentBuilder,
};

type Observed = ObservedElement<Stateful<Div>>;

use crate::basis::{Text, column, heading, row, small, tiny, title};
use crate::controls::{Button, FieldState, field, tip};
use crate::tokens::{height, radius, space, width};
use crate::{Tone, colors, fuzzy};

/// The letters of room its words have at least; a control that leaves less goes under them.
const WORDS: usize = 20;

#[derive(Default)]
struct Sought(HashMap<WindowId, SharedString>);

impl Global for Sought {}

/// Sets what the search over settings of `window` looks for; a setting and a group whose name has
/// it are marked there.
pub fn seek(words: impl Into<SharedString>, window: WindowId, cx: &mut App) {
    cx.default_global::<Sought>().0.insert(window, words.into());
}

fn marked(name: &str, text: Text, window: &Window, cx: &App) -> Div {
    let window = window.window_handle().window_id();
    let sought = cx.try_global::<Sought>().and_then(|s| s.0.get(&window));
    let sought = sought.filter(|words| !words.is_empty());
    let hit = sought.is_some_and(|words| fuzzy::find(words, name).is_some());
    div()
        .flex()
        .child(div().min_w_0().child(text).when(hit, |d| {
            d.px(space::XS).rounded(radius::LETTER).bg(colors(cx).at)
        }))
}

#[derive(IntoElement)]
pub struct Setting {
    id: ElementId,
    name: SharedString,
    file: bool,
    lead: Option<AnyElement>,
    about: Option<(ElementId, SharedString)>,
    tip: Option<SharedString>,
    tone: Tone,
    controls: Vec<AnyElement>,
    under: Vec<AnyElement>,
}

pub fn setting(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Setting {
    Setting {
        id: id.into(),
        name: name.into(),
        file: false,
        lead: None,
        about: None,
        tip: None,
        tone: Tone::Dim,
        controls: Vec::new(),
        under: Vec::new(),
    }
}

impl Setting {
    /// The name is of files: cut in the middle, so that its end tells it apart.
    pub fn file(mut self) -> Self {
        self.file = true;
        self
    }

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

    /// What the line about it leaves out.
    pub fn tip(mut self, words: impl Into<SharedString>) -> Self {
        self.tip = Some(words.into());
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let name = small(self.name.clone()).whole();
        let name = match self.file {
            true => name.elides_middle(),
            false => name,
        };
        let words = column()
            .flex_grow(1.)
            .flex_basis(width::letters(WORDS))
            .gap(space::XS / 2.)
            .child(marked(&self.name, name, window, cx))
            .children(self.about.map(|(id, line)| {
                let line = said(id, line, self.tone);
                line.when_some(self.tip, |line, words| line.tooltip(tip(words)))
            }));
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

/// A field under its name.
pub fn named(
    id: impl Into<ElementId>,
    name: &'static str,
    state: &Entity<FieldState>,
) -> impl IntoElement {
    column()
        .w_full()
        .gap(space::XS)
        .child(tiny(name).dim())
        .child(field(id, state, name))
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let head = self.title.map(|title| {
            let words = column()
                .flex_1()
                .gap(space::XS / 2.)
                .child(marked(&title, heading(title.clone()), window, cx))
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
    fn a_name_the_search_looks_for_is_marked(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            settings().child(setting("fetch", "Fetch by itself"))
        });
        cx.update(|w, cx| {
            let plain = w.painted_quads().len();
            seek("FETCH", WindowId::from(u64::MAX), cx);
            w.render_frame(cx);
            assert_eq!(w.painted_quads().len(), plain, "another window seeks");
            seek("FETCH", w.window_handle().window_id(), cx);
            w.render_frame(cx);
            assert!(w.painted_quads().len() > plain);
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
