//! Accessible terminal text over scrollback and screen with a 500 ms output throttle and UTF-16
//! selection ranges (ported from shellio, MIT; see `LICENSE-shellio.txt`).

use std::time::{Duration, Instant};

use super::ghostty::Term;

pub(super) const AX_SCREEN_LIMIT: u64 = 10_000;
pub(super) const AX_WINDOW: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Range16 {
    pub start: usize,
    pub len: usize,
}

impl Range16 {
    pub(super) const fn new(start: usize, len: usize) -> Self {
        Self { start, len }
    }

    pub(super) fn end(self) -> Option<usize> {
        self.start.checked_add(self.len)
    }
}

pub(super) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum AxScope {
    Screen,
    Viewport,
}

/// Full scrollback + screen up to `limit` lines; above that or before the first scrollbar reading,
/// fall back to the visible viewport.
pub(super) fn ax_scope(total: Option<u64>, limit: u64) -> AxScope {
    match total {
        Some(total) if total <= limit => AxScope::Screen,
        Some(_) | None => AxScope::Viewport,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AxText {
    text: String,
    len16: usize,
}

impl AxText {
    pub(super) fn new(text: String) -> Self {
        let len16 = utf16_len(&text);
        Self { text, len16 }
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn len16(&self) -> usize {
        self.len16
    }

    /// Maps a UTF-16 code-unit offset into a Unicode scalar index for AccessKit `character_lengths`.
    pub(super) fn char_index_for_utf16(&self, unit: usize) -> usize {
        let mut units = 0;
        let mut chars = 0;
        for ch in self.text.chars() {
            if units >= unit {
                return chars;
            }
            units += ch.len_utf16();
            chars += 1;
        }
        chars
    }
}

/// UTF-16 selection range inside `text`, verified against `tail` (from selection start to scope end)
/// and `selection` (selected text).
pub(super) fn selection_range(text: &AxText, tail: &str, selection: &str) -> Option<Range16> {
    if !text.text.ends_with(tail) || !tail.starts_with(selection) {
        return None;
    }
    Some(Range16::new(
        text.len16 - utf16_len(tail),
        utf16_len(selection),
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AxSnapshot {
    pub text: AxText,
    pub selection: Option<Range16>,
}

impl AxSnapshot {
    pub(super) fn selected_range(&self) -> Range16 {
        self.selection
            .unwrap_or_else(|| Range16::new(self.text.len16(), 0))
    }

    pub(super) fn selected_char_range(&self) -> (usize, usize) {
        let range = self.selected_range();
        let start = self.text.char_index_for_utf16(range.start);
        let end = range
            .end()
            .map_or(start, |end| self.text.char_index_for_utf16(end));
        (start, end)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Built {
    frame: u64,
    at: Instant,
    scope: AxScope,
}

/// Rebuilds at most once per [`AX_WINDOW`] during output floods, and immediately on user scroll,
/// selection change, or scope change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AxCache {
    built: Option<Built>,
    stale: bool,
    scroll: Option<(u64, u64, u64)>,
}

impl AxCache {
    pub(super) fn read_due(&self, frame: u64, scope: AxScope, now: Instant) -> bool {
        let Some(built) = self.built else {
            return true;
        };
        if self.stale || built.scope != scope {
            return true;
        }
        built.frame != frame && now.saturating_duration_since(built.at) >= AX_WINDOW
    }

    pub(super) fn deferred_for(
        &self,
        frame: u64,
        scope: AxScope,
        now: Instant,
    ) -> Option<Duration> {
        let built = self.built?;
        if self.stale || built.scope != scope || built.frame == frame {
            return None;
        }
        AX_WINDOW
            .checked_sub(now.saturating_duration_since(built.at))
            .filter(|d| !d.is_zero())
    }

    pub(super) fn built(&mut self, frame: u64, scope: AxScope, now: Instant) {
        self.built = Some(Built {
            frame,
            at: now,
            scope,
        });
        self.stale = false;
    }

    pub(super) fn selection_changed(&mut self) {
        self.stale = true;
    }

    /// A user scroll changes both `offset` and distance from bottom `(total - len) - offset`;
    /// streaming output changes only one and stays throttled by `AX_WINDOW`.
    pub(super) fn scrolled(&mut self, total: u64, offset: u64, len: u64) {
        let back = |(total, offset, len): (u64, u64, u64)| {
            total.saturating_sub(len).saturating_sub(offset)
        };
        let next = (total, offset, len);
        if self
            .scroll
            .is_some_and(|was| was.1 != offset && back(was) != back(next))
        {
            self.stale = true;
        }
        self.scroll = Some(next);
    }

    pub(super) fn total(&self) -> Option<u64> {
        self.scroll.map(|(total, _, _)| total)
    }

    #[cfg(test)]
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Default)]
pub(super) struct A11yState {
    cache: AxCache,
    snapshot: Option<AxSnapshot>,
}

impl A11yState {
    pub(super) fn selection_changed(&mut self) {
        self.cache.selection_changed();
    }

    pub(super) fn snapshot(
        &mut self,
        term: &Term,
        now: Instant,
        force: bool,
    ) -> (&AxSnapshot, Option<Duration>) {
        if let Some(sb) = term.scrollbar() {
            self.cache.scrolled(sb.total, sb.offset, sb.len);
        }
        let scope = ax_scope(self.cache.total(), AX_SCREEN_LIMIT);
        let frame = term.revision();
        if force || self.snapshot.is_none() || self.cache.read_due(frame, scope, now) {
            let whole = scope == AxScope::Screen;
            let text = AxText::new(term.plain_text(whole));
            let selection = term
                .selection_tail_and_text(whole)
                .and_then(|(tail, sel)| selection_range(&text, &tail, &sel));
            self.cache.built(frame, scope, now);
            return (self.snapshot.insert(AxSnapshot { text, selection }), None);
        }
        let defer = self.cache.deferred_for(frame, scope, now);
        let snap = self.snapshot.get_or_insert_with(|| AxSnapshot {
            text: AxText::new(String::new()),
            selection: None,
        });
        (snap, defer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::ghostty::Gesture;
    use crate::terminal::session::Grid;

    #[test]
    fn scope_caps_scrollback_at_ten_thousand_lines() {
        assert_eq!(ax_scope(None, AX_SCREEN_LIMIT), AxScope::Viewport);
        assert_eq!(ax_scope(Some(10_000), AX_SCREEN_LIMIT), AxScope::Screen);
        assert_eq!(ax_scope(Some(10_001), AX_SCREEN_LIMIT), AxScope::Viewport);
    }

    #[test]
    fn cache_throttles_output_to_500ms_and_rebuilds_at_once_on_user_scroll_or_selection() {
        let start = Instant::now();
        let mut cache = AxCache::default();
        assert!(cache.read_due(1, AxScope::Screen, start));
        cache.scrolled(100, 90, 10);
        cache.built(1, AxScope::Screen, start);

        // Same frame never rebuilds even past the window.
        assert!(!cache.read_due(1, AxScope::Screen, start + Duration::from_secs(5)));

        // Output at the bottom advances total and offset together: stays throttled for 499 ms.
        for step in 1..=5u64 {
            cache.scrolled(100 + step, 90 + step, 10);
            let now = start + Duration::from_millis(step * 50);
            assert!(!cache.read_due(1 + step, AxScope::Screen, now));
        }
        assert!(cache.read_due(7, AxScope::Screen, start + AX_WINDOW));
        cache.built(7, AxScope::Screen, start + AX_WINDOW);

        // User scroll up changes both offset and distance from bottom: rebuilds immediately.
        let scroll_at = start + AX_WINDOW + Duration::from_millis(10);
        cache.scrolled(105, 40, 10);
        assert!(cache.read_due(7, AxScope::Screen, scroll_at));
        cache.built(7, AxScope::Screen, scroll_at);

        // Output arriving below a scrolled-back viewport stays throttled.
        cache.scrolled(110, 40, 10);
        assert!(!cache.read_due(8, AxScope::Screen, scroll_at + Duration::from_millis(100)));

        // Selection change rebuilds immediately.
        cache.selection_changed();
        assert!(cache.read_due(8, AxScope::Screen, scroll_at + Duration::from_millis(100)));
        cache.built(8, AxScope::Screen, scroll_at + Duration::from_millis(100));

        // Scope change rebuilds immediately; reset clears cached scrollbar total.
        assert!(cache.read_due(8, AxScope::Viewport, scroll_at + Duration::from_millis(100)));
        assert_eq!(cache.total(), Some(110));
        cache.reset();
        assert_eq!(cache.total(), None);
        assert!(cache.read_due(8, AxScope::Viewport, scroll_at));
    }

    #[test]
    fn selection_range_counts_utf16_units_and_maps_char_indices() {
        let text = AxText::new("history\nbug 🙂 test\nend".into());
        let range = selection_range(&text, "test\nend", "test").unwrap();
        assert_eq!(range, Range16::new(utf16_len("history\nbug 🙂 "), 4));
        let snap = AxSnapshot {
            text,
            selection: Some(range),
        };
        assert_eq!(snap.selected_range(), range);
        // "history\nbug 🙂 " has 15 Unicode chars (emoji is 1 char, 2 UTF-16 units).
        assert_eq!(snap.selected_char_range(), (15, 19));
        assert_eq!(selection_range(&snap.text, "other", "other"), None);
    }

    #[test]
    fn snapshot_covers_scrollback_and_reports_utf16_selection_from_term() {
        let mut term = Term::new(None, None).unwrap();
        term.resize(Grid { cols: 40, rows: 5 }, 8, 16);
        for i in 1..=12 {
            term.advance(format!("line-{i:02}\r\n").as_bytes());
        }
        term.advance("a🙂 hello".as_bytes());
        // Select "hello" on the active bottom row (row 4, cols 4..=8; 🙂 occupies cols 1..=2).
        term.select(Gesture::Press, (4, 4), (33.6, 72.), (8., 16.));
        term.select(Gesture::Drag, (4, 8), (70.4, 72.), (8., 16.));
        term.select(Gesture::Release, (4, 8), (70.4, 72.), (8., 16.));

        let mut state = A11yState::default();
        let (snap, defer) = state.snapshot(&term, Instant::now(), false);
        assert_eq!(defer, None);
        assert!(snap.text.text().contains("line-01"));
        assert!(snap.text.text().contains("a🙂 hello"));
        let expected_start = utf16_len(
            snap.text
                .text()
                .strip_suffix("hello")
                .expect("text ends with hello"),
        );
        assert_eq!(snap.selection, Some(Range16::new(expected_start, 5)));
    }

    #[test]
    fn snapshot_reports_remaining_window_when_output_is_deferred() {
        let mut term = Term::new(None, None).unwrap();
        term.resize(Grid { cols: 40, rows: 5 }, 8, 16);
        term.advance(b"first\r\n");

        let start = Instant::now();
        let mut state = A11yState::default();
        let (snap, defer) = state.snapshot(&term, start, false);
        assert_eq!(defer, None);
        assert!(snap.text.text().contains("first"));

        // Unchanged terminal does not request a trailing redraw.
        let (_, defer) = state.snapshot(&term, start + Duration::from_millis(100), false);
        assert_eq!(defer, None);

        // Output inside AX_WINDOW returns the cached snapshot and the remaining delay.
        term.advance(b"second\r\n");
        let (snap, defer) = state.snapshot(&term, start + Duration::from_millis(100), false);
        assert!(!snap.text.text().contains("second"));
        assert_eq!(defer, Some(Duration::from_millis(400)));

        // Once AX_WINDOW elapses, the trailing snapshot rebuilds and clears the deferral.
        let (snap, defer) = state.snapshot(&term, start + AX_WINDOW, false);
        assert!(snap.text.text().contains("second"));
        assert_eq!(defer, None);
    }
}
