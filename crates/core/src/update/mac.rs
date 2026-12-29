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
    let parent = path
        .parent()
        .ok_or_else(|| Error::Other("An update journal needs a parent directory".into()))?;
    let usable = |j: &Journal| {
        j.staging.starts_with(STAGE)
            && Path::new(&j.staging).components().count() == 1
            && fs::symlink_metadata(parent.join(&j.staging)).map_or(true, |m| m.is_dir())
    };
    let Some(j) = serde_json::from_slice(&raw).ok().filter(usable) else {
        crate::logger::warn(
            "update",
            "The journal of an update was damaged and is dropped",
        );
        fs::remove_file(&path)?;
        return Ok(false);
    };
    let stage = parent.join(j.staging);
    let backup = stage.join("Detached.app");
    // An app put there by hand since then stays.
    let restored = !j.committed
        && identity(app)? == j.candidate
        && identity(&backup).is_ok_and(|old| old == j.installed);
    if restored {
        exchange(app, &backup)?;
    }
    #[cfg(target_os = "macos")]
    forget(&backup);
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
fn has_orphan_stage(parent: &Path) -> bool {
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            entry.file_name().to_string_lossy().starts_with(STAGE)
                && fs::symlink_metadata(entry.path()).is_ok_and(|m| m.is_dir())
        })
}

/// Recovers any recorded swap and removes stray `.detached-update-*` folders once no journal
/// names them.
fn recover_and_clean(app: &Path, mut forget: impl FnMut(&Path)) -> Result<bool> {
    let restored = recover(app)?;
    let journal = journal_path(app)?;
    if journal.try_exists()? {
        return Ok(restored);
    }
    let Some(parent) = journal.parent() else {
        return Ok(restored);
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Ok(restored);
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(STAGE) {
            continue;
        }
        let path = entry.path();
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        forget(&path.join("Detached.app"));
        if let Err(e) = fs::remove_dir_all(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            crate::logger::again(
                "update",
                format!("Could not remove an abandoned update folder: {e}"),
            );
        }
    }
    Ok(restored)
}

#[cfg(target_os = "macos")]
pub(super) fn recover_running_app() -> Result<Option<PathBuf>> {
    let Some(super::Install::Mac(app)) = super::Install::current() else {
        return Ok(None);
    };
    let journal = journal_path(&app)?;
    let has_orphan = journal.parent().is_some_and(has_orphan_stage);
    if !journal.try_exists()? && !has_orphan {
        return Ok(None);
    }
    let _lock = lock(&journal)?;
    Ok(recover_and_clean(&app, forget)?.then(|| app.join("Contents/MacOS/detached")))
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
    recover_and_clean(app, forget)?;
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

#[cfg(target_os = "macos")]
pub(super) fn start_again(app: &Path) -> Result<()> {
    if super::is_host() {
        let job = crate::launchd::job();
        return super::relaunch(&["/bin/launchctl", "kickstart", &job].map(AsRef::as_ref));
    }
    super::relaunch(&["/usr/bin/open".as_ref(), app.as_os_str()])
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
    fn a_journal_that_no_rollback_can_use_is_dropped() {
        for case in ["torn", "strange", "put by hand", "without a backup"] {
            let dir = tempfile::tempdir().unwrap();
            let app = dir.path().join("Detached.app");
            let stage = dir.path().join(format!("{STAGE}test"));
            fs::create_dir(&app).unwrap();
            fs::create_dir(&stage).unwrap();
            let before = identity(&app).unwrap();
            let journal = Journal {
                staging: match case {
                    "strange" => "../x".into(),
                    _ => format!("{STAGE}test"),
                },
                installed: FileId(1, 1),
                candidate: match case {
                    "without a backup" => before,
                    _ => FileId(1, 2),
                },
                committed: false,
            };
            let path = journal_path(&app).unwrap();
            save(&path, &journal).unwrap();
            if case == "torn" {
                fs::write(&path, "{\"staging\"").unwrap();
            }
            assert!(!recover(&app).unwrap(), "{case}");
            assert!(!path.exists(), "{case}");
            let named = !["torn", "strange"].contains(&case);
            assert_eq!(stage.exists(), !named, "{case}: only a stage it names goes");
            assert_eq!(identity(&app).unwrap(), before);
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

    #[test]
    fn orphan_staging_dirs_are_removed_without_a_journal() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Detached.app");
        let orphan = dir.path().join(format!("{STAGE}orphan"));
        let keep = dir.path().join("keep");
        let link = dir.path().join(format!("{STAGE}link"));
        fs::create_dir(&app).unwrap();
        fs::create_dir_all(orphan.join("Detached.app")).unwrap();
        fs::create_dir(&keep).unwrap();
        std::os::unix::fs::symlink(&keep, &link).unwrap();

        let mut forgotten = Vec::new();
        assert!(!recover_and_clean(&app, |p| forgotten.push(p.to_path_buf())).unwrap());
        assert_eq!(forgotten, [orphan.join("Detached.app")]);
        assert!(!orphan.exists());
        assert!(keep.exists());
        assert!(fs::symlink_metadata(&link).is_ok());

        // A damaged journal is dropped and any stray stage beside it goes too.
        let stray = dir.path().join(format!("{STAGE}stray"));
        fs::create_dir_all(stray.join("Detached.app")).unwrap();
        fs::write(journal_path(&app).unwrap(), "{\"staging\"").unwrap();
        forgotten.clear();
        assert!(!recover_and_clean(&app, |p| forgotten.push(p.to_path_buf())).unwrap());
        assert_eq!(forgotten, [stray.join("Detached.app")]);
        assert!(!stray.exists());
    }
}
