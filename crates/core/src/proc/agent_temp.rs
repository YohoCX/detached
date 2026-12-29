use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

const PREFIX: &str = "run-";

/// Temporary files of a single provider process.
pub struct AgentTemp {
    // Dropped before `_dir` so `.lease` closes before `TempDir` removes the folder on Windows.
    #[cfg_attr(windows, allow(dead_code))]
    pub(super) lease: File,
    _dir: tempfile::TempDir,
    path: PathBuf,
    pub(crate) gradle_home: Option<PathBuf>,
}

impl AgentTemp {
    pub fn new(
        data_dir: &Path,
        env: &mut Vec<(String, OsString)>,
        claude: bool,
    ) -> io::Result<Self> {
        let root = data_dir.join("agent-tmp");
        fs::create_dir_all(&root)?;
        let _lock = lock_root(&root, true)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(PREFIX);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir_in(&root)?;
        let lease = marker(&dir.path().join(".lease"), true)?;
        lease.lock()?;
        let path = dir.path().join("scratch");
        fs::create_dir(&path)?;
        let mut vars = vec!["TMPDIR", "TMP", "TEMP"];
        if claude {
            vars.push("CLAUDE_CODE_TMPDIR");
        }
        env.retain(|(key, _)| !vars.contains(&key.as_str()));
        env.extend(
            vars.into_iter()
                .map(|key| (key.into(), path.clone().into())),
        );
        Ok(Self {
            lease,
            _dir: dir,
            path,
            gradle_home: None,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn writable_gradle_home(&self) -> Option<&Path> {
        self.gradle_home.as_deref()
    }
}

fn marker(path: &Path, create: bool) -> io::Result<File> {
    let mut options = File::options();
    options
        .read(true)
        .write(true)
        .create(create)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

fn lock_root(root: &Path, create: bool) -> io::Result<File> {
    if !root.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let lock = marker(&root.join(".lock"), create)?;
    lock.lock()?;
    Ok(lock)
}

pub(crate) fn reap(data_dir: &Path) -> io::Result<()> {
    let root = data_dir.join("agent-tmp");
    let _lock = match lock_root(&root, false) {
        Ok(lock) => lock,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in fs::read_dir(root)?.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(PREFIX)
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let dir = entry.path();
        match marker(&dir.join(".lease"), false) {
            Ok(lease) if lease.try_lock().is_ok() => {
                drop(lease);
                let _ = fs::remove_dir_all(dir);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let _ = fs::remove_dir(dir);
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_dir_is_removed_on_drop_and_reaped_when_abandoned() {
        let storage = tempfile::tempdir().unwrap();
        let root = storage.path();
        let mut env = vec![];
        let temp = AgentTemp::new(root, &mut env, false).unwrap();
        let dir = temp.path().parent().unwrap().to_owned();
        reap(root).unwrap();
        assert!(temp.path().is_dir());
        drop(temp);
        assert!(!dir.exists());

        let abandoned = AgentTemp::new(root, &mut env, false).unwrap();
        let AgentTemp { lease, _dir, .. } = abandoned;
        let kept = _dir.keep();
        reap(root).unwrap();
        assert!(kept.is_dir());
        drop(lease);
        reap(root).unwrap();
        assert!(!kept.exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod unix {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        use std::time::Duration;

        use super::*;
        use crate::proc::{Proc, Spec, leash};

        fn agent(root: &Path) -> (Spec, AgentTemp) {
            let mut env = vec![("TMPDIR".into(), "/unused".into())];
            let temp = AgentTemp::new(root, &mut env, true).unwrap();
            let spec = Spec {
                program: "/bin/sh".into(),
                args: [
                    "-c",
                    "printf '%s\\n' \"$TMPDIR|$TMP|$TEMP|$CLAUDE_CODE_TMPDIR\"; read -r line; true",
                ]
                .map(OsString::from)
                .to_vec(),
                cwd: temp.path().into(),
                env,
                temporary_dir: None,
            };
            (spec, temp)
        }

        #[test]
        fn simultaneous_agents_use_separate_scratch_and_reap_on_exit() {
            let storage = tempfile::tempdir().unwrap();
            let root = storage.path();
            let spawn = || {
                let (spec, temp) = agent(root);
                let path = temp.path().to_owned();
                let mut proc = Proc::spawn_agent(&spec, None, Some(temp)).unwrap();
                let mut output = String::new();
                BufReader::new(proc.stdout.take().unwrap())
                    .read_line(&mut output)
                    .unwrap();
                let vars: Vec<&str> = output.trim_end().split('|').collect();
                assert_eq!(vars, [path.to_str().unwrap(); 4]);
                assert!(path.starts_with(root.join("agent-tmp")));
                (proc, path)
            };
            let (mut first, a) = spawn();
            let (mut second, b) = spawn();
            assert_ne!(a, b);
            reap(root).unwrap();
            assert!(a.is_dir() && b.is_dir());
            drop(first.stdin.take());
            assert!(first.wait(Duration::from_secs(10)).unwrap().success());
            assert!(!a.exists() && b.is_dir());
            drop(second.stdin.take());
            assert!(second.wait(Duration::from_secs(10)).unwrap().success());
            assert!(!b.exists());
        }

        #[test]
        fn startup_reaps_abandoned_scratch_after_its_supervisor_exits() {
            let storage = tempfile::tempdir().unwrap();
            let root = storage.path();
            let (spec, temp) = agent(root);
            let (mut cmd, control) = leash::command(&spec, Some(&temp.lease)).unwrap();
            let mut child = cmd
                .current_dir(&spec.cwd)
                .env_clear()
                .envs(spec.env.iter().cloned())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            drop(cmd);
            let mut ready = String::new();
            BufReader::new(child.stdout.take().unwrap())
                .read_line(&mut ready)
                .unwrap();
            assert!(!ready.is_empty());

            let AgentTemp {
                _dir, path, lease, ..
            } = temp;
            let abandoned = _dir.keep();
            drop(lease);
            let owner = root.join("agent-tmp/run-unmanaged");
            fs::create_dir(&owner).unwrap();
            fs::write(owner.join("cache"), "keep").unwrap();
            reap(root).unwrap();
            assert!(path.is_dir());
            drop(child.stdin.take());
            drop(control);
            assert!(child.wait().unwrap().success());
            reap(root).unwrap();
            assert!(!abandoned.exists());
            assert!(owner.join("cache").exists());
        }
    }
}
