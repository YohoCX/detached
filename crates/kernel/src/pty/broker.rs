//! A Unix helper owns a hosted PTY independently of the desktop or host service.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use detached_core::error::Result;
use futures::channel::{mpsc, oneshot};
use futures::{FutureExt, SinkExt, StreamExt};
use gpui::App;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::{Id, Ptys, thread};
use crate::calls::{self, Pipe};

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

#[cfg(any(not(target_os = "linux"), test))]
fn runtime_fits(runtime: &Path) -> bool {
    socket_path_len(&runtime.join("dt-pty-0000000000000000")) <= MAX_SOCKET_PATH
}

#[cfg(any(not(target_os = "linux"), test))]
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

pub(super) fn runtime_dir() -> io::Result<Option<PathBuf>> {
    #[cfg(target_os = "linux")]
    {
        Ok(std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let tmpdir = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir());
        let dir = user_runtime_dir_for(tmpdir.as_deref(), detached_core::os::euid());
        detached_core::os::ensure_private_dir(&dir)?;
        Ok(Some(dir))
    }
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
    workspace: String,
    cwd: PathBuf,
    argv: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    controlling_tty: bool,
    #[serde(default)]
    palette: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Metadata {
    pub(super) workspace: String,
    pub(super) cwd: PathBuf,
    pub(super) pid: u32,
}

#[derive(Deserialize, Serialize)]
pub(super) enum Request {
    Attach {
        offset: u64,
        snapshot_version: Option<String>,
        controls: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<super::Size>,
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
        workspace: String,
        cwd: PathBuf,
        command: super::CommandBuilder,
    ) -> io::Result<(Id, Metadata)> {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let id = Id(u64::from_le_bytes(random) | super::BROKER_ID);
        let dir = self.path(id);
        fs::DirBuilder::new().mode(0o700).create(&dir)?;

        let launched = self.launch(&dir, workspace, cwd, command);
        if launched.is_err() {
            cleanup(&dir);
        }
        launched.map(|metadata| (id, metadata))
    }

    fn launch(
        &self,
        dir: &Path,
        workspace: String,
        cwd: PathBuf,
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
            workspace,
            cwd,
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

fn cleanup(dir: &Path) {
    let _ = fs::remove_file(dir.join("io"));
    let _ = fs::remove_file(dir.join("info.json"));
    let _ = fs::remove_dir(dir);
}

fn accept(
    listener: &UnixListener,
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
                if accepting.load(Ordering::Acquire) != 0 {
                    activity = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => break,
        }
    }
}

pub(super) fn run(dir: PathBuf, cx: &mut App, palette: impl Fn(&[u8]) + 'static) {
    let ptys = Ptys::get(cx);
    let mut input = io::stdin().lock();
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
        let listener = UnixListener::bind(dir.join("io"))?;
        listener.set_nonblocking(true)?;
        let (id, exited) = ptys.spawn_shell(
            launch.workspace.clone(),
            launch.cwd.clone(),
            command,
            None,
            None,
        )?;
        let info = Metadata {
            workspace: launch.workspace,
            cwd: launch.cwd,
            pid: ptys.pid(id).ok_or_else(super::missing)?,
        };
        Ok((listener, id, exited, info))
    })();
    let (listener, id, exited, info) = match setup {
        Ok(setup) => setup,
        Err(error) => {
            if let Ok(frame) = calls::encode(&Err::<Metadata, _>(error.to_string())) {
                let mut stdout = io::stdout().lock();
                let _ = stdout.write_all(&frame).and_then(|()| stdout.flush());
            }
            cx.quit();
            return;
        }
    };
    let workspace = info.workspace.clone();
    let ready = (|| -> Result<()> {
        let data = serde_json::to_vec(&info)?;
        fs::write(dir.join("info.json"), data)?;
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
        cx.quit();
        return;
    }
    let (accepted, mut connections) = mpsc::channel(16);
    let leases = Arc::new(AtomicUsize::new(0));
    let accepting = leases.clone();
    let closed = Arc::new(AtomicBool::new(false));
    let listening = closed.clone();
    let started = thread("PTY socket accept", move || {
        accept(&listener, accepted, &accepting, &listening);
    });
    if started.is_err() {
        cx.quit();
        return;
    }
    let ended = exited.shared();
    let exited = ended.clone();
    cx.spawn(async move |_| {
        let _ = exited.await;
        closed.store(true, Ordering::Release);
    })
    .detach();
    crate::spawn(cx, async move |cx| {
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
            if let Request::Attach {
                offset,
                snapshot_version,
                controls,
                size,
            } = request
            {
                let (local, remote) = Pipe::pair();
                leases.fetch_add(1, Ordering::Release);
                let Ok(mut bridge) = bridge(stream, remote) else {
                    leases.fetch_sub(1, Ordering::Release);
                    continue;
                };
                let leases = leases.clone();
                let attach = super::Attach {
                    workspace: workspace.clone(),
                    id,
                    offset,
                    snapshot_version,
                    controls,
                    size,
                };
                cx.update(|cx| {
                    crate::spawn(cx, async move |cx| {
                        let _ = super::serve(local, attach, cx).await;
                        bridge.flush().await;
                        leases.fetch_sub(1, Ordering::Release);
                    })
                    .detach()
                });
                continue;
            }
            if matches!(request, Request::Watch) {
                let ended = ended.clone();
                cx.update(|cx| {
                    cx.spawn(async move |_| {
                        let _ = ended.await;
                        let _ = stream.shutdown(Shutdown::Both);
                    })
                    .detach()
                });
                continue;
            }
            let result = match request {
                Request::Input(bytes) => ptys.type_bytes(id, bytes),
                Request::Palette(bytes) => {
                    palette(&bytes);
                    Ok(())
                }
                Request::Close => {
                    let host = ptys.clone();
                    let workspace = workspace.clone();
                    cx.update(|cx| crate::blocking::run(cx, move || host.close(&workspace, id)))
                        .await
                }
                Request::Attach { .. } | Request::Watch => unreachable!(),
            }
            .map_err(|error| error.to_string());
            if let Ok(frame) = calls::encode(&result) {
                let _ = stream.write_all(&frame);
            }
        }
        let deadline = Instant::now() + START;
        while leases.load(Ordering::Acquire) != 0 && Instant::now() < deadline {
            cx.background_executor()
                .timer(Duration::from_millis(20))
                .await;
        }
        cleanup(&dir);
        cx.update(|cx| cx.quit());
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frozen representation of an older broker before optional `size` and `host` fields existed.
    #[derive(Deserialize, Serialize)]
    enum OlderRequest {
        Attach {
            offset: u64,
            snapshot_version: Option<String>,
            controls: bool,
        },
        Input(Vec<u8>),
        Palette(Vec<u8>),
        Watch,
        Close,
    }

    #[derive(Deserialize, Serialize)]
    enum OlderEvent {
        Changed {
            offset: u64,
            change: super::super::Change,
        },
        Ready {
            next: u64,
        },
        Exited,
        InputRefused(String),
        Leader(bool),
        Snapshot {
            next: u64,
            size: super::super::Size,
            bytes: Vec<u8>,
        },
    }

    #[test]
    fn broker_wire_format_stays_compatible_with_older_brokers() {
        let size = super::super::Size {
            cols: 120,
            rows: 40,
            pixel_width: 960,
            pixel_height: 640,
        };
        // A newer app attaching with `size` is still accepted by an older broker.
        let newer_attach = serde_json::to_vec(&Request::Attach {
            offset: 12,
            snapshot_version: Some("1.0.2".into()),
            controls: true,
            size: Some(size),
        })
        .unwrap();
        let seen_by_old: OlderRequest = serde_json::from_slice(&newer_attach).unwrap();
        assert!(matches!(
            seen_by_old,
            OlderRequest::Attach {
                offset: 12,
                snapshot_version: Some(ref v),
                controls: true
            } if v == "1.0.2"
        ));

        // Older app requests (all variants, without `size`) decode into the newer broker's `Request`.
        for (old, check) in [
            (
                OlderRequest::Attach {
                    offset: 0,
                    snapshot_version: None,
                    controls: true,
                },
                (|r: &Request| {
                    matches!(
                        r,
                        Request::Attach {
                            offset: 0,
                            snapshot_version: None,
                            controls: true,
                            size: None
                        }
                    )
                }) as fn(&Request) -> bool,
            ),
            (
                OlderRequest::Input(b"hi".to_vec()),
                |r| matches!(r, Request::Input(b) if b == b"hi"),
            ),
            (
                OlderRequest::Palette(vec![1, 2]),
                |r| matches!(r, Request::Palette(b) if *b == [1, 2]),
            ),
            (OlderRequest::Watch, |r| matches!(r, Request::Watch)),
            (OlderRequest::Close, |r| matches!(r, Request::Close)),
        ] {
            let bytes = serde_json::to_vec(&old).unwrap();
            let decoded: Request = serde_json::from_slice(&bytes).unwrap();
            assert!(check(&decoded));
        }

        // Older broker events (all variants, `Ready` without `host`) decode into newer `Event`.
        for (old, check) in [
            (
                OlderEvent::Changed {
                    offset: 0,
                    change: super::super::Change::Output(b"x".to_vec()),
                },
                (|e: &super::super::Event| {
                    matches!(
                        e,
                        super::super::Event::Changed {
                            offset: 0,
                            change: super::super::Change::Output(b)
                        } if b == b"x"
                    )
                }) as fn(&super::super::Event) -> bool,
            ),
            (OlderEvent::Ready { next: 5 }, |e| {
                matches!(
                    e,
                    super::super::Event::Ready {
                        next: 5,
                        host: None
                    }
                )
            }),
            (OlderEvent::Exited, |e| {
                matches!(e, super::super::Event::Exited)
            }),
            (
                OlderEvent::InputRefused("full".into()),
                |e| matches!(e, super::super::Event::InputRefused(s) if s == "full"),
            ),
            (OlderEvent::Leader(true), |e| {
                matches!(e, super::super::Event::Leader(true))
            }),
            (
                OlderEvent::Snapshot {
                    next: 9,
                    size,
                    bytes: vec![3, 4],
                },
                |e| {
                    matches!(
                        e,
                        super::super::Event::Snapshot {
                            next: 9,
                            bytes,
                            ..
                        } if *bytes == [3, 4]
                    )
                },
            ),
        ] {
            let bytes = serde_json::to_vec(&old).unwrap();
            let decoded: super::super::Event = serde_json::from_slice(&bytes).unwrap();
            assert!(check(&decoded));
        }

        // Newer `Ready` with `host` is still accepted by an older client/broker decoder.
        let newer_ready = serde_json::to_vec(&super::super::Event::Ready {
            next: 5,
            host: Some("dev-box".into()),
        })
        .unwrap();
        let old_ready: OlderEvent = serde_json::from_slice(&newer_ready).unwrap();
        assert!(matches!(old_ready, OlderEvent::Ready { next: 5 }));

        // Frozen `Launch`, `Metadata`, and control requests round-trip cleanly.
        let old_launch =
            br#"{"workspace":"w","cwd":"/tmp","argv":[],"env":[],"controlling_tty":true}"#;
        let launch: Launch = serde_json::from_slice(old_launch).unwrap();
        assert_eq!(launch.workspace, "w");
        assert!(launch.palette.is_empty());

        let meta_json = br#"{"workspace":"w","cwd":"/tmp","pid":42}"#;
        let meta: Metadata = serde_json::from_slice(meta_json).unwrap();
        assert_eq!(meta.pid, 42);
        assert_eq!(
            serde_json::to_string(&Request::Watch).unwrap(),
            r#""Watch""#
        );
        assert_eq!(
            serde_json::to_string(&Request::Close).unwrap(),
            r#""Close""#
        );
    }

    #[test]
    fn broker_socket_path_fits_within_unix_limit() {
        let mac_tmp = Path::new("/var/folders/k7/8s2v1m9x4p0q3w6z8c5n2b7r0000gn/T/");
        let typical = user_runtime_dir_for(Some(mac_tmp), 501);
        assert_eq!(typical, mac_tmp.join("dt-501"));
        assert!(runtime_fits(&typical));
        assert!(socket_path_len(&typical.join("dt-pty-0123456789abcdef")) <= MAX_SOCKET_PATH);

        let large_uid = user_runtime_dir_for(Some(mac_tmp), u32::MAX);
        assert_eq!(large_uid, PathBuf::from(format!("/tmp/dt-{}", u32::MAX)));
        assert!(runtime_fits(&large_uid));

        let long_tmp = PathBuf::from(format!("/var/folders/{}/T", "a".repeat(60)));
        let fallback = user_runtime_dir_for(Some(&long_tmp), 501);
        assert_eq!(fallback, PathBuf::from("/tmp/dt-501"));
        assert!(runtime_fits(&fallback));

        assert_eq!(
            user_runtime_dir_for(None, 501),
            PathBuf::from("/tmp/dt-501")
        );
        assert_eq!(
            user_runtime_dir_for(Some(Path::new("relative/tmp")), 501),
            PathBuf::from("/tmp/dt-501")
        );

        let base = tempfile::Builder::new()
            .prefix("dt-len-")
            .tempdir_in("/tmp")
            .unwrap();
        let too_long = base.path().join("x".repeat(70));
        fs::create_dir(&too_long).unwrap();
        let err = Broker::new(
            &too_long,
            Path::new("/cfg"),
            PathBuf::from("/bin/true"),
            false,
        )
        .err()
        .expect("overlong runtime directory must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
}
