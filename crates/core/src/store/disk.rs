use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io, thread};

use crate::error::{Error, Result};

pub(crate) fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub(crate) fn file_lock(path: &Path) -> Result<fs::File> {
    fs::create_dir_all(parent_dir(path))?;
    let file = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(parent_dir(path))?;
    io::Write::write_all(&mut tmp, bytes)?;
    persist_atomic(tmp, path)
}

/// Gives `put` the name `stem`, then `stem (2)` and so on, until it finds one that is not taken.
pub fn under_free_name<T>(stem: &str, mut put: impl FnMut(String) -> io::Result<T>) -> Result<T> {
    for n in 1..=1000 {
        let name = match n {
            1 => stem.to_owned(),
            n => format!("{stem} ({n})"),
        };
        match put(name) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            done => return Ok(done?),
        }
    }
    Err(Error::Other(
        "Too many copies use this name. Pick another folder.".into(),
    ))
}

/// Writes the file `stem.ext` into `folder` over no other, and says what it is called.
pub fn fresh(folder: &Path, stem: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf> {
    under_free_name(stem, |name| {
        let path = folder.join(format!("{name}.{ext}"));
        let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
        io::Write::write_all(&mut tmp, bytes)?;
        tmp.persist_noclobber(&path).map_err(|e| e.error)?;
        Ok(path)
    })
}

pub(crate) fn persist_atomic(mut tmp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    // Else a power cut leaves the new name on an empty file.
    flush(tmp.as_file())?;
    // On Windows, replacing a file fails transiently while a reader or scanner holds it open.
    for delay in [5, 10, 20, 40, 80, 160, 160, 160] {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(e)
                if cfg!(windows)
                    && (e.error.kind() == io::ErrorKind::PermissionDenied
                        || e.error.raw_os_error() == Some(32)) =>
            {
                tmp = e.file;
                thread::sleep(Duration::from_millis(delay));
            }
            Err(e) => return Err(e.error.into()),
        }
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// The surest flush the folder knows; one on the network may know none.
pub(crate) fn flush(file: &fs::File) -> io::Result<()> {
    let flushed = file.sync_all();
    #[cfg(target_os = "macos")]
    let flushed = flushed.or_else(|_| {
        // SAFETY: the file is open for as long as the call lasts.
        match unsafe { libc::fsync(std::os::fd::AsRawFd::as_raw_fd(file)) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    });
    flushed.or_else(|e| match e.kind() {
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput => Ok(()),
        _ => Err(e),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Some folders on the network refuse the flush in the same way.
    #[test]
    fn a_file_that_knows_no_flush_is_still_saved() {
        let null = fs::File::options().write(true).open("/dev/null").unwrap();
        assert!(null.sync_all().is_err());
        flush(&null).unwrap();
    }
}
