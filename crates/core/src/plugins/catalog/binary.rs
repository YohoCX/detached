use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::{Binary, MAX_BINARY_BYTES, binary_path, download_verified, verify_binary};
use crate::error::{Error, Result};
use crate::proc;
use crate::state::{AppState, Cancel};

pub(in crate::plugins) struct PendingBinary {
    binary: Binary,
    path: PathBuf,
    lock: Arc<Mutex<()>>,
    args: Vec<OsString>,
    cwd: PathBuf,
    env: Vec<(String, OsString)>,
    redact: Vec<String>,
}

impl PendingBinary {
    pub(in crate::plugins) fn new(
        state: &AppState,
        binary: Binary,
        args: Vec<OsString>,
        cwd: PathBuf,
        env: Vec<(String, OsString)>,
        redact: Vec<String>,
    ) -> Result<Self> {
        let (path, lock) = slot(state, &binary.sha256)?;
        Ok(Self {
            binary,
            lock,
            path,
            args,
            cwd,
            env,
            redact,
        })
    }

    pub(in crate::plugins) fn redact(&self) -> &[String] {
        &self.redact
    }

    pub(in crate::plugins) fn resolve(
        self,
        cancel: &Cancel,
        stop: Option<&Cancel>,
    ) -> Result<(proc::Spec, Vec<String>)> {
        let program = ensure_binary_at(&self.path, &self.lock, &self.binary, cancel, stop)?;
        Ok((
            proc::Spec {
                program,
                args: self.args,
                cwd: self.cwd,
                env: self.env,
                temporary_dir: None,
            },
            self.redact,
        ))
    }
}

fn slot(state: &AppState, sha256: &str) -> Result<(PathBuf, Arc<Mutex<()>>)> {
    let path = binary_path(&state.data_dir, sha256)?;
    let dir = path
        .parent()
        .ok_or_else(|| Error::Other("Invalid binary path".into()))?;
    let lock = state.locks.get(dir);
    Ok((path, lock))
}

/// Downloads `binary` on first use into `data/plugin-bins/<sha256>/` and verifies its size and
/// sha256 on disk before returning the path to spawn.
#[cfg(test)]
pub(in crate::plugins) fn ensure_binary(
    state: &AppState,
    binary: &Binary,
    cancel: &Cancel,
    stop: Option<&Cancel>,
) -> Result<PathBuf> {
    let (path, lock) = slot(state, &binary.sha256)?;
    ensure_binary_at(&path, &lock, binary, cancel, stop)
}

pub(in crate::plugins) fn ensure_binary_in(
    data: &Path,
    binary: &Binary,
    cancel: &Cancel,
) -> Result<PathBuf> {
    static LOCKS: std::sync::LazyLock<crate::state::RepoLocks> =
        std::sync::LazyLock::new(Default::default);
    let path = binary_path(data, &binary.sha256)?;
    let dir = path
        .parent()
        .ok_or_else(|| Error::Other("Invalid binary path".into()))?;
    let lock = LOCKS.get(dir);
    ensure_binary_at(&path, &lock, binary, cancel, None)
}

fn ensure_binary_at(
    path: &Path,
    lock: &Mutex<()>,
    binary: &Binary,
    cancel: &Cancel,
    stop: Option<&Cancel>,
) -> Result<PathBuf> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::Other("Invalid binary path".into()))?;
    let _guard = lock.lock().unwrap();
    if cancel.load(Ordering::Relaxed) || stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
        return Err(Error::Cancelled);
    }
    match fs::symlink_metadata(path) {
        Ok(_) => {
            verify_binary(path, binary)?;
            return Ok(path.to_path_buf());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::Builder::new().prefix(".dl-").tempfile_in(dir)?;
    download_verified(
        &binary.url,
        binary.size,
        &binary.sha256,
        Some(MAX_BINARY_BYTES),
        temp.as_file_mut(),
        cancel,
        stop,
    )?;
    #[cfg(unix)]
    fs::set_permissions(
        temp.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )?;
    temp.persist(path).map_err(|e| Error::from(e.error))?;
    verify_binary(path, binary)?;
    Ok(path.to_path_buf())
}
