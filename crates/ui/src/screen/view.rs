use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, Keystroke, ScrollStrategy,
    Subscription, UniformListScrollHandle, Window,
};

use super::{Row, Screen, init, open};
use crate::fuzzy;
use crate::menu::list_anchor;
use crate::theme;

pub(super) struct ScreenView {
    pub(super) screen: Screen,
    pub(super) section: usize,
    pub(super) selected: usize,
    pub(super) touched: bool,
    pub(super) filter: Entity<InputState>,
    pub(super) list_focus: FocusHandle,
    pub(super) scroll: UniformListScrollHandle,
    last_query: String,
    _subs: Vec<Subscription>,
}

pub(super) struct Filtered {
    pub(super) row: Row,
    pub(super) indices: Vec<usize>,
}

fn haystack(row: &Row) -> String {
    let mut s = row.label.to_string();
    for extra in [&row.detail, &row.chord, &row.search].into_iter().flatten() {
        s.push(' ');
        s.push_str(extra);
    }
    s
}

fn filter_rows(rows: Vec<Row>, query: &str) -> Vec<Filtered> {
    if query.trim().is_empty() {
        return rows
            .into_iter()
            .map(|row| Filtered {
                row,
                indices: vec![],
            })
            .collect();
    }
    let keyed: Vec<(usize, Row, String)> = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            let text = haystack(&row);
            (i, row, text)
        })
        .collect();
    let order: Vec<(usize, Vec<usize>)> = fuzzy::filter(&keyed, query, |(_, _, text)| text)
        .into_iter()
        .map(|hit| {
            let label_len = hit.item.1.label.chars().count();
            let indices = hit.indices.into_iter().filter(|&i| i < label_len).collect();
            (hit.item.0, indices)
        })
        .collect();
    let mut slots: Vec<Option<Row>> = keyed.into_iter().map(|(_, r, _)| Some(r)).collect();
    order
        .into_iter()
        .filter_map(|(i, indices)| {
            Some(Filtered {
                row: slots.get_mut(i)?.take()?,
                indices,
            })
        })
        .collect()
}

pub(super) fn printable_char(k: &Keystroke) -> Option<String> {
    let m = &k.modifiers;
    if m.control || m.alt || m.platform || m.function || k.key == "space" {
        return None;
    }
    if let Some(ch) = k.key_char.as_deref()
        && !ch.trim().is_empty()
        && ch.chars().all(|c| !c.is_control())
    {
        return Some(ch.to_owned());
    }
    if k.key.chars().count() == 1
        && !k.key.trim().is_empty()
        && !k.key.chars().any(char::is_control)
    {
        return Some(if m.shift {
            k.key.to_uppercase()
        } else {
            k.key.clone()
        });
    }
    None
}

impl ScreenView {
    pub(super) fn new(screen: Screen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        init(cx);
        let initial_query = screen.initial_query.clone();
        let filter = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("Filter…");
            if initial_query.is_empty() {
                input
            } else {
                input.default_value(initial_query.clone())
            }
        });
        if !initial_query.is_empty() {
            let end = initial_query.len();
            filter.update(cx, |f, cx| f.set_selected_range(end..end, cx));
        }
        let sub = cx.subscribe_in(
            &filter,
            window,
            |this, filter, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    let now = filter.read(cx).value().to_string();
                    let cleared = !this.last_query.is_empty() && now.is_empty();
                    this.last_query = now;
                    this.selected = 0;
                    this.touched = false;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    if cleared && this.list_mode() && this.filter_focused(window, cx) {
                        window.focus(&this.list_focus, cx);
                    }
                    cx.notify();
                }
            },
        );
        let mut subs = vec![sub];
        for watch in &screen.watches {
            subs.push(watch(cx));
        }
        let section = screen
            .initial_section
            .min(screen.sections.len().saturating_sub(1));
        let selected = screen.initial_selected;
        let scroll = UniformListScrollHandle::new();
        if selected > 0 {
            scroll.scroll_to_item(selected, ScrollStrategy::Nearest);
        }
        Self {
            screen,
            section,
            selected,
            touched: false,
            filter,
            list_focus: cx.focus_handle(),
            scroll,
            last_query: initial_query,
            _subs: subs,
        }
    }

    pub(super) fn list_mode(&self) -> bool {
        !self.screen.picker || self.screen.list_first
    }

    pub(super) fn initial_focus(&self, cx: &App) -> FocusHandle {
        if self.list_mode() && self.query(cx).is_empty() {
            self.list_focus.clone()
        } else {
            self.filter.read(cx).focus_handle(cx)
        }
    }

    pub(super) fn filter_focused(&self, window: &Window, cx: &App) -> bool {
        self.filter.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(super) fn query(&self, cx: &App) -> String {
        self.filter.read(cx).value().to_string()
    }

    pub(super) fn section_rows(&self, index: usize, query: &str, cx: &App) -> Vec<Filtered> {
        let Some(section) = self.screen.sections.get(index) else {
            return vec![];
        };
        let rows = if !query.trim().is_empty()
            && let Some(search) = &self.screen.search_rows
        {
            search(cx)
        } else {
            (section.rows)(cx)
        };
        filter_rows(rows, query)
    }

    pub(super) fn current_rows(&self, cx: &App) -> Vec<Filtered> {
        let query = self.query(cx);
        self.section_rows(self.section, &query, cx)
    }

    pub(super) fn move_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.current_rows(cx).len();
        if len == 0 {
            return;
        }
        let cur = self.selected.min(len - 1);
        let next = if delta < 0 {
            cur.saturating_sub(delta.unsigned_abs())
        } else {
            (cur + delta as usize).min(len - 1)
        };
        self.selected = next;
        self.touched = true;
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(super) fn set_section(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.screen.sections.len() {
            self.section = index;
            self.selected = 0;
            self.touched = false;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    pub(super) fn step_section(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.screen.sections.len();
        if count <= 1 {
            return;
        }
        let next = (self.section as isize + delta).rem_euclid(count as isize) as usize;
        self.set_section(next, cx);
    }

    pub(super) fn run_open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.current_rows(cx);
        let Some(item) = rows.get(index) else {
            return;
        };
        self.selected = index;
        self.touched = true;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        if !item.row.disabled
            && let Some(open) = &item.row.open
        {
            open(window, cx);
        }
        cx.notify();
    }

    pub(super) fn run_peek(&self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.current_rows(cx);
        let Some(item) = rows.get(self.selected.min(rows.len().saturating_sub(1))) else {
            return;
        };
        if let Some(peek) = &item.row.peek {
            peek(window, cx);
        }
    }

    pub(super) fn run_drill(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let rows = self.current_rows(cx);
        let Some(item) = rows.get(self.selected.min(rows.len().saturating_sub(1))) else {
            return false;
        };
        if !item.row.disabled
            && let Some(drill) = &item.row.drill
        {
            let child = drill(window, cx);
            open(child, window, cx);
            return true;
        }
        false
    }

    pub(super) fn run_screen_key(
        &self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.query(cx).is_empty() {
            return false;
        }
        let Some(sk) = self
            .screen
            .keys
            .iter()
            .find(|k| k.key == key && k.section.is_none_or(|s| s == self.section))
        else {
            return false;
        };
        let run = sk.run.clone();
        let needs_row = sk.needs_row;
        let rows = self.current_rows(cx);
        let row = rows
            .get(self.selected.min(rows.len().saturating_sub(1)))
            .map(|item| &item.row);
        if !needs_row || row.is_some() {
            run(row, window, cx);
        }
        true
    }

    pub(super) fn run_row_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.current_rows(cx);
        if rows.is_empty() {
            return;
        }
        let index = self.selected.min(rows.len() - 1);
        let Some(build) = &rows[index].row.menu else {
            return;
        };
        let at = list_anchor(&self.scroll, index, theme::screen::row());
        build(cx).show(at, window, cx);
    }

    pub(super) fn start_filter(
        &mut self,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filter.update(cx, |f, cx| {
            if let Some(ch) = initial {
                let mut value = f.value().to_string();
                value.push_str(&ch);
                let end = value.len();
                f.set_value(value, window, cx);
                f.set_selected_range(end..end, cx);
            }
            f.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn context_str(&self) -> &'static str {
        match (self.screen.picker, self.screen.sections.len() > 1) {
            (false, false) => "Screen",
            (false, true) => "Screen Sections",
            (true, false) => "Screen Picker",
            (true, true) => "Screen Picker Sections",
        }
    }
}
