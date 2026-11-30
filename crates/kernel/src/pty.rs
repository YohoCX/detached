//! Live PTYs and their ordered I/O on the owning kernel.

use std::collections::{HashMap, hash_map::Entry};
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
use futures::{SinkExt, StreamExt, pin_mut};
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
    Resize {
        cols: u16,
        rows: u16,
        pixel_width: u16,
        pixel_height: u16,
    },
}

impl From<PtySize> for Control {
    fn from(size: PtySize) -> Self {
        Self::Resize {
            cols: size.cols,
            rows: size.rows,
            pixel_width: size.pixel_width,
            pixel_height: size.pixel_height,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Event {
    Output(Vec<u8>),
    Exited,
}

enum Command {
    Apply(Control, Option<oneshot::Sender<io::Result<()>>>),
    Stop,
}

type Output = Box<dyn FnMut(&[u8]) + Send>;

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
    closing: bool,
}

type Subscriber = (mpsc::Sender<Vec<u8>>, oneshot::Sender<()>);
type Subscribers = Arc<Mutex<Vec<Subscriber>>>;
type Feed = (Input, mpsc::Receiver<Vec<u8>>, oneshot::Receiver<()>);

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
    subscribers: Subscribers,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.input.0.send(Command::Stop);
        for (_, closed) in self.subscribers.lock().unwrap().drain(..) {
            let _ = closed.send(());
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

    pub fn local_shell(
        &self,
        workspace: String,
        cwd: PathBuf,
        command: Option<CommandBuilder>,
        display: Option<DisplayEnv>,
        io: Io,
    ) -> io::Result<(Local, oneshot::Receiver<()>)> {
        let cmd = command.unwrap_or_else(shell);
        let (id, exited) = self.spawn_shell(workspace, cwd, cmd, display, io)?;
        Ok((Local { id, ptys: self.clone() }, exited))
    }

    pub fn local_plugin(
        &self,
        workspace: String,
        spec: Spec,
        io: Io,
    ) -> io::Result<(Local, oneshot::Receiver<()>)> {
        let (id, exited) = self.spawn_plugin(workspace, spec, io)?;
        Ok((Local { id, ptys: self.clone() }, exited))
    }

    pub fn open_plugin(&self, workspace: String, spec: Spec) -> io::Result<Id> {
        self.spawn_plugin(workspace, spec, Io::new())
            .map(|(id, _)| id)
    }

    pub(crate) fn open_shell(
        &self,
        workspace: String,
        cwd: PathBuf,
        command: Option<CommandBuilder>,
        display: Option<DisplayEnv>,
    ) -> io::Result<Id> {
        self.spawn_shell(
            workspace,
            cwd,
            command.unwrap_or_else(shell),
            display,
            Io::new(),
        )
        .map(|(id, _)| id)
    }

    fn spawn_shell(
        &self,
        workspace: String,
        cwd: PathBuf,
        mut cmd: CommandBuilder,
        display: Option<DisplayEnv>,
        io: Io,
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
        io: Io,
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
        io: Io,
        temporary: Option<Arc<tempfile::TempDir>>,
    ) -> io::Result<(Id, oneshot::Receiver<()>)> {
        if !cwd.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                cwd.display().to_string(),
            ));
        }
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
        let (read_master, subscribers) = (Arc::downgrade(&master), Subscribers::default());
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
            subscribers: subscribers.clone(),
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
                            subscribers
                                .lock()
                                .unwrap()
                                .retain_mut(|(tx, _)| tx.try_send(bytes.to_vec()).is_ok());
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
                        Control::Resize {
                            cols,
                            rows,
                            pixel_width,
                            pixel_height,
                        } => resize(
                            &read_master,
                            PtySize {
                                cols,
                                rows,
                                pixel_width,
                                pixel_height,
                            },
                        ),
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

    fn subscribe(&self, workspace: &str, id: Id) -> Result<Feed> {
        let state = self.0.lock().unwrap();
        let run = state
            .runs
            .get(&id)
            .filter(|r| r.workspace == workspace)
            .ok_or_else(missing)?;
        let (tx, rx) = mpsc::channel(16);
        let (closed, exit) = oneshot::channel();
        let mut subscribers = run.subscribers.lock().unwrap();
        subscribers.retain(|(tx, _)| !tx.is_closed());
        subscribers.push((tx, closed));
        Ok((run.input.clone(), rx, exit))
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
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty PTY size"));
    }
    let master = master.upgrade().ok_or(io::ErrorKind::BrokenPipe)?;
    master.lock().unwrap().resize(size)
}

fn shell() -> CommandBuilder {
    if cfg!(windows) {
        CommandBuilder::new("powershell")
    } else {
        CommandBuilder::new_default_prog()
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

pub(crate) async fn serve(mut pipe: Pipe, workspace: String, id: Id, cx: &AsyncApp) -> Result<()> {
    let subscription = cx.update(|cx| Ptys::get(cx).subscribe(&workspace, id));
    let (input, mut output, exit) = match subscription {
        Ok(subscription) => {
            pipe.send(&Ok::<_, String>(())).await?;
            subscription
        }
        Err(error) => return pipe.send(&Err::<(), _>(error.to_string())).await,
    };
    let Pipe { mut tx, mut rx } = pipe;
    let control = async {
        while let Some(control) = rx.next().await {
            input.apply(crate::calls::decode(&control)?).await?;
        }
        Err(crate::calls::closed())
    };
    let send = async {
        while let Some(bytes) = output.next().await {
            tx.send(crate::calls::encode(&Event::Output(bytes))?)
                .await
                .map_err(|_| crate::calls::closed())?;
        }
        exit.await.map_err(|_| Error::Other("PTY subscriber fell behind".into()))?;
        tx.send(crate::calls::encode(&Event::Exited)?)
            .await
            .map_err(|_| crate::calls::closed())
    };
    pin_mut!(control, send);
    select(control, send).await.factor_first().0
}

#[cfg(all(test, unix))]
mod tests {
    use std::cell::RefCell;

    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn a_hosted_plugin_uses_its_spec_and_releases_its_id_on_exit(cx: &mut TestAppContext) {
        let dir = crate::boot(cx);
        let ptys = cx.read(Ptys::get);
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
        let (input, output, exit) = ptys.subscribe("workspace", id).unwrap();
        input.send(Control::Input(b"go\n".to_vec()));
        let output = RefCell::new((output, Vec::new()));
        crate::wait_until(cx, |_| {
            let (rx, bytes) = &mut *output.borrow_mut();
            while let Ok(chunk) = rx.try_recv() {
                bytes.extend(chunk);
            }
            String::from_utf8_lossy(bytes).contains("plugin approved/none")
        });
        cx.foreground_executor().block_test(exit).unwrap();
        assert!(ptys.cwd(id.as_u64()).is_none());
    }
}
