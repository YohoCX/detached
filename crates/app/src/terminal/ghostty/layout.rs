use super::cursor::RawCursor;
use super::*;

unsafe extern "C" {
    fn detached_ghostty_layout(index: usize) -> *const usize;
}

#[test]
fn handwritten_layouts_match_the_linked_ghostty_headers() {
    macro_rules! layout {
        ($ty:ident, $($field:ident),+) => {
            (
                stringify!($ty),
                &[size_of::<$ty>(), align_of::<$ty>(), $(std::mem::offset_of!($ty, $field)),+],
            )
        };
    }
    let layouts: &[(&str, &[usize])] = &[
        layout!(Rgb, r, g, b),
        layout!(Str, ptr, len),
        layout!(Buf, ptr, cap, len),
        layout!(Coord, x, y),
        layout!(PointValue, coord),
        layout!(Point, tag, value),
        layout!(GridRef, node, x, y),
        layout!(Selection, start, end, rectangle),
        layout!(ScrollValue, delta),
        layout!(ScrollViewport, tag, value),
        layout!(ModeConfig, mode, value),
        layout!(Style, colors, flags, reserved),
        layout!(
            RawCursor, size, has_value, x, y, wide_tail, visible, blinking, password, style
        ),
        layout!(RowSelection, size, start, end),
        layout!(Content, mime, data),
        layout!(
            ClipboardWrite,
            location,
            contents,
            len,
            name,
            granted,
            can_remember,
            ctx,
            reply
        ),
        layout!(ClipboardReply, size, result, remember),
        layout!(Position, x, y),
        layout!(Geometry, columns, cell_width, padding_left, screen_height),
        layout!(
            ClipboardRead,
            location,
            mimes,
            mimes_len,
            list,
            name,
            granted,
            can_remember,
            ctx,
            reply
        ),
        layout!(
            ClipboardReadReply,
            size,
            result,
            contents,
            contents_len,
            available,
            available_len,
            remember
        ),
        layout!(
            SemanticPrompt,
            kind,
            prompt_kind,
            has_exit_code,
            exit_code,
            command,
            error
        ),
        layout!(Scrollbar, total, offset, len),
        layout!(SelectionBuf, ptr, cap, len),
    ];
    for (i, &(name, rust)) in layouts.iter().enumerate() {
        let c = unsafe { detached_ghostty_layout(i) };
        assert!(!c.is_null(), "{name} is missing from the C layout table");
        let c = unsafe { std::slice::from_raw_parts(c, rust.len()) };
        assert_eq!(rust, c, "{name}");
    }
    assert!(unsafe { detached_ghostty_layout(layouts.len()) }.is_null());
}
