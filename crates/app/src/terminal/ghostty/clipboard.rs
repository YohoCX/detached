//! OSC 52 clipboard read and write callbacks for libghostty-vt.

use std::ffi::{c_int, c_void};
use std::ptr::null;

use super::{Event, Handle, Listener, Str};

const CLIPBOARD_STANDARD: c_int = 0;
const CLIPBOARD_READ_UNSUPPORTED: c_int = 2;

/// Capped so base64 plus OSC 52 framing stays under the 64 KiB PTY reply lane with headroom.
pub(super) const MAX_CLIPBOARD_READ_BYTES: usize = 43_002;

#[repr(C)]
pub(super) struct Content {
    pub(super) mime: Str,
    pub(super) data: Str,
}

#[repr(C)]
pub(super) struct ClipboardWrite {
    pub(super) location: c_int,
    pub(super) contents: *const Content,
    pub(super) len: usize,
    pub(super) name: Str,
    pub(super) granted: bool,
    pub(super) can_remember: bool,
    pub(super) ctx: *const c_void,
    pub(super) reply: extern "C" fn(*const ClipboardWrite, *const ClipboardReply),
}

#[repr(C)]
pub(super) struct ClipboardReply {
    pub(super) size: usize,
    pub(super) result: c_int,
    pub(super) remember: bool,
}

#[repr(C)]
pub(super) struct ClipboardRead {
    pub(super) location: c_int,
    pub(super) mimes: *const Str,
    pub(super) mimes_len: usize,
    pub(super) list: bool,
    pub(super) name: Str,
    pub(super) granted: bool,
    pub(super) can_remember: bool,
    pub(super) ctx: *const c_void,
    pub(super) reply: extern "C" fn(*const ClipboardRead, *const ClipboardReadReply),
}

#[repr(C)]
pub(super) struct ClipboardReadReply {
    pub(super) size: usize,
    pub(super) result: c_int,
    pub(super) contents: *const Content,
    pub(super) contents_len: usize,
    pub(super) available: *const Str,
    pub(super) available_len: usize,
    pub(super) remember: bool,
}

/// Formats an OSC 52 clipboard read reply, returning an empty reply when unset or over the cap.
pub(in crate::terminal) fn osc52_reply(text: Option<&str>) -> Vec<u8> {
    match text.filter(|t| t.len() <= MAX_CLIPBOARD_READ_BYTES) {
        Some(text) => {
            let encoded = detached_core::base64::encode(text.as_bytes());
            format!("\x1b]52;c;{encoded}\x07").into_bytes()
        }
        None => b"\x1b]52;c;\x07".to_vec(),
    }
}

/// OSC 52 and its kin: the text they carry goes to the clipboard.
pub(super) extern "C" fn clipboard_write(_: Handle, ud: *mut c_void, w: *const ClipboardWrite) {
    if ud.is_null() || w.is_null() {
        return;
    }
    // SAFETY: ud is the terminal's boxed listener; w and its contents live for the call, and the
    // reply goes through the function it carries.
    unsafe {
        let w = &*w;
        let contents = match w.len {
            0 => &[][..],
            n => std::slice::from_raw_parts(w.contents, n),
        };
        let text = contents.iter().find(|c| {
            c.mime.len == 0
                || std::slice::from_raw_parts(c.mime.ptr, c.mime.len).starts_with(b"text/")
        });
        let listener = &*ud.cast::<Listener>();
        if !listener.replaying.get()
            && let Some(events) = &listener.events
            && let Some(c) = text.filter(|c| c.data.len > 0)
        {
            let data = std::slice::from_raw_parts(c.data.ptr, c.data.len);
            let text = String::from_utf8_lossy(data).into_owned();
            let _ = events.unbounded_send(Event::Clipboard(text));
        }
        let reply = ClipboardReply {
            size: size_of::<ClipboardReply>(),
            result: 0,
            remember: false,
        };
        (w.reply)(w, &reply);
    }
}

/// OSC 52 read (`?`): forwards standard text reads to the UI thread without blocking on the term lock.
pub(super) extern "C" fn clipboard_read(_: Handle, ud: *mut c_void, r: *const ClipboardRead) {
    if ud.is_null() || r.is_null() {
        return;
    }
    // SAFETY: ud is the terminal's boxed listener; r lives for the call and is answered via r.reply.
    unsafe {
        let r = &*r;
        let listener = &*ud.cast::<Listener>();
        let reply = ClipboardReadReply {
            size: size_of::<ClipboardReadReply>(),
            result: CLIPBOARD_READ_UNSUPPORTED,
            contents: null(),
            contents_len: 0,
            available: null(),
            available_len: 0,
            remember: false,
        };
        let standard = r.location == CLIPBOARD_STANDARD && !r.list && wants_text(r);
        if standard
            && !listener.replaying.get()
            && let Some(events) = &listener.events
        {
            // Drop libghostty's synchronous fallback reply so only the UI thread's reply is sent.
            listener.suppress_reply.set(true);
            (r.reply)(r, &reply);
            listener.suppress_reply.set(false);
            let _ = events.unbounded_send(Event::ClipboardRead);
            return;
        }
        if listener.replaying.get() {
            listener.suppress_reply.set(true);
            (r.reply)(r, &reply);
            listener.suppress_reply.set(false);
        } else {
            (r.reply)(r, &reply);
        }
    }
}

unsafe fn wants_text(r: &ClipboardRead) -> bool {
    if r.mimes_len == 0 || r.mimes.is_null() {
        return true;
    }
    // SAFETY: mimes points to mimes_len entries borrowed for the callback.
    let mimes = unsafe { std::slice::from_raw_parts(r.mimes, r.mimes_len) };
    mimes.iter().any(|m| {
        m.len == 0
            || (!m.ptr.is_null()
                && unsafe { std::slice::from_raw_parts(m.ptr, m.len) }.starts_with(b"text/"))
    })
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc;
    use kernel::pty;

    use super::*;
    use crate::terminal::ghostty::Term;

    #[test]
    fn osc52_reply_encodes_utf8_and_caps_below_reply_lane() {
        assert_eq!(osc52_reply(None), b"\x1b]52;c;\x07");
        assert_eq!(osc52_reply(Some("")), b"\x1b]52;c;\x07");
        assert_eq!(osc52_reply(Some("hello")), b"\x1b]52;c;aGVsbG8=\x07");

        let at_cap = "a".repeat(MAX_CLIPBOARD_READ_BYTES);
        let reply = osc52_reply(Some(&at_cap));
        assert!(reply.starts_with(b"\x1b]52;c;"));
        assert!(reply.ends_with(b"\x07"));
        assert!(reply.len() <= 64 * 1024 - 4096);

        let over_cap = "a".repeat(MAX_CLIPBOARD_READ_BYTES + 1);
        assert_eq!(osc52_reply(Some(&over_cap)), b"\x1b]52;c;\x07");
    }

    #[test]
    fn term_reads_kitty_flags_selects_all_and_emits_clipboard_read() {
        let (tx, mut rx) = mpsc::unbounded();
        let mut term = Term::new(Some(pty::Io::new().input()), Some(tx)).unwrap();
        assert_eq!(term.mode().kitty_flags, 0);

        term.advance(b"\x1b[>5u");
        assert_eq!(term.mode().kitty_flags, 5);
        term.advance(b"\x1b[<u");
        assert_eq!(term.mode().kitty_flags, 0);

        term.advance(b"first-line\r\nsecond-line");
        assert!(term.select_all());
        let selected = term.selection_to_string().unwrap();
        assert!(selected.contains("first-line"));
        assert!(selected.contains("second-line"));

        term.advance(b"\x1b]52;c;?\x07");
        let mut saw_read = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, Event::ClipboardRead) {
                saw_read = true;
            }
        }
        assert!(saw_read);
    }
}
