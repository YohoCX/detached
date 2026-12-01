//! Live PTYs and their ordered I/O on the owning kernel.

use std::collections::{HashMap, VecDeque, hash_map::Entry};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc as sync};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::owner::{DisplayEnv, SOCKET_VAR, Tabs};
use detached_core::proc::pty::{self, Child, ChildKiller, CommandBuilder, Pty, PtySize};
use detached_core::{os, proc::Spec};
use futures::channel::{mpsc, oneshot};
use futures::future::select;
use futures::{StreamExt, pin_mut};
use gpui::{App, AsyncApp, Global};
use serde::{Deserialize, Serialize};

use crate::calls::Pipe;

pub const INITIAL_SIZE: PtySize = PtySize {
    rows: 24,
    cols: 80,
    pixel_width: 640,
    pixel_height: 384,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Id(u64);

impl Id {
    pub fn as_u64(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Control {
    Input(Vec<u8>),
    Resize(Size),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl Size {
    pub(crate) fn valid(self) -> bool {
        self.cols > 0 && self.rows > 0 && u32::from(self.cols) * u32::from(self.rows) <= 1_000_000
    }
}

impl From<PtySize> for Size {
    fn from(size: PtySize) -> Self {
        Self {
            cols: size.cols,
            rows: size.rows,
            pixel_width: size.pixel_width,
            pixel_height: size.pixel_height,
        }
    }
}

impl From<Size> for PtySize {
    fn from(size: Size) -> Self {
        Self {
            cols: size.cols,
            rows: size.rows,
            pixel_width: size.pixel_width,
            pixel_height: size.pixel_height,
        }
    }
}

impl From<PtySize> for Control {
    fn from(size: PtySize) -> Self {
        Self::Resize(size.into())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Change {
    Output(Vec<u8>),
    Resize(Size),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Event {
    Changed { offset: u64, change: Change },
    Ready { next: u64 },
    Exited,
}

enum Command {
    Apply(Control, Option<oneshot::Sender<io::Result<()>>>),
    Stop,
}

type Output = Box<dyn FnMut(&[u8]) + Send>;
pub type Emulator = Box<dyn FnMut(&Change) + Send>;
type EmulatorFactory = fn(Input) -> io::Result<Emulator>;

#[derive(Clone)]
pub struct Input(sync::Sender<Command>);

impl Input {
    pub fn send(&self, control: Control) {
        let _ = self.0.send(Command::Apply(control, None));
    }

    async fn apply(&self, control: Control) -> Result<()> {
        let (done, result) = oneshot::channel();
        self.0
            .send(Command::Apply(control, Some(done)))
            .map_err(|_| missing())?;
        result.await.map_err(|_| missing())??;
        Ok(())
    }
}

pub struct Io {
    input: Input,
    commands: sync::Receiver<Command>,
    output: Option<Output>,
}

impl Io {
    pub fn new() -> Self {
        let (tx, commands) = sync::channel();
        Self {
            input: Input(tx),
            commands,
            output: None,
        }
    }

    pub fn on_output(&mut self, output: impl FnMut(&[u8]) + Send + 'static) {
        self.output = Some(Box::new(output));
    }

    pub fn input(&self) -> Input {
        self.input.clone()
    }
}

impl Default for Io {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Default)]
pub struct Ptys(Arc<Mutex<State>>);

impl Global for Ptys {}

#[derive(Default)]
struct State {
    runs: HashMap<Id, Run>,
    socket: Option<(PathBuf, Arc<Tabs>)>,
    emulator: Option<EmulatorFactory>,
    closing: bool,
}

const HISTORY_BYTES: usize = 8 * 1024 * 1024;
const HISTORY_EVENTS: usize = 8192;

#[derive(Default)]
struct Journal {
    changes: VecDeque<Change>,
    next: u64,
    bytes: usize,
    closed: bool,
    readers: Vec<mpsc::Sender<()>>,
    emulator: Option<Emulator>,
}

impl Journal {
    fn record(&mut self, change: Change) {
        if self.closed {
            return;
        }
        if let Some(emulator) = &mut self.emulator {
            emulator(&change);
        }
        self.bytes += output_len(&change);
        self.changes.push_back(change);
        self.next += 1;
        while (self.bytes > HISTORY_BYTES || self.changes.len() > HISTORY_EVENTS)
            && let Some(old) = self.changes.pop_front()
        {
            self.bytes -= output_len(&old);
        }
        self.readers
            .retain_mut(|wake| wake.try_send(()).is_ok() || !wake.is_closed());
    }

    fn index(&self, offset: u64) -> Result<usize> {
        let first = self.next - self.changes.len() as u64;
        if !(first..=self.next).contains(&offset) {
            return Err(Error::Other(
                "Terminal replay history is unavailable at this offset".into(),
            ));
        }
        Ok((offset - first) as usize)
    }
}

fn output_len(change: &Change) -> usize {
    match change {
        Change::Output(bytes) => bytes.len(),
        Change::Resize(_) => 0,
    }
}

struct Feed {
    journal: Arc<Mutex<Journal>>,
    wake: mpsc::Receiver<()>,
    offset: u64,
    replay_end: u64,
}

impl Feed {
    async fn recv(&mut self) -> Result<Event> {
        loop {
            {
                let journal = self.journal.lock().unwrap();
                if let Some(change) = journal.changes.get(journal.index(self.offset)?) {
                    let offset = self.offset;
                    self.offset += 1;
                    return Ok(Event::Changed {
                        offset,
                        change: change.clone(),
                    });
                }
                if journal.closed {
                    return Ok(Event::Exited);
                }
            }
            self.wake.next().await;
        }
    }
}

struct Run {
    workspace: String,
    cwd: PathBuf,
    master: Arc<Mutex<Pty>>,
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
    #[cfg(unix)]
    pid: u32,
    processes: Arc<os::Session>,
    ended: Arc<AtomicBool>,
    input: Input,
    journal: Option<Arc<Mutex<Journal>>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.input.0.send(Command::Stop);
        if let Some(journal) = &self.journal {
            let mut journal = journal.lock().unwrap();
            journal.closed = true;
            journal.readers.clear();
            journal.emulator = None;
        }
        if let Some(stop) = self.take_stop() {
            let _ = thread("PTY close", stop);
        }
    }
}

impl Run {
    fn stop(mut self) {
        if let Some(stop) = self.take_stop() {
            stop();
        }
    }

    fn take_stop(&mut self) -> Option<impl FnOnce() + Send + use<>> {
        if self.ended.load(Ordering::Acquire) {
            return None;
        }
        let mut killer = self.killer.take()?;
        let master = self.master.clone();
        let processes = self.processes.clone();
        let ended = self.ended.clone();
        Some(move || {
            if !ended.load(Ordering::Acquire) {
                master.lock().unwrap().kill_foreground();
                let _ = killer.kill();
                processes.terminate();
            }
        })
    }
}

/// Closing a local tab releases this lease. Hosted PTYs are closed explicitly by ID.
pub struct Local {
    id: Id,
    ptys: Ptys,
}

impl Drop for Local {
    fn drop(&mut self) {
        drop(remove(&self.ptys.0, self.id));
    }
}

impl Local {
    pub fn id(&self) -> Id {
        self.id
    }

    pub fn processes(&self) -> Option<Arc<os::Session>> {
        let state = self.ptys.0.lock().unwrap();
        state.runs.get(&self.id).map(|r| r.processes.clone())
    }

    pub fn foreground(&self) -> bool {
        let state = self.ptys.0.lock().unwrap();
        let Some(run) = state.runs.get(&self.id) else {
            return false;
        };
        #[cfg(unix)]
        return run.master.lock().unwrap().foreground_job(run.pid);
        #[cfg(windows)]
        return run.processes.has_children();
    }
}

impl Ptys {
    pub fn get(cx: &App) -> Self {
        cx.global::<Self>().clone()
    }

    pub fn set_emulator(&self, factory: EmulatorFactory) {
        self.0.lock().unwrap().emulator = Some(factory);
    }

    pub fn set_socket(&self, socket: PathBuf, tabs: Arc<Tabs>) {
        self.0.lock().unwrap().socket = Some((socket, tabs));
    }

    pub fn socket(cx: &App) -> Option<PathBuf> {
        let state = cx.try_global::<Self>()?.0.lock().unwrap();
        state.socket.as_ref().map(|(path, _)| path.clone())
    }

    pub fn cwd(&self, id: u64) -> Option<PathBuf> {
        self.0
            .lock()
            .unwrap()
            .runs
            .get(&Id(id))
            .map(|r| r.cwd.clone())
    }

    pub(crate) fn hosted_in(&self, paths: &[&str]) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .runs
            .values()
            .find(|run| {
                run.journal.is_some()
                    && !run.ended.load(Ordering::Acquire)
                    && paths.iter().any(|path| run.cwd.starts_with(path))
            })
            .map(|run| run.cwd.display().to_string())
    }

    pub fn local_shell(
        &self,
        workspace: String,
        cwd: PathBuf,
        command: Option<CommandBuilder>,
        display: Option<DisplayEnv>,
        io: Io,
    ) -> io::Result<(Local, oneshot::Receiver<()>)> {
        let cmd = command.unwrap_or_else(shell);
        let (id, exited) = self.spawn_shell(workspace, cwd, cmd, display, Some(io))?;
        Ok((
            Local {
                id,
                ptys: self.clone(),
            },
            exited,
        ))
    }

    pub fn local_plugin(
        &self,
        workspace: String,
        spec: Spec,
        io: Io,
    ) -> io::Result<(Local, oneshot::Receiver<()>)> {
        let (id, exited) = self.spawn_plugin(workspace, spec, Some(io))?;
        Ok((
            Local {
                id,
                ptys: self.clone(),
            },
            exited,
        ))
    }

    pub fn open_plugin(&self, workspace: String, spec: Spec) -> io::Result<Id> {
        self.spawn_plugin(workspace, spec, None).map(|(id, _)| id)
    }

    pub(crate) fn open_shell(
        &self,
        workspace: String,
        cwd: PathBuf,
        command: Option<CommandBuilder>,
        display: Option<DisplayEnv>,
    ) -> io::Result<Id> {
        self.spawn_shell(workspace, cwd, command.unwrap_or_else(shell), display, None)
            .map(|(id, _)| id)
    }

    pub(crate) fn type_line(&self, id: Id, line: String) {
        if let Some(run) = self.0.lock().unwrap().runs.get(&id) {
            run.input
                .send(Control::Input(format!("{line}\r").into_bytes()));
        }
    }

    fn spawn_shell(
        &self,
        workspace: String,
        cwd: PathBuf,
        mut cmd: CommandBuilder,
        display: Option<DisplayEnv>,
        io: Option<Io>,
    ) -> io::Result<(Id, oneshot::Receiver<()>)> {
        let socket = self.0.lock().unwrap().socket.clone();
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(display) = display {
            for (name, value) in display.vars() {
                match value {
                    Some(value) => cmd.env(name, value),
                    None => cmd.env_remove(name),
                }
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = display;
        let tabs = socket.map(|(path, tabs)| {
            cmd.env(SOCKET_VAR, path);
            tabs
        });
        self.spawn(workspace, cwd, cmd, tabs, io, None)
    }

    fn spawn_plugin(
        &self,
        workspace: String,
        spec: Spec,
        io: Option<Io>,
    ) -> io::Result<(Id, oneshot::Receiver<()>)> {
        let mut cmd = CommandBuilder::new(spec.program);
        cmd.args(spec.args);
        cmd.env_clear();
        for (key, value) in spec.env {
            cmd.env(key, value);
        }
        cmd.cwd(&spec.cwd);
        self.spawn(workspace, spec.cwd, cmd, None, io, spec.temporary_dir)
    }

    fn spawn(
        &self,
        workspace: String,
        cwd: PathBuf,
        cmd: CommandBuilder,
        tabs: Option<Arc<Tabs>>,
        io: Option<Io>,
        temporary: Option<Arc<tempfile::TempDir>>,
    ) -> io::Result<(Id, oneshot::Receiver<()>)> {
        if !cwd.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                cwd.display().to_string(),
            ));
        }
        let hosted = io.is_none();
        let io = io.unwrap_or_default();
        let journal = if hosted {
            let factory = self
                .0
                .lock()
                .unwrap()
                .emulator
                .ok_or_else(|| io::Error::other("Host terminal emulator is unavailable"))?;
            Some(Arc::new(Mutex::new(Journal {
                emulator: Some(factory(io.input())?),
                ..Journal::default()
            })))
        } else {
            None
        };
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = Id(NEXT.fetch_add(1, Ordering::Relaxed));
        let pty::Spawned {
            pty,
            mut reader,
            mut writer,
            mut child,
        } = pty::spawn(cmd, INITIAL_SIZE)?;
        let pid = child.process_id().unwrap_or(0);
        let processes = Arc::new(os::Session::new(pid));
        let ended = Arc::new(AtomicBool::new(false));
        let master = Arc::new(Mutex::new(pty));
        let read_master = Arc::downgrade(&master);
        let read_journal = journal.clone();
        let run = Run {
            workspace,
            cwd,
            master,
            killer: Some(child.clone_killer()),
            #[cfg(unix)]
            pid,
            processes: processes.clone(),
            ended: ended.clone(),
            input: io.input,
            journal: journal.clone(),
        };
        {
            let mut state = self.0.lock().unwrap();
            if state.closing {
                drop(state);
                run.stop();
                let _ = child.wait();
                return Err(io::Error::other("Detached is closing"));
            }
            if let Some(tabs) = tabs {
                tabs.add(id.0, &processes);
            }
            state.runs.insert(id, run);
        }
        let (read_done, drained) = sync::channel::<()>();
        let (exit, exited) = oneshot::channel();
        let (handoff, child_to_wait) = sync::channel::<Box<dyn Child + Send + Sync>>();
        let registry = Arc::downgrade(&self.0);
        let launched = thread("PTY wait", move || {
            let _temporary = temporary;
            let Ok(mut child) = child_to_wait.recv() else {
                return;
            };
            if child.wait().is_ok() {
                ended.store(true, Ordering::Release);
                processes.terminate();
            }
            let _ = drained.recv_timeout(Duration::from_secs(1));
            if let Some(state) = registry.upgrade() {
                drop(remove(&state, id));
            }
            let _ = exit.send(());
        })
        .and_then(|()| {
            thread("PTY read", move || {
                let mut output = io.output;
                let _done = read_done;
                let mut buffer = vec![0; 16 * 1024];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => return,
                        Ok(n) => {
                            let bytes = &buffer[..n];
                            if let Some(output) = &mut output {
                                output(bytes);
                            }
                            if let Some(journal) = &read_journal {
                                journal
                                    .lock()
                                    .unwrap()
                                    .record(Change::Output(bytes.to_vec()));
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => return,
                    }
                }
            })
        })
        .and_then(|()| {
            thread("PTY write", move || {
                for command in io.commands {
                    let Command::Apply(control, ack) = command else {
                        break;
                    };
                    let result = match control {
                        Control::Input(bytes) => writer.write_all(&bytes),
                        Control::Resize(size) => {
                            if let Some(journal) = &journal {
                                // Output from SIGWINCH must follow the resize in the journal.
                                let mut journal = journal.lock().unwrap();
                                resize(&read_master, size.into()).map(|()| {
                                    journal.record(Change::Resize(size));
                                })
                            } else {
                                resize(&read_master, size.into())
                            }
                        }
                    };
                    if let Some(ack) = ack {
                        let _ = ack.send(result);
                    }
                }
            })
        });
        if let Err(error) = launched {
            if let Some(run) = remove(&self.0, id) {
                run.stop();
            }
            let _ = child.wait();
            return Err(error);
        }
        let _ = handoff.send(child);
        Ok((id, exited))
    }

    pub fn close(&self, workspace: &str, id: Id) -> Result<()> {
        let run = {
            let mut state = self.0.lock().unwrap();
            match state.runs.entry(id) {
                Entry::Occupied(entry) if entry.get().workspace == workspace => entry.remove(),
                _ => return Err(missing()),
            }
        };
        run.stop();
        Ok(())
    }

    fn subscribe(&self, workspace: &str, id: Id, offset: u64) -> Result<(Input, Feed)> {
        let state = self.0.lock().unwrap();
        let run = state
            .runs
            .get(&id)
            .filter(|r| r.workspace == workspace)
            .ok_or_else(missing)?;
        let journal = run.journal.as_ref().ok_or_else(missing)?;
        let (tx, wake) = mpsc::channel(0);
        let mut log = journal.lock().unwrap();
        log.index(offset)?;
        log.readers.retain(|reader| !reader.is_closed());
        log.readers.push(tx);
        Ok((
            run.input.clone(),
            Feed {
                journal: journal.clone(),
                wake,
                offset,
                replay_end: log.next,
            },
        ))
    }
}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Ptys::default());
    cx.on_app_quit(|cx| {
        let ptys = Ptys::get(cx);
        let runs = {
            let mut state = ptys.0.lock().unwrap();
            state.closing = true;
            std::mem::take(&mut state.runs)
        };
        let (done, wait) = oneshot::channel();
        if !runs.is_empty() {
            let _ = thread("PTY shutdown", move || {
                for run in runs.into_values() {
                    run.stop();
                }
                let _ = done.send(());
            });
        }
        async move {
            let _ = wait.await;
        }
    })
    .detach();
}

fn remove(state: &Mutex<State>, id: Id) -> Option<Run> {
    state.lock().unwrap().runs.remove(&id)
}

fn resize(master: &Weak<Mutex<Pty>>, size: PtySize) -> io::Result<()> {
    if size.cols == 0 || size.rows == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty PTY size",
        ));
    }
    let master = master.upgrade().ok_or(io::ErrorKind::BrokenPipe)?;
    master.lock().unwrap().resize(size)
}

fn shell() -> CommandBuilder {
    #[cfg(windows)]
    return CommandBuilder::new("powershell");
    #[cfg(unix)]
    {
        let mut command = CommandBuilder::new_default_prog();
        command.env("SHELL", os::login_shell());
        command
    }
}

fn missing() -> Error {
    Error::Other("PTY has ended or belongs to another workspace".into())
}

fn thread(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(drop)
}

pub(crate) async fn serve(
    mut pipe: Pipe,
    workspace: String,
    id: Id,
    offset: u64,
    cx: &AsyncApp,
) -> Result<()> {
    let subscription = cx.update(|cx| Ptys::get(cx).subscribe(&workspace, id, offset));
    let (input, mut feed) = match subscription {
        Ok(subscription) => subscription,
        Err(error) => return pipe.send(&Err::<(), _>(error.to_string())).await,
    };
    pipe.send(&Ok::<_, String>(())).await?;
    while feed.offset < feed.replay_end {
        pipe.send(&feed.recv().await?).await?;
    }
    pipe.send(&Event::Ready { next: feed.offset }).await?;
    let Pipe { mut tx, mut rx } = pipe;
    let control = async {
        while let Some(bytes) = rx.next().await {
            let control = crate::calls::decode(&bytes)?;
            if let Control::Resize(size) = &control
                && !size.valid()
            {
                return Err(Error::Other("Invalid PTY grid size".into()));
            }
            input.apply(control).await?;
        }
        Err(crate::calls::closed())
    };
    let send = async {
        loop {
            let event = feed.recv().await?;
            let exited = matches!(event, Event::Exited);
            crate::calls::send(&mut tx, &event).await?;
            if exited {
                return Ok(());
            }
        }
    };
    pin_mut!(control, send);
    select(control, send).await.factor_first().0
}

#[cfg(all(test, unix))]
mod tests {
    use std::cell::RefCell;

    use futures::FutureExt;
    use gpui::TestAppContext;

    use super::*;

    #[test]
    fn the_pty_starts_the_selected_shell_in_login_mode() {
        let command = shell();
        let selected = os::login_shell();
        assert!(command.is_default_prog());
        assert_eq!(command.get_env("SHELL"), Some(selected.as_ref()));
        assert_eq!(command.get_shell(), selected);
    }

    #[test]
    fn history_keeps_only_offsets_inside_both_retention_limits() {
        let mut log = Journal::default();
        log.record(Change::Output(vec![0; HISTORY_BYTES]));
        log.record(Change::Output(vec![1]));
        assert_eq!(log.bytes, 1);
        assert!(log.index(0).is_err());
        assert_eq!(log.index(1).unwrap(), 0);

        for _ in 0..HISTORY_EVENTS {
            log.record(Change::Resize(INITIAL_SIZE.into()));
        }
        assert_eq!(log.changes.len(), HISTORY_EVENTS);
        assert_eq!(log.bytes, 0);
        assert!(log.index(1).is_err());
        assert_eq!(log.index(2).unwrap(), 0);
        assert_eq!(log.index(log.next).unwrap(), HISTORY_EVENTS);
        assert!(log.index(log.next + 1).is_err());
    }

    #[gpui::test]
    fn a_hosted_plugin_uses_its_spec_and_releases_its_id_on_exit(cx: &mut TestAppContext) {
        let dir = crate::boot(cx);
        let ptys = cx.read(Ptys::get);
        ptys.set_emulator(|_| Ok(Box::new(|_| {})));
        ptys.set_socket(dir.path().join("owner.sock"), Arc::new(Tabs::default()));
        let host = ptys.clone();
        let cwd = dir.path().to_path_buf();
        let launch = cx.read(|cx| {
            crate::blocking::run(cx, move || {
                host.open_plugin(
                    "workspace".into(),
                    Spec {
                        program: "/bin/sh".into(),
                        args: [
                            "-c",
                            "read line; printf 'plugin %s/%s\\n' \"$MARKER\" \"${DETACHED_SOCKET:-none}\"",
                        ]
                        .map(Into::into)
                        .to_vec(),
                        cwd,
                        env: vec![("MARKER".into(), "approved".into())],
                        temporary_dir: None,
                    },
                )
            })
        });
        let id = cx.foreground_executor().block_test(launch).unwrap();
        let (input, feed) = ptys.subscribe("workspace", id, 0).unwrap();
        input.send(Control::Input(b"go\n".to_vec()));
        let received = RefCell::new((feed, Vec::new()));
        crate::wait_until(cx, |_| {
            let (feed, output) = &mut *received.borrow_mut();
            while let Some(event) = feed.recv().now_or_never() {
                match event.unwrap() {
                    Event::Changed {
                        change: Change::Output(bytes),
                        ..
                    } => output.extend(bytes),
                    Event::Exited => return true,
                    _ => {}
                }
            }
            false
        });
        assert!(String::from_utf8_lossy(&received.into_inner().1).contains("plugin approved/none"));
        assert!(ptys.cwd(id.as_u64()).is_none());
    }
}
