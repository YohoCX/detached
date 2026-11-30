//! Terminal emulator and input for one PTY.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use detached_core::os;
use detached_core::proc::Spec;
use detached_core::proc::pty::{CommandBuilder, PtySize};
use futures::channel::{mpsc, oneshot};
use futures::future::Shared;
use futures::{FutureExt, StreamExt};
use gpui_kit::{
    App, AppContext, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Pixels, Task,
};
use parking_lot::Mutex;

use super::ghostty::{Mode, Term};
use super::keys;
use kernel::activity::Activity;
use kernel::pty::{self, Control, Input, Io, Local, Ptys};
use kernel::workspace::Workspace;
use kernel::{blocking, core};

const SCROLLBACK: usize = 1000;
const MEMORY_EVERY: Duration = Duration::from_secs(2);

pub enum Event {
    /// None resets it to the shell's name.
    Title(Option<String>),
    Clipboard(String),
    Wakeup,
}

/// Where the emulator sends its events, and its replies to the shell.
#[derive(Clone)]
pub struct Listener {
    events: mpsc::UnboundedSender<Event>,
    input: Input,
}

impl Listener {
    pub fn send(&self, e: Event) {
        let _ = self.events.unbounded_send(e);
    }

    pub fn write(&self, bytes: Vec<u8>) {
        self.input.send(Control::Input(bytes));
    }
}

/// Columns and rows of the screen.
#[derive(Clone, Copy, PartialEq)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
}

/// The shell has exited.
pub struct Exited;

pub struct Session {
    pub term: Arc<Mutex<Term>>,
    run: Option<Local>,
    listener: Listener,
    shell: String,
    command: bool,
    /// Where it started, for a new shell in its place after a restart.
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub memory: Option<u64>,
    pub focus: FocusHandle,
    pub grid: Grid,
    /// Where the rows are drawn and the size of a cell, from the last frame.
    pub layout: Option<(Bounds<Pixels>, gpui_kit::Size<Pixels>)>,
    /// A left press started a selection.
    pub pressed: bool,
    /// Wheel lines not scrolled yet.
    pub scrolled: f32,
    _tasks: [Task<()>; 2],
    _memory: Option<Task<()>>,
}

impl EventEmitter<Exited> for Session {}

type Exit = Shared<oneshot::Receiver<()>>;
type Launch = (Local, oneshot::Receiver<()>);

pub struct Started {
    screen: Screen,
    run: Local,
    pub(super) exited: Exit,
    program: String,
    cwd: PathBuf,
}

struct Screen {
    term: Arc<Mutex<Term>>,
    listener: Listener,
    rx: mpsc::UnboundedReceiver<Event>,
}

const GRID: Grid = Grid {
    cols: pty::INITIAL_SIZE.cols as usize,
    rows: pty::INITIAL_SIZE.rows as usize,
};

impl Screen {
    fn new() -> io::Result<(Self, Io)> {
        let mut io = Io::new();
        let (events, rx) = mpsc::unbounded();
        let listener = Listener {
            events,
            input: io.input(),
        };
        let term = Arc::new(Mutex::new(Term::new(GRID, SCROLLBACK, listener.clone())?));
        let screen = term.clone();
        let events = listener.events.clone();
        io.on_output(move |bytes| {
            if screen.lock().advance(bytes) {
                let _ = events.unbounded_send(Event::Wakeup);
            }
        });
        Ok((Self { term, listener, rx }, io))
    }
}

pub(crate) fn start_plugin(ptys: Ptys, workspace: String, spec: Spec) -> io::Result<Started> {
    let program = program_name(&spec.program);
    let cwd = spec.cwd.clone();
    let (screen, io) = Screen::new()?;
    let (run, exited) = ptys.local_plugin(workspace, spec, io)?;
    Ok(Started {
        screen,
        run,
        exited: exited.shared(),
        program,
        cwd,
    })
}

pub(super) fn start_command(
    ptys: Ptys,
    workspace: String,
    cwd: PathBuf,
    command: CommandBuilder,
    display: Option<detached_core::owner::DisplayEnv>,
) -> io::Result<Started> {
    let program = program_name(Path::new(&command.get_argv()[0]));
    let (screen, io) = Screen::new()?;
    let (run, exited) = ptys.local_shell(workspace, cwd.clone(), Some(command), display, io)?;
    Ok(Started {
        screen,
        run,
        exited: exited.shared(),
        program,
        cwd,
    })
}

fn program_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Session {
    pub(super) fn open(cwd: PathBuf, cx: &mut App) -> io::Result<Entity<Self>> {
        let (screen, io) = Screen::new()?;
        let workspace = Workspace::get(cx).scope().id().workspace.clone();
        let host = Ptys::get(cx);
        let core = core(cx).clone();
        let folder = cwd.clone();
        let launch = blocking::run(cx, move || {
            host.local_shell(workspace, folder, None, core.env().display, io)
        });
        Ok(cx.new(|cx| {
            let lifecycle = lifecycle(launch, cx);
            Self::with_screen(screen, cwd, None, None, lifecycle, cx)
        }))
    }

    pub(super) fn new(s: Started, cx: &mut Context<Self>) -> Self {
        let exited = exit_task(s.exited, cx);
        Self::with_screen(s.screen, s.cwd, Some(s.program), Some(s.run), exited, cx)
    }

    fn with_screen(
        s: Screen,
        cwd: PathBuf,
        program: Option<String>,
        run: Option<Local>,
        lifecycle: Task<()>,
        cx: &mut Context<Self>,
    ) -> Self {
        let memory = run
            .as_ref()
            .and_then(Local::processes)
            .map(|s| memory(s, cx));
        Self {
            term: s.term,
            run,
            listener: s.listener,
            command: program.is_some(),
            shell: program.unwrap_or_else(shell_name),
            cwd,
            title: None,
            memory: None,
            focus: cx.focus_handle(),
            grid: GRID,
            layout: None,
            pressed: false,
            scrolled: 0.,
            _tasks: [events(s.rx, cx), lifecycle],
            _memory: memory,
        }
    }

    pub fn pty_id(&self) -> Option<pty::Id> {
        self.run.as_ref().map(Local::id)
    }

    pub fn running(&self) -> bool {
        self.command || self.run.as_ref().is_some_and(Local::foreground)
    }

    pub fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.shell)
    }

    pub fn mode(&self) -> Mode {
        self.term.lock().mode()
    }

    pub fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.listener.write(bytes);
        }
    }

    /// What the user types: it scrolls back to the prompt and drops the selection.
    pub fn input(&self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let mut term = self.term.lock();
        term.scroll_to_bottom();
        term.clear_selection();
        drop(term);
        self.write(bytes);
        cx.notify();
    }

    pub fn paste(&self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.input(keys::paste(&text, self.mode()), cx);
        }
    }

    /// False when nothing is selected.
    pub fn copy(&self, cx: &mut Context<Self>) -> bool {
        let text = self.term.lock().selection_to_string();
        let copied = text.filter(|t| !t.is_empty());
        copied
            .map(|t| cx.write_to_clipboard(ClipboardItem::new_string(t)))
            .is_some()
    }

    pub fn resize(&mut self, grid: Grid, cell: gpui_kit::Size<Pixels>) {
        if grid != self.grid && grid.cols > 1 && grid.rows > 0 {
            self.grid = grid;
            let cell = (f32::from(cell.width) as u16, f32::from(cell.height) as u16);
            self.term.lock().resize(grid, cell.0, cell.1);
            self.listener.input.send(pty_size(grid, cell).into());
        }
    }

    fn on(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Title(t) => self.title = t,
            Event::Clipboard(s) => cx.write_to_clipboard(ClipboardItem::new_string(s)),
            Event::Wakeup => {}
        }
        cx.notify();
    }

    fn exited(&mut self, cx: &mut Context<Self>) {
        self._memory = None;
        cx.emit(Exited);
    }
}

fn lifecycle(launch: Task<io::Result<Launch>>, cx: &mut Context<Session>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        match launch.await {
            Ok((run, exited)) => {
                let attached = this.update(cx, |s, cx| {
                    s._memory = run.processes().map(|p| memory(p, cx));
                    s.run = Some(run);
                    cx.notify();
                });
                if attached.is_err() {
                    return;
                }
                let _ = exited.await;
            }
            Err(e) => {
                cx.update(|cx| {
                    let message = format!("Cannot start the shell: {e}");
                    Activity::global(cx).update(cx, |a, cx| a.say(message, true, cx));
                });
            }
        }
        let _ = this.update(cx, Session::exited);
    })
}

fn exit_task(exited: Exit, cx: &mut Context<Session>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let _ = exited.await;
        let _ = this.update(cx, Session::exited);
    })
}

/// Coalesces what arrived since the last frame into one update.
fn events(mut rx: mpsc::UnboundedReceiver<Event>, cx: &mut Context<Session>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        while let Some(e) = rx.next().await {
            let mut batch = vec![e];
            while let Ok(e) = rx.try_recv() {
                batch.push(e);
            }
            let alive = this.update(cx, |this, cx| {
                for e in batch {
                    this.on(e, cx);
                }
            });
            if alive.is_err() {
                return;
            }
        }
    })
}

fn memory(session: Arc<os::Session>, cx: &mut Context<Session>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            let s = session.clone();
            let bytes = cx.update(|cx| blocking::run(cx, move || s.memory())).await;
            let shown = this.update(cx, |this, cx| {
                if this.memory != bytes {
                    this.memory = bytes;
                    cx.notify();
                }
            });
            if shown.is_err() {
                return;
            }
            cx.background_executor().timer(MEMORY_EVERY).await;
        }
    })
}

fn pty_size(grid: Grid, (w, h): (u16, u16)) -> PtySize {
    let (cols, rows) = (grid.cols as u16, grid.rows as u16);
    PtySize {
        rows,
        cols,
        pixel_width: cols.saturating_mul(w),
        pixel_height: rows.saturating_mul(h),
    }
}

fn shell_name() -> String {
    #[cfg(unix)]
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".into());
    #[cfg(windows)]
    let shell = "powershell".to_string();
    crate::util::base_name(&shell).to_string()
}
