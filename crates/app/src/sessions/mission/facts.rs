//! What each repository of the mission stands at: its files, its merge request and its checks.

mod repo;

use std::collections::HashSet;

use detached_core::sessions::acceptance::Row;
use detached_core::sessions::tasks::Goes;
use detached_core::sessions::{MAIN, Workset};
use detached_core::settings::repo_defaults::effective;
use detached_core::types::{MrState, RepoStatus};
use gpui_kit::{App, AppContext, Context, Entity, EntityId, Subscription, WeakEntity};
use kernel::calls::{MrDetail, ScopeId};
use kernel::own::{owned, set_own};
use kernel::resource::{Interest, Known, Resource};
use kernel::settings::Settings;
use kernel::workset::acceptance;
use kernel::workspace::Workspace;
use kit::Tone;

use super::super::pipeline;
use super::next::{At, Next, Stand, next};
pub(in crate::sessions) use crate::forge::seen_mrs;
pub(in crate::sessions) use repo::{Check, RepoFacts};

pub(in crate::sessions) struct Facts {
    /// The mission it is about; none for the one on screen.
    mission: Option<String>,
    of: Option<(ScopeId, String)>,
    pub repos: Vec<RepoFacts>,
    rows: Option<(Workset, Interest<Vec<Row>>)>,
    /// How many files the mission changed.
    changed: usize,
    own_badge: Vec<(Tone, String)>,
    seen: bool,
    holders: HashSet<EntityId>,
    _subscriptions: [Subscription; 2],
}

pub(super) fn follow(this: &mut Facts, cx: &mut Context<Facts>) {
    this.follow(cx);
}

pub(super) fn watch<T: Send + 'static>(
    resource: Entity<Resource<T>>,
    cx: &mut Context<Facts>,
) -> Interest<T> {
    Interest::observe_view(resource, false, follow, cx)
}

impl Facts {
    /// Those of the mission on screen, one for every tool that shows them.
    pub fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(facts) = shown(cx) {
            return facts;
        }
        let facts = Self::of(None, cx);
        set_own(facts.downgrade(), cx);
        facts
    }

    pub fn of(mission: Option<String>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut this = Self {
                mission,
                of: None,
                repos: Vec::new(),
                rows: None,
                changed: 0,
                own_badge: Vec::new(),
                seen: true,
                holders: HashSet::new(),
                _subscriptions: [
                    Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
                    acceptance::observe_all(cx, |this: &mut Self, cx| this.follow(cx)),
                ],
            };
            this.follow(cx);
            this
        })
    }

    pub fn hold_by(&mut self, id: EntityId, seen: bool, cx: &mut Context<Self>) {
        match seen {
            true => self.holders.insert(id),
            false => self.holders.remove(&id),
        };
        self.set_seen(!self.holders.is_empty(), cx);
    }

    pub fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.follow(cx);
        }
        if let Some((_, rows)) = &mut self.rows {
            rows.hold(seen, cx);
        }
        let all = self.mission.is_some();
        for repo in &mut self.repos {
            repo.hold(seen, all, cx);
        }
    }

    fn set<'a>(&self, cx: &'a App) -> Option<&'a Workset> {
        match &self.mission {
            Some(id) => named(id, cx),
            None => set(cx),
        }
    }

    /// The paths and names of its checkouts.
    fn checkouts(&self, cx: &App) -> Vec<(String, String)> {
        let w = Workspace::get(cx);
        if self.mission.is_none() {
            let here = w.session_checkouts();
            return here.map(|r| (r.path.clone(), r.name.clone())).collect();
        }
        let members = self.set(cx).into_iter().flat_map(|set| &set.members);
        members
            .filter(|m| m.state.usable())
            .map(|m| (m.path.clone(), w.name_of(&m.repo).to_owned()))
            .collect()
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let id = self.mission.as_deref().unwrap_or(w.session_id()).to_owned();
        let of = (w.scope().id().clone(), id.clone());
        if !self.seen {
            if self.mission.is_none() && self.of.as_ref() == Some(&of) {
                let files = |r: &RepoFacts| r.files(cx).map_or(0, |files| files.len());
                let changed = self.repos.iter().map(files).sum();
                let own = super::super::checks::own_badges(cx);
                let mut moved = std::mem::replace(&mut self.changed, changed) != changed;
                if self.own_badge != own {
                    self.own_badge = own;
                    moved = true;
                }
                if moved {
                    cx.refresh_windows();
                }
            }
            return;
        }
        if self.of.as_ref() != Some(&of) {
            self.repos.clear();
            self.rows = None;
            self.of = Some(of);
        }
        let listed = self.checkouts(cx);
        let set = self.set(cx).cloned();
        let mut old = std::mem::take(&mut self.repos);
        for (path, name) in listed {
            let mut repo = match old.iter().position(|r| r.path == path) {
                Some(at) => old.swap_remove(at),
                None => RepoFacts::new(path, cx),
            };
            repo.name = name;
            repo.follow(&id, cx);
            self.repos.push(repo);
        }
        if self.rows.as_ref().map(|(of, _)| of) != set.as_ref() {
            self.rows = set.map(|set| {
                let scope = Workspace::get(cx).scope().clone();
                let rows = acceptance::preview(cx, scope, &set);
                (set, watch(rows, cx))
            });
        }
        let files = |r: &RepoFacts| r.files(cx).map_or(0, |files| files.len());
        let changed = self.repos.iter().map(files).sum();
        let mut moved = std::mem::replace(&mut self.changed, changed) != changed;
        if self.mission.is_none() {
            let own = super::super::checks::own_badges(cx);
            if self.own_badge != own {
                self.own_badge = own;
                moved = true;
            }
        }
        for repo in &self.repos {
            if let Some(at) = repo.pipeline(cx) {
                moved |= pipeline::keep(&repo.path, at, cx);
            }
        }
        let preview = self.rows.as_ref().and_then(|(set, _)| {
            let rows = acceptance::loaded_preview(cx, set)?;
            Some((set.clone(), super::super::state::verdict_of(rows)))
        });
        if let Some((set, at)) = preview {
            moved |= super::super::state::keep_preview(&set, at, cx);
        }
        if moved {
            cx.refresh_windows();
        }
        cx.notify();
    }

    /// Those of the checkouts `paths` that are still in the mission.
    pub fn repos_at(&self, paths: &[String]) -> Vec<&RepoFacts> {
        let at = |path: &String| self.repos.iter().find(|r| r.path == *path);
        paths.iter().filter_map(at).collect()
    }

    /// How the mission's checkout `repo` could join its target branch here.
    pub fn row<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Row> {
        let rows = self.rows.as_ref()?.1.loaded(cx)?.value.as_ref()?;
        rows.iter().find(|r| r.checkout == repo)
    }

    /// Whether the acceptance preview is still loading, failed, or loaded.
    pub fn rows_known<'a>(&self, cx: &'a App) -> Known<'a, [Row]> {
        match &self.rows {
            Some((_, rows)) => match rows.known(cx) {
                Known::Reading => Known::Reading,
                Known::Failed(why) => Known::Failed(why),
                Known::Is(list, why) => Known::Is(list.as_slice(), why),
            },
            None => Known::Is(&[], None),
        }
    }

    /// Whether it is known how the repositories could join here, and which have a merge request.
    pub fn looked(&self, cx: &App) -> bool {
        let rows = self.rows.as_ref();
        rows.is_some_and(|(_, rows)| rows.loaded(cx).is_some())
            && self.repos.iter().all(|r| r.looked(cx))
    }

    pub fn stands(&self, cx: &App) -> Vec<Stand> {
        let w = Workspace::get(cx);
        let session = self.mission.as_deref().unwrap_or(w.session_id());
        let run = acceptance::peek(cx, w.scope().id(), session);
        let stand = |repo: &RepoFacts| {
            let checking = run.is_some_and(|run| run.is_checking(&repo.path));
            Stand {
                name: repo.name.clone(),
                at: repo.at(self.row(&repo.path, cx), checking, cx),
            }
        };
        self.repos.iter().map(stand).collect()
    }

    /// How many commits of the work wait to be pushed.
    pub fn unpushed(&self, cx: &App) -> u32 {
        let commits = self.stands(cx).into_iter().map(|s| match s.at {
            At::Unpushed { commits, .. } | At::Ahead { commits } => commits,
            _ => 0,
        });
        commits.sum()
    }

    pub fn next(&self, cx: &App) -> Option<Next> {
        self.set(cx)?;
        next(&self.stands(cx))
    }

    pub fn refresh(&self, cx: &mut App) {
        for repo in &self.repos {
            repo.refresh(cx);
        }
        if let Some((_, rows)) = &self.rows {
            rows.refresh(cx);
        }
    }
}

/// The mission on screen; none in the plain checkouts.
pub(in crate::sessions) fn set(cx: &App) -> Option<&Workset> {
    named(Workspace::get(cx).session_id(), cx)
}

fn named<'a>(id: &str, cx: &'a App) -> Option<&'a Workset> {
    let mut sets = Workspace::get(cx).sessions().iter();
    sets.find(|set| id != MAIN && set.id == id)
}

/// Whether the work of `repo` joins its main branch without a merge request.
pub(super) fn goes_to_main(repo: &str, cx: &App) -> bool {
    let scope = Workspace::get(cx).scope().id();
    let settings = Settings::in_scope(cx, scope);
    settings.is_some_and(|s| effective(s, &scope.workspace, repo).work_goes.value == Goes::Main)
}

fn shown(cx: &App) -> Option<Entity<Facts>> {
    owned::<WeakEntity<Facts>>(cx)?.upgrade()
}

/// How many files the mission on screen changed.
pub(in crate::sessions) fn changed(cx: &App) -> usize {
    shown(cx).map_or(0, |facts| facts.read(cx).changed)
}

/// Whether it was merged with the checkout's last commit.
pub(in crate::sessions) fn took(mr: &MrDetail, status: &RepoStatus) -> bool {
    mr.mr.state == MrState::Merged && Some(&mr.mr.head_sha) == status.head.as_ref()
}
