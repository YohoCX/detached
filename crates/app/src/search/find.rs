//! Find in Files: matches stream in grouped by file; Enter or a click opens one at its line.

use std::collections::HashMap;
use std::iter;
use std::time::Duration;

use detached_core::types::FindQuery;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, MouseMoveEvent, ParentElement, Pixels, Point, Render, ScrollStrategy,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, Window, div,
};
use kit::basis::{Icon, tiny};
use kit::controls::{FieldEvent as InputEvent, FieldState as InputState, button, field};
use kit::fmt::count;
use kit::input::{Enter, Escape, MoveDown, MoveUp};
use kit::patterns::{found, found_line, palette};

use super::{Search, scope};
use crate::actions::{self, Registration};
use crate::files;
use crate::util::{base_name, dir_name};
use kernel::blocking::QueryId;
use kernel::calls::{FindMatch, ScopeId};
use kernel::doc::Location;
use kernel::own::{Own, own, owned};
use kernel::workspace::Workspace;

const DEBOUNCE: Duration = Duration::from_millis(150);
const TRUNCATED: &str = "Results truncated at 10,000 matches. Narrow the search.";
/// Match case, Words and Regex: id, label, title.
const TOGGLES: [(&str, &str, &str); 3] = [
    ("find.case", "Cc", "Match case"),
    ("find.word", "W", "Whole words"),
    ("find.regex", ".*", "Regular expression"),
];

struct Hit {
    line: u64,
    text: String,
    ranges: Vec<(u32, u32)>,
}

struct File {
    repo: String,
    path: String,
    hits: Vec<Hit>,
}

/// A file's header or one of its matches, by index into `files` and its `hits`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    File(usize),
    Hit(usize, usize),
}

type Ask = (FindQuery, (ScopeId, Vec<String>, Option<String>));

pub struct Find {
    open: bool,
    /// What had the keyboard before it opened.
    before: Option<FocusHandle>,
    input: Entity<InputState>,
    glob: Entity<InputState>,
    toggles: [bool; 3],
    /// The search running or waiting for the debounce.
    asked: Option<Ask>,
    seq: u64,
    wait: Option<Task<()>>,
    run: Option<(QueryId, Task<()>)>,
    running: bool,
    truncated: bool,
    error: Option<String>,
    /// The rev the rows were found at.
    rev: Option<String>,
    files: Vec<File>,
    /// `repo\0path` to its index in `files`.
    index: HashMap<String, usize>,
    rows: Vec<Row>,
    count: usize,
    /// Holds its height from one search to the next, unless nothing was found.
    tall: bool,
    sel: Option<(usize, usize)>,
    scroll: UniformListScrollHandle,
    /// A move to the same place (content scrolled under a resting pointer) does not select.
    mouse: Option<Point<Pixels>>,
    _subscriptions: Vec<Subscription>,
    _action: Registration,
}

fn show(open: bool, cx: &mut App) {
    own::<Search>(cx).find = open;
}

impl Find {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Text to find"));
        let glob =
            cx.new(|cx| InputState::new(window, cx).placeholder("File mask: *.ts, !*.test.ts"));
        let edit = |this: &mut Self, _, e: &InputEvent, cx: &mut Context<Self>| {
            if let InputEvent::Change = e {
                this.changed(cx);
            }
        };
        let subscriptions = vec![
            cx.observe_global_in::<Own<Search>>(window, Self::opened),
            Workspace::observe(cx, |this, cx| this.changed(cx)),
            cx.subscribe(&input, edit),
            cx.subscribe(&glob, edit),
        ];
        let action = actions::register(cx, "find.inFiles", |_, cx| show(true, cx));
        Find {
            open: false,
            before: None,
            input,
            glob,
            toggles: [false; 3],
            asked: None,
            seq: 0,
            wait: None,
            run: None,
            running: false,
            truncated: false,
            error: None,
            rev: None,
            files: vec![],
            index: HashMap::new(),
            rows: vec![],
            count: 0,
            tall: false,
            sel: None,
            scroll: UniformListScrollHandle::new(),
            mouse: None,
            _subscriptions: subscriptions,
            _action: action,
        }
    }

    /// Opening selects the kept text and searches it again; closing drops the search.
    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = owned::<Search>(cx).is_some_and(|s| s.find);
        if open == self.open {
            if open {
                self.changed(cx);
            }
            return;
        }
        (self.open, self.asked, self.wait) = (open, None, None);
        if open {
            crate::window::sink(window, cx);
            self.before = window.focused(cx);
            self.input.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
            self.changed(cx);
        } else {
            self.start(cx);
            let fields = [&self.input, &self.glob].map(|f| f.focus_handle(cx));
            if let Some(before) = self.before.take()
                && fields.iter().any(|f| f.is_focused(window))
            {
                window.focus(&before, cx);
            }
        }
    }

    /// The chosen repo at its tree ref, or every session repo's working tree.
    fn ask(&self, cx: &App) -> Ask {
        let w = Workspace::get(cx);
        let [case_sensitive, whole_word, regex] = self.toggles;
        let glob = self.glob.read(cx).value().trim().to_string();
        let q = FindQuery {
            text: self.input.read(cx).value().to_string(),
            case_sensitive,
            whole_word,
            regex,
            glob: (!glob.is_empty()).then_some(glob),
        };
        let (repos, rev) = super::source(&scope(cx), cx);
        (q, (w.scope().id().clone(), repos, rev))
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        let ask = self.open.then(|| self.ask(cx));
        if ask.is_none() || ask == self.asked {
            return;
        }
        let scope_changed = self.asked.as_ref().map(|a| &a.1) != ask.as_ref().map(|a| &a.1);
        self.asked = ask;
        if scope_changed {
            self.wait = None;
            self.start(cx);
            return;
        }
        cx.notify();
        self.wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.start(cx)).ok();
        }));
    }

    /// Drops the last search and its rows, then runs `asked` unless its text or repos are empty.
    fn start(&mut self, cx: &mut Context<Self>) {
        (self.wait, self.run, self.running) = (None, None, false);
        self.seq += 1;
        let seq = self.seq;
        (self.truncated, self.error) = (false, None);
        self.files.clear();
        self.index.clear();
        self.rows.clear();
        (self.count, self.sel, self.scroll) = (0, None, UniformListScrollHandle::new());
        cx.notify();
        let Some((q, (scope, repos, rev))) = self.asked.clone() else {
            return;
        };
        if q.text.is_empty() || repos.is_empty() {
            return;
        }
        let Some(scope) = Workspace::get(cx).scope_in(&scope) else {
            return;
        };
        let this = cx.weak_entity();
        let (query, done) = scope.find(cx, repos, rev.clone(), q, move |batch, cx| {
            this.update(cx, |this, cx| {
                if this.seq == seq {
                    this.take(batch, cx);
                }
            })
            .ok();
        });
        let run = cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                if this.seq != seq {
                    return;
                }
                this.running = false;
                match done {
                    Ok(truncated) => this.truncated = truncated,
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        });
        (self.run, self.running, self.rev) = (Some((query, run)), true, rev);
    }

    fn take(&mut self, batch: Vec<FindMatch>, cx: &mut Context<Self>) {
        for FindMatch {
            repo,
            path,
            line,
            text,
            ranges,
        } in batch
        {
            let files = &mut self.files;
            let key = format!("{repo}\0{path}");
            let f = *self.index.entry(key).or_insert_with(|| {
                files.push(File {
                    repo,
                    path,
                    hits: vec![],
                });
                files.len() - 1
            });
            files[f].hits.push(Hit { line, text, ranges });
            self.count += 1;
        }
        self.rows = self
            .files
            .iter()
            .enumerate()
            .flat_map(|(f, file)| {
                iter::once(Row::File(f)).chain((0..file.hits.len()).map(move |h| Row::Hit(f, h)))
            })
            .collect();
        if self.sel.is_none() && !self.files.is_empty() {
            self.sel = Some((0, 0));
        }
        cx.notify();
    }

    fn selected_row(&self) -> Option<usize> {
        let (f, h) = self.sel?;
        self.rows.iter().position(|&r| r == Row::Hit(f, h))
    }

    /// To the next match up or down, past headers; it stops at the ends.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let cur = self.selected_row();
        let hit = |&i: &usize| matches!(self.rows.get(i), Some(Row::Hit(..)));
        let next = match down {
            true => (cur.map_or(0, |s| s + 1)..self.rows.len()).find(hit),
            false => (0..cur.unwrap_or(0)).rev().find(hit),
        };
        if let Some(i) = next
            && let Row::Hit(f, h) = self.rows[i]
        {
            self.sel = Some((f, h));
            self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn choose(&mut self, (f, h): (usize, usize), cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().id();
        if self.wait.is_some()
            || !self
                .asked
                .as_ref()
                .is_some_and(|(_, (asked, _, _))| asked == scope)
        {
            return;
        }
        let Some(file) = self.files.get(f) else {
            return;
        };
        let Some(hit) = file.hits.get(h) else {
            return;
        };
        let loc = Location {
            repo: file.repo.clone(),
            rev: self.rev.clone(),
            path: file.path.clone(),
            line: Some(hit.line as u32),
            doc: None,
        };
        show(false, cx);
        files::open(cx, loc);
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let (f, h) = match self.rows[i] {
            Row::File(f) => {
                let file = &self.files[f];
                let hits = file.hits.len();
                let count = match scope(cx).is_all() {
                    true => format!("{} {hits}", Workspace::get(cx).name_of(&file.repo)),
                    false => hits.to_string(),
                };
                return found(("find.file", i), base_name(&file.path).to_owned(), &[])
                    .lead(Icon::File)
                    .place(dir_name(&file.path).to_owned(), &[])
                    .aside(count)
                    .tip(file.path.clone())
                    .into_any_element();
            }
            Row::Hit(f, h) => (f, h),
        };
        let hit = &self.files[f].hits[h];
        let runs = highlight(&hit.text, &hit.ranges).into_iter();
        let runs = runs.map(|(run, is_hit)| (run.to_owned().into(), is_hit));
        found_line(
            ("find.match", i),
            hit.line,
            runs,
            self.sel == Some((f, h)),
            cx,
        )
        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
            if this.mouse.replace(e.position) != Some(e.position) && this.sel != Some((f, h)) {
                this.sel = Some((f, h));
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, _, cx| this.choose((f, h), cx)))
        .into_any_element()
    }

    fn status(&self) -> String {
        match self.running {
            true => format!("Searching… {}", self.count),
            false if self.count == 0 => String::new(),
            false => format!(
                "{} in {}",
                count(self.count, "match", "matches"),
                count(self.files.len(), "file", "files")
            ),
        }
    }

    fn typed(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }
}

/// `text` without its indentation, in runs that say whether they are a hit. `ranges` are byte
/// ranges, clipped to the indentation's end; one that does not fit the text is skipped.
fn highlight<'a>(text: &'a str, ranges: &[(u32, u32)]) -> Vec<(&'a str, bool)> {
    let mut pos = text.len() - text.trim_start().len();
    let mut out = vec![];
    for &(s, e) in ranges {
        let (from, to) = ((s as usize).max(pos), e as usize);
        let Some(hit) = text.get(from..to).filter(|h| !h.is_empty()) else {
            continue;
        };
        if from > pos {
            out.push((&text[pos..from], false));
        }
        out.push((hit, true));
        pos = to;
    }
    if pos < text.len() {
        out.push((&text[pos..], false));
    }
    out
}

/// Words that a screen reader finds by `id`.
fn said(id: &'static str, words: String) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .aria_label(words.clone())
        .min_w_0()
        .child(tiny(words).faint())
}

impl Render for Find {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div();
        }
        let repo_scope = scope(cx);
        let (repos, revision) = super::source(&repo_scope, cx);
        let this = cx.entity();
        let pick = move |next, window: &mut Window, cx: &mut App| {
            own::<Search>(cx).scope = next;
            this.update(cx, |this, cx| {
                this.typed(window, cx);
                this.changed(cx);
            });
        };
        let picker = crate::repos::repo_menu("find.repo", &repo_scope, true, pick, cx);
        let told = picker.is_some() && revision.is_none();
        let place = (!told).then(|| super::source_label(&repos, revision.as_deref(), cx));
        let toggles = TOGGLES.iter().enumerate().map(|(k, &(id, label, title))| {
            button(id, label)
                .quiet()
                .tip(title)
                .toggles(self.toggles[k])
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggles[k] ^= true;
                    this.typed(window, cx);
                    this.changed(cx);
                }))
        });
        let note = match self.truncated {
            true => Some(TRUNCATED.to_string()),
            false => None,
        };
        let typed = !self.input.read(cx).value().is_empty();
        let query = field("find.text", &self.input, "Text to find");
        let glob = field("find.glob", &self.glob, "File mask");
        if self.count > 0 || !self.running {
            self.tall = self.count > 0;
        }
        let mut face = palette("find", "Find in files", query, |_, cx| show(false, cx))
            .wide()
            .tall(self.tall)
            .under(div().flex_1().min_w_0().child(glob))
            .under(said("find.status", self.status()))
            .hint(self.error.clone().or(note));
        for toggle in toggles {
            face = face.end(toggle);
        }
        if let Some(place) = place {
            face = face.under(said("find.scope", place));
        }
        if let Some(picker) = picker {
            face = face.end(picker);
        }
        let none = self.count == 0 && !self.running && typed;
        let this = cx.weak_entity();
        let face = face.rows(
            "find.list",
            self.rows.len(),
            &self.scroll,
            move |i, _, cx| {
                let row = this.update(cx, |this, cx| {
                    (i < this.rows.len()).then(|| this.row(i, cx))
                });
                div().children(row.ok().flatten())
            },
        );
        let face = match none {
            true => face.none("find.none", "No matches"),
            false => face,
        };
        div()
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                show(false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Enter, _, cx| {
                if this.wait.is_some() {
                    this.start(cx);
                } else if let Some(sel) = this.sel {
                    this.choose(sel, cx);
                }
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.step(false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.step(true, cx);
                cx.stop_propagation();
            }))
            .child(face)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_maps_byte_ranges_to_runs_and_drops_the_indentation() {
        assert_eq!(
            highlight("  let x = y", &[(6, 7)]),
            [("let ", false), ("x", true), (" = y", false)]
        );
        // é is 2 bytes, 😀 is 4.
        assert_eq!(
            highlight("é😀ab", &[(6, 7)]),
            [("é😀", false), ("a", true), ("b", false)]
        );
        assert_eq!(highlight("ab", &[]), [("ab", false)]);
    }

    #[test]
    fn highlight_clips_a_range_in_the_indentation() {
        assert_eq!(
            highlight("    foo", &[(1, 6)]),
            [("fo", true), ("o", false)]
        );
        assert_eq!(highlight("    foo", &[(0, 2)]), [("foo", false)]);
    }

    #[gpui_kit::test]
    fn streaming_hits_in_an_earlier_file_keep_the_selected_match(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use std::collections::BTreeMap;
        use std::sync::Arc;

        use detached_core::git::testutil::Sandbox;
        use gpui_kit::WindowOptions;
        use gpui_kit::test::TestWindowExt;
        use kernel::doc::Doc;
        use kernel::ui_state;

        let Sandbox { dir, state } = Sandbox::new();
        let repo = dir.path().display().to_string();
        cx.executor().allow_parking();
        let (window, find) = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            ui_state::init(dir.path(), cx);
            crate::keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
            crate::appearance::init(cx);
            own::<Search>(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
                cx.new(|cx| Find::new(w, cx))
            })
            .unwrap()
        });
        cx.update(|cx| show(true, cx));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.render_frame(cx))
            .unwrap();
        let hit = |path: &str, line: u64| FindMatch {
            repo: repo.clone(),
            path: path.into(),
            line,
            text: format!("hit {path}:{line}"),
            ranges: vec![(0, 3)],
        };
        find.update(cx, |f, cx| {
            f.take(vec![hit("a.rs", 1), hit("b.rs", 1)], cx);
            f.step(true, cx);
            f.take(vec![hit("a.rs", 2), hit("a.rs", 3)], cx);
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| Workspace::get(cx).shown().cloned()),
            Some(Doc::File(Location {
                repo,
                rev: None,
                path: "b.rs".into(),
                line: Some(1),
                doc: None,
            }))
        );
    }
}
