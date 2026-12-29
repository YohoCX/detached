//! A Unix helper owns a hosted PTY independently of the desktop or host service.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use detached_core::error::Result;
use detached_core::store;
use futures::channel::{mpsc, oneshot};
use futures::{FutureExt, SinkExt, StreamExt};
use gpui::App;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::{Id, Place, Ptys, thread};
use crate::calls::{self, Pipe};

mod fds;
#[cfg(test)]
mod tests;

const IDLE: Duration = Duration::from_secs(30 * 60);
const START: Duration = Duration::from_secs(8);
// sun_path is 104 bytes on macOS (108 on Linux), including the trailing NUL.
const MAX_SOCKET_PATH: usize = 103;

fn socket_path_len(root: &Path) -> usize {
    root.join("0000000000000000")
        .join("io")
        .as_os_str()
        .as_bytes()
        .len()
}

fn runtime_fits(runtime: &Path) -> bool {
    socket_path_len(&runtime.join("dt-pty-0000000000000000")) <= MAX_SOCKET_PATH
}

fn user_runtime_dir_for(tmpdir: Option<&Path>, uid: u32) -> PathBuf {
    let name = format!("dt-{uid}");
    if let Some(dir) = tmpdir.filter(|p| p.is_absolute()) {
        let candidate = dir.join(&name);
        if runtime_fits(&candidate) {
            return candidate;
        }
    }
    PathBuf::from("/tmp").join(name)
}

fn runtime_dir_for(xdg: Option<&Path>, tmpdir: Option<&Path>, uid: u32) -> io::Result<PathBuf> {
    if let Some(dir) = xdg.filter(|p| p.is_absolute() && p.is_dir() && runtime_fits(p))
        && detached_core::os::ensure_private_dir(dir).is_ok()
    {
        return Ok(dir.to_path_buf());
    }
    let tmpdir = tmpdir.filter(|p| p.is_absolute() && p.is_dir());
    let dir = user_runtime_dir_for(tmpdir, uid);
    detached_core::os::ensure_private_dir(&dir)?;
    Ok(dir)
}

pub(super) fn runtime_dir() -> io::Result<Option<PathBuf>> {
    let xdg = cfg!(target_os = "linux")
        .then(|| std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from))
        .flatten();
    let tmpdir = (!cfg!(target_os = "linux"))
        .then(|| std::env::var_os("TMPDIR").map(PathBuf::from))
        .flatten();
    runtime_dir_for(xdg.as_deref(), tmpdir.as_deref(), detached_core::os::euid()).map(Some)
}

#[derive(Clone)]
pub(super) struct Broker {
    root: PathBuf,
    program: PathBuf,
    service: bool,
    palette: Arc<Mutex<Vec<u8>>>,
}

#[derive(Deserialize, Serialize)]
struct Launch {
    #[serde(flatten)]
    place: Place,
    argv: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    controlling_tty: bool,
    #[serde(default)]
    palette: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Metadata {
    #[serde(flatten)]
    pub(super) place: Place,
    pub(super) pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) broker_pid: Option<u32>,
}

#[derive(Deserialize, Serialize)]
pub(super) enum Request {
    Attach {
        offset: u64,
        snapshot_version: Option<String>,
        controls: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<super::Size>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        from_kept: bool,
    },
    Input(Vec<u8>),
    Palette(Vec<u8>),
    Watch,
    Close,
}

impl Broker {
    pub(super) fn new(
        runtime: &Path,
        config: &Path,
        program: PathBuf,
        service: bool,
    ) -> io::Result<Self> {
        let hash = config
            .as_os_str()
            .as_bytes()
            .iter()
            .fold(0xcbf29ce484222325u64, |hash, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
            });
        let root = runtime.join(format!("dt-pty-{hash:016x}"));
        if socket_path_len(&root) > MAX_SOCKET_PATH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Terminal socket path exceeds the Unix socket limit",
            ));
        }
        detached_core::os::ensure_private_dir(&root)?;
        Ok(Self {
            root,
            program,
            service,
            palette: Arc::default(),
        })
    }

    pub(super) fn set_palette(&self, palette: Vec<u8>) {
        *self.palette.lock().unwrap() = palette;
    }

    fn path(&self, id: Id) -> PathBuf {
        self.root.join(format!("{:016x}", id.as_u64()))
    }

    pub(super) fn metadata(&self, id: Id) -> Option<Metadata> {
        serde_json::from_slice(&fs::read(self.path(id).join("info.json")).ok()?).ok()
    }

    pub(super) fn rename(&self, id: Id, name: Option<String>) -> Result<()> {
        let mut info = self.metadata(id).ok_or_else(super::missing)?;
        info.place.name = name;
        store::atomic(
            &self.path(id).join("info.json"),
            &serde_json::to_vec(&info)?,
        )
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = (Id, Metadata)> + '_ {
        fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let name = entry.ok()?.file_name();
                let id = Id(u64::from_str_radix(name.to_str()?, 16).ok()?);
                Some((id, self.metadata(id)?))
            })
    }

    pub(super) fn open(
        &self,
        place: Place,
        command: super::CommandBuilder,
    ) -> io::Result<(Id, Metadata)> {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let id = Id(u64::from_le_bytes(random) | super::BROKER_ID);
        let dir = self.path(id);
        fs::DirBuilder::new().mode(0o700).create(&dir)?;

        let launched = self.launch(&dir, place, command);
        if launched.is_err() {
            cleanup(&dir);
        }
        launched.map(|metadata| (id, metadata))
    }

    fn launch(
        &self,
        dir: &Path,
        place: Place,
        command: super::CommandBuilder,
    ) -> io::Result<Metadata> {
        let mut launch = if cfg!(target_os = "linux") && self.service {
            let mut launch = Command::new("systemd-run");
            launch.args(["--user", "--scope", "--quiet", "--collect", "--"]);
            launch.arg(&self.program);
            launch
        } else {
            let mut launch = Command::new(&self.program);
            detached_core::os::detach_session(&mut launch);
            launch
        };
        fds::cloexec_inherited(&mut launch);
        let mut child = launch
            .arg("--pty-broker")
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("Missing terminal helper input"))?;
        let mut ready = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Missing terminal helper output"))?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        thread("PTY helper start", move || {
            let _ = tx.send(read_start(&mut ready));
            drop(ready);
            let _ = child.wait();
        })?;
        let mut env: Vec<(OsString, OsString)> = command
            .iter_full_env_as_str()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        env.extend(std::env::vars_os().filter_map(|(key, _)| {
            let value = command.get_env(&key)?;
            (key.to_str().is_none() || value.to_str().is_none())
                .then(|| (key.clone(), value.to_owned()))
        }));
        let frame = calls::encode(&Launch {
            place,
            argv: command.get_argv().clone(),
            env,
            controlling_tty: command.get_controlling_tty(),
            palette: self.palette.lock().unwrap().clone(),
        })
        .map_err(io::Error::other)?;
        input.write_all(&frame)?;
        let info = rx.recv_timeout(START).map_err(io::Error::other)??;
        input.write_all(&[1])?;
        Ok(info)
    }

    pub(super) fn connect(&self, id: Id, request: Request) -> Result<UnixStream> {
        let mut stream = UnixStream::connect(self.path(id).join("io"))?;
        stream.set_write_timeout(Some(START))?;
        stream.write_all(&calls::encode(&request)?)?;
        stream.set_write_timeout(None)?;
        Ok(stream)
    }

    pub(super) fn command(&self, id: Id, request: Request) -> Result<()> {
        let mut stream = self.connect(id, request)?;
        stream.set_read_timeout(Some(START))?;
        read_json::<std::result::Result<(), String>>(&mut stream)?
            .map_err(detached_core::error::Error::Other)
    }
}

fn read_start(reader: &mut impl Read) -> io::Result<Metadata> {
    let response: std::result::Result<Metadata, String> =
        read_json(reader).map_err(io::Error::other)?;
    response.map_err(io::Error::other)
}

fn read_frame(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0; 4];
    reader.read_exact(&mut header)?;
    let len = u32::from_be_bytes(header) as usize;
    if len > calls::MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Terminal frame exceeds limit",
        ));
    }
    let mut frame = vec![0; 4 + len];
    frame[..4].copy_from_slice(&header);
    reader.read_exact(&mut frame[4..])?;
    Ok(frame)
}

fn read_json<T: DeserializeOwned>(reader: &mut impl Read) -> Result<T> {
    calls::decode(&read_frame(reader)?)
}

pub(super) struct Bridge {
    socket: UnixStream,
    done: oneshot::Receiver<()>,
    flushed: oneshot::Receiver<()>,
}

impl Bridge {
    pub(super) async fn wait(&mut self) -> Result<()> {
        let _ = (&mut self.done).await;
        Ok(())
    }

    async fn flush(&mut self) {
        let _ = (&mut self.flushed).await;
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

pub(super) fn bridge(mut stream: UnixStream, pipe: Pipe) -> Result<Bridge> {
    let mut reader = stream.try_clone()?;
    let socket = stream.try_clone()?;
    let Pipe { mut tx, mut rx } = pipe;
    let (finished, done) = oneshot::channel();
    let (flushing, flushed) = oneshot::channel();
    let bridge = Bridge {
        socket,
        done,
        flushed,
    };
    thread("PTY socket read", move || {
        futures::executor::block_on(async {
            while let Ok(frame) = read_frame(&mut reader) {
                if tx.send(frame).await.is_err() {
                    break;
                }
            }
        });
        let _ = reader.shutdown(Shutdown::Both);
        let _ = finished.send(());
    })?;
    thread("PTY socket write", move || {
        futures::executor::block_on(async {
            while let Some(frame) = rx.next().await {
                if stream.write_all(&frame).is_err() {
                    break;
                }
            }
        });
        let _ = stream.shutdown(Shutdown::Both);
        let _ = flushing.send(());
    })?;
    Ok(bridge)
}

type SocketId = (u64, u64);

fn socket_id(path: &Path) -> io::Result<SocketId> {
    let meta = fs::symlink_metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

fn socket_present(path: &Path, id: SocketId) -> bool {
    socket_id(path).is_ok_and(|current| current == id)
}

fn socket_replaced(path: &Path, id: SocketId) -> bool {
    socket_id(path).is_ok_and(|current| current != id)
}

fn cleanup(dir: &Path) {
    let _ = fs::remove_file(dir.join("io"));
    let _ = fs::remove_file(dir.join("info.json"));
    let _ = fs::remove_dir(dir);
}

fn quit(cx: &mut App) {
    // Linux's event loop drops a quit issued before it starts running.
    crate::spawn(cx, async |cx| cx.update(|cx| cx.quit())).detach();
}

fn reply(stream: &mut UnixStream, result: Result<()>) {
    let result = result.map_err(|error| error.to_string());
    if let Ok(frame) = calls::encode(&result) {
        let _ = stream.write_all(&frame);
    }
}

fn accept(
    listener: &UnixListener,
    socket: (&Path, SocketId),
    mut accepted: mpsc::Sender<UnixStream>,
    accepting: &AtomicUsize,
    listening: &AtomicBool,
) {
    let mut activity = Instant::now();
    while !listening.load(Ordering::Acquire) && activity.elapsed() < IDLE {
        match listener.accept() {
            Ok((stream, _)) => {
                activity = Instant::now();
                // macOS hands out accepted sockets nonblocking like their listener.
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                if futures::executor::block_on(accepted.send(stream)).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if !socket_present(socket.0, socket.1) {
                    break;
                }
                if accepting.load(Ordering::Acquire) != 0 {
                    activity = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => break,
        }
    }
}

struct BrokerRun {
    ptys: Ptys,
    id: Id,
    workspace: String,
    dir: PathBuf,
    socket_path: PathBuf,
    socket_id: SocketId,
    leases: Arc<AtomicUsize>,
    closed: Arc<AtomicBool>,
    ended: futures::future::Shared<oneshot::Receiver<bool>>,
}

fn watch(
    stream: UnixStream,
    leases: Arc<AtomicUsize>,
    ended: futures::future::Shared<oneshot::Receiver<bool>>,
    cx: &mut App,
) {
    let Ok(mut reader) = stream.try_clone() else {
        return;
    };
    leases.fetch_add(1, Ordering::Release);
    let (done, closed) = oneshot::channel();
    let held = leases.clone();
    if thread("PTY watch", move || {
        let mut buf = [0];
        while match reader.read(&mut buf) {
            Ok(n) => n > 0,
            Err(e) => e.kind() == io::ErrorKind::Interrupted,
        } {}
        held.fetch_sub(1, Ordering::Release);
        let _ = done.send(());
    })
    .is_err()
    {
        leases.fetch_sub(1, Ordering::Release);
        return;
    }
    cx.spawn(async move |_| {
        let _ = futures::future::select(ended, closed).await;
        let _ = stream.shutdown(Shutdown::Both);
    })
    .detach();
}

async fn serve_connections(
    run: BrokerRun,
    mut connections: mpsc::Receiver<UnixStream>,
    palette: impl Fn(&[u8]) + 'static,
    cx: &mut gpui::AsyncApp,
) {
    while let Some(mut stream) = connections.next().await {
        let request = cx
            .update(|cx| {
                crate::blocking::run(cx, move || {
                    stream.set_read_timeout(Some(START))?;
                    let request = read_json::<Request>(&mut stream)?;
                    stream.set_read_timeout(None)?;
                    Ok::<_, detached_core::error::Error>((stream, request))
                })
            })
            .await;
        let Ok((mut stream, request)) = request else {
            continue;
        };
        match request {
            Request::Attach {
                offset,
                snapshot_version,
                controls,
                size,
                from_kept,
            } => {
                let (local, remote) = Pipe::pair();
                run.leases.fetch_add(1, Ordering::Release);
                let Ok(mut bridge) = bridge(stream, remote) else {
                    run.leases.fetch_sub(1, Ordering::Release);
                    continue;
                };
                let leases = run.leases.clone();
                let attach = super::Attach {
                    workspace: run.workspace.clone(),
                    id: run.id,
                    offset,
                    snapshot_version,
                    controls,
                    size,
                    from_kept,
                };
                cx.update(|cx| {
                    crate::spawn(cx, async move |cx| {
                        let _ = super::serve(local, attach, cx).await;
                        bridge.flush().await;
                        leases.fetch_sub(1, Ordering::Release);
                    })
                    .detach()
                });
            }
            Request::Watch => {
                let leases = run.leases.clone();
                let ended = run.ended.clone();
                cx.update(|cx| watch(stream, leases, ended, cx));
            }
            Request::Input(bytes) => reply(&mut stream, run.ptys.type_bytes(run.id, bytes)),
            Request::Palette(bytes) => {
                palette(&bytes);
                reply(&mut stream, Ok(()));
            }
            Request::Close => {
                let host = run.ptys.clone();
                let workspace = run.workspace.clone();
                let id = run.id;
                let result = cx
                    .update(|cx| crate::blocking::run(cx, move || host.close(&workspace, id)))
                    .await;
                let ok = result.is_ok();
                reply(&mut stream, result);
                if ok {
                    run.closed.store(true, Ordering::Release);
                    break;
                }
            }
        }
    }
    if !run.closed.load(Ordering::Acquire) {
        let host = run.ptys.clone();
        let workspace = run.workspace.clone();
        let id = run.id;
        let _ = cx
            .update(|cx| crate::blocking::run(cx, move || host.close(&workspace, id)))
            .await;
    }
    let deadline = Instant::now() + START;
    while run.leases.load(Ordering::Acquire) != 0 && Instant::now() < deadline {
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
    }
    if !socket_replaced(&run.socket_path, run.socket_id) {
        cleanup(&run.dir);
    }
    cx.update(|cx| cx.quit());
}

pub(super) fn run(dir: PathBuf, cx: &mut App, palette: impl Fn(&[u8]) + 'static) {
    let ptys = Ptys::get(cx);
    let mut input = io::stdin().lock();
    let socket_path = dir.join("io");
    let setup = (|| -> Result<_> {
        let launch: Launch = read_json(&mut input)?;
        palette(&launch.palette);
        let mut command = if launch.argv.is_empty() {
            super::CommandBuilder::new_default_prog()
        } else {
            super::CommandBuilder::from_argv(launch.argv)
        };
        command.env_clear();
        command.set_controlling_tty(launch.controlling_tty);
        for (key, value) in launch.env {
            command.env(key, value);
        }
        let listener = UnixListener::bind(&socket_path)?;
        listener.set_nonblocking(true)?;
        let socket_id = socket_id(&socket_path)?;
        let (id, exited) = ptys.spawn_shell(launch.place.clone(), Some(command), None, None)?;
        let info = Metadata {
            place: launch.place,
            pid: ptys.pid(id).ok_or_else(super::missing)?,
            broker_pid: Some(std::process::id()),
        };
        Ok((listener, socket_id, id, exited, info))
    })();
    let (listener, socket_id, id, exited, info) = match setup {
        Ok(setup) => setup,
        Err(error) => {
            if let Ok(frame) = calls::encode(&Err::<Metadata, _>(error.to_string())) {
                let mut stdout = io::stdout().lock();
                let _ = stdout.write_all(&frame).and_then(|()| stdout.flush());
            }
            quit(cx);
            return;
        }
    };
    let workspace = info.place.workspace.clone();
    let ready = (|| -> Result<()> {
        let data = serde_json::to_vec(&info)?;
        store::atomic(&dir.join("info.json"), &data)?;
        {
            let mut stdout = io::stdout().lock();
            stdout.write_all(&calls::encode(&Ok::<_, String>(info))?)?;
            stdout.flush()?;
        }
        let mut confirm = [0];
        input.read_exact(&mut confirm)?;
        if confirm != [1] {
            return Err(io::Error::other("Invalid terminal helper handshake").into());
        }
        Ok(())
    })();
    if ready.is_err() {
        cleanup(&dir);
        quit(cx);
        return;
    }
    let (accepted, connections) = mpsc::channel(16);
    let leases = Arc::new(AtomicUsize::new(0));
    let accepting = leases.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let listening = closed.clone();
    let accept_path = socket_path.clone();
    let started = thread("PTY socket accept", move || {
        accept(
            &listener,
            (&accept_path, socket_id),
            accepted,
            &accepting,
            &listening,
        );
    });
    if started.is_err() {
        cleanup(&dir);
        quit(cx);
        return;
    }
    let ended = exited.shared();
    let exited = ended.clone();
    let watch_closed = closed.clone();
    cx.spawn(async move |_| {
        let _ = exited.await;
        watch_closed.store(true, Ordering::Release);
    })
    .detach();
    let run = BrokerRun {
        ptys,
        id,
        workspace,
        dir,
        socket_path,
        socket_id,
        leases,
        closed,
        ended,
    };
    crate::spawn(cx, async move |cx| {
        serve_connections(run, connections, palette, cx).await;
    })
    .detach();
}
