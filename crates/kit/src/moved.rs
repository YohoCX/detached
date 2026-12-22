//! Stands in for the parts of gpui-component the moved code still names; gone once it is reshaped.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Global, Hsla, IntoElement, ParentElement as _, Pixels,
    RenderOnce, SharedString, StyleRefinement, Styled, Window, black, blue, div, green, hsla,
    prelude::FluentBuilder as _, px, red, white, yellow,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::highlight::{HighlightTheme, HighlightThemeStyle};

pub use gpui_kit::base::{StyledExt, h_flex, v_flex};

macro_rules! t {
    (if $changed:ident { if $side:ident == $old:path { $a:tt } else { $b:tt } } else { $c:tt }, $($rest:tt)*) => {
        match ($changed, $side == $old) {
            (true, true) => t!($a, $($rest)*),
            (true, false) => t!($b, $($rest)*),
            _ => t!($c, $($rest)*),
        }
    };
    ("Diff.BinaryChanges") => { std::borrow::Cow::from("Binary file changed") };
    ("Diff.NoTextChanges") => { std::borrow::Cow::from("No text changes in this patch") };
    ("Diff.NoChanges") => { std::borrow::Cow::from("No changes") };
    ("Diff.EmptyFile") => { std::borrow::Cow::from("Empty file") };
    ("Diff.AddedFile") => { std::borrow::Cow::from("Added file") };
    ("Diff.DeletedFile") => { std::borrow::Cow::from("Deleted file") };
    ("Diff.RenamedFile") => { std::borrow::Cow::from("Renamed") };
    ("Diff.CopiedFile") => { std::borrow::Cow::from("Copied") };
    ("Diff.HiddenLines", count = $count:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("{} lines not in patch", $count)) };
    ("Diff.ExpandAbove", count = $count:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Show {} lines above", $count)) };
    ("Diff.ExpandBelow", count = $count:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Show {} lines below", $count)) };
    ("Diff.CollapseFile", name = $name:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Collapse {}", $name)) };
    ("Diff.ExpandFile", name = $name:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Expand {}", $name)) };
    ("Diff.AddAnnotation", line = $line:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Add annotation to line {}", $line)) };
    ("Diff.ConflictedFile") => { std::borrow::Cow::from("Conflicts") };
    ("Diff.CurrentChange") => { std::borrow::Cow::from("Current change") };
    ("Diff.IncomingChange") => { std::borrow::Cow::from("Incoming change") };
    ("Diff.BaseChange") => { std::borrow::Cow::from("Common ancestor") };
    ("Diff.AcceptCurrent") => { std::borrow::Cow::from("Accept Current") };
    ("Diff.AcceptIncoming") => { std::borrow::Cow::from("Accept Incoming") };
    ("Diff.AcceptBoth") => { std::borrow::Cow::from("Accept Both") };
    ("Diff.AcceptedCurrent") => { std::borrow::Cow::from("Accepted current change") };
    ("Diff.AcceptedIncoming") => { std::borrow::Cow::from("Accepted incoming change") };
    ("Diff.AcceptedBoth") => { std::borrow::Cow::from("Accepted both changes") };
    ("Diff.UndoResolution") => { std::borrow::Cow::from("Undo") };
    ("Diff.Original") => { std::borrow::Cow::from("Original") };
    ("Diff.Modified") => { std::borrow::Cow::from("Modified") };
    ("Diff.ExpandLines", count = $count:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Expand {} unchanged lines", $count)) };
    ("Diff.SourceLine", side = $side:expr, line = $line:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("{} line {}", $side, $line)) };
    ("Diff.AddedLine", side = $side:expr, line = $line:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("{} line {}, added", $side, $line)) };
    ("Diff.RemovedLine", side = $side:expr, line = $line:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("{} line {}, removed", $side, $line)) };
    ("Diff.UnchangedLines", count = $count:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("{} unchanged lines", $count)) };
    ("Diff.SelectLine", side = $side:expr, line = $line:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Select {} line {}", $side, $line)) };
    ("Diff.NoNewline") => { std::borrow::Cow::from("No newline at end of file") };
    ("Diff.Viewer", name = $name:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Diff for {}", $name)) };
    ("Diff.ViewerFiles", count = $count:expr $(,)?) => { std::borrow::Cow::<str>::from(format!("Diff for {} files", $count)) };
}
pub(crate) use t;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

pub static DEFAULT_THEME_COLORS: LazyLock<HashMap<ThemeMode, ((), Arc<HighlightTheme>)>> =
    LazyLock::new(|| {
        serde_json::from_str::<HashMap<ThemeMode, HighlightThemeStyle>>(include_str!("moved.json"))
            .expect("the moved themes parse")
            .into_iter()
            .map(|(appearance, style)| {
                let name = format!("{appearance:?}");
                (
                    appearance,
                    (
                        (),
                        Arc::new(HighlightTheme {
                            name,
                            appearance,
                            style,
                        }),
                    ),
                )
            })
            .collect()
    });

pub struct Theme {
    pub background: Hsla,
    pub foreground: Hsla,
    pub border: Hsla,
    pub muted: Hsla,
    pub muted_foreground: Hsla,
    pub selection: Hsla,
    pub list_hover: Hsla,
    pub danger: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub info: Hsla,
    pub primary: Hsla,
    pub primary_foreground: Hsla,
    pub red: Hsla,
    pub yellow: Hsla,
    pub green: Hsla,
    pub blue: Hsla,
    pub cyan: Hsla,
    pub radius: Pixels,
    pub mono_font_family: SharedString,
    pub mono_font_size: Pixels,
    pub highlight_theme: Arc<HighlightTheme>,
}

impl Global for Theme {}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    let gray = |l| hsla(0., 0., l, 1.);
    cx.set_global(Theme {
        background: white(),
        foreground: black(),
        border: gray(0.9),
        muted: gray(0.96),
        muted_foreground: gray(0.45),
        selection: blue().opacity(0.3),
        list_hover: gray(0.95),
        danger: red(),
        success: green(),
        warning: yellow(),
        info: blue(),
        primary: black(),
        primary_foreground: white(),
        red: red(),
        yellow: yellow(),
        green: green(),
        blue: blue(),
        cyan: hsla(0.5, 1., 0.5, 1.),
        radius: px(6.),
        mono_font_family: "Menlo".into(),
        mono_font_size: px(13.),
        highlight_theme: HighlightTheme::default_light(),
    });
    crate::diff::init(cx);
}

#[derive(Clone, Copy)]
pub enum IconName {
    ArrowDown,
    ArrowUp,
    ChevronDown,
    ChevronRight,
    ChevronsUpDown,
    Plus,
}

#[derive(IntoElement)]
pub struct Icon(IconName);

impl Icon {
    pub fn new(name: IconName) -> Self {
        Self(name)
    }
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().child(match self.0 {
            IconName::ArrowDown => "\u{2193}",
            IconName::ArrowUp => "\u{2191}",
            IconName::ChevronDown => "\u{25be}",
            IconName::ChevronRight => "\u{25b8}",
            IconName::ChevronsUpDown => "\u{2195}",
            IconName::Plus => "+",
        })
    }
}

pub trait Sizable: Sized {
    fn xsmall(self) -> Self {
        self
    }
}

impl Sizable for Icon {}
impl Sizable for Button {}

#[derive(IntoElement)]
pub struct Button {
    base: gpui_kit::base::Button,
    icon: Option<AnyElement>,
    label: Option<SharedString>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            base: gpui_kit::base::Button::new(id),
            icon: None,
            label: None,
        }
    }

    pub fn ghost(self) -> Self {
        self
    }

    pub fn icon(mut self, name: IconName) -> Self {
        self.icon = Some(Icon::new(name).into_any_element());
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.base = self.base.accessibility_label(label);
        self
    }

    pub fn on_click(mut self, on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.base = self.base.on_click(on);
        self
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.base
            .flex()
            .items_center()
            .text_xs()
            .when_some(self.icon, |this, icon| this.child(icon))
            .when_some(self.label, |this, label| this.child(label))
    }
}
