//! The owner socket for tab-scoped CLI requests, launch handoff, and host recovery.
//! One JSON line each way: an `Ask` in, a `Result<Value, String>` out.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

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

impl Bound {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn serve(mut self, tabs: Arc<Tabs>, handle: Handler) -> Result<Server> {
        let mut listener = self.listener.take().expect("bound listener");
        #[cfg(unix)]
        let lock = self.lock.take();
        let path = std::mem::take(&mut self.path);
        let stop = Arc::new(AtomicBool::new(false));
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
                            let tab = pid.and_then(|p| tabs.of(p));
                            let handle = handle.clone();
                            let _ = std::thread::Builder::new()
                                .spawn(move || answer(conn, tab, &handle));
                        }
                        Err(e) => {
                            eprintln!("owner socket: {e}");
                            // Out of descriptors lasts a while: no busy loop meanwhile.
                            std::thread::sleep(std::time::Duration::from_millis(100));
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

pub fn serve(path: &Path, tabs: Arc<Tabs>, handle: Handler) -> Result<Server> {
    bind(path)?.serve(tabs, handle)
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

fn answer(conn: sys::Conn, tab: Option<u64>, handle: &Handler) {
    let mut reader = BufReader::new((&conn).take(1 << 20));
    let mut line = String::new();
    let ask = reader
        .read_line(&mut line)
        .map_err(Error::from)
        .and_then(|_| {
            if !line.ends_with('\n') {
                return Err(Error::Other("Incomplete owner request".into()));
            }
            Ok(serde_json::from_str::<Ask>(&line)?)
        });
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

/// Sends `ask` to the app listening at `path`.
pub fn ask(path: &Path, ask: &Ask) -> Result<Value> {
    let conn =
        sys::connect(path).map_err(|e| Error::Other(format!("Detached is not running ({e}).")))?;
    (&conn).write_all((serde_json::to_string(ask)? + "\n").as_bytes())?;
    let mut line = String::new();
    BufReader::new(&conn).read_line(&mut line)?;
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
    let timeout = Some(std::time::Duration::from_secs(15));
    conn.set_read_timeout(timeout)
        .map_err(ControlError::Temporary)?;
    conn.set_write_timeout(timeout)
        .map_err(ControlError::Temporary)?;
    let mut sent = serde_json::to_vec(ask).map_err(|e| ControlError::Refused(e.to_string()))?;
    sent.push(b'\n');
    let unknown = |e: io::Error| ControlError::Unconfirmed(e.to_string());
    (&conn).write_all(&sent).map_err(unknown)?;
    let mut line = String::new();
    BufReader::new((&conn).take(1 << 20))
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
    let appimage = if cfg!(target_os = "linux") {
        std::env::var_os("APPIMAGE").map(PathBuf::from)
    } else {
        None
    };
    install_target(exe_dir, env, appimage.as_deref())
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
    Ok(match std::env::split_paths(&env.path).any(|p| p == dir) {
        true => format!("detached-cli is on the PATH, in {}.", dir.display()),
        false => format!("detached-cli is in {}. {todo}", dir.display()),
    })
}

/// The user's raw Path with `dir` added, and whether it expands `%VAR%`; None when it has `dir`.
#[cfg(any(windows, test))]
fn path_with(old: Option<(&str, bool)>, dir: &str) -> Option<(String, bool)> {
    let (path, expand) = old.unwrap_or(("", true));
    let trim = |e: &str| e.trim_end_matches('\\').to_lowercase();
    if path.split(';').any(|e| trim(e) == trim(dir)) {
        return None;
    }
    let path = path.trim_end_matches(';');
    let sep = if path.is_empty() { "" } else { ";" };
    Some((format!("{path}{sep}{dir}"), expand))
}

#[cfg(unix)]
mod sys {
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    pub type Conn = UnixStream;

    pub struct Listener(UnixListener);

    pub fn listen(path: &Path) -> io::Result<(Listener, std::fs::File)> {
        use std::fs::{DirBuilder, OpenOptions, Permissions, TryLockError, set_permissions};
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let dir = path.parent().unwrap_or(Path::new("."));
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        owned(dir)?;
        set_permissions(dir, Permissions::from_mode(0o700))?;
        let lock_path = path.with_extension("lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        set_permissions(&lock_path, Permissions::from_mode(0o600))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let e = "the detached-cli socket is already in use";
                return Err(io::Error::new(io::ErrorKind::AddrInUse, e));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
        // Catches an older process listening on the socket without the lock file.
        if connect(path).is_ok() {
            let e = "the detached-cli socket is already in use";
            return Err(io::Error::new(io::ErrorKind::AddrInUse, e));
        }
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        set_permissions(path, Permissions::from_mode(0o600))?;
        Ok((Listener(listener), lock))
    }

    pub fn connect(path: &Path) -> io::Result<Conn> {
        owned(path.parent().unwrap_or(Path::new(".")))?;
        UnixStream::connect(path)
    }

    // The socket may sit in a shared /tmp, where another user could have made the directory first.
    fn owned(dir: &Path) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        let shared = dir.parent().filter(|p| p.starts_with("/tmp/detached-"));
        for dir in std::iter::once(dir).chain(shared) {
            let meta = std::fs::symlink_metadata(dir)?;
            // SAFETY: geteuid has no input requirements.
            if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
                let e = format!("{} is not a directory of this user", dir.display());
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, e));
            }
        }
        Ok(())
    }

    impl Listener {
        pub fn accept(&mut self) -> io::Result<(Conn, Option<u32>)> {
            let (conn, _) = self.0.accept()?;
            let pid = peer(&conn);
            Ok((conn, pid))
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn peer(conn: &UnixStream) -> Option<u32> {
        let mut pid: libc::pid_t = 0;
        let mut len = size_of_val(&pid) as libc::socklen_t;
        let r = unsafe {
            libc::getsockopt(
                conn.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERPID,
                (&raw mut pid).cast(),
                &mut len,
            )
        };
        (r == 0 && pid > 0).then_some(pid as u32)
    }

    #[cfg(target_os = "macos")]
    pub fn peer_uid(conn: &UnixStream) -> Option<libc::uid_t> {
        let (mut uid, mut gid) = (0, 0);
        let r = unsafe { libc::getpeereid(conn.as_raw_fd(), &mut uid, &mut gid) };
        (r == 0).then_some(uid)
    }

    #[cfg(not(target_os = "macos"))]
    fn peer(conn: &UnixStream) -> Option<u32> {
        let pid = peer_credentials(conn)?.pid;
        (pid > 0).then_some(pid as u32)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn peer_uid(conn: &UnixStream) -> Option<libc::uid_t> {
        peer_credentials(conn).map(|peer| peer.uid)
    }

    #[cfg(not(target_os = "macos"))]
    fn peer_credentials(conn: &UnixStream) -> Option<libc::ucred> {
        let mut peer = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = size_of_val(&peer) as libc::socklen_t;
        let r = unsafe {
            libc::getsockopt(
                conn.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut peer).cast(),
                &mut len,
            )
        };
        (r == 0 && len as usize == size_of_val(&peer)).then_some(peer)
    }
}

#[cfg(windows)]
mod sys {
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        WaitNamedPipeW,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    pub type Conn = File;

    pub struct Listener {
        name: Vec<u16>,
        sd: PSECURITY_DESCRIPTOR,
        pipe: HANDLE,
    }

    // SAFETY: the handle and the descriptor are used from the accept thread alone.
    unsafe impl Send for Listener {}

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain([0]).collect()
    }

    fn check(ok: i32) -> io::Result<()> {
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn listen(path: &Path) -> io::Result<Listener> {
        let name = wide(path.as_os_str());
        let sd = owner_only()?;
        let pipe = create(&name, sd, true)?;
        Ok(Listener { name, sd, pipe })
    }

    pub fn connect(path: &Path) -> io::Result<Conn> {
        let open = || File::options().read(true).write(true).open(path);
        for _ in 0..3 {
            match open() {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => unsafe {
                    WaitNamedPipeW(wide(path.as_os_str()).as_ptr(), 2000);
                },
                r => return r,
            }
        }
        open()
    }

    impl Listener {
        pub fn accept(&mut self) -> io::Result<(Conn, Option<u32>)> {
            let ok = unsafe { ConnectNamedPipe(self.pipe, null_mut()) };
            let err = unsafe { GetLastError() };
            if ok == 0 && err != ERROR_PIPE_CONNECTED && err != ERROR_NO_DATA {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let next = create(&self.name, self.sd, false)?;
            let conn = std::mem::replace(&mut self.pipe, next);
            let mut pid = 0;
            let known = unsafe { GetNamedPipeClientProcessId(conn, &mut pid) } != 0;
            Ok((unsafe { File::from_raw_handle(conn) }, known.then_some(pid)))
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.pipe);
                LocalFree(self.sd);
            }
        }
    }

    fn create(name: &[u16], sd: PSECURITY_DESCRIPTOR, first: bool) -> io::Result<HANDLE> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let first = if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | first,
                mode,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                &sa,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(pipe)
    }

    /// Adds `dir` to the user's Path as it is stored, unexpanded, and tells running programs.
    pub fn add_to_user_path(dir: &str) -> io::Result<()> {
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegQueryValueExW, RegSetValueExW,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        };
        let win = |r: u32| match r {
            0 => Ok(()),
            r => Err(io::Error::from_raw_os_error(r as i32)),
        };
        let (env, name) = (wide("Environment".as_ref()), wide("Path".as_ref()));
        let mut key = null_mut();
        win(unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                env.as_ptr(),
                0,
                null(),
                0,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                null(),
                &mut key,
                null_mut(),
            )
        })?;
        let added = (|| -> io::Result<bool> {
            let (mut kind, mut len) = (0, 0);
            let query = |kind: &mut u32, data: *mut u8, len: &mut u32| unsafe {
                RegQueryValueExW(key, name.as_ptr(), null(), kind, data, len)
            };
            let old = match query(&mut kind, null_mut(), &mut len) {
                ERROR_FILE_NOT_FOUND => None,
                r => {
                    win(r)?;
                    let mut buf = vec![0u16; len as usize / 2 + 1];
                    win(query(&mut kind, buf.as_mut_ptr().cast(), &mut len))?;
                    buf.truncate(len as usize / 2);
                    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    Some(String::from_utf16_lossy(&buf[..n]))
                }
            };
            let old = old.as_deref().map(|p| (p, kind == REG_EXPAND_SZ));
            let Some((path, expand)) = super::path_with(old, dir) else {
                return Ok(false);
            };
            let data = wide(path.as_ref());
            let kind = if expand { REG_EXPAND_SZ } else { REG_SZ };
            let len = (data.len() * 2) as u32;
            win(unsafe { RegSetValueExW(key, name.as_ptr(), 0, kind, data.as_ptr().cast(), len) })?;
            Ok(true)
        })();
        unsafe { RegCloseKey(key) };
        if added? {
            let mut r = 0;
            let env = env.as_ptr() as isize;
            unsafe {
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    0,
                    env,
                    SMTO_ABORTIFHUNG,
                    5000,
                    &mut r,
                )
            };
        }
        Ok(())
    }

    /// A DACL that grants the current user alone, and no one inherits.
    fn owner_only() -> io::Result<PSECURITY_DESCRIPTOR> {
        unsafe {
            let mut token = null_mut();
            check(OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY,
                &mut token,
            ))?;
            // Aligned for TOKEN_USER's pointer.
            let mut buf = [0usize; 64];
            let (size, mut len) = (size_of_val(&buf) as u32, 0);
            let got =
                GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), size, &mut len);
            CloseHandle(token);
            check(got)?;
            let user = &*buf.as_ptr().cast::<TOKEN_USER>();
            let mut sid = null_mut();
            check(ConvertSidToStringSidW(user.User.Sid, &mut sid))?;
            let n = (0..).take_while(|&i| *sid.add(i) != 0).count();
            let sid_text = String::from_utf16_lossy(std::slice::from_raw_parts(sid, n));
            LocalFree(sid.cast());
            let sddl = wide(format!("D:P(A;;GA;;;{sid_text})").as_ref());
            let mut sd = null_mut();
            check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            ))?;
            Ok(sd)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn control_reports_a_lost_reply_without_sending_again() {
        use std::os::unix::net::UnixListener;
        let dir = crate::testutil::socket_dir();
        let path = dir.path().join("control.sock");
        let req = Ask::Message(ShellMessage {
            from: "sender".into(),
            to: "receiver".into(),
            text: "one".into(),
            generation: None,
        });
        assert!(matches!(
            control(&path, &req),
            Err(ControlError::Unavailable(_))
        ));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(conn).read_line(&mut line).unwrap();
            serde_json::from_str::<Ask>(&line).unwrap()
        });
        assert!(matches!(
            control(&path, &req),
            Err(ControlError::Unconfirmed(_))
        ));
        assert_eq!(server.join().unwrap(), req);
    }

    #[test]
    fn answers_a_process_in_a_tab_s_session_and_refuses_one_outside() {
        let dir = tempfile::tempdir().unwrap();
        let path = socket(dir.path());
        let tabs = Arc::new(Tabs::default());
        let handle: Handler =
            Box::new(|tab, ask| Ok(serde_json::json!({ "tab": tab, "ask": ask })));
        let opens = vec![PathBuf::from("/a/b.rs")];
        let _server = serve(&path, tabs.clone(), handle).unwrap();
        let q = Ask::Q("{ schema }".into());
        let refused = ask(&path, &q).unwrap_err().to_string();
        assert_eq!(refused, REFUSED);
        #[cfg(unix)]
        let events = Ask::Events { after: None };
        #[cfg(unix)]
        assert!(
            matches!(control(&path, &events), Err(ControlError::Refused(message)) if message == REFUSED)
        );
        // This process's own session, or on Windows a job it joins.
        #[cfg(unix)]
        let me = unsafe { libc::getsid(0) } as u32;
        #[cfg(windows)]
        let me = std::process::id();
        let shell = Arc::new(os::Session::new(me));
        tabs.add(7, &shell);
        let answer = ask(&path, &q).unwrap();
        #[cfg(unix)]
        assert_eq!(control(&path, &events).unwrap()["tab"], 7);
        assert_eq!(
            answer,
            serde_json::json!({ "tab": 7, "ask": { "q": "{ schema }" } })
        );
        drop(shell);
        assert_eq!(ask(&path, &q).unwrap_err().to_string(), REFUSED);
        let opened = ask(&path, &Ask::Open(opens.clone())).unwrap();
        assert_eq!(opened["tab"], Value::Null);
        assert_eq!(opened["ask"], serde_json::json!({ "open": ["/a/b.rs"] }));
        assert!(open(dir.path(), opens).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn recovery_requires_peer_credentials_and_works_without_a_tab() {
        let uid = unsafe { libc::geteuid() };
        assert_eq!(
            recovery_peer(None).unwrap_err().to_string(),
            RECOVERY_REFUSED
        );
        assert_eq!(
            recovery_peer(Some(uid ^ 1)).unwrap_err().to_string(),
            RECOVERY_REFUSED
        );
        let dir = tempfile::tempdir().unwrap();
        let path = socket(dir.path());
        let _server = serve(
            &path,
            Arc::default(),
            Box::new(|tab, ask| {
                assert_eq!(tab, None);
                Ok(serde_json::to_value(ask)?)
            }),
        )
        .unwrap();
        assert_eq!(
            ask(&path, &Ask::Recovery(Recovery::Devices)).unwrap(),
            serde_json::json!({ "recovery": "devices" })
        );
        for request in [Ask::Q("x".into()), Ask::Env("dev".into())] {
            assert_eq!(ask(&path, &request).unwrap_err().to_string(), REFUSED);
        }
    }

    #[cfg(unix)]
    #[test]
    fn install_links_the_cli_into_local_bin_and_keeps_a_file_that_is_not_its_link() {
        let dir = tempfile::tempdir().unwrap();
        let (exe, home) = (dir.path().join("app"), dir.path().join("home"));
        let env = |path: String| Env {
            path,
            git: "git".into(),
            vars: vec![("HOME".into(), home.display().to_string())],
            ..Default::default()
        };
        let install = |path| install_target(&exe, &env(path), None);
        assert!(install("/usr/bin".into()).is_err());
        std::fs::create_dir(&exe).unwrap();
        std::fs::write(exe.join("detached-cli"), "").unwrap();
        let said = install("/usr/bin".into()).unwrap();
        assert!(said.contains("Add that folder"), "{said}");
        let link = home.join(".local/bin/detached-cli");
        assert_eq!(std::fs::read_link(&link).unwrap(), exe.join("detached-cli"));
        let path = format!("/usr/bin:{}", home.join(".local/bin").display());
        assert!(install(path.clone()).unwrap().contains("is on the PATH"));
        let theirs = dir.path().join("theirs");
        std::fs::write(&theirs, "").unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&theirs, &link).unwrap();
        let refused = install(path.clone()).unwrap_err().to_string();
        assert!(refused.contains(&link.display().to_string()), "{refused}");
        assert_eq!(std::fs::read_link(&link).unwrap(), theirs);
        std::fs::remove_file(&theirs).unwrap();
        install(path.clone()).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), exe.join("detached-cli"));
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "a script").unwrap();
        assert!(install(path).is_err());
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "a script");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn installing_from_an_appimage_replaces_the_mount_link() {
        let dir = tempfile::tempdir().unwrap();
        let mount = dir.path().join("mount");
        let image = dir.path().join("Detached.AppImage");
        std::fs::create_dir(&mount).unwrap();
        std::fs::write(mount.join("detached-cli"), "").unwrap();
        std::fs::write(&image, "").unwrap();
        let env = Env {
            vars: vec![("HOME".into(), dir.path().display().to_string())],
            ..Default::default()
        };
        install_target(&mount, &env, None).unwrap();
        install_target(&mount, &env, Some(&image)).unwrap();
        std::fs::remove_dir_all(mount).unwrap();
        let link = dir.path().join(".local/bin/detached-cli");
        assert_eq!(std::fs::read_link(&link).unwrap(), image);
        assert!(link.is_file());
    }

    #[test]
    fn a_second_server_is_refused_and_the_first_removes_its_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = socket(dir.path());
        let null = || -> Handler { Box::new(|_, _| Ok(Value::Null)) };
        let first = serve(&path, Default::default(), null()).unwrap();
        assert!(serve(&path, Default::default(), null()).is_err());
        let q = Ask::Q("x".into());
        assert_eq!(ask(&path, &q).unwrap_err().to_string(), REFUSED);
        drop(first);
        #[cfg(unix)]
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_data_dir_too_long_for_a_socket_listens_in_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("d".repeat(100));
        let path = socket(&data);
        assert!(
            path.to_str().unwrap().starts_with("/tmp/detached-") && path.as_os_str().len() < 104
        );
        assert_ne!(path, socket(dir.path().join("e".repeat(100)).as_path()));
        let handle: Handler = Box::new(|_, _| Ok(Value::Null));
        let server = serve(&socket(&data), Default::default(), handle).unwrap();
        let q = Ask::Q("x".into());
        assert_eq!(ask(&path, &q).unwrap_err().to_string(), REFUSED);
        drop(server);
        assert!(!path.exists());
    }

    #[test]
    fn a_path_keeps_its_entries_unexpanded_and_gets_the_folder_once() {
        let apps = r"%USERPROFILE%\AppData\Local\Microsoft\WindowsApps";
        let dir = r"C:\Program Files\Detached";
        let added = path_with(Some((&format!("{apps};"), true)), dir);
        assert_eq!(added, Some((format!("{apps};{dir}"), true)));
        let (path, _) = added.unwrap();
        assert_eq!(path_with(Some((&path, true)), dir), None);
        let other_case = format!("{apps};{}\\", dir.to_uppercase());
        assert_eq!(path_with(Some((&other_case, true)), dir), None);
        assert_eq!(
            path_with(Some(("C:\\bin", false)), dir),
            Some((format!("C:\\bin;{dir}"), false))
        );
        assert_eq!(path_with(None, dir), Some((dir.into(), true)));
        assert_eq!(path_with(Some(("", false)), dir), Some((dir.into(), false)));
    }

    #[cfg(unix)]
    #[test]
    fn the_socket_is_the_owner_s_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = socket(dir.path());
        let _server = serve(&path, Default::default(), Box::new(|_, _| Ok(Value::Null))).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&path.with_extension("lock")), 0o600);
    }

    #[test]
    fn show_is_answered_outside_a_tab_and_carries_the_display_env() {
        let dir = tempfile::tempdir().unwrap();
        let path = socket(dir.path());
        let handle: Handler =
            Box::new(|tab, ask| Ok(serde_json::json!({ "tab": tab, "ask": ask })));
        let _server = serve(&path, Arc::default(), handle).unwrap();
        let env = DisplayEnv {
            wayland_display: Some("wayland-0".into()),
            x11_display: Some(":0".into()),
            xdg_runtime_dir: Some("/run/user/1000".into()),
            activation_token: Some("tok-1".into()),
            session_id: Some(2),
        };
        let reply = ask(&path, &Ask::Show(env.clone())).unwrap();
        assert_eq!(reply["tab"], Value::Null);
        let roundtrip: Ask = serde_json::from_value(reply["ask"].clone()).unwrap();
        assert_eq!(roundtrip, Ask::Show(env.clone()));
        assert!(show(dir.path(), env).is_ok());
        assert_eq!(
            serde_json::to_value(Ask::Show(DisplayEnv::default())).unwrap(),
            serde_json::json!({ "show": {} })
        );
    }

    #[test]
    fn bind_takes_ownership_atomically_and_serves_waiting_clients() {
        use std::sync::Barrier;
        let dir = tempfile::tempdir().unwrap();
        let path = socket(dir.path());
        let n = 6;
        let barrier = Arc::new(Barrier::new(n));
        let threads: Vec<_> = (0..n)
            .map(|_| {
                let (b, p) = (barrier.clone(), path.clone());
                std::thread::spawn(move || {
                    b.wait();
                    bind(&p)
                })
            })
            .collect();
        let (mut won, mut lost) = (vec![], vec![]);
        for t in threads {
            match t.join().unwrap() {
                Ok(bound) => won.push(bound),
                Err(e) => lost.push(e),
            }
        }
        assert_eq!(won.len(), 1);
        assert_eq!(lost.len(), n - 1);
        assert!(lost.iter().all(is_in_use), "{lost:?}");

        let bound = won.pop().unwrap();
        assert!(bind(&path).err().is_some_and(|e| is_in_use(&e)));
        let env = DisplayEnv {
            wayland_display: Some("wayland-1".into()),
            ..DisplayEnv::default()
        };
        let (data, sent) = (dir.path().to_path_buf(), env.clone());
        let client = std::thread::spawn(move || show(&data, sent));
        let seen = Arc::new(Mutex::new(None));
        let capture = seen.clone();
        let server = bound
            .serve(
                Arc::default(),
                Box::new(move |_, ask| {
                    *capture.lock().unwrap() = Some(ask);
                    Ok(Value::Null)
                }),
            )
            .unwrap();
        client.join().unwrap().unwrap();
        assert_eq!(seen.lock().unwrap().take(), Some(Ask::Show(env)));
        let dev_dir = dir.path().join("my-plugin");
        let got = ask(&path, &Ask::PluginDev(dev_dir.clone())).unwrap();
        assert_eq!(got, Value::Null);
        assert_eq!(seen.lock().unwrap().take(), Some(Ask::PluginDev(dev_dir)));
        drop(server);

        let bound = rebind(&path);
        drop(bound);
        #[cfg(unix)]
        assert!(!path.exists());
        let _again = rebind(&path);
    }

    /// A process another test forks inherits the lock until its exec closes it.
    fn rebind(path: &Path) -> Bound {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match bind(path) {
                Err(e) if is_in_use(&e) && std::time::Instant::now() < deadline => {
                    std::thread::yield_now()
                }
                bound => return bound.unwrap(),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn control_error_formats_each_variant() {
        assert_eq!(
            ControlError::Unavailable(io::Error::other("gone")).to_string(),
            "gone"
        );
        assert_eq!(
            ControlError::Temporary(io::Error::other("busy")).to_string(),
            "busy"
        );
        assert_eq!(ControlError::Refused("no".into()).to_string(), "no");
        assert_eq!(
            ControlError::Unconfirmed("eof".into()).to_string(),
            "The owner did not confirm the request: eof"
        );
    }
}
