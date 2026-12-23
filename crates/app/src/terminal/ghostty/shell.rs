//! Semantic prompt (OSC 133), working directory (OSC 7) and reset hooks on libghostty-vt.

use std::ffi::{c_int, c_void};
use std::path::PathBuf;
use std::ptr::null;

use super::super::session::{Event, SCROLLBACK};
use super::{
    Handle, Listener, OK, Str, Term, data, ghostty_terminal_get, ghostty_terminal_set, opt, out,
    ptr, pwd,
};

/// Enables `shell_redraws_prompt` (off by default in C API) then resets the screen cleanly.
pub(super) const PROMPT_REDRAW: &[u8] = b"\x1b]133;A;redraw=1\x07\x1bc";

/// Local PTYs know their host at creation; viewers wait for `Event::Ready { host }`.
pub(super) fn initial_hostname(local: bool) -> String {
    local
        .then(kernel::pty::hostname)
        .flatten()
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::terminal) enum PromptStep {
    PromptStart,
    InputStart,
    OutputStart,
    CommandEnd,
}

impl PromptStep {
    fn is_running(self) -> bool {
        matches!(self, Self::OutputStart | Self::CommandEnd)
    }
}

#[repr(C)]
pub(super) struct SemanticPrompt {
    pub(super) kind: c_int,
    pub(super) prompt_kind: c_int,
    pub(super) has_exit_code: bool,
    pub(super) exit_code: i32,
    pub(super) command: Str,
    pub(super) error: Str,
}

impl Term {
    pub(in crate::terminal) fn cwd(&self) -> Option<&PathBuf> {
        self.cwd.as_ref()
    }

    pub(in crate::terminal) fn shell_running(&self) -> Option<bool> {
        self.listener.prompt.get().map(PromptStep::is_running)
    }

    pub(in crate::terminal) fn shell_command(&self) -> Option<String> {
        self.listener.command.borrow().clone()
    }

    pub(in crate::terminal) fn set_hostname(&mut self, hostname: String) {
        if self.hostname != hostname {
            self.hostname = hostname;
            self.listener.pwd_touched.set(true);
            self.sync_pwd();
        }
    }

    pub(super) fn install_shell_options(&self) {
        // SAFETY: live terminal handle; userdata is installed and outlives the terminal.
        unsafe {
            let t = self.t;
            ghostty_terminal_set(t, opt::SEMANTIC_PROMPT, semantic_prompt as *const c_void);
            ghostty_terminal_set(t, opt::PWD_CHANGED, pwd_changed as *const c_void);
            ghostty_terminal_set(t, opt::RESET, reset as *const c_void);
            ghostty_terminal_set(t, opt::SCROLLBACK_MAX_BYTES, ptr(&usize::MAX));
            ghostty_terminal_set(t, opt::SCROLLBACK_MAX_LINES, ptr(&SCROLLBACK));
        }
    }

    pub(super) fn sync_restored_shell(&mut self, hostname: String) {
        self.hostname = hostname;
        self.listener.pwd_touched.set(true);
        self.sync_pwd();
        if cursor_at_prompt(self.t) {
            self.listener.prompt.set(Some(PromptStep::PromptStart));
        }
    }

    pub(super) fn notify_shell_changes(
        &mut self,
        prev_running: Option<bool>,
        prev_command: Option<String>,
    ) {
        let cwd = self.sync_pwd();
        let running = self.shell_running();
        let command = self.shell_command();
        if self.listener.input.is_some()
            && let Some(events) = &self.listener.events
        {
            if let Some(cwd) = cwd {
                let _ = events.unbounded_send(Event::Pwd(cwd));
            }
            if running != prev_running {
                let _ = events.unbounded_send(Event::Running(running));
            }
            if command != prev_command {
                let _ = events.unbounded_send(Event::Command(command));
            }
        }
    }

    fn sync_pwd(&mut self) -> Option<PathBuf> {
        if !self.listener.pwd_touched.replace(false) {
            return None;
        }
        if let Some(raw) = terminal_pwd(self.t)
            && let Ok(parsed) = pwd::parse_osc7(&raw, &self.hostname)
        {
            self.cwd_raw = Some(raw);
            let path = PathBuf::from(parsed);
            if self.cwd.as_ref() == Some(&path) {
                return None;
            }
            self.cwd = Some(path.clone());
            return Some(path);
        }
        if (self.listener.input.is_some() || !self.hostname.is_empty())
            && let Some(prev) = self.cwd_raw.as_deref()
        {
            // Keep libghostty-vt's pwd on the last accepted local directory so snapshots preserve it.
            set_terminal_pwd(self.t, prev);
        }
        None
    }
}

extern "C" fn semantic_prompt(_: Handle, ud: *mut c_void, ev: *const SemanticPrompt) {
    if ud.is_null() || ev.is_null() {
        return;
    }
    // SAFETY: `ud` is the boxed listener and `ev` is valid for the duration of the callback.
    let (listener, ev) = unsafe { (&*ud.cast::<Listener>(), &*ev) };
    let step = match ev.kind {
        1 => PromptStep::PromptStart,
        2 => PromptStep::InputStart,
        3 => PromptStep::OutputStart,
        4 => PromptStep::CommandEnd,
        _ => return,
    };
    listener.prompt.set(Some(step));
    if ev.kind == 3 && !ev.command.ptr.is_null() && ev.command.len > 0 {
        // SAFETY: the command's bytes live as long as `ev`.
        let bytes = unsafe { std::slice::from_raw_parts(ev.command.ptr, ev.command.len) };
        let cmd = std::str::from_utf8(bytes)
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        listener.command.replace(cmd);
    } else if ev.kind == 1 {
        listener.command.replace(None);
    }
}

extern "C" fn pwd_changed(_: Handle, ud: *mut c_void) {
    if ud.is_null() {
        return;
    }
    // SAFETY: `ud` is the terminal's boxed listener.
    unsafe { &*ud.cast::<Listener>() }.pwd_touched.set(true);
}

extern "C" fn reset(_: Handle, ud: *mut c_void) {
    if ud.is_null() {
        return;
    }
    // SAFETY: `ud` is the terminal's boxed listener.
    let listener = unsafe { &*ud.cast::<Listener>() };
    listener.prompt.set(None);
    listener.command.replace(None);
    listener.pwd_touched.set(true);
}

fn set_terminal_pwd(t: Handle, raw: &[u8]) {
    let pwd = Str {
        ptr: raw.as_ptr(),
        len: raw.len(),
    };
    // SAFETY: live handle; `OPT_PWD` copies the `GhosttyString` bytes during the call.
    unsafe {
        ghostty_terminal_set(t, opt::PWD, ptr(&pwd));
    }
}

fn terminal_pwd(t: Handle) -> Option<Vec<u8>> {
    let mut pwd = Str {
        ptr: null(),
        len: 0,
    };
    // SAFETY: `pwd` is borrowed until the next terminal mutation and copied before return.
    unsafe {
        if ghostty_terminal_get(t, data::PWD, out(&mut pwd)) != OK
            || pwd.ptr.is_null()
            || pwd.len == 0
        {
            return None;
        }
        Some(std::slice::from_raw_parts(pwd.ptr, pwd.len).to_vec())
    }
}

fn cursor_at_prompt(t: Handle) -> bool {
    let mut at_prompt = false;
    // SAFETY: `CURSOR_AT_PROMPT` writes a `bool`.
    let ok = unsafe { ghostty_terminal_get(t, data::CURSOR_AT_PROMPT, out(&mut at_prompt)) == OK };
    ok && at_prompt
}
