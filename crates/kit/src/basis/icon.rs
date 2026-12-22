//! Stroke icons, drawn in the surrounding text color. From Lucide (ISC, see `LICENSE-lucide.txt`).

use std::time::Duration;

use gpui_kit::{
    Animation, AnimationExt, App, Hsla, IntoElement, Pixels, RenderOnce, Styled, Transformation,
    Window, percentage, svg,
};

use crate::tokens;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Branch,
    Fetch,
    Pull,
    Refresh,
    Plus,
    Minus,
    Close,
    Stop,
    Square,
    Folder,
    Changes,
    Home,
    File,
    Repo,
    Tree,
    Mr,
    Merge,
    Chevron,
    Down,
    Check,
    Up,
    Next,
    External,
    Search,
    EyeOff,
    Edit,
    Gear,
    Chat,
    PanelLeft,
    PanelBottom,
    PanelRight,
    Copy,
    Archive,
    Trash,
    Question,
    More,
    Warning,
    Error,
    Overview,
    Plugin,
    Bell,
    Terminal,
    Chart,
    Book,
    Conductor,
    Case,
    Machine,
    Server,
    Database,
    Agent,
    Picture,
    Share,
    Attach,
    Today,
    History,
}

/// 1.3 px thick at the usual 15 px.
macro_rules! lucide {
    ($body:literal) => {
        concat!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='#000' ",
            "stroke-width='2.08' stroke-linecap='round' stroke-linejoin='round'>",
            $body,
            "</svg>"
        )
    };
}

impl Icon {
    fn svg(self) -> &'static str {
        match self {
            Icon::Branch => lucide!(
                "<path d='M15 6a9 9 0 0 0-9 9V3M15 6a3 3 0 1 0 6 0 3 3 0 1 0 -6 0M3 18a3 3 0 1 0 6 0 3 3 0 1 0 -6 0'/>"
            ),
            Icon::Fetch => lucide!(
                "<path d='M12 13v8l-4-4M12 21l4-4M4.393 15.269A7 7 0 1 1 15.71 8h1.79a4.5 4.5 0 0 1 2.436 8.284'/>"
            ),
            Icon::Pull => lucide!("<path d='M12 17V3M6 11l6 6 6-6M19 21H5'/>"),
            Icon::Refresh => lucide!(
                "<path d='M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8M21 3v5h-5M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16M8 16H3v5'/>"
            ),
            Icon::Plus => lucide!("<path d='M5 12h14M12 5v14'/>"),
            Icon::Minus => lucide!("<path d='M5 12h14'/>"),
            Icon::Close => lucide!("<path d='M18 6 6 18M6 6l12 12'/>"),
            Icon::Stop => lucide!("<rect width='12' height='12' x='6' y='6' rx='2' fill='#000'/>"),
            Icon::Square => lucide!("<rect width='18' height='18' x='3' y='3' rx='2'/>"),
            Icon::Folder => lucide!(
                "<path d='M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z'/>"
            ),
            Icon::Changes => lucide!("<path d='M12 3v14M5 10h14M5 21h14'/>"),
            Icon::Home => lucide!(
                "<path d='M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8M3 10a2 2 0 0 1 .709-1.528l7-6a2 2 0 0 1 2.582 0l7 6A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>"
            ),
            Icon::File => lucide!(
                "<path d='M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2zM14 2v5a1 1 0 0 0 1 1h5M10 9H8M16 13H8M16 17H8'/>"
            ),
            Icon::Repo => lucide!(
                "<path d='M10 2v8l3-3 3 3V2M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H19a1 1 0 0 1 1 1v18a1 1 0 0 1-1 1H6.5a1 1 0 0 1 0-5H20'/>"
            ),
            Icon::Tree => lucide!(
                "<path d='M20 10a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1h-2.5a1 1 0 0 1-.8-.4l-.9-1.2A1 1 0 0 0 15 3h-2a1 1 0 0 0-1 1v5a1 1 0 0 0 1 1ZM20 21a1 1 0 0 0 1-1v-3a1 1 0 0 0-1-1h-2.9a1 1 0 0 1-.88-.55l-.42-.85a1 1 0 0 0-.92-.6H13a1 1 0 0 0-1 1v5a1 1 0 0 0 1 1ZM3 5a2 2 0 0 0 2 2h3M3 3v13a2 2 0 0 0 2 2h3'/>"
            ),
            Icon::Mr => lucide!(
                "<path d='M15 18a3 3 0 1 0 6 0 3 3 0 1 0 -6 0M3 6a3 3 0 1 0 6 0 3 3 0 1 0 -6 0M13 6h3a2 2 0 0 1 2 2v7M6 9 6 21'/>"
            ),
            Icon::Merge => lucide!(
                "<path d='M15 18a3 3 0 1 0 6 0 3 3 0 1 0 -6 0M3 6a3 3 0 1 0 6 0 3 3 0 1 0 -6 0M6 21V9a9 9 0 0 0 9 9'/>"
            ),
            Icon::Chevron => lucide!("<path d='M9 18l6 -6 -6 -6'/>"),
            Icon::Down => lucide!("<path d='M6 9l6 6 6 -6'/>"),
            Icon::Check => lucide!("<path d='M20 6 9 17l-5-5'/>"),
            Icon::Up => lucide!("<path d='M5 12l7 -7 7 7M12 19V5'/>"),
            Icon::Next => lucide!("<path d='M12 5v14M19 12l-7 7-7-7'/>"),
            Icon::External => lucide!(
                "<path d='M21 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h6M21 3l-9 9M15 3h6v6'/>"
            ),
            Icon::Search => {
                lucide!("<path d='M21 21l-4.34 -4.34M3 11a8 8 0 1 0 16 0 8 8 0 1 0 -16 0'/>")
            }
            Icon::EyeOff => lucide!(
                "<path d='M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49M14.084 14.158a3 3 0 0 1-4.242-4.242M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143M2 2l20 20'/>"
            ),
            Icon::Edit => lucide!(
                "<path d='M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z'/>"
            ),
            Icon::Gear => lucide!(
                "<path d='M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915M9 12a3 3 0 1 0 6 0 3 3 0 1 0 -6 0'/>"
            ),
            Icon::Chat
            | Icon::PanelLeft
            | Icon::PanelBottom
            | Icon::PanelRight
            | Icon::Copy
            | Icon::Archive
            | Icon::Trash
            | Icon::Question
            | Icon::More
            | Icon::Warning
            | Icon::Error
            | Icon::Overview
            | Icon::Plugin
            | Icon::Bell
            | Icon::Terminal
            | Icon::Chart
            | Icon::Book
            | Icon::Conductor
            | Icon::Case
            | Icon::Machine
            | Icon::Server
            | Icon::Database
            | Icon::Agent
            | Icon::Picture
            | Icon::Share
            | Icon::Attach
            | Icon::Today
            | Icon::History => self.svg_more(),
        }
    }

    fn svg_more(self) -> &'static str {
        match self {
            Icon::Chat => lucide!(
                "<path d='M22 17a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 21.286V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2z'/>"
            ),
            Icon::PanelLeft => {
                lucide!("<path d='M9 3v18'/><rect width='18' height='18' x='3' y='3' rx='2'/>")
            }
            Icon::PanelBottom => {
                lucide!("<path d='M3 15h18'/><rect width='18' height='18' x='3' y='3' rx='2'/>")
            }
            Icon::PanelRight => {
                lucide!("<path d='M15 3v18'/><rect width='18' height='18' x='3' y='3' rx='2'/>")
            }
            Icon::Copy => lucide!(
                "<path d='M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2'/><rect width='14' height='14' x='8' y='8' rx='2' ry='2'/>"
            ),
            Icon::Archive => lucide!(
                "<path d='M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4'/><rect width='20' height='5' x='2' y='3' rx='1'/>"
            ),
            Icon::Trash => lucide!(
                "<path d='M10 11v6M14 11v6M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2'/>"
            ),
            Icon::Question => lucide!(
                "<path d='M2 12a10 10 0 1 0 20 0 10 10 0 1 0 -20 0M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3M12 17h.01'/>"
            ),
            Icon::More => lucide!(
                "<path d='M11 12a1 1 0 1 0 2 0 1 1 0 1 0 -2 0M18 12a1 1 0 1 0 2 0 1 1 0 1 0 -2 0M4 12a1 1 0 1 0 2 0 1 1 0 1 0 -2 0'/>"
            ),
            Icon::Warning => lucide!(
                "<path d='M21.73 18l-8 -14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3M12 9v4M12 17h.01'/>"
            ),
            Icon::Error => lucide!(
                "<path d='M2 12a10 10 0 1 0 20 0 10 10 0 1 0 -20 0M12 8 12 12M12 16 12.01 16'/>"
            ),
            Icon::Overview => lucide!(
                "<rect width='7' height='7' x='3' y='3' rx='1'/><rect width='7' height='7' x='14' y='3' rx='1'/><rect width='7' height='7' x='14' y='14' rx='1'/><rect width='7' height='7' x='3' y='14' rx='1'/>"
            ),
            Icon::Plugin => lucide!(
                "<path d='M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z'/>"
            ),
            Icon::Bell => lucide!(
                "<path d='M10.268 21a2 2 0 0 0 3.464 0M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326'/>"
            ),
            Icon::Terminal => lucide!(
                "<path d='M7 11l2 -2 -2 -2M11 13h4'/><rect width='18' height='18' x='3' y='3' rx='2' ry='2'/>"
            ),
            Icon::Chart => lucide!("<path d='M3 3v16a2 2 0 0 0 2 2h16M18 17V9M13 17V5M8 17v-3'/>"),
            Icon::Book => lucide!(
                "<path d='M12 5v16M20.001 19A2 2 0 0022 17V5a2 2 0 00-1.999-2L16 3.002A5 5 0 0012 5a5 5 0 00-4-2H4a2 2 0 00-2 2v12a2 2 0 001.999 2H8a5 5 0 014 2 5 5 0 014-2z'/>"
            ),
            Icon::Conductor => lucide!(
                "<path d='M11.017 2.814a1 1 0 0 1 1.966 0l1.051 5.558a2 2 0 0 0 1.594 1.594l5.558 1.051a1 1 0 0 1 0 1.966l-5.558 1.051a2 2 0 0 0-1.594 1.594l-1.051 5.558a1 1 0 0 1-1.966 0l-1.051-5.558a2 2 0 0 0-1.594-1.594l-5.558-1.051a1 1 0 0 1 0-1.966l5.558-1.051a2 2 0 0 0 1.594-1.594zM20 2v4M22 4h-4M2 20a2 2 0 1 0 4 0 2 2 0 1 0 -4 0'/>"
            ),
            Icon::Case => lucide!(
                "<path d='M2 16l4.039 -9.69a.5.5 0 0 1 .923 0L11 16M22 9v7M3.304 13h6.392M15 12.5a3.5 3.5 0 1 0 7 0 3.5 3.5 0 1 0 -7 0'/>"
            ),
            Icon::Machine => lucide!(
                "<path d='M8 21 16 21M12 17 12 21'/><rect width='20' height='14' x='2' y='3' rx='2'/>"
            ),
            Icon::Server => lucide!(
                "<path d='M6 6 6.01 6M6 18 6.01 18'/><rect width='20' height='8' x='2' y='2' rx='2' ry='2'/><rect width='20' height='8' x='2' y='14' rx='2' ry='2'/>"
            ),
            Icon::Database => lucide!(
                "<path d='M3 5V19A9 3 0 0 0 21 19V5M3 12A9 3 0 0 0 21 12'/><ellipse cx='12' cy='5' rx='9' ry='3'/>"
            ),
            Icon::Agent => lucide!(
                "<path d='M12 8V4H8M2 14h2M20 14h2M15 13v2M9 13v2'/><rect width='16' height='12' x='4' y='8' rx='2'/>"
            ),
            Icon::Picture => lucide!(
                "<path d='M7 9a2 2 0 1 0 4 0 2 2 0 1 0 -4 0M21 15l-3.086-3.086a2 2 0 0 0-2.828 0L6 21'/><rect width='18' height='18' x='3' y='3' rx='2' ry='2'/>"
            ),
            Icon::Share => lucide!(
                "<path d='M12 2v13M16 6l-4-4-4 4M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8'/>"
            ),
            Icon::Attach => lucide!(
                "<path d='M16 6l-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551'/>"
            ),
            Icon::Today => lucide!(
                "<path d='M22 12 16 12 14 15 10 15 8 12 2 12M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z'/>"
            ),
            Icon::History => lucide!(
                "<path d='M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8'/><path d='M3 3v5h5'/><path d='M12 7v5l4 2'/>"
            ),
            _ => "",
        }
    }

    pub fn size(self, size: Pixels) -> Glyph {
        Glyph { icon: self, size }
    }
}

#[derive(IntoElement)]
pub struct Glyph {
    icon: Icon,
    size: Pixels,
}

impl RenderOnce for Glyph {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        svg()
            .data(self.icon.svg().as_bytes())
            .size(self.size)
            .flex_none()
            .text_color(window.text_style().color)
    }
}

impl IntoElement for Icon {
    type Element = <Glyph as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.size(tokens::ICON).into_element()
    }
}

const SPINNER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" fill="none" stroke="#000" stroke-width="1.5"><path d="M8 8A4.25 4.25 0 1 1 8 2"/></svg>"##;

/// The 10px ring of a running op, turning once every 0.8 s.
pub fn spinner(color: Hsla) -> impl IntoElement {
    svg()
        .data(SPINNER.as_bytes())
        .size(tokens::SPINNER)
        .flex_none()
        .text_color(color)
        .with_animation(
            "spinner",
            Animation::new(Duration::from_millis(800)).repeat(),
            |s, t| s.with_transformation(Transformation::rotate(percentage(t))),
        )
}
