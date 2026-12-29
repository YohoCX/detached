use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use tempfile::TempDir;

use crate::accounts::store::MemoryStore;
use crate::env::{self, Env};
use crate::git::runner::{Kind, Opts, run};
use crate::state::AppState;
use crate::testutil::eventually;

static GIT: LazyLock<PathBuf> =
    LazyLock::new(|| env::find_git(&std::env::var("PATH").unwrap()).unwrap());

/// Removes `dir` when the process ends: a thread or a program that a test left at work may write
/// into its folder again after the folder is gone.
fn swept(dir: &Path) {
    static DIRS: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);
    extern "C" fn sweep() {
        for dir in DIRS.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            _ = std::fs::remove_dir_all(dir);
        }
    }
    let mut dirs = DIRS.lock().unwrap_or_else(PoisonError::into_inner);
    if dirs.is_empty() {
        // SAFETY: `sweep` touches statics alone, which outlive every exit handler.
        unsafe { libc::atexit(sweep) };
    }
    dirs.push(dir.into());
}

/// A folder that stays until the tests end.
pub fn folder() -> PathBuf {
    let dir = tempfile::tempdir().unwrap().keep();
    swept(&dir);
    dir
}

/// A cached template directory held under a shared file lock so runs share and prune it safely.
pub struct Template {
    path: PathBuf,
    _lock: std::fs::File,
}

impl Template {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Temp dir plus an `AppState` whose git runs with HOME and global config in the dir, no system config.
pub struct Sandbox {
    pub dir: TempDir,
    pub state: AppState,
}

/// The docker of this computer is not the tests': in this folder it fails.
fn no_docker(dir: &Path) -> PathBuf {
    let bin = dir.join("no-docker");
    std::fs::create_dir(&bin).unwrap();
    for name in ["docker", "podman", "docker-compose"] {
        #[cfg(unix)]
        std::os::unix::fs::symlink("/usr/bin/false", bin.join(name)).unwrap();
        // An empty program does not start.
        #[cfg(windows)]
        std::fs::File::create(bin.join(format!("{name}.exe"))).unwrap();
    }
    bin
}

impl Sandbox {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Sandbox {
        let temp = crate::os::canonical(&std::env::temp_dir()).unwrap();
        let sandbox = Self::in_dir(&temp);
        swept(sandbox.dir.path());
        sandbox
    }

    fn in_dir(parent: &Path) -> Sandbox {
        let dir = tempfile::tempdir_in(parent).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let global = home.join(".gitconfig");
        // No template: without the sample hooks a repo is a third of the files to write and delete.
        // No upkeep: a commit leaves it running, and its lock comes and goes among the objects.
        std::fs::write(
            &global,
            "[user]\n\tname = Test\n\temail = test@example.com\n[init]\n\tdefaultBranch = main\n\ttemplateDir =\n[maintenance]\n\tauto = false\n",
        )
        .unwrap();
        let git = GIT.clone();
        let s = |p: &Path| p.display().to_string();
        let path = std::env::var("PATH").unwrap();
        let sep = if cfg!(windows) { ';' } else { ':' };
        let path = format!("{}{sep}{path}", s(&no_docker(dir.path())));
        let mut vars = vec![
            ("HOME".into(), s(&home)),
            ("USERPROFILE".into(), s(&home)),
            ("GIT_CONFIG_GLOBAL".into(), s(&global)),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            // The tests reach only local fakes: temp repos, the forge fake, a stub ssh.
            ("GIT_ALLOW_PROTOCOL".into(), "file:http:ssh".into()),
        ];
        for (key, folder) in [
            ("DETACHED_CONFIG_DIR", "config"),
            ("DETACHED_DATA_DIR", "data"),
            ("DETACHED_CACHE_DIR", "cache"),
            ("DETACHED_UNTRUSTED_ROOT", "untrusted/root"),
        ] {
            vars.push((key.into(), s(&dir.path().join(folder))));
        }
        let state = AppState::new(
            dir.path().join("config"),
            Default::default(),
            Env {
                path,
                git,
                vars,
                ..Default::default()
            },
            Arc::new(MemoryStore::default()),
        );
        Sandbox { dir, state }
    }

    /// Joined per part, so on Windows it matches the `\` paths discovery lists.
    pub fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p.split('/').collect::<PathBuf>())
    }

    pub fn git(&self, repo: &Path, args: &[&str]) -> String {
        let o = run(&self.state.env(), repo, args, Kind::Write, Opts::default()).unwrap();
        assert_eq!(o.code, 0, "git {args:?}: {}", o.stderr);
        o.text().trim().to_string()
    }

    pub fn commit(&self, repo: &Path, file: &str, content: &str, msg: &str) -> String {
        let at = repo.join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, content).unwrap();
        self.git(repo, &["add", file]);
        self.git(repo, &["commit", "-qm", msg]);
        self.git(repo, &["rev-parse", "HEAD"])
    }

    /// Recursively copies `src` to `dst`, creating missing directories.
    pub fn copy_tree(src: &Path, dst: &Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let to = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                Self::copy_tree(&entry.path(), &to);
            } else {
                std::fs::copy(entry.path(), to).unwrap();
            }
        }
    }

    /// Replaces `from` with `to` in a UTF-8 file.
    pub fn rewrite(path: &Path, from: &str, to: &str) {
        let text = std::fs::read_to_string(path).unwrap();
        std::fs::write(path, text.replace(from, to)).unwrap();
    }

    /// Builds or reuses a lock-protected template under `target/fake/templates` so static caches
    /// do not leak into `$TMPDIR`.
    pub fn template(name: &str, build: impl Fn(&Sandbox)) -> Template {
        let root = crate::testutil::fake_dir().join("templates");
        std::fs::create_dir_all(&root).unwrap();
        let root = crate::os::canonical(&root).unwrap();
        let exe = std::env::current_exe().unwrap();
        let at = std::fs::metadata(&exe)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let key = format!("{name}-{at}");
        let dir = root.join(&key);
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(format!("{key}.lock")))
            .unwrap();
        let ready = || dir.join(".ready").is_file();
        loop {
            // Polls: a blocking `flock` on macOS can miss its wakeup and hang the test.
            eventually("the template lock", || lock.try_lock_shared().is_ok());
            if ready() {
                return Template {
                    path: dir,
                    _lock: lock,
                };
            }
            lock.unlock().unwrap();
            // Once it is built, the tests that use it keep the lock from this one.
            eventually("the template lock to build", || {
                ready() || lock.try_lock().is_ok()
            });
            if !ready() {
                _ = std::fs::remove_dir_all(&dir);
                let built = {
                    let sb = Self::in_dir(&root);
                    build(&sb);
                    sb.dir.keep()
                };
                std::fs::write(built.join(".ready"), b"").unwrap();
                std::fs::rename(&built, &dir).unwrap();
                prune_old_templates(&root, name, &key);
            }
            _ = lock.unlock();
        }
    }

    /// A bare `origin.git` and a clone `name` of it with one pushed commit on main.
    pub fn clone_pair(&self, name: &str) -> PathBuf {
        static TEMPLATE: LazyLock<Template> = LazyLock::new(|| {
            Sandbox::template("clone-pair", |sb| {
                let root = sb.dir.path();
                sb.git(root, &["init", "-q", "--bare", "origin.git"]);
                sb.git(root, &["clone", "-q", "origin.git", "seed"]);
                let seed = root.join("seed");
                sb.commit(&seed, "f", "initial\n", "initial");
                sb.git(&seed, &["push", "-q", "origin", "main"]);
                sb.git(root, &["clone", "-q", "origin.git", "clone"]);
                for dir in ["seed", "clone"] {
                    sb.git(
                        &root.join(dir),
                        &["remote", "set-url", "origin", "__ORIGIN__"],
                    );
                }
            })
        });
        let root = self.dir.path();
        if !root.join("origin.git").exists() {
            let tpl = TEMPLATE.path();
            let origin = root.join("origin.git").to_string_lossy().replace('\\', "/");
            Self::copy_tree(&tpl.join("origin.git"), &root.join("origin.git"));
            Self::copy_tree(&tpl.join("seed"), &root.join("seed"));
            Self::rewrite(
                &root.join("seed").join(".git").join("config"),
                "__ORIGIN__",
                &origin,
            );
            Self::copy_tree(&tpl.join("clone"), &root.join(name));
            Self::rewrite(
                &root.join(name).join(".git").join("config"),
                "__ORIGIN__",
                &origin,
            );
            return root.join(name);
        }
        self.git(root, &["clone", "-q", "origin.git", name]);
        root.join(name)
    }

    pub fn hook(&self, repo: &Path, name: &str, body: &str) {
        let p = repo.join(".git/hooks").join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

fn prune_old_templates(root: &Path, name: &str, keep: &str) {
    let prefix = format!("{name}-");
    for entry in std::fs::read_dir(root).unwrap().flatten() {
        let file = entry.file_name();
        let Some(s) = file.to_str() else { continue };
        let Some(stem) = s.strip_suffix(".lock") else {
            continue;
        };
        if !stem.starts_with(&prefix) || stem == keep {
            continue;
        }
        let Ok(lock) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(entry.path())
        else {
            continue;
        };
        if lock.try_lock().is_ok() {
            _ = std::fs::remove_dir_all(root.join(stem));
            drop(lock);
            _ = std::fs::remove_file(entry.path());
        }
    }
}
