//! Watches Git directories, worktrees and individual files, and reports changes in batches.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::event::ModifyKind;
use notify::{
    Event, EventKind, PathOp, RecommendedWatcher, RecursiveMode, WatchPathConfig, Watcher as _,
};

use crate::error::{Error, Result};
use crate::store::Kind;
use crate::types::RepoInfo;

mod subscribe;

/// Events this close to the first of a batch join it.
const BATCH: Duration = Duration::from_millis(100);
/// Linux's directory budget. A worktree that does not fit is skipped.
const CAP: usize = if cfg!(test) { 50 } else { 10_000 };

#[derive(Debug, Default)]
pub struct Batch {
    pub repos: BTreeSet<String>,
    /// The repos whose folder is no longer there.
    pub gone: BTreeSet<String>,
    /// By repo, the refs that moved; None when it is not known which.
    pub refs: BTreeMap<String, BTreeSet<Option<String>>>,
    /// The repos whose remotes are not what they were.
    pub remotes: BTreeSet<String>,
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
    /// What git's config says, by common directory.
    configs: HashMap<PathBuf, String>,
    current: Vec<Current>,
    git: Watches,
    work: Watches,
    files: Vec<(String, PathBuf)>,
    dirs: Vec<(String, PathBuf)>,
    watched: Watches,
    /// The repos whose folder went before the watches were set again, so that no event tells of it.
    went: Vec<String>,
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
        #[cfg(target_os = "macos")]
        allow_files();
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
        self.apply_all(repos, worktrees, files, dirs, false);
    }

    pub fn rearm(
        &self,
        repos: &[RepoInfo],
        worktrees: &[String],
        files: &BTreeSet<String>,
        dirs: &BTreeSet<String>,
    ) {
        self.apply_all(repos, worktrees, files, dirs, true);
    }

    fn apply_all(
        &self,
        repos: &[RepoInfo],
        worktrees: &[String],
        files: &BTreeSet<String>,
        dirs: &BTreeSet<String>,
        rearm: bool,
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
        let common = dirs_repos.iter().map(|d| &d.common);
        let mut kept: HashMap<_, _> = common.map(|at| (at.clone(), config(at))).collect();
        let mut s = inner.state.lock().unwrap();
        // An event of a change made meanwhile is still to come.
        kept.extend(
            s.configs
                .drain()
                .filter(|(at, _)| dirs_repos.iter().any(|d| d.common == *at)),
        );
        s.configs = kept;
        let has = |all: &[Dirs], repo: &str| all.iter().any(|d| d.repo == repo);
        let went = repos.iter().map(|r| &r.path);
        let went = went.filter(|r| has(&s.repos, r) && !has(&dirs_repos, r));
        let went: Vec<_> = went.cloned().collect();
        if !went.is_empty() {
            s.went.extend(went);
            _ = inner.events.send(Ok(Event::default()));
        }
        let changed = s.current.len() != current.len()
            || s.current.iter().zip(&current).any(|(before, after)| {
                before.root != after.root || before.exclude != after.exclude
            });
        (s.repos, s.git, s.current, s.files, s.dirs) =
            (dirs_repos, git, current, files, watched_dirs);
        if rearm {
            inner.unwatch_all(&mut s);
        }
        drop(s);
        if changed {
            inner.walk();
        } else {
            inner.subscribe(&mut inner.state.lock().unwrap());
        }
    }

    /// The worktrees whose files Linux's budget has no room for.
    pub fn skipped(&self) -> BTreeSet<String> {
        let s = self.0.state.lock().unwrap();
        let over = |c: &&Current| cfg!(target_os = "linux") && !s.work.contains_key(&c.root);
        s.current
            .iter()
            .filter(over)
            .map(|c| c.repo.clone())
            .collect()
    }
}

/// `notify` watches a path for every twelve files the process may open, and an app started by Finder
/// may open 256.
#[cfg(target_os = "macos")]
fn allow_files() {
    const FILES: libc::rlim_t = 10_240;
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls only read or write `limit`.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < FILES {
            limit.rlim_cur = FILES.min(limit.rlim_max);
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

impl Inner {
    /// Moves the watches from `old` to `new`; returns those that took.
    fn apply(&self, old: &Watches, mut new: Watches) -> Watches {
        if *old == new {
            return new;
        }
        let gone = old.iter().filter(|(p, m)| new.get(*p) != Some(m));
        let fresh = new.iter().filter(|(p, m)| old.get(*p) != Some(m));
        let watch = |(p, m): (&PathBuf, &_)| PathOp::Watch(p.clone(), WatchPathConfig::new(*m));
        let mut ops: Vec<_> = gone.map(|(p, _)| PathOp::unwatch(p)).collect();
        ops.extend(fresh.map(watch));
        let mut notify = self.notify.lock().unwrap();
        // It stops at each path it refuses.
        while !ops.is_empty()
            && let Err(refused) = notify.update_paths(ops)
        {
            ops = refused.remaining;
            let mut error = refused.source;
            match refused.origin {
                Some(PathOp::Unwatch(_)) => continue,
                Some(op) => {
                    let path = op.into_path();
                    new.remove(&path);
                    if error.paths.is_empty() {
                        error.paths.push(path);
                    }
                }
                None => {}
            }
            let _ = self.events.send(Err(error));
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

    fn unwatch_all(&self, state: &mut State) {
        let old = std::mem::take(&mut state.watched);
        self.apply(&old, Watches::new());
    }

    fn subscribe(&self, state: &mut State) {
        state.watched = self.apply(&state.watched, subscribe::want(state));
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
                let empty = PathBuf::new();
                for p in e.paths.iter().chain(e.paths.is_empty().then_some(&empty)) {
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
        s.move_head(&mut b);
        b.repos.extend(s.went.drain(..));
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
        // A removed worktree still shares common refs; drop missing directories before dispatch.
        let (there, gone) = std::mem::take(&mut b.repos)
            .into_iter()
            .partition(|p| Path::new(p).is_dir());
        (b.repos, b.gone) = (there, gone);
        b.refs.retain(|p, _| Path::new(p).is_dir());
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
                b.refs.entry(d.repo.clone()).or_default().insert(None);
            }
        }
    }

    /// `origin/HEAD` moves with the branch it stands for.
    fn move_head(&self, b: &mut Batch) {
        const HEAD: &str = "refs/remotes/origin/HEAD";
        for d in &self.repos {
            let Some(moved) = b.refs.get_mut(&d.repo) else {
                continue;
            };
            let head = std::fs::read_to_string(d.common.join(HEAD)).unwrap_or_default();
            let branch = head
                .strip_prefix("ref: ")
                .map(|name| name.trim().to_owned());
            let local = branch
                .as_deref()
                .and_then(|name| name.strip_prefix("refs/remotes/origin/"))
                .map(|name| format!("refs/heads/{name}"));
            if branch.is_some()
                && (moved.contains(&branch) || (local.is_some() && moved.contains(&local)))
            {
                moved.insert(Some(HEAD.into()));
            }
        }
    }

    fn detached(&self, p: &Path) -> bool {
        self.repos.iter().any(|d| {
            p.starts_with(d.git.join("detached"))
                || p.starts_with(d.common.join("detached"))
                || p.starts_with(d.refs.join("detached"))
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
        let parent = p.parent();
        if name == "config"
            && let Some((common, was)) = parent.and_then(|at| Some((at, self.configs.get_mut(at)?)))
        {
            let now = config(common);
            if *was != now {
                let of = self.repos.iter().filter(|d| d.common == common);
                let of = of.map(|d| d.repo.clone());
                if remotes(was) != remotes(&now) {
                    b.remotes.extend(of.clone());
                }
                b.repos.extend(of);
                *was = now;
            }
            return false;
        }
        for d in &self.repos {
            if parent == Some(d.git.as_path()) && (name == "HEAD" || name == "index") {
                b.repos.insert(d.repo.clone());
                hit = true;
            }
            // Git writes `X.lock` and renames it over `X`.
            let loose = p.starts_with(&d.refs) && !name.ends_with(".lock");
            if loose || (parent == Some(d.common.as_path()) && name == "packed-refs") {
                let moved = p.strip_prefix(&d.common).ok().filter(|_| loose && !dir);
                let moved = moved.and_then(Path::to_str).map(|r| r.replace('\\', "/"));
                if moved
                    .as_deref()
                    .is_none_or(|r| !r.starts_with("refs/heads/") || on_branch(&d.git, r))
                {
                    b.repos.insert(d.repo.clone());
                }
                b.refs.entry(d.repo.clone()).or_default().insert(moved);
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

fn on_branch(git: &Path, moved: &str) -> bool {
    match std::fs::read_to_string(git.join("HEAD")) {
        Ok(head) => head
            .strip_prefix("ref: ")
            .is_some_and(|r| r.trim() == moved),
        Err(_) => true,
    }
}

fn config(common: &Path) -> String {
    std::fs::read_to_string(common.join("config")).unwrap_or_default()
}

/// The lines of a git config on its remotes.
fn remotes(config: &str) -> Vec<&str> {
    let mut within = false;
    let of_remote = |line: &&str| {
        if line.starts_with('[') {
            within = line.starts_with("[remote ");
        }
        within
    };
    config.lines().filter(of_remote).collect()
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
            || !batch.gone.is_empty()
            || !batch.refs.is_empty()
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
mod tests;
