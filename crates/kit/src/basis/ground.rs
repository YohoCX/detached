//! What is behind the window's content: a plain color, soft lights, snow or a picture.

mod light;
mod mist;
mod picture;
mod scene;
mod snow;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{App, IntoElement, Pixels, RenderOnce, SharedString, Window};

pub use mist::{Mist, Over, mist};
use scene::Scene;
pub use scene::retry_picture;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Ground {
    None,
    #[default]
    Depth,
    Aurora,
    Sunset,
    Snow,
    /// Snow on black. A light theme has no black, there it is `Snow`.
    Night,
    Picture(Arc<Path>),
}

impl Ground {
    pub fn name(&self) -> &'static str {
        match self {
            Ground::None => "None",
            Ground::Depth => "Depth",
            Ground::Aurora => "Aurora",
            Ground::Sunset => "Sunset",
            Ground::Snow => "Snow",
            Ground::Night => "Night snow",
            Ground::Picture(_) => "Your picture",
        }
    }

    pub fn moves(&self) -> bool {
        self.snows() || *self == Ground::Aurora
    }

    pub(crate) fn snows(&self) -> bool {
        matches!(self, Ground::Snow | Ground::Night)
    }
}

/// How wide the places with words are, which snow is dimmer behind: the menu, the text of the chat
/// in the middle of what is left, the panel. A place that is not shown is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Zones {
    pub menu: Pixels,
    pub text: Pixels,
    pub panel: Pixels,
}

type Fault = Rc<dyn Fn(&Path, SharedString, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Backdrop {
    look: Look,
    on_fault: Option<Fault>,
}

#[derive(Clone, PartialEq)]
struct Look {
    kind: Ground,
    dark: bool,
    motion: bool,
    /// Without them there are no flakes.
    zones: Option<Zones>,
    corners: Pixels,
}

/// Fills its parent, so it comes before the parent's other children. While it moves, the view it is
/// in is drawn again with every frame: keep the rest of the window in cached views beside it.
pub fn ground(kind: Ground, dark: bool, motion: bool, zones: Zones) -> Backdrop {
    Backdrop {
        look: Look {
            kind,
            dark,
            motion,
            zones: Some(zones),
            corners: Pixels::ZERO,
        },
        on_fault: None,
    }
}

/// The lights or the picture alone, for a small place.
pub(crate) fn still(kind: Ground, dark: bool) -> Backdrop {
    let mut still = ground(kind, dark, false, Zones::default());
    still.look.zones = None;
    still
}

impl Backdrop {
    /// Where the app draws the window's corners itself.
    pub fn corners(mut self, radius: Pixels) -> Self {
        self.look.corners = radius;
        self
    }

    /// The picture could not be shown, and why. The plain color is there instead.
    pub fn on_fault(
        mut self,
        f: impl Fn(&Path, SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_fault = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Backdrop {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = self.look.clone();
        let scene = window.use_keyed_state("ground", cx, |window, cx| Scene::new(look, window, cx));
        scene.update(cx, |s, _| s.set(self.look, self.on_fault));
        scene
    }
}
