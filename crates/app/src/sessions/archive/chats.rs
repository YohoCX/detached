//! The past conversations of a mission, or those that belong to none.

use std::collections::{BTreeMap, BTreeSet};

use detached_core::adapters::PROVIDERS;
use detached_core::backend::Past;
use detached_core::sessions::MAIN;
use gpui_kit::{App, Context};
use kernel::calls::{ArchiveHistory, Earlier, Scope, ScopeId};
use kernel::resource::{self, Interest, On};
use kernel::settings::Settings;
use kernel::workspace::Workspace;

pub(super) struct Chats {
    /// None: of no mission.
    mission: Option<String>,
    /// The checkouts of the mission, or of the workspace.
    folders: Vec<String>,
    past: Vec<(&'static str, Interest<ArchiveHistory>)>,
}

impl Chats {
    pub(super) fn of_mission<V: 'static>(
        scope: &Scope,
        id: &str,
        changed: fn(&mut V, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> Self {
        let folders = mission_folders(scope.id(), id, cx);
        let archived = BTreeMap::from([(id.to_owned(), folders.clone())]);
        Self::load(scope, Some(id.to_owned()), folders, archived, changed, cx)
    }

    pub(super) fn of_none<V: 'static>(
        scope: &Scope,
        changed: fn(&mut V, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> Self {
        let folders = loose_folders(scope.id(), cx);
        Self::load(scope, None, folders, BTreeMap::new(), changed, cx)
    }

    pub(super) fn sync<V: 'static>(
        &mut self,
        scope: &Scope,
        changed: fn(&mut V, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> bool {
        let folders = match &self.mission {
            Some(id) => mission_folders(scope.id(), id, cx),
            None => loose_folders(scope.id(), cx),
        };
        if folders == self.folders {
            return false;
        }
        *self = match &self.mission {
            Some(id) => Self::of_mission(scope, id, changed, cx),
            None => Self::of_none(scope, changed, cx),
        };
        true
    }

    fn load<V: 'static>(
        scope: &Scope,
        mission: Option<String>,
        folders: Vec<String>,
        archived: BTreeMap<String, Vec<String>>,
        changed: fn(&mut V, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> Self {
        let past = PROVIDERS.map(|provider| {
            let query = (folders.clone(), archived.clone());
            let past = resource::named_for_view(
                cx,
                scope.clone(),
                format!("chat.archive:{}:{folders:?}:{archived:?}", provider.id),
                kernel::session::history_policy(),
                vec![On::ChatHistory, On::Turns],
                move |scope, cx| {
                    let (folders, archived) = query.clone();
                    scope.chat_archive(cx, provider.id.into(), folders, archived)
                },
            );
            (provider.id, Interest::observe_view(past, true, changed, cx))
        });
        Self {
            mission,
            folders,
            past: past.into(),
        }
    }

    /// The latest first.
    pub(super) fn all(&self, cx: &App) -> Vec<Past> {
        let mut all: Vec<_> = self
            .past
            .iter()
            .filter_map(|(_, history)| history.read(cx).value.as_ref())
            .flat_map(|h| h.history.chats.iter().filter(|p| self.has(h, p)))
            .cloned()
            .collect();
        all.sort_by(|a, b| (b.modified, &a.id).cmp(&(a.modified, &b.id)));
        all.dedup_by(|a, b| a.id == b.id && a.provider == b.provider);
        all
    }

    /// The closed chats Detached started before chats had a mission or a checkout to belong to.
    pub(super) fn left_over(&self, cx: &App) -> Vec<Past> {
        let read = self.past.iter();
        let read = read.filter_map(|(_, history)| history.read(cx).value.as_ref());
        let old = read.flat_map(|h| {
            let chats = h.history.chats.iter();
            chats.filter(|p| self.has(h, p) && home(h, p).is_none())
        });
        old.filter(|p| p.owned && p.archived()).cloned().collect()
    }

    fn has(&self, history: &ArchiveHistory, past: &Past) -> bool {
        let Some(folder) = &past.cwd else {
            return false;
        };
        match (&self.mission, home(history, past)) {
            (Some(id), Some(home)) => id == home,
            (None, Some(home)) => home == MAIN,
            (_, None) => self.folders.contains(folder),
        }
    }

    pub(super) fn retry(&self, cx: &mut App) {
        self.past.iter().for_each(|(_, read)| read.refresh(cx));
    }

    pub(super) fn errors(&self, cx: &App) -> Vec<String> {
        let errors = |(id, history): &(&'static str, Interest<ArchiveHistory>)| {
            let (name, history) = (crate::chat::provider(id).name, history.read(cx));
            let read = history.value.iter().flat_map(|h| &h.history.errors);
            let errors = history.error.iter().chain(read);
            errors.map(|e| format!("{name}: {e}")).collect::<Vec<_>>()
        };
        let errors: BTreeSet<_> = self.past.iter().flat_map(errors).collect();
        errors.into_iter().collect()
    }

    pub(super) fn loading(&self, cx: &App) -> bool {
        let mut past = self.past.iter();
        past.any(|(_, h)| h.read(cx).value.is_none() && h.read(cx).loading())
    }
}

fn mission_folders(scope: &ScopeId, id: &str, cx: &App) -> Vec<String> {
    Workspace::get(cx)
        .sessions_in(scope)
        .iter()
        .filter(|s| s.id == id)
        .flat_map(|s| &s.members)
        .map(|m| m.path.clone())
        .collect()
}

fn loose_folders(scope: &ScopeId, cx: &App) -> Vec<String> {
    let w = Workspace::get(cx);
    let folders = Settings::in_scope(cx, scope)
        .into_iter()
        .flat_map(|s| &s.workspaces)
        .filter(|ws| ws.id == scope.workspace)
        .flat_map(|ws| &ws.folders);
    let repos = w.repos_in(scope).iter().map(|r| &r.path);
    let mut folders: BTreeSet<_> = folders.chain(repos).cloned().collect();
    for set in w.sessions_in(scope) {
        for member in &set.members {
            folders.remove(&member.path);
        }
    }
    folders.into_iter().collect()
}

/// The mission a chat belongs to, if any, or `MAIN`.
fn home<'a>(history: &'a ArchiveHistory, past: &Past) -> Option<&'a String> {
    let folder = past.cwd.as_ref();
    let home = history.homes.get(&past.id);
    home.or_else(|| folder.and_then(|f| history.scratch.get(f)))
}

pub(super) fn earlier(past: &Past) -> Earlier {
    Earlier {
        provider: past.provider.clone(),
        repo: past.cwd.clone().unwrap_or_default(),
        id: past.id.clone(),
        title: past.title.clone(),
    }
}
