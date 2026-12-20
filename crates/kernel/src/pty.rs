//! Live PTYs and their ordered I/O on the owning kernel.

use std::collections::{HashMap, VecDeque, hash_map::Entry};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc as sync};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::owner::{DisplayEnv, SOCKET_VAR, Tabs};
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use detached_core::proc::pty::ChildKiller;
use detached_core::proc::pty::{self, Child, CommandBuilder, Pty, PtySize};
use detached_core::{os, proc::Spec};
use futures::channel::{mpsc, oneshot};
use futures::future::select;
use futures::{SinkExt, StreamExt, pin_mut};
use gpui::{App, AsyncApp, Global};
use serde::{Deserialize, Serialize};

use crate::calls::Pipe;

#[cfg(target_os = "linux")]
mod broker;
mod shell;
#[cfg(all(test, unix))]
mod tests;

pub use shell::{ShellScripts, hostname};

const BROKER_ID: u64 = 1 << 63;

pub const INITIAL_SIZE: PtySize = PtySize {
    rows: 24,
    cols: 80,
    pixel_width: 640,
    pixel_height: 384,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Id(u64);

impl Id {
    pub fn from_durable_id(id: u64) -> Option<Self> {
        let id = Self(id);
        id.durable().then_some(id)
    }

    pub fn durable(self) -> bool {
        self.0 & BROKER_ID != 0
    }

    pub fn as_u64(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Control {
    Input(Vec<u8>),
    Resize(Size),
    TakeControl,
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
        Size {
            cols: size.cols,
            rows: size.rows,
            pixel_width: size.pixel_width,
            pixel_height: size.pixel_height,
        }
    }
}

impl From<Size> for PtySize {
    fn from(size: Size) -> Self {
        PtySize {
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
    Changed {
        offset: u64,
        change: Change,
    },
    Ready {
        next: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    Exited,
    InputRefused(String),
    Leader(bool),
    Snapshot {
        next: u64,
        size: Size,
        bytes: Vec<u8>,
    },
}

pub(crate) const INPUT_BYTES: usize = 256 * 1024;
const REPLY_BYTES: usize = 64 * 1024;

#[derive(Clone, Default)]
pub(crate) struct Budget(Arc<AtomicUsize>);

pub(crate) struct Charge {
    budget: Budget,
    bytes: usize,
}

impl Budget {
    pub(crate) fn reserve(&self, bytes: usize, limit: usize) -> Result<Charge> {
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|&total| total <= limit)
            })
            .map_err(|_| {
                Error::Io(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Terminal input queue is full",
                ))
            })?;
        Ok(Charge {
            budget: self.clone(),
            bytes,
        })
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.budget.0.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

type Output = Box<dyn FnMut(&[u8]) + Send>;
pub struct Emulator {
    pub change: Box<dyn FnMut(&Change) + Send>,
    pub snapshot: Option<Box<dyn Fn() -> io::Result<Vec<u8>> + Send>>,
}
type EmulatorFactory = Arc<dyn Fn(Input) -> io::Result<Emulator> + Send + Sync>;
type Resize = (Size, Option<oneshot::Sender<io::Result<()>>>);
type Bytes = (Box<[u8]>, Charge);

#[derive(Default)]
struct Writes {
    input: VecDeque<Bytes>,
    replies: VecDeque<Bytes>,
    sizes: VecDeque<Resize>,
    closed: bool,
}

#[derive(Clone)]
pub struct Input {
    writes: Arc<(Mutex<Writes>, std::sync::Condvar)>,
    input: Budget,
    replies: Budget,
}

impl Input {
    pub fn send(&self, control: Control) -> Result<()> {
        match control {
            Control::Input(bytes) => self.enqueue(bytes, false),
            Control::Resize(size) => self.resize(size, None),
            Control::TakeControl => {
                Err(Error::Other("Terminal control belongs to its host".into()))
            }
        }
    }

    pub fn reply(&self, bytes: Vec<u8>) -> Result<()> {
        self.enqueue(bytes, true)
    }

    fn enqueue(&self, bytes: Vec<u8>, reply: bool) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let (budget, limit) = if reply {
            (&self.replies, REPLY_BYTES)
        } else {
            (&self.input, INPUT_BYTES)
        };
        let charge = budget.reserve(bytes.len().max(64), limit)?;
        let (writes, wake) = &*self.writes;
        let mut writes = writes.lock().unwrap();
        if writes.closed {
            return Err(missing());
        }
        let queue = if reply {
            &mut writes.replies
        } else {
            &mut writes.input
        };
        queue.push_back((bytes.into_boxed_slice(), charge));
        wake.notify_all();
        Ok(())
    }

    fn resize(&self, size: Size, ack: Option<oneshot::Sender<io::Result<()>>>) -> Result<()> {
        let (writes, wake) = &*self.writes;
        let mut writes = writes.lock().unwrap();
        if writes.closed {
            return Err(missing());
        }
        if writes.sizes.len() == 32 {
            return Err(
                io::Error::new(io::ErrorKind::WouldBlock, "Terminal resize queue is full").into(),
            );
        }
        writes.sizes.push_back((size, ack));
        wake.notify_all();
        Ok(())
    }

    fn submit(&self, control: Control) -> Result<Option<oneshot::Receiver<io::Result<()>>>> {
        if let Control::Resize(size) = control {
            let (done, result) = oneshot::channel();
            self.resize(size, Some(done))?;
            return Ok(Some(result));
        }
        self.send(control)?;
        Ok(None)
    }

    fn next_write(&self) -> Option<Bytes> {
        let (writes, wake) = &*self.writes;
        let mut writes = writes.lock().unwrap();
        loop {
            if writes.closed {
                return None;
            }
            if let Some(write) = writes
                .replies
                .pop_front()
                .or_else(|| writes.input.pop_front())
            {
                return Some(write);
            }
            writes = wake.wait(writes).unwrap();
        }
    }

    fn next_size(&self) -> Option<Resize> {
        let (writes, wake) = &*self.writes;
        let mut writes = writes.lock().unwrap();
        loop {
            if writes.closed {
                return None;
            }
            if let Some(size) = writes.sizes.pop_front() {
                return Some(size);
            }
            writes = wake.wait(writes).unwrap();
        }
    }

    fn close(&self) {
        let (writes, wake) = &*self.writes;
        *writes.lock().unwrap() = Writes {
            closed: true,
            ..Writes::default()
        };
        wake.notify_all();
    }
}

pub struct Io {
    input: Input,
    output: Option<Output>,
}

impl Io {
    pub fn new() -> Self {
        Self {
            input: Input {
                writes: Arc::default(),
                input: Budget::default(),
                replies: Budget::default(),
            },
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
    snapshot_version: Option<String>,
    #[cfg(unix)]
    shell_scripts: Option<ShellScripts>,
    closing: bool,
    #[cfg(target_os = "linux")]
    broker: Option<broker::Broker>,
    #[cfg(target_os = "linux")]
    durable: HashMap<Id, Durable>,
}

#[cfg(target_os = "linux")]
struct Durable {
    workspace: String,
    cwd: PathBuf,
    pid: u32,
    processes: Arc<os::Session>,
}

#[cfg(target_os = "linux")]
impl From<broker::Metadata> for Durable {
    fn from(run: broker::Metadata) -> Self {
        Self {
            workspace: run.workspace,
            cwd: run.cwd,
            pid: run.pid,
            processes: Arc::new(os::Session::new(run.pid)),
        }
    }
}

const HISTORY_BYTES: usize = 8 * 1024 * 1024;
const HISTORY_EVENTS: usize = 8192;
pub(crate) const SNAPSHOT_BYTES: usize = (crate::calls::MAX_FRAME - 1024) / 4;

struct Reader {
    id: u64,
    wake: mpsc::Sender<()>,
    size: Option<Size>,
}

#[derive(Default)]
struct Journal {
    changes: VecDeque<Change>,
    next: u64,
    bytes: usize,
    closed: bool,
    readers: VecDeque<Reader>,
    next_reader: u64,
    size: Option<Size>,
    emulator: Option<Emulator>,
}

impl Journal {
    fn record(&mut self, change: Change) {
        if self.closed {
            return;
        }
        if let Some(emulator) = &mut self.emulator {
            (emulator.change)(&change);
        }
        if let Change::Resize(size) = &change {
            self.size = Some(*size);
        }
        self.bytes += output_len(&change);
        self.changes.push_back(change);
        self.next += 1;
        while (self.bytes > HISTORY_BYTES || self.changes.len() > HISTORY_EVENTS)
            && let Some(old) = self.changes.pop_front()
        {
            self.bytes -= output_len(&old);
        }
        self.wake_readers();
    }

    fn wake_readers(&mut self) {
        self.readers
            .retain_mut(|r| r.wake.try_send(()).is_ok() || !r.wake.is_closed());
    }

    fn leader(&self, viewer: u64) -> bool {
        self.readers.front().is_some_and(|r| r.id == viewer)
    }

    fn remember_size(&mut self, viewer: u64, size: Size) {
        if let Some(reader) = self.readers.iter_mut().find(|r| r.id == viewer) {
            reader.size = Some(size);
        }
    }

    fn leader_pending_size(&self) -> Option<Size> {
        let size = self.readers.front()?.size?;
        (self.size != Some(size)).then_some(size)
    }

    fn take_control(&mut self, viewer: u64) {
        if let Some(index) = self.readers.iter().position(|r| r.id == viewer)
            && index > 0
            && let Some(reader) = self.readers.remove(index)
        {
            self.readers.push_front(reader);
            self.wake_readers();
        }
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
    input: Input,
    wake: mpsc::Receiver<()>,
    offset: u64,
    replay_end: u64,
    viewer: u64,
    leadership: Option<bool>,
    deferred_resize: bool,
}

impl Feed {
    async fn recv(&mut self) -> Result<Event> {
        loop {
            {
                let journal = self.journal.lock().unwrap();
                let index = journal.index(self.offset)?;
                if !journal.closed && self.offset >= self.replay_end {
                    let leader = journal.leader(self.viewer);
                    if self.leadership != Some(leader) {
                        self.leadership = Some(leader);
                        return Ok(Event::Leader(leader));
                    }
                }
                if let Some(change) = journal.changes.get(index) {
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

impl Drop for Feed {
    fn drop(&mut self) {
        let mut journal = self.journal.lock().unwrap();
        let was_leader = journal.leader(self.viewer);
        journal.readers.retain(|r| r.id != self.viewer);
        if was_leader && let Some(size) = journal.leader_pending_size() {
            let _ = self.input.send(Control::Resize(size));
        }
        journal.wake_readers();
    }
}

struct Run {
    workspace: String,
    cwd: PathBuf,
    master: Arc<Mutex<Pty>>,
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    stopping: bool,
    #[cfg(unix)]
    pid: u32,
    processes: Arc<os::Session>,
    ended: Arc<AtomicBool>,
    input: Input,
    journal: Option<Arc<Mutex<Journal>>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.input.close();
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
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if std::mem::replace(&mut self.stopping, true) {
            return None;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let mut killer = self.killer.take()?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let master = self.master.clone();
        let processes = self.processes.clone();
        let ended = self.ended.clone();
        Some(move || {
            if !ended.load(Ordering::Acquire) {
                #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                {
                    master.lock().unwrap().kill_foreground();
                    let _ = killer.kill();
                }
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

    pub fn set_emulator(
        &self,
        factory: impl Fn(Input) -> io::Result<Emulator> + Send + Sync + 'static,
    ) {
        self.0.lock().unwrap().emulator = Some(Arc::new(factory));
    }

    pub fn set_snapshot_version(&self, version: String) {
        self.0.lock().unwrap().snapshot_version = Some(version);
    }

    pub fn set_shell_scripts(&self, scripts: ShellScripts) {
        #[cfg(unix)]
        {
            self.0.lock().unwrap().shell_scripts = Some(scripts);
        }
        #[cfg(not(unix))]
        let _ = scripts;
    }

    pub(crate) fn snapshot_version(&self) -> Option<String> {
        self.0.lock().unwrap().snapshot_version.clone()
    }

    #[cfg(target_os = "linux")]
    pub fn configure_broker(
        &self,
        runtime: PathBuf,
        config: PathBuf,
        program: PathBuf,
        service: bool,
    ) -> io::Result<()> {
        let broker = broker::Broker::new(&runtime, &config, program, service)?;
        let mut state = self.0.lock().unwrap();
        let mut durable = HashMap::new();
        for (id, metadata) in broker.entries() {
            if let Ok(stream) = broker.connect(id, broker::Request::Watch) {
                self.watch_broker(id, stream);
                durable.insert(id, Durable::from(metadata));
            }
        }
        if let Some((_, tabs)) = &state.socket {
            for (id, metadata) in &durable {
                tabs.add(id.0, &metadata.processes);
            }
        }
        state.durable = durable;
        state.broker = Some(broker);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn watch_broker(&self, id: Id, mut stream: std::os::unix::net::UnixStream) {
        let state = Arc::downgrade(&self.0);
        let _ = thread("PTY helper wait", move || {
            let _ = stream.read(&mut [0]);
            if let Some(state) = state.upgrade() {
                state.lock().unwrap().durable.remove(&id);
            }
        });
    }

    #[cfg(target_os = "linux")]
    pub fn update_broker_palette(&self, palette: Vec<u8>) {
        let (broker, ids) = {
            let state = self.0.lock().unwrap();
            let Some(broker) = state.broker.clone() else {
                return;
            };
            (broker, state.durable.keys().copied().collect::<Vec<_>>())
        };
        broker.set_palette(palette.clone());
        for id in ids {
            let _ = broker.command(id, broker::Request::Palette(palette.clone()));
        }
    }

    #[cfg(target_os = "linux")]
    fn pid(&self, id: Id) -> Option<u32> {
        self.0.lock().unwrap().runs.get(&id).map(|run| run.pid)
    }

    pub fn set_socket(&self, socket: PathBuf, tabs: Arc<Tabs>) {
        let mut state = self.0.lock().unwrap();
        #[cfg(target_os = "linux")]
        for (id, metadata) in &state.durable {
            tabs.add(id.0, &metadata.processes);
        }
        state.socket = Some((socket, tabs));
    }

    pub fn socket(cx: &App) -> Option<PathBuf> {
        let state = cx.try_global::<Self>()?.0.lock().unwrap();
        state.socket.as_ref().map(|(path, _)| path.clone())
    }

    pub fn broker_available(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.0.lock().unwrap().broker.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    pub fn can_restore(&self, workspace: &str, id: Id) -> bool {
        #[cfg(target_os = "linux")]
        return self.broker_for(workspace, id).is_ok();
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (workspace, id);
            false
        }
    }

    pub fn cwd(&self, id: u64) -> Option<PathBuf> {
        self.tab_context(id).map(|(_, cwd)| cwd)
    }

    pub(crate) fn tab_context(&self, id: u64) -> Option<(String, PathBuf)> {
        let state = self.0.lock().unwrap();
        #[cfg(target_os = "linux")]
        if let Some(run) = state.durable.get(&Id(id)) {
            return Some((run.workspace.clone(), run.cwd.clone()));
        }
        state
            .runs
            .get(&Id(id))
            .map(|r| (r.workspace.clone(), r.cwd.clone()))
    }

    pub(crate) fn live_terminals(&self) -> Vec<(u32, String)> {
        #[cfg(unix)]
        {
            let title = |cwd: &std::path::Path| {
                cwd.file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| cwd.display().to_string(), str::to_owned)
            };
            let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let runs = state
                .runs
                .values()
                .filter(|r| r.pid > 0 && !r.ended.load(Ordering::Acquire))
                .map(|r| (r.pid, title(&r.cwd)));
            #[cfg(target_os = "linux")]
            let runs = runs.chain(
                state
                    .durable
                    .values()
                    .filter(|d| d.pid > 0)
                    .map(|d| (d.pid, title(&d.cwd))),
            );
            runs.collect()
        }
        #[cfg(not(unix))]
        Vec::new()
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

    pub fn open_shell(
        &self,
        workspace: String,
        cwd: PathBuf,
        command: Option<CommandBuilder>,
        display: Option<DisplayEnv>,
    ) -> io::Result<Id> {
        self.spawn_shell(workspace, cwd, command.unwrap_or_else(shell), display, None)
            .map(|(id, _)| id)
    }

    pub(crate) fn type_line(&self, id: Id, line: String) -> Result<()> {
        self.type_bytes(id, format!("{line}\r").into_bytes())
    }

    fn type_bytes(&self, id: Id, bytes: Vec<u8>) -> Result<()> {
        let state = self.0.lock().unwrap();
        #[cfg(target_os = "linux")]
        if id.durable()
            && let Some(broker) = state.broker.clone()
        {
            drop(state);
            return broker.command(id, broker::Request::Input(bytes));
        }
        let run = state.runs.get(&id).ok_or_else(missing)?;
        run.input.send(Control::Input(bytes))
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
        #[cfg(target_os = "linux")]
        let broker = self.0.lock().unwrap().broker.clone();
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .all(|k| cmd.get_env(k).is_none_or(|v| v.is_empty()))
        {
            // An app started from Finder has no locale, and a shell then drops non-ASCII input.
            cmd.env("LANG", UTF8_LOCALE);
        }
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
        #[cfg(target_os = "linux")]
        if io.is_none()
            && let Some(broker) = broker
        {
            let (id, run) = broker.open(workspace, cwd, cmd)?;
            let run = Durable::from(run);
            if let Some(tabs) = tabs {
                tabs.add(id.0, &run.processes);
            }
            self.0.lock().unwrap().durable.insert(id, run);
            if let Ok(stream) = broker.connect(id, broker::Request::Watch) {
                self.watch_broker(id, stream);
            } else {
                self.0.lock().unwrap().durable.remove(&id);
            }
            return Ok((id, oneshot::channel().1));
        }
        #[cfg(unix)]
        if let Some(scripts) = self.0.lock().unwrap().shell_scripts
            && let Ok(dir) = shell::stage(scripts)
        {
            shell::integrate(&mut cmd, &dir);
        }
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
                .clone()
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
        let write_input = io.input();
        let resize_input = io.input();
        let run = Run {
            workspace,
            cwd,
            master,
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            killer: Some(child.clone_killer()),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            stopping: false,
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
            processes.before_reap();
            if child.wait().is_ok() {
                ended.store(true, Ordering::Release);
                #[cfg(not(any(target_os = "linux", target_os = "macos")))]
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
                while let Some((bytes, _charge)) = write_input.next_write() {
                    if writer.write_all(&bytes).is_err() {
                        write_input.close();
                        break;
                    }
                }
            })
        })
        .and_then(|()| {
            thread("PTY resize", move || {
                while let Some((size, ack)) = resize_input.next_size() {
                    let result = if let Some(journal) = &journal {
                        // Output from SIGWINCH must follow the resize in the journal.
                        let mut journal = journal.lock().unwrap();
                        resize(&read_master, size.into()).map(|()| {
                            journal.record(Change::Resize(size));
                        })
                    } else {
                        resize(&read_master, size.into())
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
        #[cfg(target_os = "linux")]
        if id.durable() {
            let broker = self.broker_for(workspace, id)?;
            broker.command(id, broker::Request::Close)?;
            self.0.lock().unwrap().durable.remove(&id);
            return Ok(());
        }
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

    #[cfg(target_os = "linux")]
    fn broker_for(&self, workspace: &str, id: Id) -> Result<broker::Broker> {
        let state = self.0.lock().unwrap();
        state
            .durable
            .get(&id)
            .filter(|run| run.workspace == workspace)
            .ok_or_else(missing)?;
        state.broker.clone().ok_or_else(missing)
    }

    fn subscribe(&self, attach: &Attach) -> Result<(Input, Feed, Option<Event>)> {
        let attach_size = attach.size.filter(|_| attach.controls);
        if let Some(size) = attach_size
            && !size.valid()
        {
            return Err(Error::Other("Invalid PTY grid size".into()));
        }
        let (input, master, journal, compatible) = {
            let state = self.0.lock().unwrap();
            let run = state
                .runs
                .get(&attach.id)
                .filter(|r| r.workspace == attach.workspace)
                .ok_or_else(missing)?;
            let journal = run.journal.clone().ok_or_else(missing)?;
            let advertised = attach
                .snapshot_version
                .as_deref()
                .filter(|_| attach.controls);
            (
                run.input.clone(),
                run.master.clone(),
                journal,
                advertised.is_some() && state.snapshot_version.as_deref() == advertised,
            )
        };
        let (tx, wake) = mpsc::channel(0);
        let mut log = journal.lock().unwrap();
        let needs_snapshot = match log.index(attach.offset) {
            Ok(_) => false,
            Err(error) => {
                let has_snapshot = log
                    .emulator
                    .as_ref()
                    .is_some_and(|emulator| emulator.snapshot.is_some());
                if compatible && attach.offset < log.next && has_snapshot {
                    true
                } else {
                    return Err(error);
                }
            }
        };
        let first = log.next - log.changes.len() as u64;
        let would_evict =
            !needs_snapshot && log.changes.len() >= HISTORY_EVENTS && attach.offset == first;
        let mut deferred_resize = false;
        if log.readers.is_empty()
            && !log.closed
            && let Some(size) = attach_size
            && log.size != Some(size)
        {
            if would_evict {
                deferred_resize = true;
            } else if master.lock().unwrap().resize(size.into()).is_ok() {
                log.record(Change::Resize(size));
            }
        }
        let mut snapshot = None;
        if needs_snapshot {
            let Some(encode) = log
                .emulator
                .as_ref()
                .and_then(|emulator| emulator.snapshot.as_ref())
            else {
                return Err(missing());
            };
            let bytes = encode()?;
            if bytes.len() > SNAPSHOT_BYTES {
                return Err(Error::Other(
                    "Terminal snapshot exceeds the connection limit".into(),
                ));
            }
            snapshot = Some(Event::Snapshot {
                next: log.next,
                size: log.size.unwrap_or_else(|| INITIAL_SIZE.into()),
                bytes,
            });
        }
        let viewer = log.next_reader;
        log.next_reader += 1;
        log.readers.push_back(Reader {
            id: viewer,
            wake: tx,
            size: attach_size,
        });
        Ok((
            input.clone(),
            Feed {
                journal: journal.clone(),
                input,
                wake,
                offset: if snapshot.is_some() {
                    log.next
                } else {
                    attach.offset
                },
                replay_end: log.next,
                viewer,
                leadership: None,
                deferred_resize,
            },
            snapshot,
        ))
    }
}

pub fn init(cx: &mut App) {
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

const UTF8_LOCALE: &str = if cfg!(target_os = "macos") {
    "en_US.UTF-8"
} else {
    "C.UTF-8"
};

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

#[cfg(target_os = "linux")]
pub fn run_broker(dir: PathBuf, cx: &mut App, palette: impl Fn(&[u8]) + 'static) {
    broker::run(dir, cx, palette);
}

pub(crate) struct Attach {
    pub workspace: String,
    pub id: Id,
    pub offset: u64,
    pub snapshot_version: Option<String>,
    pub controls: bool,
    pub size: Option<Size>,
}

pub(crate) async fn serve(mut pipe: Pipe, attach: Attach, cx: &AsyncApp) -> Result<()> {
    #[cfg(target_os = "linux")]
    if attach.id.durable() {
        let request = broker::Request::Attach {
            offset: attach.offset,
            snapshot_version: attach.snapshot_version,
            controls: attach.controls,
            size: attach.size,
        };
        let workspace = attach.workspace;
        let id = attach.id;
        let socket = cx
            .update(|cx| {
                let ptys = Ptys::get(cx);
                crate::blocking::run(cx, move || {
                    ptys.broker_for(&workspace, id)?.connect(id, request)
                })
            })
            .await;
        return match socket {
            Ok(stream) => broker::bridge(stream, pipe)?.wait().await,
            Err(error) => pipe.send(&Err::<(), _>(error.to_string())).await,
        };
    }
    let controls = attach.controls;
    let subscription = cx.update(|cx| {
        let ptys = Ptys::get(cx);
        crate::blocking::run(cx, move || ptys.subscribe(&attach))
    });
    let (input, mut feed, snapshot) = match subscription.await {
        Ok(subscription) => subscription,
        Err(error) => return pipe.send(&Err::<(), _>(error.to_string())).await,
    };
    pipe.send(&Ok::<_, String>(controls.then_some(true)))
        .await?;
    if let Some(snapshot) = snapshot {
        pipe.send(&snapshot).await?;
    }
    while feed.offset < feed.replay_end {
        pipe.send(&feed.recv().await?).await?;
    }
    if feed.deferred_resize {
        let log = feed.journal.lock().unwrap();
        if log.leader(feed.viewer)
            && let Some(size) = log.leader_pending_size()
        {
            let _ = input.send(Control::Resize(size));
        }
    }
    pipe.send(&Event::Ready {
        next: feed.offset,
        host: hostname(),
    })
    .await?;
    let Pipe { mut tx, mut rx } = pipe;
    let (mut refusals, mut refused) = mpsc::channel(0);
    let journal = feed.journal.clone();
    let viewer = feed.viewer;
    let control = async {
        while let Some(bytes) = rx.next().await {
            let control = crate::calls::decode(&bytes)?;
            if let Control::Resize(size) = &control
                && !size.valid()
            {
                return Err(Error::Other("Invalid PTY grid size".into()));
            }
            let submitted = apply_control(&journal, &input, viewer, control);
            match submitted {
                Ok(Some(resized)) => resized.await.map_err(|_| missing())??,
                Err(Error::Io(error))
                    if controls
                        && matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::PermissionDenied
                        ) =>
                {
                    refusals
                        .send(Event::InputRefused(error.to_string()))
                        .await
                        .map_err(|_| crate::calls::closed())?;
                }
                Ok(None) => {}
                Err(error) => return Err(error),
            }
        }
        Err(crate::calls::closed())
    };
    let send = async {
        loop {
            let next = feed.recv();
            pin_mut!(next);
            let event = match select(refused.next(), next).await {
                futures::future::Either::Right((event, _)) => event?,
                futures::future::Either::Left((Some(event), _)) => event,
                futures::future::Either::Left((None, _)) => return Err(crate::calls::closed()),
            };
            if !controls && matches!(event, Event::Leader(_)) {
                continue;
            }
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

fn apply_control(
    journal: &Mutex<Journal>,
    input: &Input,
    viewer: u64,
    control: Control,
) -> Result<Option<oneshot::Receiver<io::Result<()>>>> {
    let mut journal = journal.lock().unwrap();
    match control {
        Control::TakeControl => {
            journal.take_control(viewer);
            match journal.leader_pending_size() {
                Some(size) => input.submit(Control::Resize(size)),
                None => Ok(None),
            }
        }
        Control::Resize(size) => {
            journal.remember_size(viewer, size);
            if journal.leader(viewer) {
                input.submit(Control::Resize(size))
            } else {
                Ok(None)
            }
        }
        control @ Control::Input(_) if journal.leader(viewer) => input.submit(control),
        Control::Input(_) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Another viewer controls this terminal",
        )
        .into()),
    }
}
