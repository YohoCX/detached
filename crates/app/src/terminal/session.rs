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
    App, AppContext, AsyncApp, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Pixels, Task, WeakEntity,
};
use parking_lot::Mutex;

use super::ghostty::{Mode, Term};
use super::keys;
use kernel::activity::Activity;
use kernel::calls::{AttachError, HostedPty, PtyInput, Scope};
use kernel::pty::{self, Control, Input, Io, Local, Ptys};
use kernel::remote::{LinkState, Remote, devices::Access};
use kernel::workspace::Workspace;
use kernel::{blocking, core};

pub(super) const SCROLLBACK: usize = 1000;
const MEMORY_EVERY: Duration = Duration::from_secs(2);

pub enum Event {
    /// None resets it to the shell's name.
    Title(Option<String>),
    Clipboard(String),
    Wakeup,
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
    input: Option<Input>,
    hosted: Option<Hosted>,
    host_target: Option<(Scope, HostedPty)>,
    shell: String,
    command: bool,
    /// Where it started, for a new shell in its place after a restart.
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub memory: Option<u64>,
    pub focus: FocusHandle,
    pub grid: Grid,
    cell: (u16, u16),
    /// Where the rows are drawn and the size of a cell, from the last frame.
    pub layout: Option<(Bounds<Pixels>, gpui_kit::Size<Pixels>)>,
    /// A left press started a selection.
    pub pressed: bool,
    /// Wheel lines not scrolled yet.
    pub scrolled: f32,
    _tasks: [Task<()>; 2],
    _memory: Option<Task<()>>,
}

#[derive(Default)]
struct Hosted {
    input: Option<PtyInput>,
    requested: Option<pty::Size>,
    error: Option<String>,
}

impl EventEmitter<Exited> for Session {}

type Exit = Shared<oneshot::Receiver<()>>;
type Launch = (Local, oneshot::Receiver<()>, String);

pub struct Started {
    screen: Screen,
    run: Local,
    pub(super) exited: Exit,
    program: String,
    cwd: PathBuf,
}

struct Screen {
    term: Arc<Mutex<Term>>,
    input: Option<Input>,
    rx: mpsc::UnboundedReceiver<Event>,
}

pub(super) const GRID: Grid = Grid {
    cols: pty::INITIAL_SIZE.cols as usize,
    rows: pty::INITIAL_SIZE.rows as usize,
};

impl Screen {
    fn new(io: Option<&mut Io>) -> io::Result<Self> {
        let (events, rx) = mpsc::unbounded();
        let input = io.as_deref().map(Io::input);
        let term = Arc::new(Mutex::new(Term::new(input.clone(), Some(events.clone()))?));
        if let Some(io) = io {
            let screen = term.clone();
            io.on_output(move |bytes| {
                if screen.lock().advance(bytes) {
                    let _ = events.unbounded_send(Event::Wakeup);
                }
            });
        }
        Ok(Self { term, input, rx })
    }

    fn local() -> io::Result<(Self, Io)> {
        let mut io = Io::new();
        Ok((Self::new(Some(&mut io))?, io))
    }
}

pub(crate) fn start_plugin(ptys: Ptys, workspace: String, spec: Spec) -> io::Result<Started> {
    let program = program_name(&spec.program);
    let cwd = spec.cwd.clone();
    let (screen, io) = Screen::local()?;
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
    let (screen, io) = Screen::local()?;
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
        let (screen, io) = Screen::local()?;
        let workspace = Workspace::get(cx).local_id().workspace.clone();
        let host = Ptys::get(cx);
        let core = core(cx).clone();
        let folder = cwd.clone();
        let launch = blocking::run(cx, move || {
            let (run, exited) =
                host.local_shell(workspace, folder, None, core.env().display, io)?;
            Ok((run, exited, shell_name()))
        });
        Ok(cx.new(|cx| {
            let lifecycle = lifecycle(launch, cx);
            Self::with_screen(screen, cwd, None, None, lifecycle, cx)
        }))
    }

    pub fn attach_hosted(
        cwd: PathBuf,
        scope: Scope,
        pty: HostedPty,
        cx: &mut App,
    ) -> io::Result<Entity<Self>> {
        let screen = Screen::new(None)?;
        Ok(cx.new(|cx| {
            if let Some(remote) = Remote::get(scope.id(), cx) {
                cx.observe(&remote, |session: &mut Self, remote, cx| {
                    if *remote.read(cx).state() == LinkState::Refused(Access::Revoked) {
                        session.exited(cx);
                    } else {
                        cx.notify();
                    }
                })
                .detach();
            }
            let term = screen.term.clone();
            let (route, terminal) = (scope.clone(), pty.clone());
            let lifecycle = cx.spawn(async move |this, cx| {
                follow_host(this, term, route, terminal, cx).await;
            });
            let mut session = Self::with_screen(screen, cwd, None, None, lifecycle, cx);
            session.shell = "Terminal".into();
            session.hosted = Some(Hosted::default());
            session.host_target = Some((scope, pty));
            session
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
            input: s.input,
            hosted: None,
            host_target: None,
            command: program.is_some(),
            shell: program.unwrap_or_else(|| {
                if cfg!(windows) {
                    "powershell"
                } else {
                    "Terminal"
                }
                .into()
            }),
            cwd,
            title: None,
            memory: None,
            focus: cx.focus_handle(),
            grid: GRID,
            cell: (0, 0),
            layout: None,
            pressed: false,
            scrolled: 0.,
            _tasks: [events(s.rx, cx), lifecycle],
            _memory: memory,
        }
    }

    pub(super) fn close_hosted(&mut self, cx: &App) {
        if let Some((scope, pty)) = self.host_target.take() {
            scope.close_pty(cx, &pty).detach();
        }
    }

    pub fn pty_id(&self) -> Option<pty::Id> {
        self.run.as_ref().map(Local::id)
    }

    pub fn host_target(&self) -> Option<(&Scope, &HostedPty)> {
        self.host_target.as_ref().map(|(scope, pty)| (scope, pty))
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

    fn send(&mut self, control: Control) -> bool {
        if let Some(input) = &self.input {
            input.send(control);
            true
        } else {
            self.hosted
                .as_mut()
                .and_then(|hosted| hosted.input.as_mut())
                .is_some_and(|input| input.try_send(control))
        }
    }

    pub fn write(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.send(Control::Input(bytes));
        }
    }

    pub fn input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if !self.send(Control::Input(bytes)) {
            return;
        }
        let mut term = self.term.lock();
        term.scroll_to_bottom();
        term.clear_selection();
        drop(term);
        cx.notify();
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.input(keys::paste(&text, self.mode()), cx);
        }
    }

    pub fn host_status(&self) -> Option<&str> {
        let hosted = self.hosted.as_ref()?;
        hosted.input.is_none().then(|| {
            hosted
                .error
                .as_deref()
                .unwrap_or("Reconnecting to host terminal…")
        })
    }

    /// False when nothing is selected.
    pub fn copy(&self, cx: &mut Context<Self>) -> bool {
        let text = self.term.lock().selection_to_string();
        let copied = text.filter(|t| !t.is_empty());
        copied
            .map(|t| cx.write_to_clipboard(ClipboardItem::new_string(t)))
            .is_some()
    }

    pub fn resize(&mut self, grid: Grid, cell: gpui_kit::Size<Pixels>) -> bool {
        if grid.cols <= 1 || grid.rows == 0 {
            return false;
        }
        let cell = (f32::from(cell.width) as u16, f32::from(cell.height) as u16);
        let size = pty_size(grid, cell);
        if let Some(hosted) = &mut self.hosted {
            let size = pty::Size::from(size);
            if hosted.requested != Some(size)
                && let Some(input) = &mut hosted.input
                && input.try_send(Control::Resize(size))
            {
                hosted.requested = Some(size);
            }
            return false;
        }
        if grid == self.grid && cell == self.cell {
            return false;
        }
        self.grid = grid;
        self.cell = cell;
        self.term.lock().resize(grid, cell.0, cell.1);
        self.send(size.into());
        true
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
        if let Some(hosted) = &mut self.hosted {
            hosted.input = None;
            hosted.error = Some("Host terminal ended".into());
        }
        cx.emit(Exited);
    }
}

async fn follow_host(
    this: WeakEntity<Session>,
    term: Arc<Mutex<Term>>,
    scope: Scope,
    pty: HostedPty,
    cx: &mut AsyncApp,
) {
    let mut offset = 0;
    loop {
        let attach = cx.update(|cx| scope.attach_pty(cx, &pty, offset));
        match attach.await {
            Ok(mut link) => {
                let mut replaying = true;
                while let Ok(first) = link.recv().await {
                    let mut batch = vec![first];
                    while batch.len() < 16 {
                        let Some(Ok(event)) = link.recv().now_or_never() else {
                            break;
                        };
                        batch.push(event);
                    }
                    let term = term.clone();
                    let (next, grid, title, ready, exited) = cx
                        .background_executor()
                        .spawn(async move {
                            let mut next = offset;
                            let (mut ready, mut exited) = (false, false);
                            let mut term = term.lock();
                            for event in batch {
                                match event {
                                    pty::Event::Changed { offset, change } => {
                                        term.apply(&change, replaying && !ready);
                                        next = offset + 1;
                                    }
                                    pty::Event::Ready { .. } => ready = true,
                                    pty::Event::Exited => exited = true,
                                }
                            }
                            (next, term.grid(), term.title(), ready, exited)
                        })
                        .await;
                    offset = next;
                    let shown = this.update(cx, |s, cx| {
                        s.grid = grid;
                        s.title = title;
                        if ready && let Some(hosted) = &mut s.hosted {
                            hosted.input = link.input();
                        }
                        if exited {
                            s.exited(cx);
                        }
                        cx.notify();
                    });
                    if shown.is_err() || exited {
                        return;
                    }
                    replaying &= !ready;
                    if !replaying {
                        cx.background_executor().timer(blocking::FRAME).await;
                    }
                }
            }
            Err(AttachError::Unavailable(error)) => {
                let _ = this.update(cx, |s, cx| {
                    if let Some(hosted) = &mut s.hosted {
                        hosted.error = Some(error);
                    }
                    cx.notify();
                });
                return;
            }
            Err(AttachError::Disconnected) => {}
        }
        let shown = this.update(cx, |s, cx| {
            if let Some(hosted) = &mut s.hosted {
                hosted.input = None;
            }
            cx.notify();
        });
        if shown.is_err() {
            return;
        }
        cx.background_executor().timer(Duration::from_secs(1)).await;
    }
}

fn lifecycle(launch: Task<io::Result<Launch>>, cx: &mut Context<Session>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        match launch.await {
            Ok((run, exited, shell)) => {
                let attached = this.update(cx, |s, cx| {
                    s.shell = shell;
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
    return program_name(Path::new(&os::login_shell()));
    #[cfg(windows)]
    "powershell".into()
}
