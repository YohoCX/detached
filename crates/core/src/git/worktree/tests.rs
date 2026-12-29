use super::*;
use crate::git::testutil::Sandbox;
use crate::store::Files;

pub(super) fn sandbox() -> (Sandbox, PathBuf) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    sb.commit(&repo, ".gitignore", ".env*\n*.log\n", "ignore");
    (sb, repo)
}

pub(super) fn set_recipe(sb: &Sandbox, repo: &Path, text: &str) {
    let files: Files = [(PathBuf::new(), text.as_bytes().to_vec())].into();
    let store = RepoStore::open(&sb.state, repo).unwrap();
    store
        .write(&sb.state, store::Kind::Recipes, RECIPE, &files)
        .unwrap();
}

pub(super) fn new(sb: &Sandbox, repo: &Path, branch: &str) -> Result<PathBuf> {
    let folder = repo.parent().unwrap();
    create(
        &sb.state,
        repo,
        repo,
        folder,
        branch,
        None,
        &Cancel::default(),
        &|_| {},
    )
}

pub(super) fn rm(sb: &Sandbox, repo: &Path, path: &Path, force: bool) -> Result<()> {
    remove(
        &sb.state,
        repo,
        path,
        force,
        None,
        &Cancel::default(),
        &|_| {},
    )
}

#[test]
fn a_cancelled_copy_leaves_no_partial_destination_and_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".env.local");
    let cancel = Cancel::default();
    struct Interrupted(Cancel);
    impl Read for Interrupted {
        fn read(&mut self, chunk: &mut [u8]) -> std::io::Result<usize> {
            chunk[..3].copy_from_slice(b"env");
            self.0.store(true, Ordering::SeqCst);
            Ok(3)
        }
    }
    let mut input = Interrupted(cancel.clone());
    assert!(matches!(
        publish_copy(&mut input, dir.path(), &path, &cancel),
        Err(Error::Cancelled)
    ));
    assert!(!path.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    let cancel = Cancel::default();
    assert!(publish_copy(&mut &b"complete"[..], dir.path(), &path, &cancel).unwrap());
    assert!(!publish_copy(&mut &b"replacement"[..], dir.path(), &path, &cancel).unwrap());
    assert_eq!(fs::read(&path).unwrap(), b"complete");
}

#[test]
fn hard_interrupted_recipe_staging_is_excluded_from_git() {
    const ROOT: &str = "DETACHED_TEST_INTERRUPTED_COPY_ROOT";
    const ADMIN: &str = "DETACHED_TEST_INTERRUPTED_COPY_ADMIN";
    if let (Some(root), Some(admin)) = (std::env::var_os(ROOT), std::env::var_os(ADMIN)) {
        struct Interrupt(bool);
        impl Read for Interrupt {
            fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
                if self.0 {
                    std::process::exit(23);
                }
                self.0 = true;
                bytes[..8].copy_from_slice(b"partial!");
                Ok(8)
            }
        }
        let _ = publish_copy(
            &mut Interrupt(false),
            Path::new(&admin),
            &Path::new(&root).join(".env.local"),
            &Cancel::default(),
        );
        panic!("copy did not reach the interruption");
    }

    let (sb, repo) = sandbox();
    let tree = new(&sb, &repo, "interrupted").unwrap();
    let git = sb.git(&tree, &["rev-parse", "--absolute-git-dir"]);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "git::worktree::tests::hard_interrupted_recipe_staging_is_excluded_from_git",
        ])
        .env(ROOT, &tree)
        .env(ADMIN, &git)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(23));
    assert!(fs::read_dir(&git).unwrap().flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with("detached-copy-")
            && fs::read(entry.path()).is_ok_and(|bytes| bytes == b"partial!")
    }));
    assert!(!tree.join(".env.local").exists());
    sb.git(&tree, &["add", "-A"]);
    assert!(
        sb.git(&tree, &["diff", "--cached", "--name-only"])
            .is_empty()
    );
}

#[test]
fn create_copies_installs_and_remove_tears_down_and_keeps_the_branch() {
    let (sb, repo) = sandbox();
    fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
    let torn = sb.path("torn");
    set_recipe(
        &sb,
        &repo,
        &format!(
            "copies = [\".env\", \".env.local\"]\ninstall = \"echo installed> install.log\"\n\
             teardown = 'echo down> \"{}\"'\n",
            torn.display()
        ),
    );
    let path = new(&sb, &repo, "feat/x").unwrap();
    assert_eq!(path, sb.path("worktrees/repo/feat/x"));
    assert_eq!(fs::read_to_string(path.join(".env")).unwrap(), "SECRET=1\n");
    assert!(!path.join(".env.local").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path.join(".env"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let log = fs::read_to_string(path.join("install.log")).unwrap();
    assert_eq!(log.trim(), "installed");
    assert_eq!(sb.git(&path, &["branch", "--show-current"]), "feat/x");

    fs::write(path.join("draft.txt"), "keep\n").unwrap();
    let error = rm(&sb, &repo, &path, false).unwrap_err().to_string();
    assert!(error.contains("has changes"), "{error}");
    assert!(path.join(".env").exists());
    assert!(!torn.exists());
    fs::remove_file(path.join("draft.txt")).unwrap();
    rm(&sb, &repo, &path, false).unwrap();
    assert_eq!(fs::read_to_string(&torn).unwrap().trim(), "down");
    assert!(!sb.path("worktrees/repo").exists());
    assert!(sb.path("worktrees").exists());
    assert_eq!(sb.git(&repo, &["branch", "--list", "feat/x"]), "feat/x");
    fs::remove_file(&torn).unwrap();
    assert!(
        rm(&sb, &repo, &repo, true).is_err(),
        "a main checkout stays"
    );
    assert!(!torn.exists(), "its teardown does not run");
}

#[test]
fn install_output_that_is_not_utf8_is_read_to_the_end() {
    let (sb, repo) = sandbox();
    fs::write(repo.join("bad.log"), b"caf\xe9\n").unwrap();
    let cat = if cfg!(windows) { "type" } else { "cat" };
    let install = format!("{cat} bad.log && echo after");
    set_recipe(
        &sb,
        &repo,
        &format!("copies = [\"bad.log\"]\ninstall = \"{install}\"\n"),
    );
    let lines = std::sync::Mutex::new(vec![]);
    let folder = repo.parent().unwrap();
    let progress = |l: &str| lines.lock().unwrap().push(l.trim().to_string());
    let cancel = Cancel::default();
    create(
        &sb.state, &repo, &repo, folder, "feat", None, &cancel, &progress,
    )
    .unwrap();
    let lines = lines.into_inner().unwrap();
    assert!(lines.contains(&"caf\u{fffd}".to_string()), "{lines:?}");
    assert_eq!(lines.last().map(String::as_str), Some("after"));
}

#[test]
fn a_copy_under_a_symlink_of_the_new_branch_makes_nothing_outside() {
    let (sb, repo) = sandbox();
    let outside = sb.path("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(sb.path("target"), outside.display().to_string()).unwrap();
    let blob = sb.git(
        &repo,
        &[
            "hash-object",
            "-w",
            &sb.path("target").display().to_string(),
        ],
    );
    sb.git(&repo, &["checkout", "-qb", "feat"]);
    let entry = format!("120000,{blob},cfg");
    sb.git(&repo, &["update-index", "--add", "--cacheinfo", &entry]);
    sb.git(&repo, &["commit", "-qm", "link"]);
    sb.git(&repo, &["checkout", "-q", "-"]);
    fs::create_dir_all(repo.join("cfg/sub")).unwrap();
    fs::write(repo.join("cfg/sub/.env"), "KEY=1\n").unwrap();
    set_recipe(&sb, &repo, "copies = [\"cfg/sub/.env\"]\n");
    let error = new(&sb, &repo, "feat").unwrap_err().to_string();
    assert!(error.contains("leaves the worktree"), "{error}");
    assert!(!outside.join("sub").exists());
}

#[test]
fn a_copy_the_repo_does_not_ignore_is_refused_before_anything_is_made() {
    let (sb, repo) = sandbox();
    for copies in ["\"f\"", "\"../.env\"", "\"notes.txt\""] {
        fs::write(repo.join("notes.txt"), "x").unwrap();
        set_recipe(&sb, &repo, &format!("copies = [{copies}]\n"));
        assert!(new(&sb, &repo, "feat").is_err(), "{copies}");
        assert!(!sb.path("worktrees").exists());
        fs::remove_dir_all(RepoStore::open(&sb.state, &repo).unwrap().local).unwrap();
    }
    assert!(sb.git(&repo, &["branch", "--list", "feat"]).is_empty());
}

#[test]
fn a_branch_with_a_post_checkout_hook_gets_a_worktree_with_nothing_run() {
    let (sb, repo) = sandbox();
    let marker = sb.path("ran").display().to_string().replace('\\', "/");
    fs::create_dir(repo.join(".githooks")).unwrap();
    let hook = format!("#!/bin/sh\necho ran >> '{marker}'\n");
    fs::write(repo.join(".githooks/post-checkout"), hook).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(repo.join(".githooks/post-checkout"), mode).unwrap();
    }
    sb.git(&repo, &["add", ".githooks"]);
    sb.git(
        &repo,
        &["update-index", "--chmod=+x", ".githooks/post-checkout"],
    );
    sb.git(&repo, &["commit", "-qm", "hook"]);
    sb.git(&repo, &["config", "core.hooksPath", ".githooks"]);
    sb.git(&repo, &["checkout", "-qb", "probe"]);
    assert!(sb.path("ran").exists(), "the hook runs on a plain checkout");
    fs::remove_file(sb.path("ran")).unwrap();

    let path = new(&sb, &repo, "feat").unwrap();
    assert!(path.join(".githooks/post-checkout").exists());
    rm(&sb, &repo, &path, false).unwrap();
    assert!(!sb.path("ran").exists());
}

#[test]
fn a_shared_recipe_asks_for_trust_before_it_runs() {
    let (sb, repo) = sandbox();
    let shared = repo.join(".detached/recipes").join(RECIPE);
    fs::create_dir_all(shared.parent().unwrap()).unwrap();
    fs::write(&shared, "install = \"echo installed> install.log\"\n").unwrap();
    let error = new(&sb, &repo, "feat").unwrap_err().to_string();
    assert!(error.contains("Accept the worktree recipe"), "{error}");
    assert!(!sb.path("worktrees").exists());

    let store = RepoStore::open(&sb.state, &repo).unwrap();
    let item = store
        .list(&sb.state, store::Kind::Recipes)
        .unwrap()
        .remove(0)
        .unwrap();
    store.accept(&sb.state, &item).unwrap();
    let path = new(&sb, &repo, "feat").unwrap();
    assert!(path.join("install.log").exists());
}

#[test]
fn repo_folders_with_one_basename_each_list_their_own_worktrees() {
    let sb = Sandbox::new();
    let mains: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|ws| {
            fs::create_dir(sb.path(ws)).unwrap();
            let repo = sb.clone_pair(&format!("{ws}/app"));
            let id = sb.state.save_workspace(ws.into(), None).unwrap();
            let s = repo.display().to_string();
            sb.state.add_folder(Some(id), s.clone()).unwrap();
            let path = create(
                &sb.state,
                &repo,
                &repo,
                &repo,
                "feat",
                None,
                &Cancel::default(),
                &|_| {},
            )
            .unwrap();
            assert!(path.starts_with(sb.state.data_dir.join("worktrees")));
            (s, path)
        })
        .collect();
    assert_ne!(mains[0].1, mains[1].1);
    let repos = sb.state.all_repos();
    for (main, path) in &mains {
        let trees: Vec<_> = repos
            .iter()
            .filter(|r| r.worktree_of.as_ref() == Some(main))
            .collect();
        assert_eq!(trees.len(), 1, "{repos:?}");
        assert_eq!(trees[0].name, "feat");
        assert_eq!(trees[0].folder, *main);
        let real = |p: &Path| p.canonicalize().unwrap();
        assert_eq!(real(Path::new(&trees[0].path)), real(path));
    }
    assert_eq!(repos.len(), 4);
}

#[test]
fn files_are_copied_beside_a_worktree_on_another_disk() {
    let (git, tree) = (Path::new("/one/.git"), Path::new("/two/api/fix"));
    let across = |dir: &Path| match dir.starts_with("/two") {
        true => Ok(dir.to_path_buf()),
        false => Err(Error::Io(std::io::ErrorKind::CrossesDevices.into())),
    };
    assert_eq!(
        on_its_disk(git, tree, across).unwrap(),
        tree.parent().unwrap()
    );
    let here = |dir: &Path| Ok(dir.to_path_buf());
    assert_eq!(on_its_disk(git, tree, here).unwrap(), git);
}

#[test]
fn worktree_add_and_remove_serialize_on_the_common_git_dir_across_checkouts() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    let (sb, repo) = sandbox();
    let wt = new(&sb, &repo, "first").unwrap();
    let common = crate::git::common_lock(&sb.state.locks, &sb.state.env(), &repo).unwrap();

    let held = common.lock().unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let second = std::thread::scope(|s| {
        let done_t = done.clone();
        let adding = s.spawn(|| {
            let path = create(
                &sb.state,
                &wt,
                &repo,
                repo.parent().unwrap(),
                "second",
                None,
                &Cancel::default(),
                &|_| {},
            )
            .unwrap();
            done_t.store(true, Ordering::SeqCst);
            path
        });
        crate::testutil::eventually("add reached checkout lock", || {
            sb.state.locks.get(&wt).try_lock().is_err() || done.load(Ordering::SeqCst)
        });
        assert!(!done.load(Ordering::SeqCst), "add bypassed common_lock");
        assert!(sb.state.locks.get(&wt).try_lock().is_err());
        drop(held);
        adding.join().unwrap()
    });
    assert!(second.is_dir());

    let held = common.lock().unwrap();
    done.store(false, Ordering::SeqCst);
    std::thread::scope(|s| {
        let done_t = done.clone();
        let removing = s.spawn(|| {
            remove(
                &sb.state,
                &wt,
                &second,
                false,
                None,
                &Cancel::default(),
                &|_| {},
            )
            .unwrap();
            done_t.store(true, Ordering::SeqCst);
        });
        crate::testutil::eventually("remove reached checkout lock", || {
            sb.state.locks.get(&wt).try_lock().is_err() || done.load(Ordering::SeqCst)
        });
        assert!(!done.load(Ordering::SeqCst), "remove bypassed common_lock");
        assert!(sb.state.locks.get(&wt).try_lock().is_err());
        drop(held);
        removing.join().unwrap();
    });
    assert!(!second.exists());
}

#[cfg(unix)]
#[test]
fn cancelling_worktree_add_and_remove_stops_git() {
    use std::os::unix::fs::PermissionsExt;

    let (sb, repo) = sandbox();
    let victim = new(&sb, &repo, "victim").unwrap();
    let started = sb.path("wt-started");
    let finished = sb.path("wt-finished");
    let wrapper = sb.path("slow-wt-git");
    let real = sb.state.env().git;
    let script = format!(
        "#!/bin/sh\n\
         case \" $* \" in\n\
         *\" worktree add \"*|*\" worktree remove \"*)\n\
           trap 'exit 143' TERM\n\
           : > '{0}.tmp' && mv '{0}.tmp' '{0}'\n\
           sleep 5 &\n\
           wait $!\n\
           : > '{1}'\n\
           ;;\n\
         esac\n\
         exec '{2}' \"$@\"\n",
        started.display(),
        finished.display(),
        real.display()
    );
    fs::write(&wrapper, script).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    sb.state.env.write().unwrap().git = wrapper;

    let cancel = Cancel::default();
    let added = std::thread::scope(|s| {
        let stopper = s.spawn(|| {
            crate::testutil::eventually("worktree add started", || started.exists());
            cancel.store(true, Ordering::SeqCst);
        });
        let result = create(
            &sb.state,
            &repo,
            &repo,
            repo.parent().unwrap(),
            "slow",
            None,
            &cancel,
            &|_| {},
        );
        stopper.join().unwrap();
        result
    });
    assert!(added.is_err(), "{added:?}");
    assert!(!finished.exists(), "git worktree add ignored cancel");

    fs::remove_file(&started).unwrap();
    let cancel = Cancel::default();
    let removed = std::thread::scope(|s| {
        let stopper = s.spawn(|| {
            crate::testutil::eventually("worktree remove started", || started.exists());
            cancel.store(true, Ordering::SeqCst);
        });
        let result = remove(&sb.state, &repo, &victim, false, None, &cancel, &|_| {});
        stopper.join().unwrap();
        result
    });
    assert!(removed.is_err(), "{removed:?}");
    assert!(!finished.exists(), "git worktree remove ignored cancel");
}
