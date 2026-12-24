use gpui_kit::{
    App, Background, Corners, Div, IntoElement, ParentElement, Pixels, RenderOnce, Styled, Window,
    div, linear_color_stop, linear_gradient, relative, rgb,
};

use crate::theme::colors;

/// What stands on the mist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// Words in the middle alone.
    Chat,
    /// Words from side to side, in a page as well.
    Panel,
}

/// How thick the mist is behind words and at the sides of a chat.
pub(super) const DARK: Shade = Shade {
    color: 0x121419,
    side: 0.42,
    words: 0.66,
};
pub(super) const LIGHT: Shade = Shade {
    color: 0xffffff,
    side: 0.5,
    words: 0.8,
};

pub(super) struct Shade {
    pub color: u32,
    pub side: f32,
    pub words: f32,
}

/// The part of a chat's width where the mist thickens, at each side.
pub(super) const SIDE: f32 = 0.16;

#[derive(IntoElement)]
pub struct Mist {
    over: Over,
    corners: Corners<Pixels>,
}

/// Dims the ground behind words. Fills its parent, so it comes before the parent's other children.
pub fn mist(over: Over, corners: impl Into<Corners<Pixels>>) -> Mist {
    Mist {
        over,
        corners: corners.into(),
    }
}

impl RenderOnce for Mist {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let shade = if colors(cx).dark() { DARK } else { LIGHT };
        let at = |strength| rgb(shade.color).opacity(strength);
        let left = |d: Div| {
            d.rounded_tl(self.corners.top_left)
                .rounded_bl(self.corners.bottom_left)
        };
        let right = |d: Div| {
            d.rounded_tr(self.corners.top_right)
                .rounded_br(self.corners.bottom_right)
        };
        let words = div().h_full().flex_1().bg(at(shade.words));
        let place = div().absolute().inset_0().flex();
        if self.over == Over::Panel {
            return place.child(left(right(words)));
        }
        // GPUI's gradients have two stops, so the four are three strips.
        let side = |from, to| {
            let across: Background = linear_gradient(
                90.,
                linear_color_stop(at(from), 0.),
                linear_color_stop(at(to), 1.),
            );
            div().h_full().flex_none().w(relative(SIDE)).bg(across)
        };
        place
            .child(left(side(shade.side, shade.words)))
            .child(words)
            .child(right(side(shade.words, shade.side)))
    }
}
