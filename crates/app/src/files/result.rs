//! The pane with what a mark of a file gave, and each mark's last result until the app ends.

use std::collections::HashMap;
use std::rc::Rc;

use detached_core::error::{Error, Result};
use detached_core::plugins::files::{Part, PartKind, RunResult, RunState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, Global, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div,
};
use kernel::calls::ScopeId;
use kit::basis::{Icon, column, row, small, spinner_in};
use kit::code::{EditorState, Mark, code};
use kit::controls::{button, copy, dot, icon_button, select, tip};
use kit::markdown::{Markdown, Options};
use kit::patterns::{banner, col, empty, tab, table, tabs};
use kit::tokens::{ICON_SMALL, height, radius, space};
use kit::{TestSupportExt, Tone};

use super::tabs_in;

pub(super) const WAITING: &str = "Waiting for the owner";

pub(super) fn waiting_words(question: &str) -> String {
    format!("{WAITING}: {question}")
}

/// A mark by its title and its number among those with the same title: lines move with each edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MarkId {
    title: SharedString,
    nth: usize,
}

impl MarkId {
    pub(super) fn at(marks: &[Mark], line: u32) -> Option<Self> {
        let ix = marks.iter().position(|mark| mark.line == line)?;
        let title = marks[ix].title.clone();
        let nth = marks[..ix].iter().filter(|m| m.title == title).count();
        Some(Self { title, nth })
    }

    pub(super) fn line(&self, marks: &[Mark]) -> Option<u32> {
        let mut same = marks.iter().filter(|mark| mark.title == self.title);
        same.nth(self.nth).map(|mark| mark.line)
    }

    fn label(&self) -> SharedString {
        match self.nth {
            0 => self.title.clone(),
            n => format!("{} ({})", self.title, n + 1).into(),
        }
    }
}

/// A file read by one plugin.
pub(super) type FileKey = (ScopeId, String, String);

/// What the last run of a mark came to.
pub(super) struct Last {
    pub tone: Tone,
    pub word: &'static str,
    pub title: SharedString,
}

impl Last {
    fn of(state: RunState, title: &str, environment: Option<&str>) -> Self {
        let (tone, word) = match state {
            RunState::Good => (Tone::Good, "Good"),
            RunState::Warns => (Tone::Waits, "Warning"),
            RunState::Bad => (Tone::Bad, "Failed"),
        };
        let title = if title.is_empty() { word } else { title };
        let title = match environment.filter(|env| !env.is_empty()) {
            Some(env) => format!("{title} in {env}"),
            None => title.to_owned(),
        };
        Self {
            tone,
            word,
            title: title.into(),
        }
    }
}

struct Kept {
    mark: MarkId,
    environment: Option<String>,
    result: Rc<RunResult>,
}

/// The last one is the latest.
#[derive(Default)]
struct Results(HashMap<FileKey, Vec<Kept>>);

impl Global for Results {}

fn doc_path(doc: &kernel::doc::Doc) -> Option<String> {
    match doc {
        kernel::doc::Doc::File(loc) if loc.rev.is_none() => {
            Some(crate::util::checkout_path(&loc.repo, &loc.path))
        }
        kernel::doc::Doc::Loose(path) => Some(path.clone()),
        _ => None,
    }
}

/// Drops cached run results for `path` once no open tab shows it in `scope`.
pub(super) fn forget_file(scope: &ScopeId, path: &str, cx: &mut App) {
    let still_open = tabs_in(scope, cx).into_iter().any(|tab| {
        let tab = tab.read(cx);
        !tab.archived() && doc_path(&tab.doc).as_deref() == Some(path)
    });
    if !still_open {
        cx.default_global::<Results>()
            .0
            .retain(|(s, p, _), _| s != scope || p != path);
    }
}

/// Drops all cached run results belonging to `scope`.
pub(super) fn forget_workspace(scope: &ScopeId, cx: &mut App) {
    cx.default_global::<Results>()
        .0
        .retain(|(s, _, _), _| s != scope);
}

#[derive(Clone, Copy)]
pub(super) enum PaneEvent {
    Cancel,
    Close,
}

enum Now {
    Still,
    /// Another one may be shown meanwhile.
    Runs {
        mark: Option<MarkId>,
        environment: Option<String>,
        waiting: Option<String>,
    },
    Failed(SharedString),
}

struct Shown {
    state: RunState,
    title: SharedString,
    environment: Option<String>,
    parts: Vec<ShownPart>,
}

struct ShownPart {
    title: SharedString,
    kind: PartKind,
    /// What `Copy` takes.
    text: SharedString,
    columns: Vec<SharedString>,
    rows: Rc<Vec<Vec<SharedString>>>,
    note: Option<SharedString>,
    view: Option<View>,
}

enum View {
    Code(Entity<EditorState>),
    Markdown(Entity<Markdown>),
}

impl Shown {
    fn of(kept: &Kept) -> Self {
        let result = &kept.result;
        let parts = result.parts.iter().enumerate();
        Self {
            state: result.state,
            title: result.title.clone().into(),
            environment: kept.environment.clone(),
            parts: parts
                .map(|(ix, part)| ShownPart {
                    title: match part.title.as_str() {
                        "" => format!("Part {}", ix + 1).into(),
                        title => title.to_owned().into(),
                    },
                    kind: part.kind,
                    text: copy_text(part).into(),
                    columns: part.columns.iter().cloned().map(Into::into).collect(),
                    rows: Rc::new(
                        (part.rows.iter())
                            .map(|row| row.iter().cloned().map(Into::into).collect())
                            .collect(),
                    ),
                    note: (part.truncated.clone())
                        .or_else(|| result.truncated.clone())
                        .map(Into::into),
                    view: None,
                })
                .collect(),
        }
    }
}

pub(super) struct ResultPane {
    file: Option<FileKey>,
    mark: Option<MarkId>,
    now: Now,
    shown: Option<Shown>,
    part: usize,
    /// The marks whose last run gave way to another.
    stopped: Vec<MarkId>,
}

impl EventEmitter<PaneEvent> for ResultPane {}

impl ResultPane {
    pub(super) fn new() -> Self {
        Self {
            file: None,
            mark: None,
            now: Now::Still,
            shown: None,
            part: 0,
            stopped: vec![],
        }
    }

    pub(super) fn keep_stopped(&mut self) {
        if let Now::Runs { mark, .. } = &self.now {
            self.stopped.extend(mark.clone());
        }
    }

    /// Whether the one shown is the one that runs.
    fn runs_here(&self) -> bool {
        matches!(&self.now, Now::Runs { mark, .. } if *mark == self.mark)
    }

    /// Shows the latest result of `file`, if there is one.
    pub(super) fn open(&mut self, file: FileKey, cx: &mut Context<Self>) -> bool {
        self.file = Some(file);
        self.stopped.clear();
        self.now = Now::Still;
        let latest = self.results(cx).last().map(|kept| kept.mark.clone());
        self.show(latest, cx);
        self.shown.is_some()
    }

    pub(super) fn start(
        &mut self,
        mark: Option<MarkId>,
        environment: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let follows = !matches!(self.now, Now::Runs { .. }) || self.runs_here();
        self.now = Now::Runs {
            mark: mark.clone(),
            environment,
            waiting: None,
        };
        self.stopped.retain(|m| Some(m) != mark.as_ref());
        if follows {
            self.show(mark, cx);
        }
    }

    pub(super) fn wait(&mut self, question: Option<String>, cx: &mut Context<Self>) {
        if let Now::Runs { waiting, .. } = &mut self.now
            && *waiting != question
        {
            *waiting = question;
            cx.notify();
        }
    }

    pub(super) fn stop(&mut self, cx: &mut Context<Self>) {
        self.now = Now::Still;
        cx.notify();
    }

    /// Keeps the result of the one that runs.
    pub(super) fn keep(&mut self, result: RunResult, cx: &mut Context<Self>) {
        if let (
            Some(file),
            Now::Runs {
                mark: Some(mark),
                environment,
                ..
            },
        ) = (&self.file, &self.now)
        {
            let all = &mut cx.default_global::<Results>().0;
            let all = all.entry(file.clone()).or_default();
            all.retain(|other| other.mark != *mark);
            all.push(Kept {
                mark: mark.clone(),
                environment: environment.clone(),
                result: Rc::new(result),
            });
        }
        if self.runs_here() {
            self.show(self.mark.clone(), cx);
        }
    }

    pub(super) fn finish(&mut self, outcome: Result<RunResult>, cx: &mut Context<Self>) {
        match outcome {
            Ok(result) => {
                self.keep(result, cx);
                self.stop(cx);
            }
            Err(Error::Cancelled) => self.stop(cx),
            Err(error) => {
                if let Now::Runs { mark, .. } = &self.now {
                    self.mark = mark.clone();
                }
                self.now = Now::Failed(error.to_string().into());
                self.shown = None;
                cx.notify();
            }
        }
    }

    fn results<'a>(&self, cx: &'a App) -> &'a [Kept] {
        let all = cx.try_global::<Results>();
        all.zip(self.file.as_ref())
            .and_then(|(all, file)| all.0.get(file))
            .map_or(&[], Vec::as_slice)
    }

    /// The last result of each of `marks` that ran, by its line.
    pub(super) fn last(&self, marks: &[Mark], cx: &App) -> HashMap<u32, Last> {
        let ran = self.results(cx).iter();
        ran.filter_map(|kept| {
            let line = kept.mark.line(marks)?;
            let env = kept.environment.as_deref();
            let last = Last::of(kept.result.state, &kept.result.title, env);
            Some((line, last))
        })
        .collect()
    }

    pub(super) fn pick(&mut self, mark: Option<MarkId>, cx: &mut Context<Self>) {
        if !matches!(self.now, Now::Runs { .. }) {
            self.now = Now::Still;
        }
        self.show(mark, cx);
    }

    fn show(&mut self, mark: Option<MarkId>, cx: &mut Context<Self>) {
        let mut results = self.results(cx).iter();
        let kept = results.find(|other| Some(&other.mark) == mark.as_ref());
        self.shown = kept.map(Shown::of);
        if mark.as_ref().is_some_and(|m| self.stopped.contains(m)) {
            self.shown = None;
        }
        self.mark = mark;
        self.part = 0;
        cx.notify();
    }

    fn head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let runs = self.runs_here();
        let running = match &self.now {
            Now::Runs { mark, .. } => mark.as_ref(),
            _ => None,
        };
        let (title, state) = self.state(cx);
        let mut marks: Vec<_> = self.results(cx).iter().map(|k| k.mark.clone()).collect();
        for mark in self.stopped.iter().chain(running).chain(&self.mark) {
            if !marks.contains(mark) {
                marks.push(mark.clone());
            }
        }
        let picked = marks.iter().position(|m| Some(m) == self.mark.as_ref());
        let labels: Vec<_> = marks.iter().map(MarkId::label).collect();
        let pane = cx.entity();
        let of = (!marks.is_empty()).then(|| {
            select("plugin.result.mark", "Result of", labels)
                .picked(picked)
                .disabled(marks.len() < 2)
                .on_pick(move |ix, _, cx| {
                    let mark = marks.get(ix).cloned();
                    pane.update(cx, |p, cx| p.pick(mark, cx));
                })
        });
        let cancel = runs.then(|| {
            button("plugin.result.cancel", "Cancel")
                .quiet()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Cancel)))
        });
        let copied = self
            .shown
            .as_ref()
            .and_then(|shown| shown.parts.get(self.part));
        let copy = copied.map(|part| copy("plugin.result.copy", "Copy", part.text.clone()));
        let close = icon_button("plugin.result.close", Icon::Close, "Close result")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Close)));
        row()
            .id("plugin.result.head")
            .test_support()
            .flex_none()
            .w_full()
            .min_w_0()
            .min_h(height::control())
            .gap(space::SM)
            .px(space::SM)
            .child(state)
            .child(
                div()
                    .id("plugin.result.title")
                    .test_support()
                    .aria_label(title.clone())
                    .tooltip(tip(title.clone()))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(small(title).strong()),
            )
            .children(of)
            .children(cancel)
            .children(copy)
            .child(close)
    }

    fn state(&self, cx: &App) -> (SharedString, AnyElement) {
        let spins = |title: &'static str, tone: Tone| {
            let spinner = spinner_in(ICON_SMALL, tone.color(cx));
            (title.into(), spinner.into_any_element())
        };
        let done = |title: SharedString, tone, word| (title, dot(tone, word).into_any_element());
        match (&self.now, &self.shown) {
            (Now::Runs { waiting, .. }, _) if self.runs_here() => match waiting {
                Some(_) => spins(WAITING, Tone::Waits),
                None => spins("Running…", Tone::Runs),
            },
            (Now::Failed(_), _) => done("Failed".into(), Tone::Bad, "Failed"),
            (_, None) if self.mark.iter().any(|m| self.stopped.contains(m)) => {
                done("Stopped".into(), Tone::Dim, "Stopped")
            }
            (_, None) => ("Result".into(), div().into_any_element()),
            (_, Some(shown)) => {
                let last = Last::of(shown.state, &shown.title, shown.environment.as_deref());
                done(last.title, last.tone, last.word)
            }
        }
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let place = div().flex_1().min_w_0().min_h_0();
        let picked = self.part;
        let runs = self.runs_here();
        let Some(shown) = &mut self.shown else {
            return place
                .children(runs.then(|| empty("Running…")))
                .into_any_element();
        };
        let strip = (shown.parts.len() > 1).then(|| {
            let items = shown.parts.iter().enumerate().map(|(ix, part)| {
                let id = SharedString::from(format!("plugin.result.tab.{ix}"));
                tab(id, part.title.clone())
            });
            let pane = cx.entity();
            tabs("plugin.result.tabs", items)
                .picked(picked)
                .on_pick(move |ix, _, cx| {
                    pane.update(cx, |p, cx| {
                        p.part = ix;
                        cx.notify();
                    });
                })
        });
        let Some(part) = shown.parts.get_mut(picked) else {
            return place.child(empty("No output")).into_any_element();
        };
        let note = part.note.clone();
        let note = note.map(|note| div().px(space::SM).child(small(note).dim()));
        column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap(space::XS)
            .children(strip)
            .children(note)
            .child(
                place.child(
                    div()
                        .id(SharedString::from(format!("plugin.result.part.{picked}")))
                        .test_support()
                        .size_full()
                        .min_h_0()
                        .rounded(radius::ROW)
                        .overflow_hidden()
                        .child(render_part(picked, part, window, cx)),
                ),
            )
            .into_any_element()
    }
}

impl Render for ResultPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = match &self.now {
            Now::Runs {
                waiting: Some(question),
                ..
            } if self.runs_here() => {
                Some(banner("plugin.result.waiting", waiting_words(question)).tone(Tone::Waits))
            }
            Now::Failed(error) => {
                Some(banner("plugin.result.error", error.clone()).tone(Tone::Bad))
            }
            _ => None,
        };
        column()
            .id("plugin.result")
            .test_support()
            .size_full()
            .min_w_0()
            .min_h_0()
            .gap(space::XS)
            .p(space::XS)
            .child(self.head(cx))
            .children(bar)
            .child(self.body(window, cx))
    }
}

fn render_part(ix: usize, part: &mut ShownPart, window: &mut Window, cx: &mut App) -> AnyElement {
    if part.kind == PartKind::Table {
        let columns: Vec<_> = part.columns.iter().map(|name| col(name.clone())).collect();
        let rows = part.rows.clone();
        let id = SharedString::from(format!("plugin.result.table.{ix}"));
        let draw = move |row: usize, _: &mut Window, _: &mut App| {
            let cells = rows.get(row).into_iter().flatten().enumerate();
            cells
                .map(|(n, cell)| {
                    let id = SharedString::from(format!("plugin.result.cell.{ix}.{row}.{n}"));
                    let mut place = div()
                        .id(id)
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .child(small(cell.clone()));
                    if !cell.is_empty() {
                        place = place.tooltip(tip(cell.clone()));
                    }
                    place.into_any_element()
                })
                .collect()
        };
        return table(id, part.title.clone(), columns, part.rows.len(), draw).into_any_element();
    }
    let text = &part.text;
    let view = part.view.get_or_insert_with(|| match part.kind {
        PartKind::Markdown => {
            View::Markdown(cx.new(|cx| Markdown::new(text.to_string(), Options::default(), cx)))
        }
        kind => View::Code(cx.new(|cx| {
            let state = EditorState::new(window, cx);
            let state = match kind {
                PartKind::Json => state.language("json"),
                _ => state,
            };
            state.default_value(text.clone())
        })),
    });
    match view {
        View::Code(editor) => code("Result", editor).into_any_element(),
        View::Markdown(markdown) => markdown.clone().into_any_element(),
    }
}

fn copy_text(part: &Part) -> String {
    if part.kind != PartKind::Table {
        return part.text.clone().unwrap_or_default();
    }
    let head = (!part.columns.is_empty()).then_some(&part.columns);
    let lines = head.into_iter().chain(&part.rows);
    let lines: Vec<_> = lines.map(|row| row.join("\t")).collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_found_after_the_lines_move() {
        let marks = |all: &[(u32, &'static str)]| -> Vec<Mark> {
            let mark = |&(line, title): &(u32, &'static str)| Mark {
                line,
                title: title.into(),
            };
            all.iter().map(mark).collect()
        };
        let before = marks(&[(1, "GET a"), (3, "GET b"), (5, "GET a")]);
        let after = marks(&[(2, "GET a"), (9, "GET a")]);
        let find = |line| MarkId::at(&before, line).unwrap().line(&after);
        assert_eq!([find(1), find(3), find(5)], [Some(2), None, Some(9)]);
        assert_eq!(MarkId::at(&before, 5).unwrap().label(), "GET a (2)");
        assert_eq!(MarkId::at(&before, 2), None);
    }

    #[test]
    fn last_includes_the_environment_when_present() {
        let title = |t, e| Last::of(RunState::Good, t, e).title;
        assert_eq!(title("200 OK", Some("dev")), "200 OK in dev");
        assert_eq!(title("", Some("dev")), "Good in dev");
        assert_eq!(title("200 OK", None), "200 OK");
        assert_eq!(title("200 OK", Some("")), "200 OK");
    }

    #[gpui_kit::test]
    fn table_result_cells_show_their_full_text_in_a_tip(cx: &mut gpui_kit::TestAppContext) {
        use std::time::Duration;

        use gpui_kit::base::test_support::texts;
        use gpui_kit::test::TestWindowExt;
        use gpui_kit::{VisualTestContext, WindowOptions};

        let long = "expected status 200 OK but received 503 Service Unavailable from upstream";
        let window = cx.update(|cx| {
            gpui_kit::init(cx);
            kit::init(cx);
            let pane = cx.new(|cx| {
                let mut pane = ResultPane::new();
                let key = (
                    ScopeId::local("ws".into()),
                    "api.http".into(),
                    "http".into(),
                );
                let mark = MarkId {
                    title: "GET api".into(),
                    nth: 0,
                };
                pane.open(key, cx);
                pane.start(Some(mark), None, cx);
                pane.finish(
                    Ok(RunResult {
                        title: "503".into(),
                        state: RunState::Bad,
                        parts: vec![Part {
                            title: "Tests".into(),
                            kind: PartKind::Table,
                            text: None,
                            columns: vec!["Test".into(), "Details".into()],
                            rows: vec![vec!["status".into(), long.into()]],
                            truncated: None,
                        }],
                        truncated: None,
                    }),
                    cx,
                );
                pane
            });
            let opts = WindowOptions::default();
            gpui_kit::open_window(opts, cx, |_, _| pane).unwrap().0
        });
        let mut vcx = VisualTestContext::from_window(window, cx);
        // activation resets the pointer to (0, 0), so finish it before hovering
        vcx.update(|w, _| w.activate_window());
        vcx.run_until_parked();
        vcx.update(|w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
        });
        let count = |vcx: &mut VisualTestContext| {
            vcx.update(|w, _| {
                texts(w)
                    .into_iter()
                    .filter(|t| t.visible() && t.text() == long)
                    .count()
            })
        };
        assert_eq!(count(&mut vcx), 1);
        vcx.update(|w, cx| w.hover("plugin.result.cell.0.0.1", cx));
        vcx.run_until_parked();
        vcx.executor().advance_clock(Duration::from_secs(1));
        vcx.run_until_parked();
        vcx.update(|w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
        });
        assert_eq!(count(&mut vcx), 2);
    }
}
