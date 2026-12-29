//! Scrollback reads, search over screen and scrollback, and selection formatting on libghostty-vt.

use std::ffi::{c_int, c_void};
use std::ptr::{null, null_mut};

use super::{
    Coord, GridRef, Handle, OK, Point, PointValue, Selection, Str, Term, data, format,
    ghostty_formatter_format_alloc, ghostty_formatter_free, ghostty_formatter_set,
    ghostty_formatter_terminal_new, ghostty_free, ghostty_terminal_get, ghostty_terminal_grid_ref,
    out, ptr,
};

const OUT_OF_SPACE: c_int = -3;
const POINT_ACTIVE: c_int = 0;
const POINT_VIEWPORT: c_int = 1;
const POINT_SCREEN: c_int = 2;
const ORDER_FORWARD: c_int = 0;

mod search_opt {
    use std::ffi::c_int;
    pub const NEEDLE: c_int = 1;
}

mod search_data {
    use std::ffi::c_int;
    pub const NEEDLE: c_int = 2;
    pub const TOTAL_MATCHES: c_int = 3;
    pub const SELECTED_INDEX: c_int = 4;
    pub const SELECTED_MATCH: c_int = 5;
    pub const VIEWPORT_MATCHES: c_int = 7;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::terminal) struct Scrollbar {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

#[repr(C)]
pub(super) struct SelectionBuf {
    pub(super) ptr: *mut Selection,
    pub(super) cap: usize,
    pub(super) len: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::terminal) struct SearchStatus {
    pub total: usize,
    pub selected: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::terminal) struct MatchSpan {
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub selected: bool,
}

#[cfg(test)]
thread_local! {
    static SEARCH_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(in crate::terminal) fn take_search_runs() -> usize {
    SEARCH_RUNS.with(|n| n.replace(0))
}

unsafe extern "C" {
    fn ghostty_search_new(alloc: *const c_void, out: *mut Handle, t: Handle) -> c_int;
    pub(super) fn ghostty_search_free(s: Handle);
    fn ghostty_search_set(s: Handle, opt: c_int, value: *const c_void) -> c_int;
    fn ghostty_search_get(s: Handle, data: c_int, value: *mut c_void) -> c_int;
    fn ghostty_search_run(s: Handle) -> c_int;
    fn ghostty_search_select_next(s: Handle) -> c_int;
    fn ghostty_search_select_prev(s: Handle) -> c_int;
    fn ghostty_terminal_point_from_grid_ref(
        t: Handle,
        r: *const GridRef,
        tag: c_int,
        out: *mut Coord,
    ) -> c_int;
    fn ghostty_terminal_selection_ordered(
        t: Handle,
        sel: *const Selection,
        desired: c_int,
        out: *mut Selection,
    ) -> c_int;
    fn ghostty_terminal_selection_equal(
        t: Handle,
        a: *const Selection,
        b: *const Selection,
        out: *mut bool,
    ) -> c_int;
}

fn empty_ref() -> GridRef {
    GridRef {
        node: null_mut(),
        x: 0,
        y: 0,
    }
}

pub(super) fn empty_selection() -> Selection {
    Selection {
        start: empty_ref(),
        end: empty_ref(),
        rectangle: false,
    }
}

impl Term {
    pub(in crate::terminal) fn revision(&self) -> u64 {
        self.revision
    }

    pub(in crate::terminal) fn scrollbar(&self) -> Option<Scrollbar> {
        let mut sb = Scrollbar::default();
        // SAFETY: live handle; SCROLLBAR writes GhosttyTerminalScrollbar.
        let rc = unsafe { ghostty_terminal_get(self.t, data::SCROLLBAR, out(&mut sb)) };
        (rc == OK).then_some(sb)
    }

    pub(super) fn current_needle(&self) -> Option<String> {
        if !self.search_active || self.search.is_null() {
            return None;
        }
        let mut needle = Str {
            ptr: null(),
            len: 0,
        };
        // SAFETY: live search handle; borrowed bytes are copied before any mutation.
        unsafe {
            if ghostty_search_get(self.search, search_data::NEEDLE, out(&mut needle)) != OK
                || needle.ptr.is_null()
                || needle.len == 0
            {
                return None;
            }
            Some(
                String::from_utf8_lossy(std::slice::from_raw_parts(needle.ptr, needle.len))
                    .into_owned(),
            )
        }
    }

    pub(in crate::terminal) fn search_set(&mut self, query: &str) -> SearchStatus {
        if query.is_empty() {
            self.search_clear();
            return SearchStatus::default();
        }
        if !self.ensure_search() {
            return SearchStatus::default();
        }
        let needle = Str {
            ptr: query.as_ptr(),
            len: query.len(),
        };
        // SAFETY: live search and terminal handles; needle is copied by libghostty-vt.
        if unsafe { ghostty_search_set(self.search, search_opt::NEEDLE, ptr(&needle)) } != OK {
            return SearchStatus::default();
        }
        self.search_active = true;
        self.search_urgent = true;
        self.run_search();
        self.search_status()
    }

    pub(in crate::terminal) fn search_clear(&mut self) {
        if !self.search.is_null() {
            // SAFETY: live search handle; NULL clears the needle.
            unsafe {
                ghostty_search_set(self.search, search_opt::NEEDLE, null());
            }
        }
        self.search_active = false;
        self.search_dirty = false;
        self.search_urgent = false;
    }

    pub(in crate::terminal) fn search_pending(&self) -> Option<bool> {
        let active = self.search_active && !self.search.is_null();
        (active && (self.search_urgent || self.search_dirty)).then_some(self.search_urgent)
    }

    fn run_search(&mut self) {
        #[cfg(test)]
        SEARCH_RUNS.with(|n| n.set(n.get() + 1));
        // SAFETY: live search and terminal handles.
        unsafe {
            ghostty_search_run(self.search);
        }
        self.search_dirty = false;
    }

    pub(in crate::terminal) fn search_next(&mut self) -> SearchStatus {
        self.search_step(true)
    }

    pub(in crate::terminal) fn search_prev(&mut self) -> SearchStatus {
        self.search_step(false)
    }

    fn search_step(&mut self, next: bool) -> SearchStatus {
        if !self.search_active || self.search.is_null() {
            return SearchStatus::default();
        }
        self.search_refresh();
        // SAFETY: live search and terminal handles; select_next/prev steps and scrolls viewport.
        unsafe {
            if next {
                ghostty_search_select_next(self.search);
            } else {
                ghostty_search_select_prev(self.search);
            }
        }
        // select() scrolls after feeding, so viewport matches need a refresh on the new page.
        self.search_dirty = true;
        self.search_urgent = true;
        self.revision = self.revision.wrapping_add(1);
        self.search_status()
    }

    pub(in crate::terminal) fn search_refresh(&mut self) -> SearchStatus {
        if !self.search_active || self.search.is_null() {
            return SearchStatus::default();
        }
        if self.search_dirty {
            self.run_search();
        }
        self.search_status()
    }

    pub(in crate::terminal) fn viewport_matches(&mut self) -> Vec<MatchSpan> {
        if !self.search_active || self.search.is_null() {
            return Vec::new();
        }
        self.search_refresh();
        self.search_urgent = false;
        let Some(sb) = self.scrollbar() else {
            return Vec::new();
        };
        let mut query = SelectionBuf {
            ptr: null_mut(),
            cap: 0,
            len: 0,
        };
        // SAFETY: live search handle; null ptr with cap 0 queries required entry count.
        let rc = unsafe {
            ghostty_search_get(self.search, search_data::VIEWPORT_MATCHES, out(&mut query))
        };
        if (rc != OK && rc != OUT_OF_SPACE) || query.len == 0 {
            return Vec::new();
        }
        let mut raw = vec![empty_selection(); query.len];
        let mut buf = SelectionBuf {
            ptr: raw.as_mut_ptr(),
            cap: raw.len(),
            len: 0,
        };
        // SAFETY: buffer has capacity `raw.len()` for `Selection` entries.
        let rc = unsafe {
            ghostty_search_get(self.search, search_data::VIEWPORT_MATCHES, out(&mut buf))
        };
        if rc != OK {
            return Vec::new();
        }
        raw.truncate(buf.len);

        let mut selected_match = empty_selection();
        // SAFETY: live search handle; SELECTED_MATCH writes GhosttySelection.
        let has_selected = unsafe {
            ghostty_search_get(
                self.search,
                search_data::SELECTED_MATCH,
                out(&mut selected_match),
            ) == OK
        };
        let top = sb.offset;
        let bottom = top.saturating_add(self.grid.rows as u64);
        let last_col = self.grid.cols.saturating_sub(1);
        let mut spans = Vec::new();
        for m in &raw {
            let mut is_selected = false;
            let mut ordered = empty_selection();
            let mut start = Coord { x: 0, y: 0 };
            let mut end = Coord { x: 0, y: 0 };
            // SAFETY: `m` and `selected_match` are snapshots from this terminal with no mutations since.
            unsafe {
                if has_selected {
                    let mut eq = false;
                    if ghostty_terminal_selection_equal(self.t, m, &selected_match, &mut eq) == OK {
                        is_selected = eq;
                    }
                }
                if ghostty_terminal_selection_ordered(self.t, m, ORDER_FORWARD, &mut ordered) != OK
                    || ghostty_terminal_point_from_grid_ref(
                        self.t,
                        &ordered.start,
                        POINT_SCREEN,
                        &mut start,
                    ) != OK
                    || ghostty_terminal_point_from_grid_ref(
                        self.t,
                        &ordered.end,
                        POINT_SCREEN,
                        &mut end,
                    ) != OK
                {
                    continue;
                }
            }
            let (s_y, e_y) = (u64::from(start.y), u64::from(end.y));
            if e_y < top || s_y >= bottom {
                continue;
            }
            for sy in s_y.max(top)..=e_y.min(bottom.saturating_sub(1)) {
                spans.push(MatchSpan {
                    row: (sy - top) as usize,
                    start_col: if sy == s_y { usize::from(start.x) } else { 0 },
                    end_col: if sy == e_y {
                        usize::from(end.x)
                    } else {
                        last_col
                    },
                    selected: is_selected,
                });
            }
        }
        spans
    }

    pub(in crate::terminal) fn plain_text(&self, whole_screen: bool) -> String {
        if whole_screen {
            return self.format_plain(None).unwrap_or_default();
        }
        let Some((start, end)) = self.viewport_bounds() else {
            return String::new();
        };
        let sel = Selection {
            start,
            end,
            rectangle: false,
        };
        self.format_plain(Some(&sel)).unwrap_or_default()
    }

    pub(in crate::terminal) fn selection_tail_and_text(
        &self,
        whole_screen: bool,
    ) -> Option<(String, String)> {
        let mut sel = empty_selection();
        let mut ordered = empty_selection();
        // SAFETY: live terminal handle; snapshots stay valid until the next mutation.
        unsafe {
            if ghostty_terminal_get(self.t, data::SELECTION, out(&mut sel)) != OK || sel.rectangle {
                return None;
            }
            if ghostty_terminal_selection_ordered(self.t, &sel, ORDER_FORWARD, &mut ordered) != OK {
                return None;
            }
            if !whole_screen {
                let mut vp = Coord { x: 0, y: 0 };
                if ghostty_terminal_point_from_grid_ref(
                    self.t,
                    &ordered.start,
                    POINT_VIEWPORT,
                    &mut vp,
                ) != OK
                    || (vp.y as usize) >= self.grid.rows
                {
                    return None;
                }
            }
        }
        let scope_end = if whole_screen {
            self.grid_ref_at(
                POINT_ACTIVE,
                self.grid.cols.saturating_sub(1) as u16,
                self.grid.rows.saturating_sub(1) as u32,
            )?
        } else {
            self.viewport_bounds()?.1
        };
        let selected = self.format_plain(Some(&ordered))?;
        let tail = self.format_plain(Some(&Selection {
            start: ordered.start,
            end: scope_end,
            rectangle: false,
        }))?;
        Some((tail, selected))
    }

    fn ensure_search(&mut self) -> bool {
        if !self.search.is_null() {
            return true;
        }
        // SAFETY: live terminal handle; freed in Drop before ghostty_terminal_free.
        unsafe { ghostty_search_new(null(), &mut self.search, self.t) == OK }
    }

    fn search_status(&self) -> SearchStatus {
        let mut total = 0usize;
        let mut selected = 0usize;
        // SAFETY: live search handle; TOTAL_MATCHES and SELECTED_INDEX write size_t.
        let has_selected = unsafe {
            ghostty_search_get(self.search, search_data::TOTAL_MATCHES, out(&mut total));
            ghostty_search_get(self.search, search_data::SELECTED_INDEX, out(&mut selected)) == OK
        };
        SearchStatus {
            total,
            selected: has_selected.then_some(selected),
        }
    }

    fn grid_ref_at(&self, tag: c_int, x: u16, y: u32) -> Option<GridRef> {
        let point = Point {
            tag,
            value: PointValue {
                coord: Coord { x, y },
            },
        };
        let mut r = empty_ref();
        // SAFETY: live terminal handle; returned ref is valid until next mutation.
        (unsafe { ghostty_terminal_grid_ref(self.t, point, &mut r) } == OK).then_some(r)
    }

    fn viewport_bounds(&self) -> Option<(GridRef, GridRef)> {
        if self.grid.cols == 0 || self.grid.rows == 0 {
            return None;
        }
        let start = self.grid_ref_at(POINT_VIEWPORT, 0, 0)?;
        let end = self.grid_ref_at(
            POINT_VIEWPORT,
            (self.grid.cols - 1) as u16,
            (self.grid.rows - 1) as u32,
        )?;
        Some((start, end))
    }

    pub(super) fn format_plain(&self, selection: Option<&Selection>) -> Option<String> {
        let (mut f, mut bytes, mut len) = (null_mut(), null_mut(), 0);
        // SAFETY: live terminal; formatter borrows terminal for this call, allocation freed below.
        unsafe {
            if ghostty_formatter_terminal_new(null(), &mut f, self.t) != OK {
                return None;
            }
            ghostty_formatter_set(f, format::EMIT, ptr(&0 as &c_int));
            ghostty_formatter_set(f, format::TRIM, ptr(&true));
            if let Some(sel) = selection {
                ghostty_formatter_set(f, format::SELECTION, ptr(sel));
            }
            let r = ghostty_formatter_format_alloc(f, null(), &mut bytes, &mut len);
            ghostty_formatter_free(f);
            if r != OK {
                return None;
            }
            if bytes.is_null() || len == 0 {
                return Some(String::new());
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(bytes, len)).into_owned();
            ghostty_free(null(), bytes, len);
            Some(text)
        }
    }
}
