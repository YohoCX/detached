use std::collections::HashSet;
use std::mem::take;
use std::path::Path;
use std::time::Instant;

use detached_core::backend::{self, Events, Spec};
use detached_core::error::{Error, Result};
use detached_core::knowledge;
use detached_core::plugins::PluginFilter;
use detached_core::sessions;
use detached_core::skills::Skills;
use detached_core::state::AppState;
use detached_core::trust;
use detached_core::types::RepoInfo;
use futures::channel::oneshot;
use gpui::Context;

use super::{End, Item, Seat, Session, State, TRUST_STALE};
use crate::blocking;
use crate::workspace::Workspace;

pub(super) struct Started {
    pub(super) backend_name: backend::Name,
    pub(super) session: Box<dyn backend::Session>,
    pub(super) access: Access,
    pub(super) watch: Option<trust::Watch>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Access {
    pub(super) trusted: bool,
    pub(super) trees: Vec<Tree>,
    pub(super) dirs: Vec<String>,
    pub(super) repos: Option<Vec<RepoInfo>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Tree {
    pub(super) path: String,
    pub(super) fingerprint: String,
    pub(super) key: String,
    pub(super) trusted: bool,
}

pub(super) struct AssemblyChange {
    pub(super) op: Option<blocking::QueryId>,
    pub(super) paths: Vec<String>,
    pub(super) interrupted: bool,
    /// The end of the turn, which waits for the files.
    pub(super) awaited: Option<oneshot::Sender<()>>,
}

impl Access {
    /// Whether `found` brings no settings the agent was not trusted with: the same key, or a trusted one.
    pub(super) fn settled(&self, found: &Self) -> bool {
        self.repos == found.repos
            && self.trees.len() == found.trees.len()
            && (self.trees.iter().zip(&found.trees))
                .all(|(a, b)| a.path == b.path && (a.key == b.key || b.trusted))
    }

    pub(super) fn trust_passes(&self, found: &Self, has_accept: bool) -> bool {
        (!has_accept || found.trusted) && found.trees.iter().all(|t| t.trusted)
            || self.settled(found)
    }

    pub(super) fn assembly_change(&self, found: &Self, paths: &[String], complete: bool) -> bool {
        let existing = self.repos.as_deref().unwrap_or_default();
        if paths.iter().any(|p| existing.iter().any(|r| r.path == *p)) {
            return false;
        }
        let mut prior = found.clone();
        let added = |path: &str| paths.iter().any(|p| p == path);
        if complete
            && paths
                .iter()
                .any(|p| !found.trees.iter().any(|t| t.path == *p))
        {
            return false;
        }
        if let Some(repos) = &mut prior.repos {
            repos.retain(|r| !added(&r.path));
        }
        prior.trees.retain(|t| !added(&t.path));
        prior.dirs.retain(|path| !added(path));
        prior == *self
    }
}

pub(super) struct Room {
    pub(super) owner: (String, String),
    pub(super) worker: Option<Worker>,
}

#[derive(Clone)]
pub(super) enum Worker {
    Brief,
    Step(Step),
}

/// A worker whose turns Detached runs: a task in a worktree of its own.
#[derive(Clone)]
pub(super) struct Step {
    /// The trust key its checkout has to keep.
    pub(super) trust: String,
    /// The mission's checkout its worktree comes from.
    pub(super) home: String,
}

#[derive(Default)]
pub(super) struct OpenOpts {
    pub(super) seat: Option<Seat>,
    pub(super) repos: Option<Vec<RepoInfo>>,
    pub(super) workset: Option<(String, String)>,
    pub(super) worker: Option<Worker>,
    pub(super) plugins: PluginFilter,
}

impl Session {
    pub(super) fn room(&self) -> Option<Room> {
        self.who
            .workset
            .clone()
            .filter(|_| self.spec.session_chat || self.worker.is_some())
            .map(|owner| Room {
                owner,
                worker: self.worker.clone(),
            })
    }

    pub(super) fn accept(&self) -> Option<String> {
        match &self.seat {
            None => Some(self.spec.repo.clone()),
            Some(s) => s.accept.clone(),
        }
    }

    pub(super) fn scope(&mut self, repos: Vec<RepoInfo>, cx: &mut Context<Self>) {
        let old = self.who.repos.replace(repos).unwrap_or_default();
        let new = self.who.repos.as_deref().unwrap_or_default();
        let mut added = vec![];
        Workspace::sources(cx).update(cx, |w, cx| {
            for r in &old {
                if !new.iter().any(|n| n.path == r.path) {
                    w.release_in(&self.workspace, &r.path);
                }
            }
            for r in new {
                if !old.iter().any(|n| n.path == r.path) {
                    w.hold_in(&self.workspace, &r.path, cx);
                    added.push(r.path.clone());
                }
            }
        });
        for path in added {
            if crate::repo::Repo::get_in(cx, &self.workspace, &path)
                .is_some_and(|r| r.status.is_none())
            {
                crate::invalidate::status_in(cx, &self.workspace, &path).detach();
            }
        }
        cx.notify();
    }

    pub(crate) fn assembling(&self) -> bool {
        self.assembly.is_some()
    }

    pub(crate) fn start_assembly(&mut self, op: blocking::QueryId, paths: Vec<String>) {
        self.assembly = Some(AssemblyChange {
            op: Some(op),
            paths,
            interrupted: false,
            awaited: None,
        });
    }

    pub(crate) fn finish_assembly(&mut self, op: u64, at: Instant, succeeded: bool) {
        if self
            .assembly
            .as_ref()
            .and_then(|a| a.op.as_ref())
            .map(|a| a.id)
            != Some(op)
        {
            return;
        }
        if !self.cancelled
            && self.turn_at().is_none_or(|now| now == at)
            && succeeded
            && let Some(assembly) = &mut self.assembly
        {
            (assembly.op, assembly.awaited) = (None, None);
        } else {
            self.assembly = None;
        }
        _ = self.changed.unbounded_send(());
    }

    /// Until the assembly that still runs has ended.
    pub(super) fn await_assembly(&mut self) -> Option<oneshot::Receiver<()>> {
        let assembly = self.assembly.as_mut().filter(|a| a.op.is_some())?;
        let (ended, wait) = oneshot::channel();
        assembly.awaited = Some(ended);
        Some(wait)
    }

    /// Takes the new files in as the ones the agent started with; what it loaded stays.
    pub(super) fn settle(&mut self, found: Access) {
        let (trusted, dirs) = (self.access.trusted, take(&mut self.access.dirs));
        self.access = Access {
            trusted,
            dirs,
            ..found
        };
    }

    /// A trust file changed: new items that are not trusted cancel the turn and end the session,
    /// unless the backend blocks every path that moved; then the turn goes on and its end re-hash
    /// ends it.
    pub(super) fn recheck(&mut self, found: Option<Access>, cx: &mut Context<Self>) {
        if self.finishing {
            return;
        }
        if matches!(self.worker, Some(Worker::Step(_))) {
            if self.state != State::Starting && self.ending.is_none() {
                match found {
                    Some(found) if self.access.settled(&found) => self.settle(found),
                    _ => self.wind_up(End::Trust, cx),
                }
            }
            return;
        }
        if found.is_none() && self.assembly.is_some() && self.ending.is_none() {
            self.wind_up(End::Trust, cx);
            return;
        }
        let Some(found) = found.filter(|f| *f != self.access && self.ending.is_none()) else {
            return;
        };
        if self.access.settled(&found) {
            return self.settle(found);
        }
        let was = &self.access;
        if let Some(assembly) = &mut self.assembly
            && was.assembly_change(&found, &assembly.paths, false)
        {
            if assembly.op.is_none()
                && !assembly.interrupted
                && was.assembly_change(&found, &assembly.paths, true)
                && self.turn.is_some()
            {
                assembly.interrupted = true;
                self.stop_turn(cx);
            }
            return;
        }
        if self.assembly.is_some() {
            self.wind_up(End::Trust, cx);
            return;
        }
        if was.repos == found.repos
            && was.trees != found.trees
            && was.trees.len() == found.trees.len()
            && was.trees.iter().zip(&found.trees).all(|(a, b)| {
                a.path == b.path
                    && blocked(
                        (self.blocks, self.spec.provider.trust),
                        &a.fingerprint,
                        &b.fingerprint,
                    )
            })
        {
            let note = Item::Note(TRUST_STALE.into());
            if self.state == State::Running && !self.items.contains(&note) {
                self.push_item(note);
                cx.notify();
            }
            return;
        }
        self.wind_up(End::Trust, cx);
    }
}

pub(super) fn access(
    core: &AppState,
    spec: &Spec,
    accept: Option<&str>,
    room: Option<&Room>,
) -> Result<Access> {
    let mut access = Access::default();
    let env = core.env();
    if let Some(Room {
        owner: (ws, id),
        worker: Some(worker),
    }) = room
    {
        let home = match worker {
            Worker::Step(step) => &step.home,
            Worker::Brief => &spec.repo,
        };
        sessions::worker_checkout(core, ws, id, home)?;
        if matches!(worker, Worker::Step(_)) {
            let project = trust::project(&env, Path::new(&spec.repo))?;
            if let Some(why) = project.refuses(spec.provider.trust) {
                return Err(Error::Other(format!(
                    "{} cannot run here: {why}",
                    spec.provider.name
                )));
            }
            access.trusted = true;
            access.trees.push(Tree {
                path: spec.repo.clone(),
                trusted: trust::trusted(&core.config_dir, &spec.repo, &project),
                fingerprint: project.fingerprint,
                key: project.key,
            });
            return Ok(access);
        }
    }
    if let Some(accept) = accept {
        let project = trust::project(&env, Path::new(&spec.repo))?;
        if let Some(why) = project.refuses(spec.provider.trust) {
            return Err(Error::Other(format!(
                "{} cannot run here: {why}",
                spec.provider.name
            )));
        }
        access.trusted = trust::trusted(&core.config_dir, accept, &project);
        access.trees.push(Tree {
            path: spec.repo.clone(),
            fingerprint: project.fingerprint,
            key: project.key,
            trusted: access.trusted,
        });
    }
    let globs = spec.provider.trust;
    let scan_extra = |(path, main): (String, Option<String>)| -> Option<Tree> {
        let project = trust::project(&env, Path::new(&path)).ok()?;
        let trusted = project.refuses(globs).is_none()
            && trust::trusted_worktree(core, &path, main.as_deref(), &project);
        Some(Tree {
            path,
            fingerprint: project.fingerprint,
            key: project.key,
            trusted,
        })
    };
    let extras: Vec<(String, Option<String>)> = if let Some(Room {
        owner: (ws, id),
        worker: None,
    }) = room
    {
        let repos = sessions::chat_repos(core, ws, id)?;
        let settings = core.get_settings();
        let extras = repos
            .iter()
            .filter(|r| !knowledge::is_read_only_in(&settings, ws, Path::new(&r.path), None))
            .map(|r| (r.path.clone(), r.worktree_of.clone()))
            .collect();
        access.repos = Some(repos);
        extras
    } else if room.is_none() && !spec.session_repos.is_empty() {
        let base = Path::new(&spec.repo);
        spec.session_repos
            .iter()
            .filter(|(_, path)| !Path::new(path).starts_with(base))
            .map(|(_, path)| (path.clone(), None))
            .collect()
    } else {
        vec![]
    };
    for tree in super::turns::each_repo(extras, scan_extra)
        .into_iter()
        .flatten()
    {
        if access.trusted && tree.trusted {
            access.dirs.push(tree.path.clone());
        }
        access.trees.push(tree);
    }
    Ok(access)
}

pub(super) fn start(
    core: &AppState,
    backend_name: backend::Name,
    mut spec: Spec,
    past: Option<&str>,
    events: Events,
    accept: Option<String>,
    (room, workspace, plugin_skills): (Option<Room>, Option<String>, bool),
) -> Result<Started> {
    let backend = super::backend(backend_name);
    if spec.session_chat {
        sessions::prepare_chat(core, &spec.repo)?;
    }
    let access = access(core, &spec, accept.as_deref(), room.as_ref())?;
    if let Some(Room {
        worker: Some(Worker::Step(expected)),
        ..
    }) = &room
        && access.trees[0].key != expected.trust
    {
        return Err(Error::Other(
            "The stage checkout's agent settings changed.".into(),
        ));
    }
    spec.trusted = access.trusted;
    spec.extra_dirs.clone_from(&access.dirs);
    let ws = room
        .as_ref()
        .map(|r| r.owner.0.clone())
        .or_else(|| sessions::chat_owner(core, &spec.repo).map(|(ws, _)| ws.to_string()))
        .or(workspace)
        .or_else(|| knowledge::workspace_of(core, Path::new(&spec.repo)));
    if spec.kind == backend::Kind::Chat {
        let mode = spec.provider.works_in(&spec.mode, spec.trusted);
        spec.mode = mode.as_str().into();
        knowledge::require_writable(core, Path::new(&spec.repo))?;
        if let Some(ws) = ws.as_deref() {
            spec.knowledge = knowledge::repos(core, ws)
                .into_iter()
                .filter(|r| r.path != spec.repo)
                .map(|r| backend::KnowledgeRoot {
                    name: r.name,
                    path: r.path,
                })
                .collect();
        }
    }
    let repo = (!spec.session_chat && Path::new(&spec.repo).join(".git").exists())
        .then_some(spec.repo.as_str());
    spec.skills = Skills::load_trusted(core, ws.as_deref(), repo, spec.trusted).map_or_else(
        |_| vec![],
        |s| {
            if plugin_skills {
                s.all
            } else {
                s.without_plugins()
            }
        },
    );
    let session = match past {
        Some(id) => backend.resume(core, &spec, id, events)?,
        None => backend.open(core, &spec, events)?,
    };
    Ok(Started {
        backend_name,
        session,
        access,
        watch: None,
    })
}

/// Whether every trust file that differs between two fingerprints is one the backend never reloads
/// mid-turn (`blocks`) or one the provider does not load at all (`trust`).
pub(super) fn blocked((blocks, loads): (&[&str], &[&str]), was: &str, now: &str) -> bool {
    let (was, now): (HashSet<&str>, HashSet<&str>) = (was.lines().collect(), now.lines().collect());
    let file = |l: &str| l.split_once(' ').map_or(l, |(_, f)| f).to_string();
    let mut moved = was.symmetric_difference(&now).map(|l| file(l));
    let names = |globs: &[&str], f: &str| globs.iter().any(|g| trust::names(g, Path::new(f)));
    moved.all(|f| names(blocks, &f) || !names(loads, &f))
}
