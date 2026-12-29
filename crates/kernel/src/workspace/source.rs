use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use detached_core::git::discovery;
use detached_core::sessions::{Listing, MAIN, Workset};
use detached_core::settings;
use detached_core::types::RepoInfo;
use gpui::{App, AppContext, Context, Entity, Subscription};

use super::{Event, Sources, Workspace};
use crate::activity::Activity;
use crate::calls::Scope;
use crate::doc::Doc;
use crate::invalidate::RepoList;
use crate::repo::Repo;
use crate::ui_state;

type Held = (Entity<Repo>, Subscription);

pub(super) struct Source {
    pub(super) scope: Scope,
    pub(super) repos: Vec<RepoInfo>,
    pub(super) entities: HashMap<String, Held>,
    pub(super) aliases: HashMap<String, String>,
    pub(super) missing_excluded: HashSet<String>,
    pub(super) sessions: Vec<Workset>,
    pub(super) pending_session: Option<String>,
    pub(super) session_problems: HashSet<PathBuf>,
    pub(super) session: String,
    pub(super) session_repos: Vec<RepoInfo>,
    pub(super) current: Option<String>,
    pub(super) shown: Option<Doc>,
    pub(super) held: HashMap<String, usize>,
    pub(super) loaded: bool,
}

impl Source {
    pub(super) fn new(scope: Scope) -> Self {
        Self {
            scope,
            repos: vec![],
            entities: HashMap::new(),
            aliases: HashMap::new(),
            missing_excluded: HashSet::new(),
            sessions: vec![],
            pending_session: None,
            session_problems: HashSet::new(),
            session: MAIN.into(),
            session_repos: vec![],
            current: None,
            shown: None,
            held: HashMap::new(),
            loaded: false,
        }
    }

    pub(super) fn repo(&self, path: &str) -> Option<&Entity<Repo>> {
        self.entities.get(self.path_key(path)).map(|e| &e.0)
    }

    pub(super) fn path_key<'a>(&'a self, path: &'a str) -> &'a str {
        self.aliases.get(path).map_or(path, String::as_str)
    }

    pub(super) fn has_repo(&self, repo: &str) -> bool {
        let key = self.path_key(repo);
        self.repos.iter().any(|r| self.path_key(&r.path) == key)
            || self
                .sessions
                .iter()
                .any(|s| s.members.iter().any(|m| self.path_key(&m.path) == key))
    }

    pub(super) fn listed_repos(&self) -> impl Iterator<Item = &RepoInfo> {
        let mut seen = HashSet::new();
        self.repos
            .iter()
            .chain(&self.session_repos)
            .find(|r| Some(&r.path) == self.current.as_ref())
            .into_iter()
            .chain(&self.session_repos)
            .chain(&self.repos)
            .filter(move |r| seen.insert(self.path_key(&r.path)))
    }

    pub(super) fn repo_key(&self) -> String {
        let id = self.scope.id();
        if self.session == MAIN {
            id.ui_key("workspace.repo", &[])
        } else {
            id.ui_key("session.repo", &[&self.session])
        }
    }

    pub(super) fn doc_key(&self) -> String {
        self.scope.id().ui_key("session.doc", &[&self.session])
    }

    pub(super) fn restore_selection(&mut self, cx: &App) {
        self.current = ui_state::get(&self.repo_key(), cx);
        self.shown = ui_state::get(&self.doc_key(), cx);
    }

    pub(super) fn report_problems(
        &mut self,
        sessions: &Result<Listing, settings::FileProblem>,
        cx: &mut App,
    ) {
        let problems = match sessions {
            Ok(listing) => listing.problems.as_slice(),
            Err(problem) => std::slice::from_ref(problem),
        };
        let seen = std::mem::replace(
            &mut self.session_problems,
            problems.iter().map(|p| p.file.clone()).collect(),
        );
        for problem in problems.iter().filter(|p| !seen.contains(&p.file)) {
            Activity::config_problem(problem, cx);
        }
    }

    /// What it says when another mission became the current one.
    pub(super) fn apply_listing(
        &mut self,
        list: RepoList,
        sessions: Option<Vec<Workset>>,
        complete: bool,
        cx: &mut Context<Sources>,
    ) -> Option<Event> {
        self.aliases.retain(|path, _| self.held.contains_key(path));
        self.aliases.extend(list.aliases);
        self.missing_excluded = list.missing_excluded;
        let previous = self.session.clone();
        let mut how = Event::SessionChanged;
        if let Some(sessions) = sessions {
            self.sessions = sessions;
            let key = self.scope.id().ui_key("session.current", &[]);
            let saved: Option<String> = ui_state::get(&key, cx);
            let want = saved.as_deref().unwrap_or(MAIN);
            let selected = self.pending_session.take_if(|id| {
                id == MAIN || self.sessions.iter().any(|s| s.id == *id && s.visible())
            });
            let next = if let Some(id) = selected.as_deref() {
                id
            } else if self.sessions.iter().any(|s| s.id == want && s.visible()) {
                how = Event::SessionBack;
                want
            } else {
                how = Event::SessionGone;
                MAIN
            };
            self.session = next.into();
            if complete && next != want {
                ui_state::set(&key, next, cx);
            }
        }
        if !self.loaded || self.session != previous {
            self.restore_selection(cx);
        }
        self.repos = list.repos;
        // A machine of an older version sends them alike.
        discovery::tell_apart(&mut self.repos);
        self.loaded = true;
        self.apply_repos(cx);
        (self.session != previous).then_some(how)
    }

    pub(super) fn release(&mut self, repo: &str) {
        let Some(n) = self.held.get_mut(repo) else {
            return;
        };
        *n -= 1;
        if *n == 0 {
            self.held.remove(repo);
            let key = self.aliases.get(repo).map_or(repo, String::as_str);
            if !self.listed_repos().any(|r| self.path_key(&r.path) == key)
                && !self.held.keys().any(|r| self.path_key(r) == key)
            {
                self.entities.remove(key);
            }
        }
    }

    pub(super) fn apply_repos(&mut self, cx: &mut Context<Sources>) {
        self.session_repos = match self.sessions.iter().find(|s| s.id == self.session) {
            Some(set) => set
                .members
                .iter()
                .filter(|m| m.state.usable())
                .filter_map(|m| {
                    let main = self.repos.iter().find(|r| {
                        r.worktree_of.is_none() && self.path_key(&r.path) == self.path_key(&m.repo)
                    })?;
                    Some(RepoInfo {
                        name: main.name.clone(),
                        folder: main.folder.clone(),
                        path: m.path.clone(),
                        worktree_of: Some(m.repo.clone()),
                        read_only: main.read_only,
                        held: false,
                    })
                })
                .collect(),
            None => self
                .repos
                .iter()
                .filter(|r| r.worktree_of.is_none())
                .cloned()
                .collect(),
        };
        let mut paths = HashMap::new();
        for r in self.repos.iter().chain(&self.session_repos) {
            paths
                .entry(self.path_key(&r.path).to_string())
                .or_insert_with(|| r.path.clone());
        }
        let held: HashSet<_> = self
            .held
            .keys()
            .map(|r| self.path_key(r).to_string())
            .collect();
        self.entities
            .retain(|p, _| paths.contains_key(p) || held.contains(p));
        for (key, path) in paths {
            self.ensure_repo(key, path, cx);
        }
        if !self
            .current
            .as_ref()
            .is_some_and(|p| self.session_repos.iter().any(|r| &r.path == p))
        {
            self.current = self.session_repos.first().map(|r| r.path.clone());
        }
    }

    pub(super) fn ensure_repo(&mut self, key: String, path: String, cx: &mut Context<Sources>) {
        let (repo, _) = self.entities.entry(key).or_insert_with(|| {
            let id = self.scope.id().clone();
            let repo = cx.new(|_| Repo::new(id.clone(), path.clone()));
            let sub = cx.observe(&repo, move |sources: &mut Sources, repo, cx| {
                let path = repo.read(cx).path.clone();
                if sources.0.get(&id).and_then(|s| s.repo(&path)) == Some(&repo) {
                    Workspace::update_showing(&id, cx, |_, cx| cx.emit(Event::Changed(path)));
                }
            });
            (repo, sub)
        });
        if repo.read(cx).path != path {
            repo.update(cx, |r, cx| {
                r.path = path;
                cx.notify();
            });
        }
    }
}
