//! Connects an open file editor to a `[[files]]` plugin: marks, colors, problems, environments, runs.

mod ask;
mod run;
#[cfg(test)]
mod tests;
mod words;

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::plugins::files::{ColorKind, ProblemLevel, ReadResult, RunResult, Taker};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, Entity, EventEmitter, Global,
    IntoElement, Pixels, SharedString, Subscription, Task, Window,
};
use kernel::calls::Scope;
use kernel::plugins::files::Opened;
use kernel::resource::{self, Interest, Known, On, Policy};
use kernel::settings::Settings;
use kernel::ui_state;
use kit::Tone;
use kit::basis::Icon;
use kit::code::{ColorSpan, EditorState, Mark, Notes, ProblemNote, Words};
use kit::controls::{button, icon_button, item, menu, menu_button, select};
use kit::patterns::{Banner, banner};

use self::ask::{Side, under};
use self::run::{Run, above};
use super::form::{Fill, Form};
use super::result::{MarkId, PaneEvent, ResultPane};
use crate::util::base_name;

const READ_DEBOUNCE: Duration = Duration::from_millis(300);
const WAIT_POLL: Duration = Duration::from_millis(500);
/// When to ask a plugin again that was busy.
const LATE: Duration = Duration::from_secs(1);
const MAX_LATE: u8 = 10;

#[derive(Clone)]
struct File {
    scope: Scope,
    path: String,
    repo: Option<String>,
}

impl File {
    fn opened(&self, cx: &App) -> Opened {
        Opened {
            path: self.path.clone(),
            from: ui_state::get(&from_key(&self.scope, &self.path), cx),
        }
    }
}

fn from_key(scope: &Scope, path: &str) -> String {
    scope.id().ui_key("plugin.from", &[path])
}

/// Notified when a private file is opened from another checkout.
#[derive(Default)]
struct OpenedAnew;

impl Global for OpenedAnew {}

/// Keeps from which checkout the private file at `path` is opened, for its environments.
pub(super) fn opens_from(scope: &Scope, path: &str, checkout: &str, cx: &mut App) {
    let key = from_key(scope, path);
    if ui_state::get::<String>(&key, cx).as_deref() != Some(checkout) {
        ui_state::set(&key, checkout, cx);
        cx.set_global(OpenedAnew);
    }
}

pub(super) struct PluginFile {
    editor: Entity<EditorState>,
    /// Counts the changes of the text.
    edits: usize,
    file: Option<File>,
    takers: Vec<Taker>,
    chosen: Option<Taker>,
    words: Option<Words>,
    read: Rc<ReadResult>,
    notes: Option<Rc<Notes>>,
    /// `read` and `notes` are of the text as it is now.
    fresh: bool,
    failure: Option<String>,
    wants_env: bool,
    environments: std::result::Result<Vec<String>, String>,
    selected_env: Option<String>,
    form: Entity<Form>,
    fill: Option<(Entity<Fill>, Subscription)>,
    /// The mark and environment to run once the text is read with what was filled in.
    then: Option<(MarkId, Option<String>)>,
    pane: Entity<ResultPane>,
    side: Side,
    /// The part of the whole that the pane beside the file was dragged to.
    split_size: Option<f32>,
    width: Option<Pixels>,
    running: bool,
    /// What the last run was asked for; others may go before it.
    asked: Option<MarkId>,
    takers_task: Task<()>,
    read_task: Task<()>,
    late_reads: u8,
    envs: Option<Interest<Vec<String>>>,
    run_task: Task<()>,
    wait_task: Task<()>,
    _subs: [Subscription; 4],
}

impl EventEmitter<super::code::EditLine> for PluginFile {}
impl EventEmitter<PaneEvent> for PluginFile {}

impl PluginFile {
    pub(super) fn new(
        editor: Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pane = cx.new(|_| ResultPane::new());
        let form = cx.new(Form::new);
        let _subs = [
            cx.subscribe(&pane, |this, _, event, cx| {
                this.cancel_run(cx);
                cx.emit(*event);
                if matches!(event, PaneEvent::Close) {
                    this.side.open = Some(false);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&form, window, |this, _, event, window, cx| {
                this.asked(event, window, cx);
            }),
            cx.observe_global::<OpenedAnew>(|this, cx| {
                this.selected_env = this.remembered_env(cx);
                this.envs = None;
                this.read(cx);
            }),
            Settings::observe_shown(cx, |this: &mut Self, cx| {
                if let Some(envs) = &this.envs {
                    envs.refresh(cx);
                }
            }),
        ];
        Self {
            editor,
            edits: 0,
            file: None,
            takers: Vec::new(),
            chosen: None,
            words: None,
            read: Rc::default(),
            notes: None,
            fresh: false,
            failure: None,
            wants_env: false,
            environments: Ok(Vec::new()),
            selected_env: None,
            form,
            fill: None,
            then: None,
            pane,
            side: Side::default(),
            split_size: None,
            width: None,
            running: false,
            asked: None,
            takers_task: Task::ready(()),
            read_task: Task::ready(()),
            late_reads: 0,
            envs: None,
            run_task: Task::ready(()),
            wait_task: Task::ready(()),
            _subs,
        }
    }

    pub(super) fn has_marks(&self) -> bool {
        self.notes.as_ref().is_some_and(|n| !n.marks.is_empty())
    }

    pub(super) fn notes(&self) -> Option<Rc<Notes>> {
        self.notes.clone()
    }

    fn marks(&self) -> Vec<Mark> {
        marks_of(&self.read)
    }

    pub(super) fn words(&self, editable: bool) -> Option<Words> {
        editable.then(|| self.words.clone()).flatten()
    }

    /// The file as cards, when its plugin gives it so.
    pub(super) fn form(&self, cx: &App) -> Option<&Entity<Form>> {
        self.form.read(cx).has_cards().then_some(&self.form)
    }

    fn set_split_size(&mut self, size: Option<f32>, cx: &mut Context<Self>) {
        self.split_size = size;
        cx.notify();
    }

    fn set_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if self.width.replace(width) != Some(width) {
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
            self.late_reads = 0;
            self.read(cx);
            return;
        }
        self.detach(cx);
        let query = scope.plugin_files_takers(cx, path.clone());
        let key = choice_key(&path);
        let attached = (scope.id().clone(), path.clone());
        self.file = Some(File { scope, path, repo });
        self.selected_env = self.remembered_env(cx);
        self.takers_task = cx.spawn(async move |this, cx| {
            let Ok(takers) = query.await else {
                let _ = this.update(cx, |this, cx| {
                    if this
                        .file
                        .as_ref()
                        .is_some_and(|f| f.scope.id() == &attached.0 && f.path == attached.1)
                    {
                        this.file = None;
                        cx.notify();
                    }
                });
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
        self.forget_read(cx);
        self.side = Side::default();
        self.takers_task = Task::ready(());
        cx.notify();
    }

    fn forget_read(&mut self, cx: &mut Context<Self>) {
        self.form.update(cx, |form, cx| form.clear(cx));
        self.notes = None;
        self.read = Rc::default();
        self.fill = None;
        self.then = None;
        self.fresh = false;
        self.failure = None;
        self.wants_env = false;
        self.environments = Ok(Vec::new());
        self.read_task = Task::ready(());
        self.late_reads = 0;
        self.envs = None;
    }

    pub(super) fn text_changed(&mut self, cx: &mut Context<Self>) {
        self.edits += 1;
        self.fresh = false;
        self.then = None;
        self.late_reads = 0;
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
        self.words = Some(words::make_words(file, taker.id.clone()));
        self.chosen = Some(taker);
        self.forget_read(cx);
        let has_result = self.pane.update(cx, |p, cx| p.open(key, cx));
        self.side = Side {
            open: None,
            shows_result: has_result,
        };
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
        let (opened, text) = (file.opened(cx), self.editor.read(cx).text().to_string());
        let query = (file.scope).plugin_file_read(
            cx,
            plugin.id.clone(),
            opened,
            text,
            self.selected_env.clone(),
        );
        self.fresh = false;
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
                if self.wants_env && self.envs.is_none() {
                    self.watch_envs(cx);
                }
                if read.late {
                    if self.late_reads < MAX_LATE {
                        self.late_reads += 1;
                        self.read_after(LATE, cx);
                    }
                } else {
                    self.late_reads = 0;
                }
                self.show_read(Rc::new(read), cx);
            }
            Err(Error::Cancelled) => {}
            Err(error) => {
                self.then = None;
                self.failure = Some(error.to_string());
            }
        }
        cx.notify();
    }

    pub(super) fn refresh_envs(&self, cx: &mut App) {
        if let Some(envs) = &self.envs {
            envs.refresh(cx);
        }
    }

    fn watch_envs(&mut self, cx: &mut Context<Self>) {
        let Some(file) = &self.file else {
            return;
        };
        let opened = file.opened(cx);
        let key = format!("plugin.envs\0{}\0{:?}", opened.path, opened.from);
        let on = env_inputs(file, cx);
        let res = resource::named_for_view(
            cx,
            file.scope.clone(),
            key,
            Policy {
                fresh_for: None,
                poll: None,
            },
            on,
            move |scope, cx| scope.plugin_file_environments(cx, opened.clone()),
        );
        self.envs = Some(Interest::observe_view(res, true, Self::envs_landed, cx));
        self.envs_landed(cx);
    }

    fn envs_landed(&mut self, cx: &mut Context<Self>) {
        let Some(res) = self.envs.as_ref().map(|e| e.read(cx)) else {
            return;
        };
        if res.loading() {
            return;
        }
        let all = match (&res.value, &res.error) {
            (Some(all), None) => Ok(all.clone()),
            (_, Some(err)) => Err(err.clone()),
            (None, None) => return,
        };
        if let Ok(all) = &all {
            let before = self.selected_env.clone();
            let picked = before.clone().or_else(|| self.remembered_env(cx));
            self.selected_env = picked.filter(|name| all.contains(name));
            if self.selected_env != before {
                self.read(cx);
            }
        }
        self.environments = all;
        self.show_environments(cx);
        cx.notify();
    }

    /// Where the environment picked for the file is kept, then where earlier versions had it: with
    /// the slashes of git, and a private file by its own path.
    fn env_keys(&self, cx: &App) -> Option<[String; 3]> {
        let file = self.file.as_ref()?;
        let from = file.opened(cx).from;
        let of = from.as_ref().or(file.repo.as_ref()).unwrap_or(&file.path);
        let keys = [of, &of.replace('\\', "/"), &file.path];
        Some(keys.map(|of| file.scope.id().ui_key("plugin.env", &[of])))
    }

    fn remembered_env(&self, cx: &App) -> Option<String> {
        let mut keys = self.env_keys(cx)?.into_iter();
        keys.find_map(|key| ui_state::get::<String>(&key, cx))
            .filter(|s| !s.is_empty())
    }

    fn pick_env(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.selected_env = name.clone();
        self.then = None;
        self.late_reads = 0;
        if let Some([key, ..]) = self.env_keys(cx) {
            ui_state::set(&key, name.unwrap_or_default(), cx);
        }
        self.show_environments(cx);
        self.read(cx);
        cx.notify();
    }

    /// Runs the card the keyboard is at when the form is in sight, or the mark over the caret.
    pub(super) fn run_here(&mut self, reads: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (line, by) = match self.form(cx).filter(|_| reads) {
            Some(form) => (form.read(cx).line(), form.read(cx).place()),
            None => {
                self.side.open = Some(true);
                let caret = self.editor.read(cx).cursor_position().line + 1;
                let line = above(&self.marks(), caret).filter(|_| self.fresh);
                (line, under(window.mouse_position()))
            }
        };
        match line {
            Some(line) => self.run_line(line, by, window, cx),
            None => self.run(None, Some((by, window.window_handle())), cx),
        }
    }

    pub(super) fn run_mark(&mut self, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.side.open = Some(true);
        self.run_line(line, under(window.mouse_position()), window, cx);
    }

    fn run_known(&mut self, line: u32, cx: &mut Context<Self>) {
        if let Some(mark) = MarkId::at(&self.marks(), line) {
            self.run(Some(mark), None, cx);
        }
    }

    pub(super) fn is_running(&self) -> bool {
        self.running
    }

    /// Runs `mark`, or the one at or above the caret. One that runs goes on: what it sends is not
    /// sent twice. `asks` is where to ask for what the text lacks once it is read.
    fn run(
        &mut self,
        mark: Option<MarkId>,
        asks: Option<(Bounds<Pixels>, AnyWindowHandle)>,
        cx: &mut Context<Self>,
    ) {
        let (Some(file), Some(plugin)) = (self.file.clone(), self.chosen.clone()) else {
            return;
        };
        if self.running && self.asked == mark {
            return;
        }
        self.pane.update(cx, |p, _| p.keep_stopped());
        self.cancel_run(cx);
        self.running = true;
        self.asked = mark.clone();
        self.side.shows_result = true;
        let env = self.wants_env.then(|| self.selected_env.clone()).flatten();
        self.pane.update(cx, |p, cx| p.start(mark.clone(), env, cx));
        self.poll_waiting(file.scope.clone(), plugin.id.clone(), cx);
        let editor = self.editor.read(cx);
        let run = Run {
            file,
            plugin: plugin.id,
            text: editor.text().to_string(),
            caret: editor.cursor_position().line + 1,
            mark,
            environment: self.selected_env.clone(),
            read: self.fresh.then(|| self.read.clone()),
            asks,
        };
        let pane = self.pane.downgrade();
        self.run_task = cx.spawn(async move |this, cx| {
            let outcome = run.outcome(&this, &pane, cx).await;
            let _ = this.update(cx, |this, cx| this.finish(outcome, cx));
        });
        cx.notify();
    }

    fn finish(&mut self, outcome: Result<RunResult>, cx: &mut Context<Self>) {
        self.running = false;
        self.wait_task = Task::ready(());
        if matches!(&outcome, Err(error) if !matches!(error, Error::Cancelled)) {
            self.side.open = Some(true);
        }
        self.pane.update(cx, |p, cx| p.finish(outcome, cx));
        self.form.update(cx, |form, cx| form.rest(cx));
        self.show_last(cx);
        if self.form(cx).is_some() {
            // It may have made variables.
            self.read(cx);
        }
        cx.notify();
    }

    fn poll_waiting(&mut self, scope: Scope, plugin: String, cx: &mut Context<Self>) {
        let pane = self.pane.downgrade();
        let form = self.form.downgrade();
        self.wait_task = cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(WAIT_POLL).await;
                let query = cx.update(|cx| scope.plugin_file_waiting(cx, plugin.clone()));
                let waiting = query.await.ok().flatten();
                let keep = pane.update(cx, |p, cx| p.wait(waiting.clone(), cx)).is_ok();
                let _ = form.update(cx, |f, cx| f.wait(waiting, cx));
                if !keep {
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
            self.form.update(cx, |form, cx| form.rest(cx));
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
            let reading = p
                .envs
                .as_ref()
                .is_some_and(|e| matches!(e.read(cx).known(), Known::Reading));
            let tip: SharedString = match &p.environments {
                Err(err) => err.clone().into(),
                Ok(all) if all.is_empty() && reading => "Reading environments…".into(),
                Ok(all) if all.is_empty() => {
                    "Add an environment in Settings or http-client.env.json".into()
                }
                Ok(_) => "Environment for requests".into(),
            };
            let picked = p.selected_env.as_ref();
            let picked = picked.and_then(|sel| envs.iter().position(|e| e == sel));
            let options = std::iter::once("No environment").chain(envs.iter().map(String::as_str));
            let options: Vec<_> = options.map(str::to_owned).collect();
            let plugin = plugin.clone();
            let sel = select("plugin.env", "Environment", options)
                .picked(picked.map_or(0, |ix| ix + 1))
                .disabled(envs.is_empty())
                .tip(tip)
                .on_pick(move |ix, _, cx| {
                    let chosen = ix.checked_sub(1).and_then(|i| envs.get(i).cloned());
                    plugin.update(cx, |p, cx| p.pick_env(chosen, cx));
                });
            out.push(sel.into_any_element());
        }
        out.extend(Self::side_button(plugin, cx).map(IntoElement::into_any_element));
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
}

fn env_inputs(file: &File, cx: &App) -> Vec<On> {
    let from = file.opened(cx).from;
    let base = match &from {
        Some(dir) => Some(Path::new(dir.as_str())),
        None => Path::new(&file.path).parent(),
    };
    let Some(mut cur) = base else {
        return vec![];
    };
    let root = file.repo.as_deref().map(Path::new);
    let mut out = vec![On::Environments];
    loop {
        for name in ["http-client.env.json", "http-client.private.env.json"] {
            out.push(On::File(cur.join(name).to_string_lossy().into_owned()));
        }
        if root.is_none_or(|root| cur == root || !cur.starts_with(root)) {
            break;
        }
        match cur.parent() {
            Some(parent) => cur = parent,
            None => break,
        }
    }
    out
}

fn marks_of(read: &ReadResult) -> Vec<Mark> {
    let marks = read.marks.iter().map(|m| Mark {
        line: m.line,
        title: m.title.clone().into(),
    });
    marks.collect()
}

fn notes_of(read: &ReadResult) -> Notes {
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
        marks: marks_of(read),
        colors,
        problems: problems.collect(),
    }
}

fn choice_key(path: &str) -> String {
    let name = base_name(path);
    let tag = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_else(|| name.to_owned());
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
