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
    // A lock nobody answers behind is a previous owner still exiting, or a child that inherited
    // it for an instant before its exec: wait for it instead of refusing.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock)
                if connect(path).is_err() && std::time::Instant::now() < deadline =>
            {
                #[cfg(test)]
                tests::WAITS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(TryLockError::WouldBlock) => {
                let e = "the detached-cli socket is already in use";
                return Err(io::Error::new(io::ErrorKind::AddrInUse, e));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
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

pub fn set_timeouts(
    conn: &Conn,
    read: Option<std::time::Duration>,
    write: Option<std::time::Duration>,
) -> io::Result<()> {
    conn.set_read_timeout(read)?;
    conn.set_write_timeout(write)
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(super) static WAITS: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn a_lock_nobody_answers_behind_is_waited_for_not_refused() {
        let dir = crate::testutil::socket_dir();
        let path = dir.path().join("owner.sock");
        drop(super::super::bind(&path).unwrap());
        let held = std::fs::File::open(path.with_extension("lock")).unwrap();
        held.lock().unwrap();
        let before = WAITS.load(Ordering::SeqCst);
        let claim = std::thread::spawn(move || super::super::bind(&path).map(|_| ()));
        crate::testutil::eventually("the claim waits on the held lock", || {
            WAITS.load(Ordering::SeqCst) > before
        });
        drop(held);
        assert!(claim.join().unwrap().is_ok());
    }
}
