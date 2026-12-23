//! C ABI types, constants and functions for libghostty-vt.

use std::ffi::{c_char, c_int, c_void};
use std::io;

pub(super) type Handle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[repr(C)]
pub(super) struct Str {
    pub(super) ptr: *const u8,
    pub(super) len: usize,
}

#[repr(C)]
pub(super) struct Buf {
    pub(super) ptr: *mut u8,
    pub(super) cap: usize,
    pub(super) len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Coord {
    pub(super) x: u16,
    pub(super) y: u32,
}

#[repr(C)]
pub(super) union PointValue {
    pub(super) coord: Coord,
    pub(super) _pad: [u64; 2],
}

#[repr(C)]
pub(super) struct Point {
    pub(super) tag: c_int,
    pub(super) value: PointValue,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct GridRef {
    pub(super) node: *mut c_void,
    pub(super) x: u16,
    pub(super) y: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Selection {
    pub(super) start: GridRef,
    pub(super) end: GridRef,
    pub(super) rectangle: bool,
}

#[repr(C)]
pub(super) union ScrollValue {
    pub(super) delta: isize,
    pub(super) _pad: [u64; 2],
}

#[repr(C)]
pub(super) struct ScrollViewport {
    pub(super) tag: c_int,
    pub(super) value: ScrollValue,
}

#[repr(C)]
pub(super) struct ModeConfig {
    pub(super) mode: u16,
    pub(super) value: bool,
}

#[repr(C)]
#[derive(Default)]
pub(super) struct Style {
    pub(super) colors: [u8; 12],
    pub(super) flags: u16,
    pub(super) reserved: u16,
}

#[repr(C)]
pub(super) struct RowSelection {
    pub(super) size: usize,
    pub(super) start: u16,
    pub(super) end: u16,
}

#[repr(C)]
pub(super) struct Position {
    pub(super) x: f64,
    pub(super) y: f64,
}

#[repr(C)]
pub(super) struct Geometry {
    pub(super) columns: u32,
    pub(super) cell_width: u32,
    pub(super) padding_left: u32,
    pub(super) screen_height: u32,
}

// Linked by build.rs, whose library name differs per OS.
unsafe extern "C" {
    pub(super) fn ghostty_version() -> *const c_char;
    pub(super) fn ghostty_snapshot_encode_alloc(
        t: Handle,
        alloc: *const c_void,
        bytes: *mut *mut u8,
        len: *mut usize,
    ) -> c_int;
    pub(super) fn detached_ghostty_restore(
        bytes: *const u8,
        len: usize,
        continuation: usize,
        terminal: *mut Handle,
    ) -> c_int;
    pub(super) fn ghostty_terminal_new(
        alloc: *const c_void,
        out: *mut Handle,
        cols: u16,
        rows: u16,
    ) -> c_int;
    pub(super) fn ghostty_terminal_free(t: Handle);
    pub(super) fn ghostty_terminal_resize(t: Handle, cols: u16, rows: u16, w: u32, h: u32)
    -> c_int;
    pub(super) fn ghostty_terminal_set(t: Handle, opt: c_int, value: *const c_void) -> c_int;
    pub(super) fn ghostty_terminal_get(t: Handle, data: c_int, out: *mut c_void) -> c_int;
    pub(super) fn ghostty_terminal_vt_write(t: Handle, data: *const u8, len: usize);
    pub(super) fn ghostty_terminal_scroll_viewport(t: Handle, s: ScrollViewport) -> c_int;
    pub(super) fn ghostty_terminal_grid_ref(t: Handle, p: Point, out: *mut GridRef) -> c_int;
    pub(super) fn ghostty_render_state_new(alloc: *const c_void, out: *mut Handle) -> c_int;
    pub(super) fn ghostty_render_state_free(s: Handle);
    pub(super) fn ghostty_render_state_update(s: Handle, t: Handle) -> c_int;
    pub(super) fn ghostty_render_state_get(s: Handle, data: c_int, out: *mut c_void) -> c_int;
    pub(super) fn ghostty_render_state_row_iterator_new(
        alloc: *const c_void,
        out: *mut Handle,
    ) -> c_int;
    pub(super) fn ghostty_render_state_row_iterator_free(i: Handle);
    pub(super) fn ghostty_render_state_row_iterator_next(i: Handle) -> bool;
    pub(super) fn ghostty_render_state_row_get(i: Handle, data: c_int, out: *mut c_void) -> c_int;
    pub(super) fn ghostty_render_state_row_cells_new(
        alloc: *const c_void,
        out: *mut Handle,
    ) -> c_int;
    pub(super) fn ghostty_render_state_row_cells_free(c: Handle);
    pub(super) fn ghostty_render_state_row_cells_next(c: Handle) -> bool;
    pub(super) fn ghostty_render_state_row_cells_get(
        c: Handle,
        data: c_int,
        out: *mut c_void,
    ) -> c_int;
    pub(super) fn ghostty_cell_get_multi(
        cell: u64,
        count: usize,
        keys: *const c_int,
        values: *mut *mut c_void,
        written: *mut usize,
    ) -> c_int;
    pub(super) fn ghostty_color_palette_default(out: *mut Rgb);
    pub(super) fn ghostty_formatter_terminal_new(
        alloc: *const c_void,
        out: *mut Handle,
        t: Handle,
    ) -> c_int;
    pub(super) fn ghostty_formatter_set(f: Handle, opt: c_int, value: *const c_void) -> c_int;
    pub(super) fn ghostty_formatter_format_alloc(
        f: Handle,
        alloc: *const c_void,
        out: *mut *mut u8,
        len: *mut usize,
    ) -> c_int;
    pub(super) fn ghostty_formatter_free(f: Handle);
    pub(super) fn ghostty_free(alloc: *const c_void, ptr: *mut u8, len: usize);
    pub(super) fn ghostty_selection_gesture_new(alloc: *const c_void, out: *mut Handle) -> c_int;
    pub(super) fn ghostty_selection_gesture_free(g: Handle, t: Handle);
    pub(super) fn ghostty_selection_gesture_event_new(
        alloc: *const c_void,
        out: *mut Handle,
        ty: c_int,
    ) -> c_int;
    pub(super) fn ghostty_selection_gesture_event_free(e: Handle);
    pub(super) fn ghostty_selection_gesture_event_set(
        e: Handle,
        opt: c_int,
        value: *const c_void,
    ) -> c_int;
    pub(super) fn ghostty_selection_gesture_event(
        g: Handle,
        t: Handle,
        e: Handle,
        out: *mut Selection,
    ) -> c_int;
    pub(super) fn ghostty_terminal_select_all(t: Handle, out: *mut Selection) -> c_int;
}

pub(super) const OK: c_int = 0;
pub(super) const CONTINUATION_BYTES: usize = 512 * 1024;

/// Keys of the getters and setters, named as in the C headers.
pub(super) mod opt {
    use std::ffi::c_int;
    pub const USERDATA: c_int = 1;
    pub const WRITE_PTY: c_int = 2;
    pub const TITLE_CHANGED: c_int = 6;
    pub const COLOR_SCHEME: c_int = 8;
    pub const PWD: c_int = 11;
    pub const COLOR_FOREGROUND: c_int = 12;
    pub const COLOR_BACKGROUND: c_int = 13;
    pub const COLOR_PALETTE: c_int = 15;
    pub const SELECTION: c_int = 22;
    pub const CURSOR_STYLE: c_int = 23;
    pub const CURSOR_BLINK: c_int = 24;
    pub const PWD_CHANGED: c_int = 26;
    pub const CLIPBOARD_WRITE: c_int = 27;
    pub const SCROLLBACK_MAX_BYTES: c_int = 28;
    pub const SCROLLBACK_MAX_LINES: c_int = 29;
    pub const CONTINUATION_MAX_BYTES: c_int = 32;
    pub const MODE_DEFAULT: c_int = 34;
    pub const CLIPBOARD_READ: c_int = 39;
    pub const SEMANTIC_PROMPT: c_int = 43;
    pub const RESET: c_int = 44;
}

pub(super) mod data {
    use std::ffi::c_int;
    pub const COLS: c_int = 1;
    pub const ROWS: c_int = 2;
    pub const ACTIVE_SCREEN: c_int = 6;
    pub const KITTY_KEYBOARD_FLAGS: c_int = 8;
    pub const SCROLLBAR: c_int = 9;
    pub const TITLE: c_int = 12;
    pub const PWD: c_int = 13;
    pub const SELECTION: c_int = 31;
    #[cfg(test)]
    pub const SCROLLBACK_MAX_BYTES: c_int = 34;
    #[cfg(test)]
    pub const SCROLLBACK_MAX_LINES: c_int = 35;
    pub const MODE: c_int = 37;
    pub const CURSOR_AT_PROMPT: c_int = 39;
    pub const ROW_ITERATOR: c_int = 4;
    pub const CURSOR: c_int = 18;
    pub const ROW_CELLS: c_int = 3;
    pub const ROW_SELECTION: c_int = 4;
    pub const CELL_RAW: c_int = 1;
    pub const CELL_STYLE: c_int = 2;
    pub const CELL_BG: c_int = 5;
    pub const CELL_FG: c_int = 6;
    pub const CELL_UTF8: c_int = 9;
    /// Of ghostty_cell_get: WIDE, HAS_TEXT and HAS_STYLING.
    pub const WIDE_TEXT_STYLED: [c_int; 3] = [3, 4, 5];
}

pub(super) mod gesture {
    use std::ffi::c_int;
    pub const REF: c_int = 1;
    pub const POSITION: c_int = 2;
    pub const REPEAT_DISTANCE: c_int = 3;
    pub const TIME_NS: c_int = 4;
    pub const REPEAT_INTERVAL_NS: c_int = 5;
    pub const GEOMETRY: c_int = 9;
}

pub(super) mod format {
    use std::ffi::c_int;
    pub const EMIT: c_int = 1;
    pub const TRIM: c_int = 3;
    pub const SELECTION: c_int = 4;
}

/// Arguments of the C API whose pointers are only read during the call.
pub(super) fn ptr<T>(v: &T) -> *const c_void {
    (v as *const T).cast()
}

pub(super) fn out<T>(v: &mut T) -> *mut c_void {
    (v as *mut T).cast()
}

pub(super) fn check(r: c_int) -> io::Result<()> {
    match r {
        OK => Ok(()),
        r => Err(io::Error::other(format!("libghostty-vt error {r}"))),
    }
}
