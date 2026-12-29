//! The owner socket for tab-scoped CLI requests, launch handoff, and host recovery.
//! One JSON line each way: an `Ask` in, a `Result<Value, String>` out.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::env::Env;
use crate::error::{Error, Result};
use crate::os;

/// The launcher's graphical session, sent with `Ask::Show`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayEnv {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wayland_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x11_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xdg_runtime_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl DisplayEnv {
    /// Display variables applied to child processes on Linux and FreeBSD.
    pub fn vars(&self) -> [(&'static str, Option<&str>); 3] {
        [
            ("WAYLAND_DISPLAY", self.wayland_display.as_deref()),
            ("DISPLAY", self.x11_display.as_deref()),
            ("XDG_RUNTIME_DIR", self.xdg_runtime_dir.as_deref()),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ask {
    /// A read with the owner's view.
    Q(String),
    /// An env profile's values, for `env run`.
    Env(String),
    #[cfg(unix)]
    Events { after: Option<EventCursor> },
    #[cfg(unix)]
    Message(ShellMessage),
    #[cfg(unix)]
    Peers { from: Option<String> },
    /// Files for the running app to open; answered to any local process, not only a terminal tab.
    Open(Vec<PathBuf>),
    /// Show or activate the window on the launcher's display; answered to any local process.
    Show(DisplayEnv),
    /// Link a local dev plugin folder in memory; answered to same-user local processes.
    PluginDev(PathBuf),
    #[cfg(unix)]
    Recovery(Recovery),
}

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recovery {
    Devices,
    Invite,
    Pending { code: String },
    Approve { knock: String },
    Deny { knock: String },
    Revoke { endpoint: String },
    RemoteOn,
}

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventCursor {
    pub epoch: String,
    pub seq: u64,
}

#[cfg(unix)]
#[derive(Debug, Serialize, Deserialize)]
pub struct EventPage {
    pub cursor: EventCursor,
    pub reset: bool,
    pub entries: Vec<EventRecord>,
}

#[cfg(unix)]
#[derive(Debug, Serialize, Deserialize)]
pub struct EventRecord {
    pub seq: u64,
    pub at: i64,
    pub level: String,
    pub text: String,
    pub truncated: bool,
}

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellMessage {
    pub from: String,
    pub to: String,
    pub text: String,
    pub generation: Option<String>,
}

#[cfg(unix)]
#[derive(Debug, Serialize, Deserialize)]
pub struct Peer {
    pub conversation: String,
    pub generation: Option<String>,
}

#[cfg(unix)]
#[derive(Debug, Serialize, Deserialize)]
pub struct PeerGroup {
    pub from: String,
    pub peers: Vec<Peer>,
}

#[cfg(unix)]
pub const EVENTS_PER_PAGE: usize = 50;

/// Answers an ask, with the id from `Tabs::add` for a request scoped to a tab.
pub type Handler = Box<dyn Fn(Option<u64>, Ask) -> Result<Value> + Send + Sync>;

/// A terminal tab's variable that tells `detached-cli` where the socket is.
pub const SOCKET_VAR: &str = "DETACHED_SOCKET";

pub const REFUSED: &str = "Refused: detached-cli answers only in a Detached terminal tab.";

#[cfg(unix)]
const RECOVERY_REFUSED: &str = "Refused: remote recovery requires the host owner's UID.";

/// The live terminal tabs: only their shells' sessions (Unix) or jobs (Windows) may connect.
#[derive(Default)]
pub struct Tabs(Mutex<Vec<(u64, Weak<os::Session>)>>);

impl Tabs {
    pub fn add(&self, id: u64, shell: &Arc<os::Session>) {
        self.0.lock().unwrap().push((id, Arc::downgrade(shell)));
    }

    fn of(&self, pid: u32) -> Option<u64> {
        let mut tabs = self.0.lock().unwrap();
        tabs.retain(|t| t.1.strong_count() > 0);
        let holds = |t: &&(u64, Weak<os::Session>)| t.1.upgrade().is_some_and(|s| s.holds(pid));
        tabs.iter().find(holds).map(|t| t.0)
    }
}

/// `data/run/detached.sock`, or one named after the data dir in `/tmp/detached-<uid>` when that
/// path is too long for a Unix socket; on Windows a pipe named after the data dir.
pub fn socket(data: &Path) -> PathBuf {
    let hash = crate::hash::sha256(data.as_os_str().as_encoded_bytes());
    let hex = crate::hash::hex(&hash[..8]);
    #[cfg(unix)]
    {
        let path = data.join("run").join("detached.sock");
        // sun_path is 104 bytes on macOS and 108 on Linux, the NUL included.
        if path.as_os_str().len() < 104 {
            return path;
        }
        // SAFETY: geteuid has no input requirements.
        let uid = unsafe { libc::geteuid() };
        PathBuf::from(format!("/tmp/detached-{uid}/{hex}/detached.sock"))
    }
    #[cfg(windows)]
    PathBuf::from(format!(r"\\.\pipe\detached-{hex}"))
}

/// A bound owner socket; ownership of the data dir is held until dropped or passed to `serve`.
pub struct Bound {
    path: PathBuf,
    listener: Option<sys::Listener>,
    #[cfg(unix)]
    lock: Option<std::fs::File>,
}

const ASK_TIMEOUT: Duration = Duration::from_secs(15);
/// `Ask::Env` waits for the owner to approve in the window.
const ENV_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_FRAME: u64 = 1 << 20;
const MAX_CONNS: usize = 32;

struct Active(Arc<AtomicUsize>);

impl Active {
    fn try_acquire(count: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        count
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < limit).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(count.clone()))
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Bound {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn serve(self, tabs: Arc<Tabs>, handle: Handler) -> Result<Server> {
        self.serve_with(tabs, handle, MAX_CONNS, ASK_TIMEOUT)
    }

    fn serve_with(
        mut self,
        tabs: Arc<Tabs>,
        handle: Handler,
        max_conns: usize,
        timeout: Duration,
    ) -> Result<Server> {
        let mut listener = self.listener.take().expect("bound listener");
        #[cfg(unix)]
        let lock = self.lock.take();
        let path = std::mem::take(&mut self.path);
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));
        let (handle, stopped) = (Arc::new(handle), stop.clone());
        let spawned = std::thread::Builder::new()
            .name("owner socket".into())
            .spawn(move || {
                loop {
                    let accepted = listener.accept();
                    if stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    match accepted {
                        Ok((conn, pid)) => {
                            let Some(slot) = Active::try_acquire(&active, max_conns) else {
                                crate::logger::again(
                                    "app",
                                    "owner socket: too many concurrent connections",
                                );
                                continue;
                            };
                            let tab = pid.and_then(|p| tabs.of(p));
                            let handle = handle.clone();
                            let _ = std::thread::Builder::new().spawn(move || {
                                let _slot = slot;
                                answer(conn, tab, &handle, timeout);
                            });
                        }
                        Err(e) => {
                            crate::logger::again("app", format!("owner socket: {e}"));
                            // Out of descriptors lasts a while: no busy loop meanwhile.
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            });
        if let Err(e) = spawned {
            #[cfg(unix)]
            let _ = std::fs::remove_file(&path);
            return Err(e.into());
        }
        Ok(Server {
            path,
            stop,
            #[cfg(unix)]
            _lock: lock,
        })
    }
}

impl Drop for Bound {
    fn drop(&mut self) {
        if self.listener.take().is_some() {
            #[cfg(unix)]
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Listens until dropped.
pub struct Server {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    #[cfg(unix)]
    _lock: Option<std::fs::File>,
}

/// Claims ownership of the socket at `path` atomically, before starting the accept loop.
pub fn bind(path: &Path) -> Result<Bound> {
    #[cfg(unix)]
    let (listener, lock) = sys::listen(path)?;
    #[cfg(windows)]
    let listener = sys::listen(path)?;
    Ok(Bound {
        path: path.into(),
        listener: Some(listener),
        #[cfg(unix)]
        lock: Some(lock),
    })
}

/// Whether `err` means another process already owns the socket.
pub fn is_in_use(err: &Error) -> bool {
    match err {
        Error::Io(e) if e.kind() == io::ErrorKind::AddrInUse => true,
        #[cfg(windows)]
        Error::Io(e) if e.kind() == io::ErrorKind::PermissionDenied => true,
        _ => false,
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = sys::connect(&self.path);
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.path);
    }
}

fn answer(conn: sys::Conn, tab: Option<u64>, handle: &Handler, timeout: Duration) {
    if sys::set_timeouts(&conn, Some(timeout), Some(timeout)).is_err() {
        return;
    }
    let mut reader = BufReader::new((&conn).take(MAX_FRAME));
    let mut line = String::new();
    if matches!(reader.read_line(&mut line), Ok(0) | Err(_)) {
        return;
    }
    let ask = if !line.ends_with('\n') {
        Err(Error::Other("Incomplete owner request".into()))
    } else {
        serde_json::from_str::<Ask>(&line).map_err(Error::from)
    };
    let reply = match (tab, ask) {
        #[cfg(unix)]
        (_, Ok(ask @ (Ask::Recovery(_) | Ask::PluginDev(_)))) => {
            recovery_peer(sys::peer_uid(&conn))
                .and_then(|()| handle(None, ask))
                .map_err(|e| e.to_string())
        }
        #[cfg(not(unix))]
        (_, Ok(ask @ Ask::PluginDev(_))) => handle(tab, ask).map_err(|e| e.to_string()),
        (Some(_), Ok(ask)) | (None, Ok(ask @ (Ask::Open(_) | Ask::Show(_)))) => {
            handle(tab, ask).map_err(|e| e.to_string())
        }
        (None, _) => Err(REFUSED.to_string()),
        (_, Err(e)) => Err(e.to_string()),
    };
    let reply = serde_json::to_string(&reply).unwrap_or_default() + "\n";
    if (&conn).write_all(reply.as_bytes()).is_ok() {
        // Until the client has read it: a pipe closed sooner drops what it holds.
        let _ = io::copy(&mut reader, &mut io::sink());
    }
}

#[cfg(unix)]
fn recovery_peer(uid: Option<libc::uid_t>) -> Result<()> {
    if uid == Some(unsafe { libc::geteuid() }) {
        Ok(())
    } else {
        Err(Error::Other(RECOVERY_REFUSED.into()))
    }
}

#[cfg(target_os = "macos")]
pub fn listener_pid(path: &Path) -> io::Result<Option<u32>> {
    match sys::connect(path) {
        Ok(conn) => sys::peer(&conn)
            .map(Some)
            .ok_or_else(|| io::Error::other("Missing owner socket PID.")),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn ask_timeout(ask: &Ask) -> Duration {
    match ask {
        Ask::Env(_) => ENV_TIMEOUT,
        _ => ASK_TIMEOUT,
    }
}

/// Sends `ask` to the app listening at `path`.
pub fn ask(path: &Path, ask: &Ask) -> Result<Value> {
    ask_with(path, ask, ask_timeout(ask), ASK_TIMEOUT)
}

fn ask_with(
    path: &Path,
    ask: &Ask,
    read_timeout: Duration,
    write_timeout: Duration,
) -> Result<Value> {
    let conn =
        sys::connect(path).map_err(|e| Error::Other(format!("Detached is not running ({e}).")))?;
    sys::set_timeouts(&conn, Some(read_timeout), Some(write_timeout))?;
    (&conn).write_all((serde_json::to_string(ask)? + "\n").as_bytes())?;
    let mut line = String::new();
    BufReader::new((&conn).take(MAX_FRAME)).read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err(Error::Other("Incomplete owner reply".into()));
    }
    serde_json::from_str::<std::result::Result<Value, String>>(&line)?.map_err(Error::Other)
}

#[cfg(unix)]
#[derive(Debug)]
pub enum ControlError {
    Unavailable(io::Error),
    Temporary(io::Error),
    Refused(String),
    Unconfirmed(String),
}

#[cfg(unix)]
impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(err) | Self::Temporary(err) => err.fmt(f),
            Self::Refused(msg) => f.write_str(msg),
            Self::Unconfirmed(msg) => write!(f, "The owner did not confirm the request: {msg}"),
        }
    }
}

#[cfg(unix)]
impl std::error::Error for ControlError {}

#[cfg(unix)]
pub fn control(path: &Path, ask: &Ask) -> std::result::Result<Value, ControlError> {
    let conn = sys::connect(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ControlError::Unavailable(e),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
            ControlError::Temporary(e)
        }
        _ => ControlError::Refused(e.to_string()),
    })?;
    sys::set_timeouts(&conn, Some(ASK_TIMEOUT), Some(ASK_TIMEOUT))
        .map_err(ControlError::Temporary)?;
    let mut sent = serde_json::to_vec(ask).map_err(|e| ControlError::Refused(e.to_string()))?;
    sent.push(b'\n');
    let unknown = |e: io::Error| ControlError::Unconfirmed(e.to_string());
    (&conn).write_all(&sent).map_err(unknown)?;
    let mut line = String::new();
    BufReader::new((&conn).take(MAX_FRAME))
        .read_line(&mut line)
        .map_err(unknown)?;
    if !line.ends_with('\n') {
        return Err(ControlError::Unconfirmed("Incomplete reply".into()));
    }
    serde_json::from_str::<std::result::Result<Value, String>>(&line)
        .map_err(|e| ControlError::Unconfirmed(e.to_string()))?
        .map_err(ControlError::Refused)
}

/// Has the app running on `data` open `paths`.
pub fn open(data: &Path, paths: Vec<PathBuf>) -> Result<()> {
    ask(&socket(data), &Ask::Open(paths)).map(drop)
}

/// Has the app running on `data` show or activate its window on `env`.
pub fn show(data: &Path, env: DisplayEnv) -> Result<()> {
    ask(&socket(data), &Ask::Show(env)).map(drop)
}

/// Puts `detached-cli` from `exe_dir` on the PATH: a link in `~/.local/bin` on Unix, `exe_dir` in
/// the user's Path on Windows. Says where, and whether the login PATH has it yet.
pub fn install(exe_dir: &Path, env: &Env) -> Result<String> {
    install_target(exe_dir, env, crate::update::own_appimage().as_deref())
}

pub fn install_path(exe_dir: &Path, env: &Env) -> Result<PathBuf> {
    Ok(install_dir(exe_dir, env)?.join(format!("detached-cli{}", std::env::consts::EXE_SUFFIX)))
}

fn install_dir(exe_dir: &Path, env: &Env) -> Result<PathBuf> {
    if cfg!(windows) {
        return Ok(exe_dir.to_path_buf());
    }
    let home = env.vars.iter().find(|(k, _)| k == "HOME");
    let home = home.map(|(_, v)| PathBuf::from(v)).or_else(os::home_dir);
    home.map(|home| home.join(".local").join("bin"))
        .ok_or_else(|| Error::Other("No home folder.".into()))
}

fn install_target(exe_dir: &Path, env: &Env, appimage: Option<&Path>) -> Result<String> {
    let sibling = exe_dir.join(format!("detached-cli{}", std::env::consts::EXE_SUFFIX));
    if !sibling.is_file() {
        return Err(Error::Other(format!(
            "No {} beside Detached.",
            sibling.display()
        )));
    }
    let cli = appimage.unwrap_or(&sibling);
    if !cli.is_absolute() || !cli.is_file() {
        return Err(Error::Other(format!("Cannot link {}.", cli.display())));
    }
    let dir = install_dir(exe_dir, env)?;
    #[cfg(unix)]
    {
        std::fs::create_dir_all(&dir)?;
        let link = dir.join("detached-cli");
        let old = std::fs::read_link(&link).ok();
        if old.as_deref() != Some(cli) {
            let mounted = appimage.is_some() && old.as_deref() == Some(sibling.as_path());
            if link.exists() && !mounted {
                let e = format!("{} is there already; move it away first.", link.display());
                return Err(Error::Other(e));
            }
            if link.symlink_metadata().is_ok() {
                std::fs::remove_file(&link)?;
            }
            std::os::unix::fs::symlink(cli, &link)?;
        }
    }
    #[cfg(windows)]
    sys::add_to_user_path(&dir.display().to_string())?;
    let todo = if cfg!(windows) {
        "Terminals see it once Detached restarts."
    } else {
        "Add that folder to the PATH."
    };
    Ok(match on_path(&env.path, &dir) {
        true => format!("detached-cli is on the PATH, in {}.", dir.display()),
        false => format!("detached-cli is in {}. {todo}", dir.display()),
    })
}

fn on_path(path: &str, dir: &Path) -> bool {
    #[cfg(windows)]
    {
        let want = dir.to_string_lossy();
        std::env::split_paths(path).any(|p| same_entry(&p.to_string_lossy(), &want))
    }
    #[cfg(not(windows))]
    std::env::split_paths(path).any(|p| p == dir)
}

#[cfg(any(windows, test))]
fn same_entry(a: &str, b: &str) -> bool {
    let norm = |e: &str| e.trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// The user's raw Path with `dir` added, and whether it expands `%VAR%`; None when it has `dir`.
#[cfg(any(windows, test))]
fn path_with(old: Option<(&str, bool)>, dir: &str) -> Option<(String, bool)> {
    let (path, expand) = old.unwrap_or(("", true));
    if path.split(';').any(|e| same_entry(e, dir)) {
        return None;
    }
    let path = path.trim_end_matches(';');
    let sep = if path.is_empty() { "" } else { ";" };
    Some((format!("{path}{sep}{dir}"), expand))
}

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as sys;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;

#[cfg(test)]
mod tests;
