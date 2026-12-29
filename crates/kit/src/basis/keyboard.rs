//! The keys that walk through a group or a list.

use std::rc::Rc;

use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::base::input::{Backspace, Escape, InputState};
use gpui_kit::{
    App, Axis, Entity, FocusHandle, Focusable, InteractiveElement, KeyBinding, KeyDownEvent,
    Keystroke, Window,
};

gpui_kit::actions!(list_keys, [NextSection, PrevSection, QuickLook]);

/// Where the outside kit binds arrows, Enter, Space and Escape. Bound keys win over those of what
/// the group stands in; plain key handlers would not.
pub(crate) const KEYS: &str = "Select Tree";
const SECTIONS: &str = "ListSections";
const LOOK: &str = "ListLook";

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", NextSection, Some(SECTIONS)),
        KeyBinding::new("shift-tab", PrevSection, Some(SECTIONS)),
        KeyBinding::new("space", QuickLook, Some(LOOK)),
    ]);
}

/// `group`, whose arrows, Home and End lead from `at` to another of its `n` things;
/// `usize::MAX` stands before the first.
pub fn walks<E: InteractiveElement>(
    group: E,
    axis: Axis,
    at: usize,
    n: usize,
    go: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> E {
    let last = n.saturating_sub(1);
    let go = Rc::new(move |to: usize, window: &mut Window, cx: &mut App| {
        if to != at && to < n {
            go(to, window, cx);
        }
    });
    let (back, on, ends) = (go.clone(), go.clone(), go);
    let (back_to, on_to) = (at.saturating_sub(1), last.min(at.wrapping_add(1)));
    let group = group.key_context(KEYS);
    let group = match axis {
        Axis::Horizontal => group
            .on_action(move |_: &SelectLeft, window, cx| back(back_to, window, cx))
            .on_action(move |_: &SelectRight, window, cx| on(on_to, window, cx)),
        Axis::Vertical => group
            .on_action(move |_: &SelectUp, window, cx| back(back_to, window, cx))
            .on_action(move |_: &SelectDown, window, cx| on(on_to, window, cx)),
    };
    group.on_key_down(move |e: &KeyDownEvent, window, cx| {
        let to = match e.keystroke.key.as_str() {
            "home" => 0,
            "end" => last,
            _ => return,
        };
        ends(to, window, cx);
        cx.stop_propagation();
    })
}

/// `group`, whose arrows, Home and End walk a grid of `n` things, `columns` to a row.
pub(crate) fn walks_grid<E: InteractiveElement>(
    group: E,
    at: usize,
    n: usize,
    columns: usize,
    go: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> E {
    let (last, cols) = (n.saturating_sub(1), columns.max(1));
    let step = Rc::new(
        move |to: Option<usize>, window: &mut Window, cx: &mut App| {
            if let Some(to) = to.filter(|&to| to != at && to < n) {
                go(to, window, cx);
            }
        },
    );
    let on = |to| {
        let step = step.clone();
        move |window: &mut Window, cx: &mut App| step(to, window, cx)
    };
    let (left, right) = (on(at.checked_sub(1)), on(Some((at + 1).min(last))));
    let (up, down) = (on(at.checked_sub(cols)), on(Some((at + cols).min(last))));
    group
        .key_context(KEYS)
        .on_action(move |_: &SelectLeft, window, cx| left(window, cx))
        .on_action(move |_: &SelectRight, window, cx| right(window, cx))
        .on_action(move |_: &SelectUp, window, cx| up(window, cx))
        .on_action(move |_: &SelectDown, window, cx| down(window, cx))
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            let to = match e.keystroke.key.as_str() {
                "home" => 0,
                "end" => last,
                _ => return,
            };
            step(Some(to), window, cx);
            cx.stop_propagation();
        })
}

type IndexAct = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Keys for a vertical list: Up/Down/j/k/Home/End move, 1–9 pick and run, Enter runs, Space opens
/// a quick look when given, Tab jumps across sections when given, and letters start the filter.
pub struct ListKeys {
    focus: FocusHandle,
    at: usize,
    n: usize,
    go: IndexAct,
    run: Option<IndexAct>,
    look: Option<IndexAct>,
    filter: Option<Entity<InputState>>,
    sections: Vec<usize>,
    reserved: &'static str,
}

pub fn list_keys(
    at: usize,
    n: usize,
    focus: &FocusHandle,
    go: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> ListKeys {
    ListKeys {
        focus: focus.clone(),
        at,
        n,
        go: Rc::new(go),
        run: None,
        look: None,
        filter: None,
        sections: Vec::new(),
        reserved: "",
    }
}

impl ListKeys {
    pub fn on_run(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.run = Some(Rc::new(f));
        self
    }

    pub fn on_look(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.look = Some(Rc::new(f));
        self
    }

    pub fn filter(mut self, filter: &Entity<InputState>) -> Self {
        self.filter = Some(filter.clone());
        self
    }

    /// First row index of each section, for Tab / Shift+Tab.
    pub fn sections(mut self, starts: Vec<usize>) -> Self {
        self.sections = starts;
        self
    }

    /// Single lowercase letters handled by the caller instead of starting the filter.
    pub fn reserved(mut self, keys: &'static str) -> Self {
        self.reserved = keys;
        self
    }

    pub fn on<E: InteractiveElement>(self, group: E) -> E {
        let last = self.n.saturating_sub(1);
        let (at, n) = (self.at, self.n);
        let go = self.go.clone();
        let step = Rc::new(move |to: usize, window: &mut Window, cx: &mut App| {
            if to != at && to < n {
                go(to, window, cx);
            }
        });
        let (up_to, down_to) = (at.saturating_sub(1), last.min(at.wrapping_add(1)));
        let (up_f, down_f, run_f) = (self.focus.clone(), self.focus.clone(), self.focus.clone());
        let (up, down) = (step.clone(), step.clone());
        let run = self.run.clone();
        let ctx = match (self.sections.len() > 1, self.look.is_some()) {
            (true, true) => "Select Tree ListSections ListLook",
            (true, false) => "Select Tree ListSections",
            (false, true) => "Select Tree ListLook",
            (false, false) => KEYS,
        };
        let group = group
            .key_context(ctx)
            .on_action(
                move |_: &SelectUp, window, cx| match up_f.is_focused(window) {
                    true => up(up_to, window, cx),
                    false => cx.propagate(),
                },
            )
            .on_action(
                move |_: &SelectDown, window, cx| match down_f.is_focused(window) {
                    true => down(down_to, window, cx),
                    false => cx.propagate(),
                },
            )
            .on_action(move |_: &Confirm, window, cx| {
                if run_f.is_focused(window)
                    && at < n
                    && let Some(run) = &run
                {
                    run(at, window, cx);
                } else {
                    cx.propagate();
                }
            });
        let group = self.on_section_and_look(group, step.clone());
        self.on_keys(group, step)
    }

    fn on_section_and_look<E: InteractiveElement>(&self, group: E, step: IndexAct) -> E {
        let (f_look, f_next, f_prev) = (self.focus.clone(), self.focus.clone(), self.focus.clone());
        let (at, n, look) = (self.at, self.n, self.look.clone());
        let (s_next, s_prev) = (self.sections.clone(), self.sections.clone());
        let (go_next, go_prev) = (step.clone(), step);
        group
            .on_action(move |_: &QuickLook, window, cx| {
                if f_look.is_focused(window)
                    && at < n
                    && let Some(look) = &look
                {
                    look(at, window, cx);
                } else {
                    cx.propagate();
                }
            })
            .on_action(move |_: &NextSection, window, cx| {
                if f_next.is_focused(window)
                    && let Some(to) = next_section(&s_next, at, false)
                {
                    go_next(to, window, cx);
                } else {
                    cx.propagate();
                }
            })
            .on_action(move |_: &PrevSection, window, cx| {
                if f_prev.is_focused(window)
                    && let Some(to) = next_section(&s_prev, at, true)
                {
                    go_prev(to, window, cx);
                } else {
                    cx.propagate();
                }
            })
    }

    fn on_keys<E: InteractiveElement>(self, group: E, step: IndexAct) -> E {
        let ListKeys {
            focus,
            at,
            n,
            run,
            filter,
            reserved,
            ..
        } = self;
        let last = n.saturating_sub(1);
        let (up_to, down_to) = (at.saturating_sub(1), last.min(at.wrapping_add(1)));
        group.on_key_down(move |e: &KeyDownEvent, window, cx| {
            if !focus.is_focused(window) {
                return;
            }
            let m = &e.keystroke.modifiers;
            if !m.modified() {
                let to = match e.keystroke.key.as_str() {
                    "home" => Some(0),
                    "end" => Some(last),
                    "j" => Some(down_to),
                    "k" => Some(up_to),
                    _ => None,
                };
                if let Some(to) = to {
                    step(to, window, cx);
                    cx.stop_propagation();
                    return;
                }
                if let Some(digit) = digit_index(&e.keystroke.key) {
                    if digit < n {
                        step(digit, window, cx);
                        if let Some(run) = &run {
                            run(digit, window, cx);
                        }
                        cx.stop_propagation();
                    }
                    return;
                }
                if e.keystroke.key == "/"
                    && let Some(filter) = &filter
                {
                    filter.update(cx, |s, cx| s.focus(window, cx));
                    cx.stop_propagation();
                    return;
                }
            }
            if let Some(filter) = &filter
                && let Some(ch) = typed_letter(&e.keystroke)
                && !reserved.contains(ch.to_ascii_lowercase())
            {
                filter.update(cx, |s, cx| {
                    let next = format!("{}{ch}", s.value());
                    s.set_value(next, window, cx);
                    s.focus(window, cx);
                });
                cx.stop_propagation();
            }
        })
    }
}

/// Intercepts Escape before an enclosing float closes; `handle` returns true when handled.
pub fn on_escape<E: InteractiveElement>(
    el: E,
    handle: impl Fn(&mut Window, &mut App) -> bool + 'static,
) -> E {
    let handle = Rc::new(handle);
    let (h_esc, h_cancel, h_key) = (handle.clone(), handle.clone(), handle);
    el.capture_action(move |_: &Escape, window, cx| {
        if h_esc(window, cx) {
            cx.stop_propagation();
        }
    })
    .capture_action(move |_: &Cancel, window, cx| {
        if h_cancel(window, cx) {
            cx.stop_propagation();
        }
    })
    .capture_key_down(move |e: &KeyDownEvent, window, cx| {
        if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() && h_key(window, cx) {
            cx.stop_propagation();
        }
    })
}

/// Steps across sections on Tab / Shift+Tab while `focus` has the keyboard.
pub fn section_keys<E: InteractiveElement>(
    el: E,
    focus: &FocusHandle,
    step: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> E {
    let step = Rc::new(step);
    let (f_next, f_prev, next, prev) = (focus.clone(), focus.clone(), step.clone(), step);
    el.key_context(SECTIONS)
        .on_action(
            move |_: &NextSection, window, cx| match f_next.is_focused(window) {
                true => next(false, window, cx),
                false => cx.propagate(),
            },
        )
        .on_action(
            move |_: &PrevSection, window, cx| match f_prev.is_focused(window) {
                true => prev(true, window, cx),
                false => cx.propagate(),
            },
        )
}

/// Escape clears a non-empty filter before closing a float; Backspace on an empty filter returns
/// focus to `back`.
pub fn filter_keys<E: InteractiveElement>(
    el: E,
    filter: &Entity<InputState>,
    back: &FocusHandle,
) -> E {
    let (f_bs, f_esc, back) = (filter.clone(), filter.clone(), back.clone());
    let el = el.capture_action(move |_: &Backspace, window, cx| {
        if f_bs.focus_handle(cx).is_focused(window) && f_bs.read(cx).value().is_empty() {
            window.focus(&back, cx);
            cx.stop_propagation();
        }
    });
    on_escape(el, move |window, cx| {
        if f_esc.focus_handle(cx).is_focused(window) && !f_esc.read(cx).value().is_empty() {
            f_esc.update(cx, |s, cx| s.set_value("", window, cx));
            return true;
        }
        false
    })
}

fn digit_index(key: &str) -> Option<usize> {
    let [b] = key.as_bytes() else { return None };
    matches!(b, b'1'..=b'9').then(|| (b - b'1') as usize)
}

fn next_section(sections: &[usize], at: usize, back: bool) -> Option<usize> {
    if sections.len() < 2 {
        return None;
    }
    match back {
        true => sections
            .iter()
            .rev()
            .find(|s| **s < at)
            .or_else(|| sections.last())
            .copied(),
        false => sections
            .iter()
            .find(|s| **s > at)
            .or_else(|| sections.first())
            .copied(),
    }
}

fn typed_letter(k: &Keystroke) -> Option<char> {
    if k.modifiers.control || k.modifiers.platform || k.modifiers.alt {
        return None;
    }
    if let Some(ch) = k.key_char.as_deref() {
        let mut chars = ch.chars();
        let c = chars.next()?;
        return (chars.next().is_none() && c.is_alphabetic()).then_some(c);
    }
    let mut chars = k.key.chars();
    let c = chars.next()?;
    if chars.next().is_some() || !c.is_alphabetic() {
        return None;
    }
    Some(if k.modifiers.shift {
        c.to_ascii_uppercase()
    } else {
        c
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::Modifiers;

    use super::*;

    #[test]
    fn sections_step_forward_and_back_with_wrap() {
        let s = [0, 3, 7];
        assert_eq!(next_section(&s, 0, false), Some(3));
        assert_eq!(next_section(&s, 4, false), Some(7));
        assert_eq!(next_section(&s, 7, false), Some(0));
        assert_eq!(next_section(&s, 7, true), Some(3));
        assert_eq!(next_section(&s, 4, true), Some(3));
        assert_eq!(next_section(&s, 0, true), Some(7));
        assert_eq!(next_section(&[0], 0, false), None);
    }

    #[test]
    fn digit_and_letter_helpers_classify_list_keys() {
        assert_eq!(digit_index("1"), Some(0));
        assert_eq!(digit_index("9"), Some(8));
        assert_eq!(digit_index("0"), None);
        assert_eq!(digit_index("10"), None);

        let key = |k: &str, m: Modifiers| Keystroke {
            modifiers: m,
            key: k.into(),
            key_char: None,
        };
        assert_eq!(typed_letter(&key("a", Modifiers::none())), Some('a'));
        assert_eq!(typed_letter(&key("a", Modifiers::shift())), Some('A'));
        assert_eq!(typed_letter(&key("a", Modifiers::command())), None);
        assert_eq!(typed_letter(&key("enter", Modifiers::none())), None);
        assert_eq!(typed_letter(&key("1", Modifiers::none())), None);
    }
}
