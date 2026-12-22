//! Terminal emulator and input for one PTY.

mod host;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::os;
use detached_core::proc::Spec;
use detached_core::proc::pty::{CommandBuilder, PtySize};
use futures::channel::{mpsc, oneshot};
use futures::future::Shared;
use futures::{FutureExt, StreamExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Pixels, Subscription, Task, Window, WindowId,
};

use super::ghostty::{Mode, Term};
use super::ime::Composition;
use super::keys;
use kernel::calls::{HostedPty, PtyInput, Scope, ScopeId};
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
    ClipboardRead,
    Pwd(PathBuf),
    Running(Option<bool>),
    Wakeup,
}

/// Columns and rows of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
}

/// The shell has exited.
pub struct Exited;

pub struct Session {
    pub term: Arc<Mutex<Term>>,
    run: Option<Local>,
    pub(super) input: Option<Input>,
    hosted: Option<Hosted>,
    host_target: Option<(Scope, HostedPty)>,
    pub(super) durable_doc: Option<u64>,
    shell: String,
    command: bool,
    shell_running: Option<bool>,
    /// Live working directory (starts at launch dir, follows OSC 7).
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub memory: Option<u64>,
    pub focus: FocusHandle,
    pub(super) ime: Composition,
    pub(super) typing: super::caret::Typing,
    pub(super) find: Option<super::find::FindBar>,
    pub(super) a11y: super::a11y::A11yState,
    pub(super) a11y_trailing: Option<Task<()>>,
    pub(super) font_offset: i8,
    pub(super) focus_click: Option<gpui_kit::MouseButton>,
    pub(super) resize_hold: super::resize::ResizeHold,
    pub grid: Grid,
    cell: (u16, u16),
    /// Where the rows are drawn and the size of a cell, from the last frame.
    pub layout: Option<(Bounds<Pixels>, gpui_kit::Size<Pixels>)>,
    window: Option<AnyWindowHandle>,
    _focus_subscriptions: Option<[Subscription; 3]>,
    visible: bool,
    pub(super) ended: bool,
    focused: bool,
    frame_pending: Option<WindowId>,
    /// A left press started a selection.
    pub pressed: bool,
    /// Wheel lines not scrolled yet.
    pub scrolled: f32,
    pub(super) links: Vec<super::links::TerminalLink>,
    pub(super) hovered_link: Option<super::links::TerminalLink>,
    pub(super) pressed_link: Option<super::links::TerminalLink>,
    _events: Task<()>,
    _lifecycle: Task<()>,
    _memory: Option<Task<()>>,
}

#[derive(Default)]
struct Hosted {
    input: Option<PtyInput>,
    leader: bool,
    wanted: Option<pty::Size>,
    requested: Option<pty::Size>,
    sized: Option<oneshot::Sender<()>>,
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
                if super::lock(&screen).advance(bytes) {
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
            let (run, exited) = host.local_shell(workspace, folder, None, core.display(), io)?;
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
            let (sized_tx, sized_rx) = oneshot::channel();
            let lifecycle = kernel::spawn_entity(cx, async move |this, cx| {
                host::follow_host(this, term, route, terminal, sized_rx, cx).await;
            });
            let mut session = Self::with_screen(screen, cwd, None, None, lifecycle, cx);
            session.shell = if scope.id().is_local() {
                shell_name()
            } else {
                "Terminal".into()
            };
            session.durable_doc =
                (scope.id().is_local() && pty.id.durable()).then(|| pty.id.as_u64());
            session.font_offset = super::font::load(session.durable_doc, &session.cwd, cx);
            session.hosted = Some(Hosted {
                sized: Some(sized_tx),
                ..Hosted::default()
            });
            session.host_target = Some((scope, pty));
            session.sync_memory(cx);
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
        let font_offset = super::font::load(None, &cwd, cx);
        Self {
            term: s.term,
            run,
            input: s.input,
            hosted: None,
            host_target: None,
            durable_doc: None,
            command: program.is_some(),
            shell_running: None,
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
            ime: Composition::default(),
            typing: Default::default(),
            find: None,
            a11y: super::a11y::A11yState::default(),
            a11y_trailing: None,
            font_offset,
            focus_click: None,
            resize_hold: super::resize::ResizeHold::default(),
            grid: GRID,
            cell: (0, 0),
            layout: None,
            window: None,
            _focus_subscriptions: None,
            visible: true,
            ended: false,
            focused: false,
            frame_pending: None,
            pressed: false,
            scrolled: 0.,
            links: Vec::new(),
            hovered_link: None,
            pressed_link: None,
            _events: events(s.rx, cx),
            _lifecycle: lifecycle,
            _memory: memory,
        }
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            self.sync_memory(cx);
        }
    }

    pub fn polling_memory(&self) -> bool {
        self._memory.is_some()
    }

    fn processes(&self, cx: &App) -> Option<Arc<os::Session>> {
        if let Some(run) = &self.run {
            return run.processes();
        }
        let (scope, pty) = self.host_target.as_ref()?;
        scope
            .id()
            .is_local()
            .then(|| cx.try_global::<Ptys>()?.processes(pty.id))
            .flatten()
    }

    fn sync_memory(&mut self, cx: &mut Context<Self>) {
        if !self.visible || self.ended {
            self._memory = None;
        } else if self._memory.is_none()
            && let Some(p) = self.processes(cx)
        {
            self._memory = Some(memory(p, cx));
        }
    }

    fn set_memory(&mut self, bytes: Option<u64>, cx: &mut Context<Self>) {
        let mb = bytes.and_then(super::memory_mb);
        if self.memory != mb {
            self.memory = mb;
            cx.notify();
        }
    }

    pub(crate) fn close(&mut self, cx: &mut App) {
        self.ended = true;
        self._memory = None;
        self.memory = None;
        // Stop the follower so the attach lease drops before the broker exits.
        self._lifecycle = Task::ready(());
        self.run = None;
        if let Some(id) = self.durable_doc {
            super::font::forget_durable(id, cx);
        }
        if let Some((scope, pty)) = self.host_target.take() {
            if scope.id().is_local() {
                if let Some(ptys) = cx.try_global::<Ptys>().cloned() {
                    let workspace = scope.id().workspace.clone();
                    let id = pty.id;
                    blocking::run(cx, move || {
                        let _ = ptys.close(&workspace, id);
                    })
                    .detach();
                }
            } else {
                scope.close_pty(cx, &pty).detach();
            }
        }
    }

    pub fn pty_id(&self) -> Option<pty::Id> {
        self.run
            .as_ref()
            .map(Local::id)
            .or_else(|| self.host_target.as_ref().map(|(_, pty)| pty.id))
    }

    pub fn host_target(&self) -> Option<(&Scope, &HostedPty)> {
        self.host_target.as_ref().map(|(scope, pty)| (scope, pty))
    }

    pub fn running(&self) -> bool {
        if self.command {
            return true;
        }
        match self.shell_running {
            Some(running) => running,
            None => self.run.as_ref().is_some_and(Local::foreground),
        }
    }

    pub(super) fn same_scope(&self, scope: Option<&ScopeId>) -> bool {
        match (scope, self.host_target()) {
            (None, None) => true,
            (None, Some((s, _))) => s.id().is_local(),
            (Some(want), None) => want.is_local(),
            (Some(want), Some((s, _))) => s.id() == want,
        }
    }

    pub fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.shell)
    }

    pub fn mode(&self) -> Mode {
        super::lock(&self.term).mode()
    }

    pub fn write(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) -> bool {
        if bytes.is_empty() {
            return false;
        }
        let control = Control::Input(bytes);
        let result = if let Some(input) = &self.input {
            input.send(control)
        } else if let Some(input) = self
            .hosted
            .as_mut()
            .filter(|hosted| hosted.leader)
            .and_then(|hosted| hosted.input.as_mut())
        {
            input.try_send(control)
        } else {
            return false;
        };
        if let Err(error) = result {
            kernel::activity::say(error.to_string(), true, cx);
            return false;
        }
        true
    }

    pub fn input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if !self.write(bytes, cx) {
            return;
        }
        self.typing.last = Some(cx.background_executor().now());
        let mut term = super::lock(&self.term);
        term.scroll_to_bottom();
        term.clear_selection();
        drop(term);
        self.a11y.selection_changed();
        cx.notify();
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.input(keys::paste(&text, self.mode()), cx);
        }
    }

    pub(super) fn viewing_host(&self) -> bool {
        self.hosted
            .as_ref()
            .is_some_and(|hosted| hosted.input.is_some() && !hosted.leader)
    }

    pub(super) fn take_control(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self
            .hosted
            .as_mut()
            .and_then(|hosted| hosted.input.as_mut())
            && let Err(error) = input.try_send(Control::TakeControl)
        {
            kernel::activity::say(error.to_string(), true, cx);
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
        let text = super::lock(&self.term).selection_to_string();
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
            hosted.wanted = Some(size);
            if let Some(sized) = hosted.sized.take() {
                let _ = sized.send(());
            }
            if hosted.requested != Some(size)
                && let Some(input) = &mut hosted.input
                && input.try_send(Control::Resize(size)).is_ok()
            {
                hosted.requested = Some(size);
            }
            return false;
        }
        if grid == self.grid && cell == self.cell {
            return false;
        }
        if let Some(input) = &self.input
            && input.send(size.into()).is_err()
        {
            return false;
        }
        self.grid = grid;
        self.cell = cell;
        super::lock(&self.term).resize(grid, cell.0, cell.1);
        true
    }

    pub(super) fn track_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        if self.window != Some(handle) {
            self.window = Some(handle);
            self._focus_subscriptions = Some([
                cx.on_focus(&self.focus, window, Self::report_focus),
                cx.on_blur(&self.focus, window, Self::report_focus),
                cx.observe_window_activation(window, Self::report_focus),
            ]);
        }
        self.report_focus(window, cx);
    }

    fn report_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = window.is_window_active()
            && self.focus.is_focused(window)
            && self.host_status().is_none()
            && !self.viewing_host();
        if self.focused && !focused && !self.ime.text.is_empty() {
            gpui_kit::EntityInputHandler::unmark_text(self, window, cx);
        }
        if std::mem::replace(&mut self.focused, focused) != focused && self.mode().focus_events {
            self.write(if focused { b"\x1b[I" } else { b"\x1b[O" }.to_vec(), cx);
        }
    }

    fn redraw_on_frame(&mut self, cx: &mut Context<Self>) {
        let Some(window) = self.window.filter(|_| !cx.is_test()) else {
            cx.notify();
            return;
        };
        let id = window.window_id();
        if self.frame_pending == Some(id) {
            return;
        }
        let view = cx.weak_entity();
        if window
            .update(cx, |_, window, _| {
                window.on_next_frame(move |_, cx| {
                    let _ = view.update(cx, |s, cx| {
                        if s.frame_pending == Some(id) {
                            s.frame_pending = None;
                            cx.notify();
                        }
                    });
                });
            })
            .is_ok()
        {
            self.frame_pending = Some(id);
        } else {
            self.window = None;
            cx.notify();
        }
    }

    fn on(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Title(t) => self.title = t,
            Event::Clipboard(s) => cx.write_to_clipboard(ClipboardItem::new_string(s)),
            Event::ClipboardRead => {
                self.reply_clipboard(cx);
                return;
            }
            Event::Pwd(cwd) => self.cwd = cwd,
            Event::Running(running) => self.shell_running = running,
            Event::Wakeup => {}
        }
        self.redraw_on_frame(cx);
    }

    fn fail_hosted(&mut self, error: String, cx: &mut Context<Self>) {
        self.ended = true;
        self._memory = None;
        self.memory = None;
        if let Some(hosted) = &mut self.hosted {
            hosted.input = None;
            hosted.error = Some(error);
        }
        cx.notify();
    }

    fn exited(&mut self, cx: &mut Context<Self>) {
        self.fail_hosted("Host terminal ended".into(), cx);
        cx.emit(Exited);
    }
}

fn lifecycle(launch: Task<io::Result<Launch>>, cx: &mut Context<Session>) -> Task<()> {
    kernel::spawn_entity(cx, async move |this, cx| {
        match launch.await {
            Ok((run, exited, shell)) => {
                let attached = this.update(cx, |s, cx| {
                    s.shell = shell;
                    s.run = Some(run);
                    s.sync_memory(cx);
                    cx.notify();
                });
                if attached.is_err() {
                    return;
                }
                let _ = exited.await;
            }
            Err(e) => {
                cx.update(|cx| {
                    kernel::activity::say(format!("Cannot start the shell: {e}"), true, cx);
                });
            }
        }
        let _ = this.update(cx, Session::exited);
    })
}

fn exit_task(exited: Exit, cx: &mut Context<Session>) -> Task<()> {
    kernel::spawn_entity(cx, async move |this, cx| {
        let _ = exited.await;
        let _ = this.update(cx, Session::exited);
    })
}

/// Coalesces what arrived since the last frame into one update.
fn events(mut rx: mpsc::UnboundedReceiver<Event>, cx: &mut Context<Session>) -> Task<()> {
    kernel::spawn_entity(cx, async move |this, cx| {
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
    kernel::spawn_entity(cx, async move |this, cx| {
        loop {
            let s = session.clone();
            let bytes = cx.update(|cx| blocking::run(cx, move || s.memory())).await;
            if this
                .update(cx, |this, cx| this.set_memory(bytes, cx))
                .is_err()
            {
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;

    use super::*;

    #[gpui_kit::test]
    fn set_memory_skips_notify_when_rounded_mb_is_unchanged(cx: &mut TestAppContext) {
        let hits = Rc::new(Cell::new(0usize));
        let count = hits.clone();
        let (session, _obs) = cx.update(|cx| {
            let s = cx.new(|cx| {
                Session::with_screen(
                    Screen::new(None).unwrap(),
                    PathBuf::new(),
                    None,
                    None,
                    Task::ready(()),
                    cx,
                )
            });
            let obs = cx.observe(&s, move |_, _| count.set(count.get() + 1));
            (s, obs)
        });
        for (bytes, want_mb, want_hits) in [
            (Some(3 << 20), Some(3), 1),
            (Some((3 << 20) + (100 << 10)), Some(3), 1),
            (Some(4 << 20), Some(4), 2),
            (None, None, 3),
            (Some(0), None, 3),
        ] {
            session.update(cx, |s, cx| s.set_memory(bytes, cx));
            assert_eq!(session.read_with(cx, |s, _| s.memory), want_mb);
            assert_eq!(hits.get(), want_hits);
        }
    }

    #[gpui_kit::test]
    fn fail_hosted_stops_and_clears_memory(cx: &mut TestAppContext) {
        let hits = Rc::new(Cell::new(0usize));
        let count = hits.clone();
        let (session, _obs) = cx.update(|cx| {
            let s = cx.new(|cx| {
                let mut s = Session::with_screen(
                    Screen::new(None).unwrap(),
                    PathBuf::new(),
                    None,
                    None,
                    Task::ready(()),
                    cx,
                );
                s.hosted = Some(Hosted::default());
                s.memory = Some(14);
                s._memory = Some(Task::ready(()));
                s
            });
            let obs = cx.observe(&s, move |_, _| count.set(count.get() + 1));
            (s, obs)
        });
        session.update(cx, |s, cx| s.fail_hosted("broker gone".into(), cx));
        session.read_with(cx, |s, _| {
            assert!(s.ended);
            assert!(!s.polling_memory());
            assert_eq!(s.memory, None);
            assert_eq!(s.host_status(), Some("broker gone"));
        });
        assert_eq!(hits.get(), 1);
    }
}
