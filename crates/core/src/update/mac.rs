use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

const STAGE: &str = ".detached-update-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct FileId(u64, u64);

fn identity(path: &Path) -> Result<FileId> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() {
        return Err(Error::Other(format!(
            "Expected an app directory at {}",
            path.display()
        )));
    }
    Ok(FileId(m.dev(), m.ino()))
}

#[derive(Serialize, Deserialize)]
struct Journal {
    staging: String,
    installed: FileId,
    candidate: FileId,
    committed: bool,
}

fn journal_path(app: &Path) -> Result<PathBuf> {
    let parent = app
        .parent()
        .ok_or_else(|| Error::Other("An app needs a parent directory".into()))?;
    let name = app
        .file_name()
        .ok_or_else(|| Error::Other("An app needs a file name".into()))?;
    Ok(parent.join(format!(".{}.update.json", name.to_string_lossy())))
}

fn save(path: &Path, j: &Journal) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| Error::Other("An update journal needs a parent directory".into()))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&serde_json::to_vec(j)?)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    sync(dir)?;
    Ok(())
}

fn sync(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

fn exchange(app: &Path, other: &Path) -> Result<()> {
    let a = CString::new(app.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let b = CString::new(other.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: both C strings remain valid for the call. The kernel exchanges the directory entries.
    let status = unsafe {
        #[cfg(target_os = "macos")]
        {
            libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP)
        }
        #[cfg(target_os = "linux")]
        {
            libc::renameat2(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_EXCHANGE,
            )
        }
    };
    if status != 0 {
        return Err(io::Error::last_os_error().into());
    }
    sync(app.parent().unwrap_or_else(|| Path::new(".")))?;
    sync(other.parent().unwrap_or_else(|| Path::new(".")))?;
    Ok(())
}

fn recover(app: &Path) -> Result<bool> {
    let path = journal_path(app)?;
    let raw = match fs::read(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let j: Journal = serde_json::from_slice(&raw)?;
    let parent = path
        .parent()
        .ok_or_else(|| Error::Other("An update journal needs a parent directory".into()))?;
    if !j.staging.starts_with(STAGE) || Path::new(&j.staging).components().count() != 1 {
        return Err(Error::Other(
            "Invalid directory in the macOS update journal".into(),
        ));
    }
    let stage = parent.join(j.staging);
    match fs::symlink_metadata(&stage) {
        Ok(m) if !m.is_dir() => {
            return Err(Error::Other(
                "Invalid macOS update staging directory".into(),
            ));
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let current = identity(app)?;
    let restored = match (j.committed, current) {
        (true, current) if current == j.candidate => false,
        (false, current) if current == j.installed => false,
        (false, current) if current == j.candidate => {
            let backup = stage.join("Detached.app");
            if identity(&backup)? != j.installed {
                return Err(Error::Other(
                    "The previous app does not match the update journal".into(),
                ));
            }
            exchange(app, &backup)?;
            true
        }
        _ => {
            return Err(Error::Other(
                "The installed app does not match the update journal".into(),
            ));
        }
    };
    #[cfg(target_os = "macos")]
    forget(&stage.join("Detached.app"));
    match fs::remove_dir_all(&stage) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            crate::logger::again(
                "update",
                format!("Could not clean up the previous update: {e}"),
            );
            return Ok(restored);
        }
    }
    fs::remove_file(&path)?;
    sync(parent)?;
    Ok(restored)
}

#[cfg(target_os = "macos")]
fn lock(journal: &Path) -> Result<File> {
    use std::fs::{OpenOptions, TryLockError};
    use std::os::unix::fs::OpenOptionsExt;

    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(journal.with_extension("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Other(
            "Another process is updating the macOS app".into(),
        )),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

#[cfg(target_os = "macos")]
pub(super) fn recover_running_app() -> Result<Option<PathBuf>> {
    let Some(super::Install::Mac(app)) = super::Install::current() else {
        return Ok(None);
    };
    let journal = journal_path(&app)?;
    if !journal.try_exists()? {
        return Ok(None);
    }
    let _lock = lock(&journal)?;
    Ok(recover(&app)?.then(|| app.join("Contents/MacOS/detached")))
}

#[cfg(any(target_os = "macos", test))]
fn prepare_stage(
    app: &Path,
    stage: tempfile::TempDir,
    journal: &Path,
    verify: impl FnOnce(&Path) -> Result<()>,
    forget: impl FnOnce(&Path),
) -> Result<(PathBuf, Journal)> {
    let candidate = stage.path().join("Detached.app");
    let staged = stage
        .path()
        .file_name()
        .ok_or_else(|| Error::Other("Invalid update directory".into()))?
        .to_string_lossy()
        .into_owned();
    let result = (|| {
        let record = Journal {
            staging: staged,
            installed: identity(app)?,
            candidate: identity(&candidate)?,
            committed: false,
        };
        verify(&candidate)?;
        Ok(record)
    })();
    let record = match result {
        Ok(record) => record,
        Err(e) => {
            forget(&candidate);
            return Err(e);
        }
    };
    // The journal owns both bundles from here until the next launch or rollback.
    let stage = stage.keep();
    if let Err(e) = save(journal, &record) {
        if !journal.exists() {
            forget(&candidate);
            let _ = fs::remove_dir_all(stage);
        }
        return Err(e);
    }
    Ok((stage, record))
}

#[cfg(target_os = "macos")]
pub(super) fn apply(app: &Path, package: &Path) -> Result<()> {
    use std::process::Command;

    let journal = journal_path(app)?;
    let _lock = lock(&journal)?;
    recover(app)?;
    if journal.try_exists()? {
        return Err(Error::Other(
            "Could not clean up the previous macOS update".into(),
        ));
    }
    let dir = journal
        .parent()
        .ok_or_else(|| Error::Other("An update journal needs a parent directory".into()))?;
    let stage = tempfile::Builder::new().prefix(STAGE).tempdir_in(dir)?;
    command(
        Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(package)
            .arg(stage.path()),
    )?;
    let (stage, mut record) = prepare_stage(app, stage, &journal, |c| verify(app, c), forget)?;
    let candidate = stage.join("Detached.app");
    let updated = (|| {
        exchange(app, &candidate)?;
        smoke(app, &stage)?;
        super::relaunch(&["/usr/bin/open".as_ref(), app.as_os_str()])?;
        record.committed = true;
        save(&journal, &record)
    })();
    if let Err(update) = updated {
        if let Err(rollback) = recover(app) {
            return Err(Error::Other(format!(
                "{update}. Could not recover the previous app: {rollback}"
            )));
        }
        return Err(update);
    }
    Ok(())
}

/// Takes a staged copy out of LaunchServices, which would keep it as another Detached.
#[cfg(target_os = "macos")]
fn forget(app: &Path) {
    const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    _ = std::process::Command::new(LSREGISTER)
        .arg("-u")
        .arg(app)
        .output();
}

#[cfg(target_os = "macos")]
fn command(cmd: &mut std::process::Command) -> Result<std::process::Output> {
    let out = cmd.output()?;
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr);
        return Err(Error::Other(format!(
            "{}: {}",
            cmd.get_program().to_string_lossy(),
            detail.trim()
        )));
    }
    Ok(out)
}

#[cfg(target_os = "macos")]
fn verify(installed: &Path, candidate: &Path) -> Result<()> {
    use std::process::Command;
    let codesign = || Command::new("/usr/bin/codesign");
    let current = command(codesign().args(["--display", "-r-"]).arg(installed))?;
    let stderr = String::from_utf8_lossy(&current.stderr);
    let stdout = String::from_utf8_lossy(&current.stdout);
    let requirement = stderr
        .lines()
        .chain(stdout.lines())
        .find_map(|line| line.strip_prefix("designated => "))
        .filter(|line| !line.is_empty())
        .ok_or_else(|| {
            Error::Other("The installed app has no designated signing requirement".into())
        })?;
    command(
        codesign()
            .args(["--verify", "--deep", "--strict"])
            .arg(candidate),
    )?;
    command(
        codesign()
            .args(["--verify", "--strict"])
            .arg(format!("-R={requirement}"))
            .arg(candidate),
    )?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn smoke(app: &Path, stage: &Path) -> Result<()> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut child = Command::new(app.join("Contents/MacOS/detached"))
        .arg("--smoke")
        .env("DETACHED_CONFIG_DIR", stage.join("smoke-config"))
        .env_remove("DETACHED_DATA_DIR")
        .env_remove("DETACHED_CACHE_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(Error::Other(format!(
                    "The updated app failed its smoke check ({status})"
                )))
            };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(Error::Other(
        "The updated app did not finish its smoke check".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_retains_only_a_committed_swap() {
        for committed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let app = dir.path().join("Detached.app");
            let staging = format!("{STAGE}test");
            let stage = dir.path().join(&staging);
            let candidate = stage.join("Detached.app");
            fs::create_dir(&app).unwrap();
            fs::create_dir_all(&candidate).unwrap();
            let installed_id = identity(&app).unwrap();
            let candidate_id = identity(&candidate).unwrap();
            let path = journal_path(&app).unwrap();
            let j = Journal {
                staging,
                installed: installed_id,
                candidate: candidate_id,
                committed,
            };
            save(&path, &j).unwrap();
            exchange(&app, &candidate).unwrap();
            assert_eq!(recover(&app).unwrap(), !committed);
            assert_eq!(
                identity(&app).unwrap(),
                if committed {
                    candidate_id
                } else {
                    installed_id
                }
            );
            assert!(!path.exists());
            assert!(!stage.exists());
            assert!(!recover(&app).unwrap());
        }
    }

    #[test]
    fn failed_verify_or_save_forgets_and_removes_the_staged_copy() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Detached.app");
        fs::create_dir(&app).unwrap();

        let stage = tempfile::Builder::new()
            .prefix(STAGE)
            .tempdir_in(dir.path())
            .unwrap();
        let stage_path = stage.path().to_path_buf();
        let candidate = stage_path.join("Detached.app");
        fs::create_dir(&candidate).unwrap();
        let mut forgotten = Vec::new();
        let journal = journal_path(&app).unwrap();
        assert!(
            prepare_stage(
                &app,
                stage,
                &journal,
                |_| Err(Error::Other("bad signature".into())),
                |p| forgotten.push(p.to_path_buf()),
            )
            .is_err()
        );
        assert_eq!(forgotten, [candidate]);
        assert!(!stage_path.exists());

        let stage = tempfile::Builder::new()
            .prefix(STAGE)
            .tempdir_in(dir.path())
            .unwrap();
        let stage_path = stage.path().to_path_buf();
        let candidate = stage_path.join("Detached.app");
        fs::create_dir(&candidate).unwrap();
        forgotten.clear();
        let missing_journal = dir.path().join("missing/update.json");
        assert!(
            prepare_stage(
                &app,
                stage,
                &missing_journal,
                |_| Ok(()),
                |p| forgotten.push(p.to_path_buf()),
            )
            .is_err()
        );
        assert_eq!(forgotten, [candidate]);
        assert!(!stage_path.exists());
    }
}
