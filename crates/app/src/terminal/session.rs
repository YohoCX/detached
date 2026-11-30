//! One shell on a PTY: the emulator, the threads around the PTY, and their events on the UI thread.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc as channel};
use std::time::Duration;

use detached_core::os;
use detached_core::proc::Spec;
use detached_core::proc::pty::{self, ChildKiller, CommandBuilder, Pty, PtySize};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui_kit::{Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Pixels, Task};
use parking_lot::Mutex;

use super::ghostty::{Mode, Term};
use super::keys;
use kernel::blocking;

const SCROLLBACK: usize = 1000;
const MEMORY_EVERY: Duration = Duration::from_secs(2);

pub enum Event {
    /// None resets it to the shell's name.
    Title(Option<String>),
    Clipboard(String),
    Wakeup,
    Exit,
}

/// Where the emulator sends its events, and its replies to the shell.
#[derive(Clone)]
pub struct Listener {
    events: mpsc::UnboundedSender<Event>,
    pty: channel::Sender<Vec<u8>>,
}

impl Listener {
    pub fn send(&self, e: Event) {
        let _ = self.events.unbounded_send(e);
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.pty.send(bytes);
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
    run: PtyRun,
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
}

impl EventEmitter<Exited> for Session {}

/// A shell started on its PTY, not yet on the UI thread.
pub struct Started {
    term: Arc<Mutex<Term>>,
    run: PtyRun,
    listener: Listener,
    program: Option<String>,
    plugin: bool,
    cwd: PathBuf,
    rx: mpsc::UnboundedReceiver<Event>,
}

struct PtyRun {
    pty: Pty,
    killer: Box<dyn ChildKiller + Send + Sync>,
    #[cfg(unix)]
    pid: u32,
    processes: Arc<os::Session>,
    ended: Arc<AtomicBool>,
}

impl Drop for PtyRun {
    fn drop(&mut self) {
        if self.ended.load(Ordering::Acquire) {
            return;
        }
        let processes = self.processes.clone();
        let _ = thread("PTY close", move || processes.terminate());
        self.pty.kill_foreground();
        let _ = self.killer.kill();
    }
}

pub(super) fn start_plugin(spec: Spec) -> io::Result<Started> {
    let mut cmd = CommandBuilder::new(spec.program);
    cmd.args(spec.args);
    cmd.env_clear();
    for (key, value) in spec.env {
        cmd.env(key, value);
    }
    cmd.cwd(&spec.cwd);
    spawn(cmd, spec.cwd, None, true)
}

/// The shell in `cwd`, a thread reading its output into the emulator, one writing its input and
/// one waiting for its exit. `socket` is the owner socket's, for `detached-cli`.
pub fn start(
    cwd: PathBuf,
    socket: Option<PathBuf>,
    graphical: Option<gpui_kit::GraphicalEnvironment>,
    command: Option<(CommandBuilder, oneshot::Sender<()>)>,
) -> io::Result<Started> {
    let (mut cmd, done) = match command {
        Some((cmd, done)) => (cmd, Some(done)),
        None if cfg!(windows) => (CommandBuilder::new("powershell"), None),
        None => (CommandBuilder::new_default_prog(), None),
    };
    cmd.cwd(&cwd);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if let Some(env) = graphical {
        apply_graphical(&mut cmd, &env);
    }
    if let Some(socket) = socket {
        cmd.env(detached_core::owner::SOCKET_VAR, socket);
    }
    spawn(cmd, cwd, done, false)
}

fn spawn(
    cmd: CommandBuilder,
    cwd: PathBuf,
    done: Option<oneshot::Sender<()>>,
    plugin: bool,
) -> io::Result<Started> {
    let program = (plugin || done.is_some()).then(|| {
        let program = &cmd.get_argv()[0];
        Path::new(program)
            .file_name()
            .unwrap_or(program)
            .to_string_lossy()
            .into_owned()
    });
    let grid = Grid { cols: 80, rows: 24 };
    let pty::Spawned {
        pty,
        mut reader,
        mut writer,
        mut child,
    } = pty::spawn(cmd, pty_size(grid, (8, 16)))?;
    let pid = child.process_id().unwrap_or(0);
    let ended = Arc::new(AtomicBool::new(false));
    let run = PtyRun {
        pty,
        killer: child.clone_killer(),
        #[cfg(unix)]
        pid,
        processes: Arc::new(os::Session::new(pid)),
        ended: ended.clone(),
    };
    let (tx, rx) = mpsc::unbounded();
    let (to_pty, input) = channel::channel::<Vec<u8>>();
    let listener = Listener {
        events: tx,
        pty: to_pty,
    };
    let term = Arc::new(Mutex::new(Term::new(grid, SCROLLBACK, listener.clone())?));
    let (t, events) = (term.clone(), listener.events.clone());
    thread("PTY read", move || {
        let mut buf = vec![0; 1 << 16];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => {
                    let wake = t.lock().advance(&buf[..n]);
                    if wake {
                        let _ = events.unbounded_send(Event::Wakeup);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    })?;
    // Ends once the session and its emulator are gone, the holders of the input's senders.
    thread("PTY write", move || {
        for bytes in input {
            if writer.write_all(&bytes).is_err() {
                return;
            }
        }
    })?;
    let events = listener.events.clone();
    let processes = run.processes.clone();
    thread("PTY wait", move || {
        if child.wait().is_ok() {
            ended.store(true, Ordering::Release);
            processes.terminate();
        }
        if let Some(done) = done {
            let _ = done.send(());
        }
        let _ = events.unbounded_send(Event::Exit);
    })?;
    Ok(Started {
        term,
        run,
        listener,
        program,
        plugin,
        cwd,
        rx,
    })
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn apply_graphical(cmd: &mut CommandBuilder, env: &gpui_kit::GraphicalEnvironment) {
    for (name, value) in [
        ("WAYLAND_DISPLAY", &env.wayland_display),
        ("DISPLAY", &env.x11_display),
        ("XDG_RUNTIME_DIR", &env.xdg_runtime_dir),
    ] {
        match value {
            Some(v) => cmd.env(name, v),
            None => cmd.env_remove(name),
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn apply_graphical(_: &mut CommandBuilder, _: &gpui_kit::GraphicalEnvironment) {}

fn thread(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(drop)
}

impl Session {
    pub fn new(s: Started, cx: &mut Context<Self>) -> Self {
        if !s.plugin {
            crate::owner::add_tab(cx.entity_id().as_u64(), &s.run.processes, cx);
        }
        let memory = memory(s.run.processes.clone(), cx);
        Session {
            term: s.term,
            run: s.run,
            listener: s.listener,
            command: s.program.is_some(),
            shell: s.program.unwrap_or_else(shell_name),
            cwd: s.cwd,
            title: None,
            memory: None,
            focus: cx.focus_handle(),
            grid: Grid { cols: 80, rows: 24 },
            layout: None,
            pressed: false,
            scrolled: 0.,
            _tasks: [events(s.rx, cx), memory],
        }
    }

    pub fn running(&self) -> bool {
        if self.command {
            return true;
        }
        #[cfg(unix)]
        return self.run.pty.foreground_job(self.run.pid);
        #[cfg(windows)]
        return self.run.processes.has_children();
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
            let _ = self.run.pty.resize(pty_size(grid, cell));
        }
    }

    fn on(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Title(t) => self.title = t,
            Event::Clipboard(s) => cx.write_to_clipboard(ClipboardItem::new_string(s)),
            Event::Exit => cx.emit(Exited),
            Event::Wakeup => {}
        }
        cx.notify();
    }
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
