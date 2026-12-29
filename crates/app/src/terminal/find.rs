//! Terminal find bar and counter over screen and scrollback (counter model from shellio, MIT;
//! see `LICENSE-shellio.txt`).

use std::time::{Duration, Instant};

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, StatefulInteractiveElement, Subscription, Task, Window, div,
};
use kit::basis::{Icon, tiny};
use kit::controls::{FieldEvent, FieldState, field, icon_button};
use kit::find::{find_bar, over_corner};
use kit::input::Escape;

use super::ghostty::{MatchSpan, SearchStatus, Term};
use super::session::Session;
use crate::keymap;

const SEARCH_WINDOW: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SearchCount {
    #[default]
    Empty,
    NoMatches,
    Found(usize),
    Selected {
        selected: usize,
        total: usize,
    },
}

impl SearchCount {
    pub(super) fn from_status(query: &str, status: SearchStatus) -> Self {
        if query.is_empty() {
            return Self::Empty;
        }
        match (status.total, status.selected) {
            (0, _) => Self::NoMatches,
            (total, None) => Self::Found(total),
            (total, Some(selected)) => Self::Selected { selected, total },
        }
    }

    pub(super) fn text(self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::NoMatches => "No matches".to_owned(),
            Self::Found(total) => format!("{total} found"),
            Self::Selected { selected, total } => format!("{} of {total}", selected + 1),
        }
    }
}

#[derive(Default)]
struct SearchCache {
    matches: Vec<MatchSpan>,
    searched_at: Option<Instant>,
}

impl SearchCache {
    fn sync(
        &mut self,
        query: &str,
        term: &mut Term,
        now: Instant,
    ) -> (Option<SearchCount>, Option<Duration>) {
        if query.is_empty() {
            self.matches.clear();
            self.searched_at = None;
            return (Some(SearchCount::Empty), None);
        }
        let Some(urgent) = term.search_pending() else {
            return (None, None);
        };
        if !urgent && let Some(at) = self.searched_at {
            let elapsed = now.saturating_duration_since(at);
            if let Some(left) = SEARCH_WINDOW.checked_sub(elapsed).filter(|d| !d.is_zero()) {
                return (None, Some(left));
            }
        }
        let status = term.search_refresh();
        self.matches = term.viewport_matches();
        self.searched_at = Some(now);
        (Some(SearchCount::from_status(query, status)), None)
    }
}

pub(super) struct FindBar {
    input: Entity<FieldState>,
    query: String,
    count: SearchCount,
    cache: SearchCache,
    pub(super) trailing: Option<Task<()>>,
    _sub: Subscription,
}

impl FindBar {
    pub(super) fn sync(&mut self, term: &mut Term, now: Instant) -> Option<Duration> {
        let (count, defer) = self.cache.sync(&self.query, term, now);
        if let Some(count) = count {
            self.count = count;
        }
        defer
    }

    pub(super) fn matches(&self) -> &[MatchSpan] {
        &self.cache.matches
    }
}

impl Session {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &self.find {
            let input = find.input.clone();
            input.update(cx, |i, cx| {
                i.focus(window, cx);
                i.select_all(window, cx);
            });
            return;
        }
        let input = cx.new(|cx| FieldState::new(window, cx).placeholder("Find in terminal"));
        input.update(cx, |i, cx| i.focus(window, cx));
        let sub = cx.subscribe(
            &input,
            |this: &mut Self, input, e: &FieldEvent, cx| match e {
                FieldEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    this.update_find_query(query, cx);
                }
                FieldEvent::PressEnter { shift, .. } => {
                    if *shift {
                        this.find_prev(cx);
                    } else {
                        this.find_next(cx);
                    }
                }
                _ => {}
            },
        );
        self.find = Some(FindBar {
            input,
            query: String::new(),
            count: SearchCount::Empty,
            cache: SearchCache::default(),
            trailing: None,
            _sub: sub,
        });
        cx.notify();
    }

    fn update_find_query(&mut self, query: String, cx: &mut Context<Self>) {
        let status = super::lock(&self.term).search_set(&query);
        if let Some(find) = &mut self.find {
            find.count = SearchCount::from_status(&query, status);
            find.query = query;
        }
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_none() {
            return;
        }
        super::lock(&self.term).search_clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn find_next(&mut self, cx: &mut Context<Self>) {
        self.step_find(true, cx);
    }

    pub(super) fn find_prev(&mut self, cx: &mut Context<Self>) {
        self.step_find(false, cx);
    }

    fn step_find(&mut self, next: bool, cx: &mut Context<Self>) {
        let Some(query) = self.find.as_ref().map(|f| f.query.clone()) else {
            return;
        };
        if query.is_empty() {
            return;
        }
        let status = {
            let mut term = super::lock(&self.term);
            if next {
                term.search_next()
            } else {
                term.search_prev()
            }
        };
        if let Some(find) = &mut self.find {
            find.count = SearchCount::from_status(&query, status);
        }
        cx.notify();
    }

    pub(super) fn render_find_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let count = find.count.text();
        let count = div()
            .id("terminal.find.count")
            .test_support()
            .aria_label(count.clone())
            .child(tiny(count).dim());
        let act = |id: &'static str, icon, name: &'static str, action| {
            icon_button(id, icon, name).tip(keymap::tip(name, action, cx))
        };
        let next = act(
            "terminal.find.next",
            Icon::Up,
            "Next match",
            "terminal.findNext",
        );
        let prev = act(
            "terminal.find.prev",
            Icon::Next,
            "Previous match",
            "terminal.findPrev",
        );
        let close = icon_button("terminal.find.close", Icon::Close, "Close");
        let acts = [
            next.on_click(cx.listener(|s, _, _, cx| s.find_next(cx))),
            prev.on_click(cx.listener(|s, _, _, cx| s.find_prev(cx))),
            close.on_click(cx.listener(|s, _, window, cx| s.close_find(window, cx))),
        ];
        let words = field("terminal.find.input", &find.input, "Find in terminal").bare();
        let bar = find_bar(words, Some(count.into_any_element()), acts, None, None, cx)
            .id("terminal.find")
            .test_support()
            .on_action(cx.listener(|s, _: &Escape, window, cx| {
                s.close_find(window, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    s.close_find(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }));
        // Over the text, so that opening it never resizes the terminal.
        Some(over_corner(bar, cx).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::ghostty::take_search_runs;
    use crate::terminal::session::Grid;

    #[test]
    fn counter_formats_empty_no_matches_found_and_selected() {
        let status = |total, selected| SearchStatus { total, selected };
        assert_eq!(SearchCount::from_status("", status(3, Some(0))).text(), "");
        assert_eq!(
            SearchCount::from_status("abc", status(0, None)).text(),
            "No matches"
        );
        assert_eq!(
            SearchCount::from_status("abc", status(17, None)).text(),
            "17 found"
        );
        assert_eq!(
            SearchCount::from_status("abc", status(17, Some(2))).text(),
            "3 of 17"
        );
    }

    #[test]
    fn search_scans_screen_and_scrollback_and_steps_between_matches() {
        let mut term = Term::new(None, None).unwrap();
        term.resize(Grid { cols: 40, rows: 5 }, 8, 16);
        term.advance(b"needle-top\r\n");
        for i in 1..=450 {
            term.advance(format!("filler-{i:03}\r\n").as_bytes());
        }
        term.advance(b"needle-bottom");

        let found = term.search_set("NEEDLE");
        assert_eq!(
            found,
            SearchStatus {
                total: 2,
                selected: None
            }
        );

        let first = term.search_next();
        assert_eq!(
            first,
            SearchStatus {
                total: 2,
                selected: Some(0)
            }
        );
        let vp_first = term.viewport_matches();
        assert!(vp_first.iter().any(|m| m.selected));

        let second = term.search_next();
        assert_eq!(
            second,
            SearchStatus {
                total: 2,
                selected: Some(1)
            }
        );
        let mut visible = String::new();
        term.screen(|c| visible.push_str(c.text));
        assert!(
            visible.contains("needle-top"),
            "stepping to older match must scroll viewport into scrollback"
        );
        let vp_second = term.viewport_matches();
        assert!(vp_second.iter().any(|m| m.selected));

        let back = term.search_prev();
        assert_eq!(
            back,
            SearchStatus {
                total: 2,
                selected: Some(0)
            }
        );
        let vp_back = term.viewport_matches();
        assert!(vp_back.iter().any(|m| m.selected));

        term.search_clear();
        assert!(term.viewport_matches().is_empty());
    }

    #[test]
    fn search_cache_throttles_output_and_refreshes_immediately_on_user_actions() {
        let mut term = Term::new(None, None).unwrap();
        term.resize(Grid { cols: 40, rows: 5 }, 8, 16);
        term.advance(b"needle-0\r\n");
        let t0 = Instant::now();
        let mut cache = SearchCache::default();

        let _ = take_search_runs();
        term.search_set("needle");
        assert_eq!(take_search_runs(), 1);
        let (count, defer) = cache.sync("needle", &mut term, t0);
        assert_eq!(count, Some(SearchCount::Found(1)));
        assert_eq!(defer, None);
        assert_eq!(cache.matches.len(), 1);
        assert_eq!(take_search_runs(), 0);

        let (count, defer) = cache.sync("needle", &mut term, t0 + Duration::from_millis(10));
        assert_eq!((count, defer), (None, None));
        assert_eq!(take_search_runs(), 0);

        for i in 1..=20 {
            term.advance(format!("needle-{i}\r\n").as_bytes());
            let at = t0 + Duration::from_millis(i * 5);
            let (count, defer) = cache.sync("needle", &mut term, at);
            assert_eq!(count, None);
            assert!(defer.is_some());
        }
        assert_eq!(take_search_runs(), 0);

        let t1 = t0 + SEARCH_WINDOW;
        let (count, defer) = cache.sync("needle", &mut term, t1);
        assert_eq!(count, Some(SearchCount::Found(21)));
        assert_eq!(defer, None);
        assert_eq!(take_search_runs(), 1);

        term.scroll(1);
        let (count, defer) = cache.sync("needle", &mut term, t1 + Duration::from_millis(5));
        assert_eq!(count, Some(SearchCount::Found(21)));
        assert_eq!(defer, None);
        assert_eq!(take_search_runs(), 1);

        term.search_next();
        let _ = take_search_runs();
        let (count, defer) = cache.sync("needle", &mut term, t1 + Duration::from_millis(10));
        assert_eq!(
            count,
            Some(SearchCount::Selected {
                selected: 0,
                total: 21
            })
        );
        assert_eq!(defer, None);
        assert_eq!(take_search_runs(), 1);
        assert!(cache.matches.iter().any(|m| m.selected));
    }
}
