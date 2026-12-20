//! Watches Git directories, worktrees and individual files, and reports changes in batches.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::error::{Error, Result};
use crate::store::Kind;
use crate::types::RepoInfo;

/// Events this close to the first of a batch join it.
const BATCH: Duration = Duration::from_millis(100);
/// Linux's directory budget. A worktree that does not fit is skipped.
const CAP: usize = if cfg!(test) { 50 } else { 10_000 };

#[derive(Debug, Default)]
pub struct Batch {
    pub repos: BTreeSet<String>,
    pub refs: BTreeSet<String>,
    pub files: BTreeSet<String>,
    pub dirs: BTreeSet<String>,
    pub errors: BTreeSet<String>,
}

pub struct Watcher(Arc<Inner>);

struct Inner {
    notify: Mutex<RecommendedWatcher>,
    state: Mutex<State>,
    events: mpsc::Sender<notify::Result<Event>>,
    /// Held through a `set` or a walk, so they never interleave.
    setup: Mutex<()>,
}

type Watches = HashMap<PathBuf, RecursiveMode>;

#[derive(Default)]
struct State {
    repos: Vec<Dirs>,
    current: Vec<Current>,
    git: Watches,
    work: Watches,
    files: Vec<(String, PathBuf)>,
    dirs: Vec<(String, PathBuf)>,
    watched: Watches,
    /// A walk of the worktrees is queued.
    walking: bool,
}

struct Dirs {
    repo: String,
    work: PathBuf,
    git: PathBuf,
    common: PathBuf,
    refs: PathBuf,
}

struct Current {
    repo: String,
    root: PathBuf,
    /// The global excludes and `info/exclude`.
    base: Vec<Arc<Gitignore>>,
    /// `info/exclude` as read, to walk again when it changed.
    exclude: Vec<u8>,
    /// Each directory's `.gitignore`, read when an event first passes it.
    ignores: HashMap<PathBuf, Arc<Gitignore>>,
}

impl Watcher {
    /// Starts watching nothing; `on_batch` runs on the watcher's thread.
    pub fn new(on_batch: impl Fn(Batch) + Send + 'static) -> Result<Watcher> {
        let (tx, rx) = mpsc::channel();
        let events = tx.clone();
        let notify = notify::recommended_watcher(move |e| _ = tx.send(e))
            .map_err(|e| Error::Other(e.to_string()))?;
        let inner = Arc::new(Inner {
            notify: Mutex::new(notify),
            state: Mutex::default(),
            events,
            setup: Mutex::default(),
        });
        let weak = Arc::downgrade(&inner);
        thread::Builder::new()
            .name("watch".into())
            .spawn(move || run(rx, weak, on_batch))?;
        Ok(Watcher(inner))
    }

    /// Watches `repos` and the listed working trees, and reads their excludes again.
    pub fn set(&self, repos: &[RepoInfo], worktrees: &[String]) {
        self.set_with_files(repos, worktrees, &BTreeSet::new());
    }

    pub fn set_with_files(
        &self,
        repos: &[RepoInfo],
        worktrees: &[String],
        files: &BTreeSet<String>,
    ) {
        self.set_all(repos, worktrees, files, &BTreeSet::new());
    }

    pub fn set_all(
        &self,
        repos: &[RepoInfo],
        worktrees: &[String],
        files: &BTreeSet<String>,
        dirs: &BTreeSet<String>,
    ) {
        let inner = &self.0;
        let _setup = inner.setup.lock().unwrap();
        let dirs_repos: Vec<Dirs> = repos.iter().filter_map(Dirs::of).collect();
        // A handle inside a repo stops its folder from being renamed on Windows.
        let folders: Vec<PathBuf> = if cfg!(windows) {
            repos.iter().filter_map(|r| canon(&r.folder)).collect()
        } else {
            vec![]
        };
        let mut git: Watches = folders
            .iter()
            .map(|f| (f.clone(), RecursiveMode::Recursive))
            .collect();
        for d in &dirs_repos {
            let each = [
                (&d.git, RecursiveMode::NonRecursive),
                (&d.common, RecursiveMode::NonRecursive),
                (&d.refs, RecursiveMode::Recursive),
            ];
            for (p, mode) in each {
                if !folders.iter().any(|f| p.starts_with(f)) {
                    git.insert(p.clone(), mode);
                }
            }
        }
        let current: Vec<_> = worktrees
            .iter()
            .filter_map(|path| {
                let d = dirs_repos.iter().find(|d| &d.repo == path)?;
                Current::new(path, &d.common)
            })
            .collect();
        let files = files
            .iter()
            .filter_map(|file| {
                let path = Path::new(file);
                let parent = path.parent()?;
                let (anchor, real) = parent
                    .ancestors()
                    .find_map(|p| canon(p).map(|real| (p, real)))?;
                Some((file.clone(), real.join(path.strip_prefix(anchor).ok()?)))
            })
            .collect();
        let watched_dirs = dirs
            .iter()
            .filter_map(|dir| {
                let path = Path::new(dir);
                let (anchor, real) = path
                    .ancestors()
                    .find_map(|p| canon(p).map(|real| (p, real)))?;
                Some((dir.clone(), real.join(path.strip_prefix(anchor).ok()?)))
            })
            .collect();
        let mut s = inner.state.lock().unwrap();
        let changed = s.current.len() != current.len()
            || s.current.iter().zip(&current).any(|(before, after)| {
                before.root != after.root || before.exclude != after.exclude
            });
        (s.repos, s.git, s.current, s.files, s.dirs) =
            (dirs_repos, git, current, files, watched_dirs);
        drop(s);
        if changed {
            inner.walk();
        } else {
            inner.subscribe(&mut inner.state.lock().unwrap());
        }
    }
}

impl Inner {
    /// Moves the watches from `old` to `new`; returns those that took.
    fn apply(&self, old: &Watches, mut new: Watches) -> Watches {
        if *old == new {
            return new;
        }
        let mut notify = self.notify.lock().unwrap();
        let mut paths = notify.paths_mut();
        for p in old.iter().filter(|(p, m)| new.get(*p) != Some(m)) {
            _ = paths.remove(p.0);
        }
        new.retain(|p, m| {
            if old.get(p) == Some(m) {
                return true;
            }
            match paths.add(p, *m) {
                Ok(()) => true,
                Err(mut e) => {
                    if e.paths.is_empty() {
                        e.paths.push(p.clone());
                    }
                    let _ = self.events.send(Err(e));
                    false
                }
            }
        });
        if let Err(e) = paths.commit() {
            let _ = self.events.send(Err(e));
        }
        new
    }

    fn walk(&self) {
        let state = self.state.lock().unwrap();
        let roots: Vec<_> = state.current.iter().map(|c| c.root.clone()).collect();
        // Windows' watched repo folders already cover the worktrees inside them.
        let covering: Vec<_> = roots.iter().chain(state.git.keys()).cloned().collect();
        drop(state);
        let mut want = Watches::new();
        if cfg!(target_os = "linux") {
            for root in roots {
                want.extend(work(&root, &want));
            }
        } else {
            for root in roots {
                if !covering.iter().any(|r| *r != root && root.starts_with(r)) {
                    want.insert(root, RecursiveMode::Recursive);
                }
            }
        }
        let mut state = self.state.lock().unwrap();
        state.work = want;
        self.subscribe(&mut state);
    }

    fn subscribe(&self, state: &mut State) {
        let mut want = state.git.clone();
        let mut add = |path: PathBuf, mode| {
            if mode == RecursiveMode::Recursive {
                want.insert(path, mode);
            } else {
                want.entry(path).or_insert(mode);
            }
        };
        for (path, mode) in &state.work {
            add(path.clone(), *mode);
        }
        for (_, path) in &state.files {
            if let Some(parent) = path.ancestors().skip(1).find(|p| p.is_dir()) {
                add(parent.to_path_buf(), RecursiveMode::NonRecursive);
            }
        }
        for (_, dir) in &state.dirs {
            if dir.is_dir() {
                add(dir.clone(), RecursiveMode::Recursive);
            } else if let Some(parent) = dir.ancestors().skip(1).find(|p| p.is_dir()) {
                add(parent.to_path_buf(), RecursiveMode::NonRecursive);
            }
        }
        state.watched = self.apply(&state.watched, want);
    }

    fn mark(self: &Arc<Self>, events: Vec<notify::Result<Event>>) -> Batch {
        let mut b = Batch::default();
        let mut s = self.state.lock().unwrap();
        let mut again = false;
        let mut files_moved = false;
        for event in events {
            let e = match event {
                Ok(e) => e,
                Err(e) => {
                    b.errors.insert(e.to_string());
                    continue;
                }
            };
            if e.need_rescan() {
                let all = [PathBuf::new()];
                let paths = if e.paths.is_empty() {
                    &all[..]
                } else {
                    &e.paths
                };
                for p in paths {
                    files_moved |= s.mark_files(p, true, &mut b);
                    files_moved |= s.mark_dirs(p, true, &mut b);
                    s.dropped(p, &mut b);
                }
            } else if !matches!(e.kind, EventKind::Access(_)) {
                let moved = matches!(
                    e.kind,
                    EventKind::Create(_)
                        | EventKind::Remove(_)
                        | EventKind::Modify(ModifyKind::Name(_))
                );
                for p in &e.paths {
                    files_moved |= s.mark_files(p, moved, &mut b);
                    files_moved |= s.mark_dirs(p, moved, &mut b);
                    again |= s.mark(p, e.kind, &mut b);
                }
            }
        }
        if cfg!(target_os = "linux") && again && !s.walking {
            s.walking = true;
            let inner = self.clone();
            thread::spawn(move || {
                let _setup = inner.setup.lock().unwrap();
                inner.state.lock().unwrap().walking = false;
                inner.walk();
            });
        }
        drop(s);
        if files_moved {
            let _setup = self.setup.lock().unwrap();
            self.subscribe(&mut self.state.lock().unwrap());
        }
        b
    }
}

impl State {
    fn mark_files(&self, path: &Path, moved: bool, batch: &mut Batch) -> bool {
        let mut rearm = false;
        for (file, wanted) in &self.files {
            if wanted == path || moved && wanted.starts_with(path) {
                batch.files.insert(file.clone());
                rearm |= wanted != path;
            }
        }
        rearm
    }

    fn mark_dirs(&self, path: &Path, moved: bool, batch: &mut Batch) -> bool {
        let mut rearm = false;
        for (dir, wanted) in &self.dirs {
            if path.as_os_str().is_empty()
                || path.starts_with(wanted)
                || moved && wanted.starts_with(path)
            {
                batch.dirs.insert(dir.clone());
                rearm |= moved && wanted.starts_with(path);
            }
        }
        rearm
    }

    fn working_tree(&mut self, path: &Path) -> Option<&mut Current> {
        self.current
            .iter_mut()
            .filter(|c| path.starts_with(&c.root))
            .max_by_key(|c| c.root.components().count())
    }

    /// An empty path marks every repo; an ignored path marks none.
    fn dropped(&mut self, p: &Path, b: &mut Batch) {
        if self.detached(p) {
            return;
        }
        if let Some(c) = self.working_tree(p)
            && let Ok(rel) = p.strip_prefix(&c.root)
            && c.ignored(rel)
        {
            return;
        }
        let near = |d: &Path| p.starts_with(d) || d.starts_with(p);
        for d in &self.repos {
            if near(&d.work) || near(&d.git) || near(&d.common) {
                b.repos.insert(d.repo.clone());
                b.refs.insert(d.repo.clone());
            }
        }
    }

    fn detached(&self, p: &Path) -> bool {
        self.repos.iter().any(|d| {
            p.starts_with(d.git.join("detached"))
                || p.starts_with(d.common.join("detached"))
                || Kind::ALL.iter().any(|kind| {
                    p.starts_with(
                        d.work
                            .join(".detached")
                            .join(kind.dir())
                            .join(".detached-trash"),
                    )
                })
        })
    }

    /// True when an ignore file or a new directory needs another worktree walk.
    fn mark(&mut self, p: &Path, kind: EventKind, b: &mut Batch) -> bool {
        let Some(name) = p.file_name().map(|n| n.to_string_lossy()) else {
            return false;
        };
        let gone = matches!(
            kind,
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        );
        // inotify drops the watch of a directory that went, so one made again there is new; it may
        // exist again by now.
        if cfg!(target_os = "linux") && gone {
            self.watched.retain(|k, _| !k.starts_with(p));
        }
        if self.detached(p) {
            return false;
        }
        let dir = p.is_dir();
        // Windows reports a directory modified when a child changes, and the child too.
        let touched = matches!(kind, EventKind::Modify(m) if !matches!(m, ModifyKind::Name(_)));
        if dir && touched {
            return false;
        }
        let mut hit = false;
        for d in &self.repos {
            let parent = p.parent();
            if parent == Some(d.git.as_path()) && (name == "HEAD" || name == "index") {
                b.repos.insert(d.repo.clone());
                hit = true;
            }
            // Git writes `X.lock` and renames it over `X`.
            if (parent == Some(d.common.as_path()) && name == "packed-refs")
                || (p.starts_with(&d.refs) && !name.ends_with(".lock"))
            {
                b.repos.insert(d.repo.clone());
                b.refs.insert(d.repo.clone());
                hit = true;
            }
        }
        if hit {
            return false;
        }
        let Some(c) = self.working_tree(p) else {
            return false;
        };
        let Ok(rel) = p.strip_prefix(&c.root) else {
            return false;
        };
        if rel.components().any(|c| c.as_os_str() == ".git") {
            return false;
        }
        let ignores = name == ".gitignore";
        if ignores {
            c.ignores.clear();
        }
        if c.ignored(rel) {
            return false;
        }
        b.repos.insert(c.repo.clone());
        ignores || (dir && !self.watched.contains_key(p))
    }
}

impl Dirs {
    /// A main repo's git and common directory are both `.git`; any other `.git` is a file whose
    /// `gitdir:` names the git directory, and that directory's `commondir` the common one.
    fn of(r: &RepoInfo) -> Option<Dirs> {
        let work = Path::new(&r.path);
        let dot = work.join(".git");
        let git = if dot.is_dir() {
            canon(&dot)?
        } else {
            let text = std::fs::read_to_string(&dot).ok()?;
            canon(work.join(text.strip_prefix("gitdir:")?.trim()))?
        };
        let common = match std::fs::read_to_string(git.join("commondir")) {
            Ok(c) => canon(git.join(c.trim()))?,
            Err(_) => git.clone(),
        };
        Some(Dirs {
            repo: r.path.clone(),
            work: canon(work)?,
            refs: common.join("refs"),
            git,
            common,
        })
    }
}

impl Current {
    fn new(repo: &str, common: &Path) -> Option<Current> {
        let root = canon(repo)?;
        let path = common.join("info").join("exclude");
        let mut exclude = GitignoreBuilder::new(&root);
        exclude.add(&path);
        let base = [
            GitignoreBuilder::new(&root).build_global().0,
            exclude.build().unwrap_or_else(|_| Gitignore::empty()),
        ];
        Some(Current {
            repo: repo.into(),
            root,
            base: base.map(Arc::new).into(),
            exclude: std::fs::read(path).unwrap_or_default(),
            ignores: HashMap::new(),
        })
    }

    /// Whether git ignores `rel` or a directory above it. The deepest `.gitignore` with a rule
    /// for a path decides, as in git.
    fn ignored(&mut self, rel: &Path) -> bool {
        let mut rules = self.base.clone();
        let mut path = self.root.clone();
        let mut parts = rel.components().peekable();
        while let Some(part) = parts.next() {
            let dir = self
                .ignores
                .entry(path.clone())
                .or_insert_with_key(|d| Arc::new(Gitignore::new(d.join(".gitignore")).0));
            rules.push(dir.clone());
            path.push(part);
            let is_dir = parts.peek().is_some() || path.is_dir();
            let mut rule = rules.iter().rev().map(|g| g.matched(&path, is_dir));
            if rule.find(|m| !m.is_none()).is_some_and(|m| m.is_ignore()) {
                return true;
            }
        }
        false
    }
}

fn work(root: &Path, watched: &Watches) -> Watches {
    let mut dirs = Watches::new();
    for e in crate::git::files::walker(root).build().flatten() {
        if e.file_type().is_some_and(|t| t.is_dir()) && !watched.contains_key(e.path()) {
            if watched.len() + dirs.len() == CAP {
                return Watches::new();
            }
            dirs.insert(e.into_path(), RecursiveMode::NonRecursive);
        }
    }
    dirs
}

fn run(rx: Receiver<notify::Result<Event>>, inner: Weak<Inner>, on_batch: impl Fn(Batch)) {
    while let Ok(first) = rx.recv() {
        let until = Instant::now() + BATCH;
        let mut events = vec![first];
        while let Ok(e) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            events.push(e);
        }
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let batch = inner.mark(events);
        drop(inner);
        if !batch.repos.is_empty()
            || !batch.files.is_empty()
            || !batch.dirs.is_empty()
            || !batch.errors.is_empty()
        {
            on_batch(batch);
        }
    }
}

/// The path as events name it.
fn canon(p: impl AsRef<Path>) -> Option<PathBuf> {
    crate::os::canonical(p.as_ref()).ok()
}

#[cfg(test)]
mod tests {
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
                all.refs.extend(b.refs);
                all.files.extend(b.files);
            }
            all
        }

        /// What `f` marked, up to a commit in `control` made after it: events come in order, and
        /// the commit's ref moves last but for what marks nothing, so no part of it is left over.
        fn after(&self, f: impl FnOnce()) -> Batch {
            f();
            self.commit("control");
            let control = self.path("control");
            let mut b = self.until(|b| b.refs.contains(&control));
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
        t.watch(None);
        assert!(t.after(|| t.commit("wt")).repos.contains(&t.path("wt")));
        let b = t.after(|| t.commit("main"));
        assert_eq!(b.repos, set(&["main", "wt"], &t));
        assert_eq!(b.refs, set(&["main", "wt"], &t));
    }

    #[test]
    fn git_gc_and_a_packed_branch_deleted_rewrite_packed_refs_and_mark_the_refs() {
        let t = T::new(&["a"]);
        t.git("a", &["branch", "x"]);
        t.watch(None);
        assert_eq!(t.after(|| t.git("a", &["gc", "-q"])).refs, set(&["a"], &t));
        assert!(!t.dir("a").join(".git/refs/heads/x").exists());
        let b = t.after(|| t.git("a", &["branch", "-qD", "x"]));
        assert_eq!(b.refs, set(&["a"], &t));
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
        t.until(|b| b.refs.contains(&sep));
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
        assert!(t.after(|| t.write("big", "d1/f")).repos.is_empty());
        assert_eq!(t.after(|| t.commit("big")).repos, set(&["big"], &t));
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
        t.after(|| {
            fs::remove_dir_all(t.dir("gone")).unwrap();
            fs::rename(t.dir("moved"), t.dir("moved2")).unwrap();
        });
        t.git("sw", &["switch", "-qc", "dirs"]);
        t.write("sw", "deep/a/f");
        t.git("sw", &["add", "-A"]);
        t.git("sw", &["commit", "-qm", "deep"]);
        let b = t.after(|| t.git("sw", &["switch", "-q", "main"]));
        assert!(!t.dir("sw/deep").exists() && b.repos == set(&["sw"], &t));
        t.git("cur", &["branch", "feature/y"]);
        let b = t.after(|| t.git("cur", &["branch", "-qD", "feature/y"]));
        assert!(b.refs.contains(&t.path("cur")));
        t.after(|| t.git("cur", &["worktree", "remove", "--force", &t.path("cur-wt")]));
        assert!(!t.dir("cur-wt").exists());
    }
}
