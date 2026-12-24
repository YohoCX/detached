//! Connects an open file editor to a `[[files]]` plugin: marks, colors, problems, environments, runs.

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::plugins::files::{
    ColorKind, MAX_TEXT_BYTES, ProblemLevel, ReadResult, RunResult, Taker,
};
use futures::future::{self, Either};
use futures::pin_mut;
use gpui_kit::{
    AnyElement, App, AppContext, AsyncApp, Context, Entity, IntoElement, Pixels, SharedString,
    Subscription, Task, WeakEntity,
};
use kernel::calls::Scope;
use kernel::ui_state;
use kit::Tone;
use kit::basis::Icon;
use kit::code::{ColorSpan, EditorState, Mark, Notes, ProblemNote, Word, Words};
use kit::controls::{button, icon_button, item, menu, menu_button, select};
use kit::patterns::{Banner, banner};
use kit::tokens;

use super::result::{MarkId, PaneEvent, ResultPane};
use crate::util::base_name;

const READ_DEBOUNCE: Duration = Duration::from_millis(300);
const WAIT_POLL: Duration = Duration::from_millis(500);
/// When to ask a plugin again that was busy.
const LATE: Duration = Duration::from_secs(1);
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(2);
/// Typing on drops the question before it is asked.
const COMPLETE_PAUSE: Duration = Duration::from_millis(60);

#[derive(Clone)]
struct File {
    scope: Scope,
    path: String,
    repo: Option<String>,
}

pub(super) struct PluginFile {
    editor: Entity<EditorState>,
    /// Counts the changes of the text.
    edits: usize,
    file: Option<File>,
    takers: Vec<Taker>,
    chosen: Option<Taker>,
    words: Option<Words>,
    notes: Option<Rc<Notes>>,
    /// `notes` are of the text as it is now.
    fresh: bool,
    failure: Option<String>,
    wants_env: bool,
    environments: std::result::Result<Vec<String>, String>,
    selected_env: Option<String>,
    pane: Entity<ResultPane>,
    show_result: bool,
    split_size: Pixels,
    narrow: bool,
    running: bool,
    takers_task: Task<()>,
    read_task: Task<()>,
    env_task: Task<()>,
    run_task: Task<()>,
    wait_task: Task<()>,
    _pane: Subscription,
}

impl PluginFile {
    pub(super) fn new(editor: Entity<EditorState>, cx: &mut Context<Self>) -> Self {
        let pane = cx.new(|_| ResultPane::new());
        let _pane = cx.subscribe(&pane, |this, _, event, cx| {
            this.cancel_run(cx);
            if matches!(event, PaneEvent::Close) {
                this.show_result = false;
                cx.notify();
            }
        });
        Self {
            editor,
            edits: 0,
            file: None,
            takers: Vec::new(),
            chosen: None,
            words: None,
            notes: None,
            fresh: false,
            failure: None,
            wants_env: false,
            environments: Ok(Vec::new()),
            selected_env: None,
            pane,
            show_result: false,
            split_size: tokens::window::page_least(),
            narrow: false,
            running: false,
            takers_task: Task::ready(()),
            read_task: Task::ready(()),
            env_task: Task::ready(()),
            run_task: Task::ready(()),
            wait_task: Task::ready(()),
            _pane,
        }
    }

    pub(super) fn has_marks(&self) -> bool {
        self.notes.as_ref().is_some_and(|n| !n.marks.is_empty())
    }

    pub(super) fn notes(&self) -> Option<Rc<Notes>> {
        self.notes.clone()
    }

    pub(super) fn words(&self, editable: bool) -> Option<Words> {
        editable.then(|| self.words.clone()).flatten()
    }

    pub(super) fn pane(&self) -> Option<&Entity<ResultPane>> {
        self.show_result.then_some(&self.pane)
    }

    pub(super) fn split_size(&self) -> Pixels {
        self.split_size
    }

    pub(super) fn is_narrow(&self) -> bool {
        self.narrow
    }

    pub(super) fn set_split_size(&mut self, size: Pixels, cx: &mut Context<Self>) {
        self.split_size = size;
        cx.notify();
    }

    pub(super) fn set_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        let narrow = width < tokens::width::page();
        if self.narrow != narrow {
            self.narrow = narrow;
            cx.notify();
        }
    }

    pub(super) fn attach(
        &mut self,
        scope: Scope,
        path: String,
        repo: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(file) = &mut self.file
            && file.scope.id() == scope.id()
            && file.path == path
        {
            file.repo = repo;
            self.read(cx);
            return;
        }
        self.detach(cx);
        let query = scope.plugin_files_takers(cx, path.clone());
        let key = choice_key(&path);
        self.file = Some(File { scope, path, repo });
        self.selected_env = self.remembered_env(cx);
        self.takers_task = cx.spawn(async move |this, cx| {
            let Ok(takers) = query.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let saved: Option<String> = ui_state::get(&key, cx);
                let picked = match &takers[..] {
                    [one] => Some(one),
                    many => many.iter().find(|t| Some(&t.id) == saved.as_ref()),
                };
                let picked = picked.cloned();
                this.takers = takers;
                if let Some(taker) = picked {
                    this.select_taker(taker, cx);
                }
                cx.notify();
            });
        });
    }

    pub(super) fn detach(&mut self, cx: &mut Context<Self>) {
        self.cancel_run(cx);
        self.file = None;
        self.takers.clear();
        self.chosen = None;
        self.words = None;
        self.forget_read();
        self.show_result = false;
        self.takers_task = Task::ready(());
        cx.notify();
    }

    fn forget_read(&mut self) {
        self.notes = None;
        self.fresh = false;
        self.failure = None;
        self.wants_env = false;
        self.environments = Ok(Vec::new());
        self.read_task = Task::ready(());
        self.env_task = Task::ready(());
    }

    pub(super) fn text_changed(&mut self, cx: &mut Context<Self>) {
        self.edits += 1;
        self.fresh = false;
        if self.chosen.is_some() {
            self.read_after(READ_DEBOUNCE, cx);
        }
    }

    fn pick_taker(&mut self, taker: Taker, cx: &mut Context<Self>) {
        if let Some(file) = &self.file {
            ui_state::set(&choice_key(&file.path), &taker.id, cx);
        }
        self.select_taker(taker, cx);
    }

    fn select_taker(&mut self, taker: Taker, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let key = (file.scope.id().clone(), file.path.clone(), taker.id.clone());
        self.cancel_run(cx);
        self.words = Some(make_words(file.scope, taker.id.clone(), file.path));
        self.chosen = Some(taker);
        self.forget_read();
        self.show_result = self.pane.update(cx, |p, cx| p.open(key, cx));
        self.read(cx);
        cx.notify();
    }

    fn read_after(&mut self, time: Duration, cx: &mut Context<Self>) {
        self.read_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |this, cx| this.read(cx));
        });
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let (Some(file), Some(plugin)) = (&self.file, &self.chosen) else {
            return;
        };
        let (path, text) = (file.path.clone(), self.editor.read(cx).text().to_string());
        let query = (file.scope).plugin_file_read(
            cx,
            plugin.id.clone(),
            path,
            text,
            self.selected_env.clone(),
        );
        let edits = self.edits;
        self.read_task = cx.spawn(async move |this, cx| {
            let read = query.await;
            let _ = this.update(cx, |this, cx| this.take_read(read, edits, cx));
        });
    }

    fn take_read(&mut self, read: Result<ReadResult>, edits: usize, cx: &mut Context<Self>) {
        match read {
            Ok(read) => {
                self.failure = None;
                self.notes = Some(Rc::new(notes_of(&read)));
                self.fresh = !read.late && edits == self.edits;
                self.wants_env = read.environments;
                if self.wants_env {
                    self.refresh_envs(cx);
                }
                if read.late {
                    self.read_after(LATE, cx);
                }
            }
            Err(Error::Cancelled) => {}
            Err(error) => self.failure = Some(error.to_string()),
        }
        cx.notify();
    }

    fn refresh_envs(&mut self, cx: &mut Context<Self>) {
        let Some(file) = &self.file else {
            return;
        };
        let query = file.scope.plugin_file_environments(cx, file.path.clone());
        self.env_task = cx.spawn(async move |this, cx| {
            let all = query.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(all) = &all {
                    let picked = this.selected_env.take();
                    let picked = picked.or_else(|| this.remembered_env(cx));
                    this.selected_env = picked.filter(|name| all.contains(name));
                }
                this.environments = all.map_err(|e| e.to_string());
                cx.notify();
            });
        });
    }

    fn env_ui_key(&self) -> Option<String> {
        let file = self.file.as_ref()?;
        let key = file.repo.as_deref().unwrap_or(&file.path);
        Some(file.scope.id().ui_key("plugin.env", &[key]))
    }

    fn remembered_env(&self, cx: &App) -> Option<String> {
        let key = self.env_ui_key()?;
        ui_state::get::<String>(&key, cx).filter(|s| !s.is_empty())
    }

    fn pick_env(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.selected_env = name.clone();
        if let Some(key) = self.env_ui_key() {
            ui_state::set(&key, name.unwrap_or_default(), cx);
        }
        cx.notify();
    }

    pub(super) fn run_at_caret(&mut self, cx: &mut Context<Self>) {
        self.run(None, cx);
    }

    pub(super) fn run_mark(&mut self, line: u32, cx: &mut Context<Self>) {
        let marks = self.notes.as_ref().map_or(&[][..], |notes| &notes.marks);
        if let Some(mark) = MarkId::at(marks, line) {
            self.run(Some(mark), cx);
        }
    }

    /// Runs `mark`, or the one at or above the caret.
    fn run(&mut self, mark: Option<MarkId>, cx: &mut Context<Self>) {
        let (Some(file), Some(plugin)) = (self.file.clone(), self.chosen.clone()) else {
            return;
        };
        self.cancel_run(cx);
        self.running = true;
        self.show_result = true;
        self.pane.update(cx, |p, cx| p.start(mark.clone(), cx));
        self.poll_waiting(file.scope.clone(), plugin.id.clone(), cx);
        let editor = self.editor.read(cx);
        let run = Run {
            file,
            plugin: plugin.id,
            text: editor.text().to_string(),
            caret: editor.cursor_position().line + 1,
            mark,
            environment: self.selected_env.clone(),
            notes: self.notes.clone().filter(|_| self.fresh),
        };
        let pane = self.pane.downgrade();
        self.run_task = cx.spawn(async move |this, cx| {
            let outcome = run.outcome(&pane, cx).await;
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                this.wait_task = Task::ready(());
                this.pane.update(cx, |p, cx| p.finish(outcome, cx));
            });
        });
        cx.notify();
    }

    fn poll_waiting(&mut self, scope: Scope, plugin: String, cx: &mut Context<Self>) {
        let pane = self.pane.downgrade();
        self.wait_task = cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(WAIT_POLL).await;
                let query = cx.update(|cx| scope.plugin_file_waiting(cx, plugin.clone()));
                let waiting = query.await.ok().flatten();
                if pane.update(cx, |p, cx| p.wait(waiting, cx)).is_err() {
                    return;
                }
            }
        });
    }

    fn cancel_run(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.running) {
            self.run_task = Task::ready(());
            self.wait_task = Task::ready(());
            self.pane.update(cx, |p, cx| p.stop(cx));
        }
    }

    /// Asks which plugin opens the file, or says why it cannot be read.
    pub(super) fn bar(plugin: &Entity<Self>, cx: &App) -> Option<Banner> {
        let p = plugin.read(cx);
        if p.chosen.is_some() {
            let error = (p.failure.as_ref()).or_else(|| p.environments.as_ref().err())?;
            return Some(banner("plugin.trouble", error.clone()).tone(Tone::Bad));
        }
        if p.takers.len() < 2 {
            return None;
        }
        let words = "More than one plugin can open this file. Pick one:";
        let bar = banner("plugin.pick", words).tone(Tone::Dim);
        Some(p.takers.iter().fold(bar, |bar, taker| {
            let (plugin, taker) = (plugin.clone(), taker.clone());
            let id = SharedString::from(format!("plugin.pick.{}", taker.id));
            bar.button(button(id, taker.name.clone()).on_click(move |_, _, cx| {
                plugin.update(cx, |p, cx| p.pick_taker(taker.clone(), cx));
            }))
        }))
    }

    /// Header controls: environment select (when wanted) and `Change…` menu (when 2+ takers).
    pub(super) fn head_controls(plugin: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let p = plugin.read(cx);
        let mut out = Vec::new();
        if p.wants_env {
            let envs = p.environments.clone().unwrap_or_default();
            let picked = p.selected_env.as_ref();
            let picked = picked.and_then(|sel| envs.iter().position(|e| e == sel));
            let options = std::iter::once("No environment").chain(envs.iter().map(String::as_str));
            let options: Vec<_> = options.map(str::to_owned).collect();
            let plugin = plugin.clone();
            let sel = select("plugin.env", "Environment", options)
                .picked(picked.map_or(0, |ix| ix + 1))
                .disabled(envs.is_empty())
                .tip(match envs.is_empty() {
                    true => "Add an environment in Settings or http-client.env.json",
                    false => "Environment for requests",
                })
                .on_pick(move |ix, _, cx| {
                    let chosen = ix.checked_sub(1).and_then(|i| envs.get(i).cloned());
                    plugin.update(cx, |p, cx| p.pick_env(chosen, cx));
                });
            out.push(sel.into_any_element());
        }
        if p.takers.len() > 1 {
            let plugin = plugin.clone();
            let more = icon_button("plugin.more", Icon::More, "File options");
            let more = menu_button(more, move |cx| {
                let p = plugin.read(cx);
                let current = p.chosen.as_ref().map(|t| t.id.as_str());
                let sub = p.takers.iter().fold(menu(), |m, taker| {
                    let (plugin, taker) = (plugin.clone(), taker.clone());
                    let id = SharedString::from(format!("plugin.change.{}", taker.id));
                    m.item(
                        item(id, taker.name.clone())
                            .checked(current == Some(taker.id.as_str()))
                            .on_click(move |_, cx| {
                                plugin.update(cx, |p, cx| p.pick_taker(taker.clone(), cx));
                            }),
                    )
                });
                menu().item(item("plugin.change", "Change…").inside(sub))
            });
            out.push(more.into_any_element());
        }
        out
    }

    pub(super) fn min_sizes() -> (Pixels, Pixels) {
        (tokens::files::code_least(), tokens::CONSOLE)
    }
}

struct Run {
    file: File,
    plugin: String,
    text: String,
    caret: u32,
    mark: Option<MarkId>,
    environment: Option<String>,
    /// Of `text`.
    notes: Option<Rc<Notes>>,
}

impl Run {
    async fn outcome(self, pane: &WeakEntity<ResultPane>, cx: &mut AsyncApp) -> Result<RunResult> {
        let (scope, path) = (self.file.scope, self.file.path);
        let environment = self.environment.clone();
        let notes = match self.notes {
            Some(notes) => notes,
            None => loop {
                let (plugin, path, text) = (self.plugin.clone(), path.clone(), self.text.clone());
                let read = cx.update(|cx| {
                    scope.plugin_file_read(cx, plugin, path, text, environment.clone())
                });
                let read = read.await?;
                if !read.late {
                    break Rc::new(notes_of(&read));
                }
                cx.background_executor().timer(LATE).await;
            },
        };
        let above = || {
            let marks = notes.marks.iter().map(|mark| mark.line);
            marks.filter(|line| *line <= self.caret).max()
        };
        let line = match &self.mark {
            Some(mark) => mark.line(&notes.marks),
            None => above(),
        };
        let line = line.ok_or_else(|| Error::Other("There is nothing to run here".into()))?;
        let mark = MarkId::at(&notes.marks, line);
        let _ = pane.update(cx, |p, cx| p.start(mark, cx));
        // Dropped with this task, `_op` stops the run.
        let (_op, run) = cx.update(|cx| {
            scope.plugin_file_run(cx, self.plugin, path, self.text, line, self.environment)
        });
        run.await
    }
}

fn make_words(scope: Scope, plugin: String, path: String) -> Words {
    Rc::new(move |text, line, column, _, cx| {
        if text.len() > MAX_TEXT_BYTES {
            return Task::ready(Vec::new());
        }
        let (scope, plugin, path) = (scope.clone(), plugin.clone(), path.clone());
        cx.spawn(async move |cx| {
            cx.background_executor().timer(COMPLETE_PAUSE).await;
            let query =
                cx.update(|cx| scope.plugin_file_complete(cx, plugin, path, text, line, column));
            let timeout = cx.background_executor().timer(COMPLETE_TIMEOUT);
            pin_mut!(query, timeout);
            let Ok(result) = (match future::select(query, timeout).await {
                Either::Left((res, _)) => res,
                Either::Right(_) => return Vec::new(),
            }) else {
                return Vec::new();
            };
            result
                .items
                .into_iter()
                .map(|item| Word {
                    label: item.label.into(),
                    insert: item.insert.into(),
                    about: item.about.map(Into::into),
                })
                .collect()
        })
    })
}

fn notes_of(read: &ReadResult) -> Notes {
    let marks = read.marks.iter().map(|m| Mark {
        line: m.line,
        title: m.title.clone().into(),
    });
    let colors = read.colors.iter().map(|c| ColorSpan {
        line: c.line,
        start: c.start,
        end: c.end,
        token: token_for(c.kind),
    });
    let problems = read.problems.iter().map(|p| ProblemNote {
        line: p.line,
        chars: p.start.zip(p.end).map(|(start, end)| start..end),
        error: p.level == ProblemLevel::Error,
        message: p.message.clone().into(),
    });
    let mut colors: Vec<_> = colors.collect();
    colors.sort_by_key(|c| (c.line, c.start));
    Notes {
        marks: marks.collect(),
        colors,
        problems: problems.collect(),
    }
}

fn choice_key(path: &str) -> String {
    let p = Path::new(path);
    let tag = p
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_else(|| base_name(path).to_owned());
    format!("plugin.file.{tag}")
}

fn token_for(kind: ColorKind) -> &'static str {
    match kind {
        ColorKind::Keyword => "keyword",
        ColorKind::String => "string",
        ColorKind::Number => "number",
        ColorKind::Comment => "comment",
        ColorKind::Name => "function",
        ColorKind::Variable => "variable",
        ColorKind::Type => "type",
    }
}
