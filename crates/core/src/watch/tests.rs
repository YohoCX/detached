use std::cell::Cell;
use std::fs;

use super::*;
use crate::git::discovery::discover;
use crate::git::testutil::Sandbox;

#[test]
fn a_refused_path_is_reported_without_a_file_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing");
    let (tx, rx) = mpsc::channel();
    let watcher = Watcher::new(move |batch| _ = tx.send(batch)).unwrap();
    let wanted = [(path, RecursiveMode::NonRecursive)].into();
    assert!(watcher.0.apply(&Watches::new(), wanted).is_empty());
    let batch = rx
        .recv_timeout(crate::testutil::scaled(Duration::from_secs(10)))
        .unwrap();
    assert!(batch.repos.is_empty());
    assert!(batch.errors.iter().any(|error| error.contains("missing")));
}

#[cfg(target_os = "macos")]
#[test]
fn an_app_that_may_open_few_files_still_watches_many_folders() {
    const FEW: &str = "DETACHED_TEST_FEW_FILES";
    if std::env::var_os(FEW).is_none() {
        let status = std::process::Command::new("sh")
            .args(["-c", "ulimit -Sn 256; exec \"$0\" --exact \"$1\""])
            .arg(std::env::current_exe().unwrap())
            .arg(thread::current().name().unwrap())
            .env(FEW, "1")
            .status();
        assert!(status.unwrap().success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let folders: Watches = (0..100)
        .map(|n| {
            let path = dir.path().join(n.to_string());
            fs::create_dir(&path).unwrap();
            (path, RecursiveMode::NonRecursive)
        })
        .collect();
    let watcher = Watcher::new(|_| {}).unwrap();
    let taken = watcher.0.apply(&Watches::new(), folders.clone());
    assert_eq!(taken, folders);
}

/// Repos in a folder `ws`, `control` among them, and a watcher over them.
struct T {
    sb: Sandbox,
    w: Watcher,
    rx: Receiver<Batch>,
    n: Cell<u32>,
}

impl T {
    fn new(names: &[&str]) -> T {
        let (tx, rx) = mpsc::channel();
        let w = Watcher::new(move |b| _ = tx.send(b)).unwrap();
        let t = T {
            sb: Sandbox::new(),
            w,
            rx,
            n: Cell::new(0),
        };
        for name in ["control"].iter().chain(names) {
            fs::create_dir_all(t.dir(name)).unwrap();
            t.git(name, &["init", "-q"]);
            t.commit(name);
        }
        t
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.sb.path("ws").join(name)
    }

    fn path(&self, name: &str) -> String {
        self.dir(name).display().to_string()
    }

    fn git(&self, name: &str, args: &[&str]) {
        self.sb.git(&self.dir(name), args);
    }

    fn write(&self, name: &str, file: &str) {
        let p = self.dir(name).join(file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        self.n.set(self.n.get() + 1);
        fs::write(p, format!("{}\n", self.n.get())).unwrap();
    }

    fn commit(&self, name: &str) {
        self.write(name, "f");
        self.git(name, &["add", "f"]);
        self.git(name, &["commit", "-qm", "c"]);
    }

    /// Watches what the folder lists, then waits out what came before.
    fn watch(&self, current: Option<&str>) {
        let repos = discover(&[self.sb.path("ws").display().to_string()], &[]);
        self.w.set(&repos, current.map(|c| self.path(c)).as_slice());
        self.after(|| {});
    }

    /// The batches until `done` holds of them together.
    fn until(&self, done: impl Fn(&Batch) -> bool) -> Batch {
        let end = Instant::now() + crate::testutil::scaled(Duration::from_secs(60));
        let mut all = Batch::default();
        while !done(&all) {
            let left = end.saturating_duration_since(Instant::now());
            let b = self.rx.recv_timeout(left).expect("no batch in time");
            all.repos.extend(b.repos);
            for (repo, moved) in b.refs {
                all.refs.entry(repo).or_default().extend(moved);
            }
            all.files.extend(b.files);
            all.gone.extend(b.gone);
            all.remotes.extend(b.remotes);
        }
        all
    }

    /// What `f` marked, up to a new branch in `control` made after it: events come in order. Each has
    /// a name of its own, as a late event of the one before must not end the wait.
    fn after(&self, f: impl FnOnce()) -> Batch {
        f();
        self.n.set(self.n.get() + 1);
        let branch = format!("refs/heads/after-{}", self.n.get());
        self.git("control", &["update-ref", &branch, "HEAD"]);
        let (control, branch) = (self.path("control"), Some(branch));
        let mut b = self.until(|b| b.refs.get(&control).is_some_and(|r| r.contains(&branch)));
        b.repos.remove(&control);
        b.refs.remove(&control);
        b
    }

    /// Waits for the walk a new directory or ignore file started.
    fn walked(&self) {
        while self.w.0.state.lock().unwrap().walking {
            thread::yield_now();
        }
        drop(self.w.0.setup.lock().unwrap());
    }
}

fn set(names: &[&str], t: &T) -> BTreeSet<String> {
    names.iter().map(|n| t.path(n)).collect()
}

fn moved(
    names: &[&str],
    refs: &[Option<&str>],
    t: &T,
) -> BTreeMap<String, BTreeSet<Option<String>>> {
    let refs: BTreeSet<_> = refs.iter().map(|r| r.map(str::to_owned)).collect();
    names.iter().map(|n| (t.path(n), refs.clone())).collect()
}

#[cfg(unix)]
#[test]
fn an_explicit_file_watch_reports_ignored_saves_and_shares_the_worktree_watch() {
    let t = T::new(&["a"]);
    fs::write(t.dir("a").join(".gitignore"), "*.log\n").unwrap();
    t.write("a", "view.log");
    let file = t.dir("a").join("view.log");
    let files = [file.display().to_string()].into();
    let repos = discover(&[t.sb.path("ws").display().to_string()], &[]);
    let trees = [t.path("a")];
    t.w.set_with_files(&repos, &trees, &files);
    t.after(|| {});

    let b = t.after(|| {
        t.write("a", "ignored.log");
        fs::rename(t.dir("a").join("ignored.log"), &file).unwrap();
    });
    assert!(b.repos.is_empty());
    assert_eq!(b.files, files);

    t.w.set(&repos, &trees);
    let b = t.after(|| {
        t.write("a", "view.log");
        t.write("a", "f");
    });
    assert!(b.files.is_empty());
    assert_eq!(b.repos, set(&["a"], &t));
}

#[test]
fn trash_filter_is_limited_to_store_roots() {
    let sb = Sandbox::new();
    let root = canon(sb.dir.path())
        .unwrap()
        .join(".detached-trash/project");
    fs::create_dir_all(&root).unwrap();
    let repo = root.display().to_string();
    let git = root.join(".git");
    let common = root.join("common");
    let mut state = State {
        repos: vec![Dirs {
            repo: repo.clone(),
            work: root.clone(),
            refs: common.join("refs"),
            git: git.clone(),
            common: common.clone(),
        }],
        current: Current::new(&repo, &common).into_iter().collect(),
        ..Default::default()
    };
    for path in [
        root.join("file"),
        root.join("tracked/.detached-trash/file"),
        root.join(".detached/roles/review.md"),
        git.join("HEAD"),
        git.join("index"),
        common.join("refs/heads/main"),
    ] {
        let mut batch = Batch::default();
        state.mark(&path, EventKind::Any, &mut batch);
        assert!(batch.repos.contains(&repo), "{}", path.display());
        let mut batch = Batch::default();
        state.dropped(&path, &mut batch);
        assert!(batch.repos.contains(&repo), "{}", path.display());
    }
    for path in [
        git.join("detached/trash/random/item"),
        common.join("detached/local/roles/review.md"),
        common.join("refs/detached/turns/chat/1"),
        root.join(".detached/roles/.detached-trash/random/item"),
    ] {
        let mut batch = Batch::default();
        assert!(!state.mark(&path, EventKind::Any, &mut batch));
        state.dropped(&path, &mut batch);
        assert!(batch.repos.is_empty(), "{}", path.display());
        assert!(batch.refs.is_empty());
    }
}

#[test]
fn detached_events_mark_nothing_in_main_and_linked_worktrees() {
    let t = T::new(&["main"]);
    t.git(
        "main",
        &["worktree", "add", "-q", "-b", "side", &t.path("wt")],
    );
    let repos = discover(&[t.sb.path("ws").display().to_string()], &[]);
    let mut state = State {
        repos: repos.iter().filter_map(Dirs::of).collect(),
        ..Default::default()
    };
    let common = canon(t.dir("main").join(".git")).unwrap();
    for current in ["main", "wt"] {
        state.current = Current::new(&t.path(current), &common)
            .into_iter()
            .collect();
        t.write("main", ".git/detached/local/roles/reviewer.md");
        let path = common.join("detached/local/roles/reviewer.md");
        let mut batch = Batch::default();
        assert!(!state.mark(&path, EventKind::Any, &mut batch));
        state.dropped(&path, &mut batch);
        assert!(batch.repos.is_empty());
        assert!(batch.refs.is_empty());
        t.write(current, ".detached/roles/shared.md");
        let shared = canon(t.dir(current))
            .unwrap()
            .join(".detached/roles/shared.md");
        state.mark(&shared, EventKind::Any, &mut batch);
        assert_eq!(batch.repos, set(&[current], &t));
    }
}

#[test]
fn three_commits_in_a_row_each_arrive_in_their_repo_alone() {
    let t = T::new(&["a", "b"]);
    t.watch(None);
    for _ in 0..3 {
        assert_eq!(t.after(|| t.commit("a")).repos, set(&["a"], &t));
    }
}

#[test]
fn a_linked_worktree_commit_marks_it_and_a_ref_moved_in_the_main_repo_marks_both() {
    let t = T::new(&["main"]);
    t.git(
        "main",
        &["worktree", "add", "-q", "-b", "side", &t.path("wt")],
    );
    t.git(
        "main",
        &["worktree", "add", "-q", "-b", "other", &t.path("wt2")],
    );
    t.watch(None);
    let b = t.after(|| t.commit("wt"));
    assert_eq!(b.repos, set(&["wt"], &t));
    assert_eq!(
        b.refs,
        moved(&["main", "wt", "wt2"], &[Some("refs/heads/side")], &t)
    );
    let b = t.after(|| t.git("wt", &["branch", "plain"]));
    assert!(b.repos.is_empty(), "{:?}", b.repos);
    assert_eq!(
        b.refs,
        moved(&["main", "wt", "wt2"], &[Some("refs/heads/plain")], &t)
    );
    let b = t.after(|| t.git("wt", &["branch", "topic/one"]));
    // Linux may tell of a new folder alone: some ref moved.
    let told = |b: &Batch, name: &str| {
        let refs = &b.refs[&t.path("main")];
        refs.contains(&Some(name.into())) || refs.contains(&None)
    };
    assert!(told(&b, "refs/heads/topic/one"));
    let b = t.after(|| {
        let server = "refs/remotes/origin/main";
        t.git("wt", &["symbolic-ref", "refs/remotes/origin/HEAD", server]);
        t.git("wt", &["update-ref", server, "HEAD"]);
    });
    assert_eq!(b.repos, set(&["main", "wt", "wt2"], &t));
    assert!(told(&b, "refs/remotes/origin/HEAD") && told(&b, "refs/remotes/origin/main"));
    let b = t.after(|| t.commit("main"));
    assert_eq!(b.repos, set(&["main"], &t));
    assert_eq!(
        b.refs.keys().cloned().collect::<BTreeSet<_>>(),
        set(&["main", "wt", "wt2"], &t)
    );
    assert!(told(&b, "refs/heads/main") && told(&b, "refs/remotes/origin/HEAD"));
    let b = t.after(|| t.git("main", &["gc", "-q"]));
    assert_eq!(b.repos, set(&["main", "wt", "wt2"], &t));
    assert!(b.refs[&t.path("wt")].contains(&None));
}

#[test]
fn the_apps_own_refs_mark_nothing_while_a_branch_still_does() {
    let t = T::new(&["main"]);
    t.git(
        "main",
        &["worktree", "add", "-q", "-b", "side", &t.path("wt")],
    );
    t.watch(None);
    for dir in ["main", "wt"] {
        let b = t.after(|| {
            t.git(dir, &["update-ref", "refs/detached/turns/chat/1", "HEAD"]);
            t.git(dir, &["update-ref", "-d", "refs/detached/turns/chat/1"]);
            t.git("main", &["update-ref", "refs/detached/subjects/1", "HEAD"]);
        });
        assert_eq!((b.repos, b.refs), Default::default());
    }
    let b = t.after(|| t.git("wt", &["update-ref", "refs/heads/detached", "HEAD"]));
    let branch = [Some("refs/heads/detached")];
    assert_eq!(b.refs, moved(&["main", "wt"], &branch, &t));
}

#[test]
fn a_change_of_the_config_marks_each_worktree_and_the_remotes_only_by_theirs() {
    let t = T::new(&["main"]);
    t.git(
        "main",
        &["worktree", "add", "-q", "-b", "side", &t.path("wt")],
    );
    t.watch(None);
    let add = ["remote", "add", "origin", "https://example.com/a.git"];
    let b = t.after(|| t.git("wt", &add));
    assert_eq!(b.remotes, set(&["main", "wt"], &t));
    let b = t.after(|| t.git("main", &["config", "branch.side.remote", "origin"]));
    assert_eq!(
        (b.repos, b.remotes),
        (set(&["main", "wt"], &t), set(&[], &t))
    );
    let b = t.after(|| t.git("main", &["remote", "remove", "origin"]));
    assert_eq!(b.remotes, set(&["main", "wt"], &t));
}

#[test]
fn git_gc_and_a_packed_branch_deleted_rewrite_packed_refs_and_mark_the_refs() {
    let t = T::new(&["a"]);
    t.git("a", &["branch", "x"]);
    t.watch(None);
    let b = t.after(|| t.git("a", &["gc", "-q"]));
    assert!(b.refs[&t.path("a")].contains(&None));
    assert!(!t.dir("a").join(".git/refs/heads/x").exists());
    let b = t.after(|| t.git("a", &["branch", "-qD", "x"]));
    assert!(b.refs[&t.path("a")].contains(&None));
}

#[test]
fn a_repo_whose_git_file_points_elsewhere_is_watched() {
    let t = T::new(&[]);
    fs::create_dir_all(t.sb.path("elsewhere")).unwrap();
    fs::create_dir_all(t.dir("sep")).unwrap();
    let git = t.sb.path("elsewhere/sep.git").display().to_string();
    t.git("sep", &["init", "-q", "--separate-git-dir", &git]);
    t.commit("sep");
    t.watch(None);
    t.commit("sep");
    let sep = t.path("sep");
    t.until(|b| b.refs.contains_key(&sep));
}

#[test]
fn an_index_lock_and_cores_own_status_mark_nothing() {
    let t = T::new(&["a"]);
    t.watch(Some("a"));
    let b = t.after(|| {
        let lock = t.dir("a").join(".git/index.lock");
        fs::write(&lock, "").unwrap();
        fs::remove_file(&lock).unwrap();
        crate::api::repo_status(&t.sb.state, &t.path("a")).unwrap();
    });
    assert!(b.repos.is_empty(), "{b:?}");
}

#[test]
fn the_current_worktree_marks_a_save_and_a_new_directory_but_no_ignored_write() {
    let t = T::new(&["a", "b"]);
    fs::write(t.dir("a").join(".gitignore"), "target/\n*.log\n").unwrap();
    t.write("a", "sub/.gitignore");
    fs::write(t.dir("a").join("sub/.gitignore"), "gen/\n").unwrap();
    t.git("a", &["add", "-A"]);
    t.git("a", &["commit", "-qm", "ignores"]);
    t.watch(Some("a"));
    let b = t.after(|| {
        (0..200).for_each(|i| t.write("a", &format!("target/debug/d{}/o{i}", i % 20)));
        t.write("a", "x.log");
        t.write("a", "sub/gen/out.rs");
        t.write("b", "untracked");
    });
    assert!(b.repos.is_empty(), "{b:?}");
    assert_eq!(t.after(|| t.write("a", "f")).repos, set(&["a"], &t));
    assert_eq!(t.after(|| t.write("a", "src/new/a")).repos, set(&["a"], &t));
    t.walked();
    assert_eq!(t.after(|| t.write("a", "src/new/b")).repos, set(&["a"], &t));
    let b = t.after(|| fs::write(t.dir("a").join(".gitignore"), "").unwrap());
    assert_eq!(b.repos, set(&["a"], &t));
    t.walked();
    assert_eq!(t.after(|| t.write("a", "x.log")).repos, set(&["a"], &t));
}

#[test]
fn a_tracked_lock_file_marks_and_directories_made_again_are_watched_again() {
    let t = T::new(&["a", "b"]);
    t.write("a", "Cargo.lock");
    t.write("a", "d/f");
    t.git("a", &["add", "-A"]);
    t.git("a", &["commit", "-qm", "lock"]);
    t.watch(Some("a"));
    assert_eq!(
        t.after(|| t.write("a", "Cargo.lock")).repos,
        set(&["a"], &t)
    );
    let d = t.dir("a").join("d");
    let b = t.after(|| {
        fs::remove_dir_all(&d).unwrap();
        fs::create_dir(&d).unwrap();
    });
    assert_eq!(b.repos, set(&["a"], &t));
    t.walked();
    assert_eq!(t.after(|| t.write("a", "d/g")).repos, set(&["a"], &t));
    t.after(|| {
        fs::remove_dir_all(t.dir("b").join(".git")).unwrap();
        t.git("b", &["init", "-q"]);
    });
    t.watch(Some("a"));
    assert!(t.after(|| t.commit("b")).repos.contains(&t.path("b")));
}

#[test]
fn events_the_os_dropped_mark_the_repos_near_them_unless_git_ignores_them() {
    let t = T::new(&["a", "b"]);
    fs::write(t.dir("a").join(".gitignore"), "target/\n").unwrap();
    t.write("a", "target/x/o");
    t.watch(Some("a"));
    let dropped = |paths: Vec<PathBuf>| {
        let mut e = Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        e.paths = paths;
        t.w.0.mark(vec![Ok(e)]).repos
    };
    let a = canon(t.dir("a")).unwrap();
    assert!(dropped(vec![a.join("target/x")]).is_empty());
    assert_eq!(dropped(vec![a.join("src")]), set(&["a"], &t));
    assert_eq!(dropped(vec![]), set(&["a", "b", "control"], &t));
}

#[test]
fn the_excludes_are_read_again_on_each_set_and_a_change_walks_again() {
    let t = T::new(&["a"]);
    t.write("a", "gen/f");
    let exclude = t.dir("a").join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(&exclude, "gen/\n").unwrap();
    t.watch(Some("a"));
    assert!(t.after(|| t.write("a", "gen/x")).repos.is_empty());
    assert_eq!(t.after(|| t.write("a", "x.tmp")).repos, set(&["a"], &t));
    fs::write(&exclude, "*.tmp\n").unwrap();
    t.watch(Some("a"));
    assert!(t.after(|| t.write("a", "x.tmp")).repos.is_empty());
    assert_eq!(t.after(|| t.write("a", "gen/y")).repos, set(&["a"], &t));
}

#[test]
fn switching_the_current_repo_moves_the_worktree_watch() {
    let t = T::new(&["a", "b"]);
    t.watch(Some("a"));
    t.watch(Some("b"));
    assert!(t.after(|| t.write("a", "new")).repos.is_empty());
    assert_eq!(t.after(|| t.write("b", "new")).repos, set(&["b"], &t));
}

#[test]
fn overlapping_active_worktrees_use_the_deeper_roots_ignores_and_switch_together() {
    let t = T::new(&["outer", "outer/inner", "other"]);
    fs::write(t.dir("outer/inner").join(".gitignore"), "*.log\n").unwrap();
    let repos = discover(
        &[t.sb.path("ws").display().to_string(), t.path("outer/inner")],
        &[],
    );
    let mark = |file: &str| {
        let mut batch = Batch::default();
        let path = canon(t.dir("")).unwrap().join(file);
        t.w.0
            .state
            .lock()
            .unwrap()
            .mark(&path, EventKind::Any, &mut batch);
        batch.repos
    };
    t.w.set(&repos, &[t.path("outer"), t.path("outer/inner")]);
    assert_eq!(mark("outer/tracked"), set(&["outer"], &t));
    assert_eq!(mark("outer/inner/tracked"), set(&["outer/inner"], &t));
    assert!(mark("outer/inner/ignored.log").is_empty());
    assert!(mark("other/tracked").is_empty());

    t.w.set(&repos, &[t.path("other")]);
    assert!(mark("outer/tracked").is_empty());
    assert!(mark("outer/inner/tracked").is_empty());
    assert_eq!(mark("other/tracked"), set(&["other"], &t));
}

#[test]
#[cfg(target_os = "linux")]
fn a_worktree_over_the_cap_is_not_watched_and_its_git_directory_is() {
    let t = T::new(&["big"]);
    (0..CAP).for_each(|i| t.write("big", &format!("d{i}/f")));
    t.watch(Some("big"));
    assert!(t.w.0.state.lock().unwrap().work.is_empty());
    assert_eq!(t.w.skipped(), set(&["big"], &t));
    assert!(t.after(|| t.write("big", "d1/f")).repos.is_empty());
    assert_eq!(t.after(|| t.commit("big")).repos, set(&["big"], &t));
}

#[test]
fn a_folder_that_went_while_the_watches_were_set_again_is_told_of() {
    let t = T::new(&["gone"]);
    t.watch(Some("gone"));
    let repos = discover(&[t.sb.path("ws").display().to_string()], &[]);
    let gone = t.path("gone");
    fs::remove_dir_all(&gone).unwrap();
    t.w.set(&repos, std::slice::from_ref(&gone));
    t.until(|b| b.gone.contains(&gone));
}

/// Step 0's Windows rows: under live watches each succeeds and the watcher goes on.
#[test]
fn folders_renamed_moved_and_deleted_under_live_watches() {
    let t = T::new(&["cur", "gone", "moved", "sw"]);
    (1..=3).for_each(|i| t.write("cur", &format!("src/d{i}/f")));
    t.git(
        "cur",
        &["worktree", "add", "-q", "-b", "side", &t.path("cur-wt")],
    );
    t.watch(Some("cur"));
    let src = t.dir("cur").join("src");
    let b = t.after(|| {
        fs::rename(src.join("d1"), src.join("d1b")).unwrap();
        fs::rename(src.join("d2"), src.join("d1b/d2")).unwrap();
        fs::remove_dir_all(src.join("d3")).unwrap();
    });
    assert_eq!(b.repos, set(&["cur"], &t));
    let b = t.after(|| {
        fs::remove_dir_all(t.dir("gone")).unwrap();
        fs::rename(t.dir("moved"), t.dir("moved2")).unwrap();
    });
    assert!(b.gone.contains(&t.path("gone")));
    t.git("sw", &["switch", "-qc", "dirs"]);
    t.write("sw", "deep/a/f");
    t.git("sw", &["add", "-A"]);
    t.git("sw", &["commit", "-qm", "deep"]);
    let b = t.after(|| t.git("sw", &["switch", "-q", "main"]));
    assert!(!t.dir("sw/deep").exists() && b.repos == set(&["sw"], &t));
    t.git("cur", &["branch", "feature/y"]);
    let b = t.after(|| t.git("cur", &["branch", "-qD", "feature/y"]));
    assert!(b.refs.contains_key(&t.path("cur")));
    let b = t.after(|| t.git("cur", &["worktree", "remove", "--force", &t.path("cur-wt")]));
    assert!(!t.dir("cur-wt").exists() && !b.refs.contains_key(&t.path("cur-wt")));
    let b = t.after(|| t.commit("cur"));
    assert!(b.refs.contains_key(&t.path("cur")) && !b.repos.contains(&t.path("cur-wt")));
}

#[test]
fn setting_the_same_watches_again_restores_a_dropped_watch() {
    let t = T::new(&[]);
    let other = t.sb.path("other");
    let repo = other.join("a");
    fs::create_dir_all(&repo).unwrap();
    t.sb.git(&repo, &["init", "-q"]);
    t.sb.commit(&repo, "f", "0\n", "c");
    let repos = discover(
        &[
            t.sb.path("ws").display().to_string(),
            other.display().to_string(),
        ],
        &[],
    );
    let a = repo.display().to_string();
    let trees = [a.clone()];
    t.w.set(&repos, &trees);
    t.after(|| {});
    let write = |text: &str| fs::write(repo.join("f"), text).unwrap();
    assert_eq!(t.after(|| write("1\n")).repos, [a.clone()].into());

    let prefix = canon(&other).unwrap();
    let dropped: Vec<_> =
        t.w.0
            .state
            .lock()
            .unwrap()
            .watched
            .keys()
            .filter(|p| p.starts_with(&prefix))
            .cloned()
            .collect();
    assert!(!dropped.is_empty());
    let mut notify = t.w.0.notify.lock().unwrap();
    notify
        .update_paths(dropped.iter().map(PathOp::unwatch).collect())
        .unwrap();
    drop(notify);
    assert!(t.after(|| write("2\n")).repos.is_empty());

    t.w.rearm(&repos, &trees, &BTreeSet::new(), &BTreeSet::new());
    t.after(|| {});
    assert_eq!(t.after(|| write("3\n")).repos, [a].into());
}
