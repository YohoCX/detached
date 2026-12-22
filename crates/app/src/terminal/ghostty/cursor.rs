//! The cursor as the program in the terminal set it.

use std::ffi::c_int;

use gpui_kit::{Pixels, Point, Size, point};

#[repr(C)]
#[derive(Default)]
pub(super) struct RawCursor {
    pub(super) size: usize,
    pub(super) has_value: bool,
    pub(super) x: u16,
    pub(super) y: u16,
    pub(super) wide_tail: bool,
    pub(super) visible: bool,
    pub(super) blinking: bool,
    pub(super) password: bool,
    pub(super) style: c_int,
}

pub(super) const STYLE_BAR: c_int = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Bar,
    Block,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    pub shape: Shape,
    pub blinks: bool,
}

impl RawCursor {
    pub(super) fn new() -> Self {
        Self {
            size: size_of::<Self>(),
            ..Self::default()
        }
    }

    pub(super) fn shown(&self) -> Option<Cursor> {
        (self.visible && self.has_value).then(|| Cursor {
            row: self.y.into(),
            col: (self.x - u16::from(self.wide_tail)).into(),
            shape: match self.style {
                STYLE_BAR => Shape::Bar,
                2 => Shape::Underline,
                _ => Shape::Block,
            },
            blinks: self.blinking,
        })
    }
}

impl Cursor {
    /// Its cell's corner, from the corner of the screen.
    pub fn at(self, cell: Size<Pixels>) -> Point<Pixels> {
        point(cell.width * self.col as f32, cell.height * self.row as f32)
    }
}
