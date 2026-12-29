//! The one sheet that removes worktrees: whose each of them is, and what is lost with it.

mod view;

use std::collections::HashMap;

use detached_core::backend::random;
use detached_core::error;
use detached_core::git::worktree::Cleanup;
use detached_core::sessions::tasks::tree::stays;
use detached_core::sessions::{Member, Workset};
use gpui_kit::{App, AppContext, AsyncApp, Context, Global, Subscription, Task, Window};
use kernel::activity::{self, Activity, Op};
use kernel::calls::{EditSession, RunWorkset, Scope, ScopeId, WorktreeEdit, WriteOutcome};
use kernel::resource::Interest;
use kernel::workset::tasks::{self, Tasks};
use kernel::workset::{self, Change};
use kernel::workspace::Workspace;
use kit::fmt::count;

use crate::window;

const SHEET: &str = "trees.sheet";
const REMOVE: &str = "Remove worktree";

/// Ends the shells that stand at their prompts in these folders.
type CloseShells = fn(&[&str], &mut Window, &mut App);

struct Closer(CloseShells);

impl Global for Closer {}

pub(crate) fn register_close_shells(cx: &mut App, close: CloseShells) {
    cx.set_global(Closer(close));
}

/// Where a worktree is asked about and removed.
#[derive(Clone)]
enum Place {
    /// All that a mission has, or what it has of `only`.
    Mission {
        id: String,
        name: String,
        only: Option<String>,
    },
    Folder {
        repo: String,
        path: String,
    },
}

struct Tree {
    scope: Scope,
    place: Place,
    repo: String,
    path: String,
    member: Option<Member>,
    /// None from an older machine, which cannot tell.
    lost: Option<Result<Cleanup, String>>,
    ticked: bool,
    error: Option<String>,
    gone: bool,
}

impl Tree {
    /// Whether it can go without a loss; what an older machine cannot tell it refuses itself.
    fn clean(&self) -> bool {
        let lost = self.lost.as_ref();
        !self.gone && lost.is_none_or(|lost| lost.as_ref().is_ok_and(Cleanup::clean))
    }

    /// Whether it goes only with what is in it, and may.
    fn forced(&self) -> bool {
        let Some(Ok(lost)) = &self.lost else {
            return false;
        };
        !self.gone && !lost.locked && !lost.detached && (!lost.clean() || self.error.is_some())
    }

    /// Whether this row still waits for an answer or explains why it stayed.
    fn stays(&self) -> bool {
        !self.gone && (self.ticked || !self.clean() || self.error.is_some())
    }
}

/// The mission that its only worktree leaves.
struct Out {
    scope: Scope,
    id: String,
    name: String,
    repo: String,
}

struct Removal {
    trees: Vec<Tree>,
    skipped: Vec<String>,
    reading: Option<Task<()>>,
    error: Option<String>,
    out: Option<Out>,
    /// The one that is removed now, and the tag of its run.
    at: Option<(usize, String)>,
    busy: bool,
    stop: bool,
    tasks: HashMap<ScopeId, Interest<Tasks>>,
    _activity: Subscription,
}

/// Asks about the worktrees of the current workspace, each by its main checkout and its path.
pub(crate) fn remove_worktrees(trees: &[(String, String)], window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    let owned = |path: &str| {
        w.sessions().iter().find_map(|set| {
            let same = |m: &&Member| m.claims_path() && w.path_key(&m.path) == w.path_key(path);
            Some((set, set.members.iter().find(same)?))
        })
    };
    let places = trees.iter().map(|(repo, path)| match owned(path) {
        Some((set, member)) => Place::Mission {
            id: set.id.clone(),
            name: set.name.clone(),
            only: Some(member.repo.clone()),
        },
        None => Place::Folder {
            repo: repo.clone(),
            path: path.clone(),
        },
    });
    let places = places.map(|place| (w.scope().clone(), place)).collect();
    open(places, vec![], None, window, cx);
}

/// Asks about all the worktrees of these missions, each given by its id and name.
pub(crate) fn remove_worktrees_of(
    missions: Vec<(Scope, String, String)>,
    skipped: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let places = missions.into_iter().map(|(scope, id, name)| {
        let only = None;
        (scope, Place::Mission { id, name, only })
    });
    open(places.collect(), skipped, None, window, cx);
}

/// Takes `repo` out of the mission, with its worktree or without. One in History keeps it.
pub(crate) fn take_out(
    scope: Scope,
    set: &Workset,
    repo: String,
    window: &mut Window,
    cx: &mut App,
) {
    let (id, name) = (set.id.clone(), set.name.clone());
    let out = set.archived.is_none().then(|| Out {
        scope: scope.clone(),
        id: id.clone(),
        name: name.clone(),
        repo: repo.clone(),
    });
    let only = Some(repo);
    let place = Place::Mission { id, name, only };
    open(vec![(scope, place)], vec![], out, window, cx);
}

fn open(
    places: Vec<(Scope, Place)>,
    skipped: Vec<String>,
    out: Option<Out>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| {
        let mut tasks = HashMap::new();
        for (scope, place) in &places {
            if matches!(place, Place::Folder { .. }) {
                tasks
                    .entry(scope.id().clone())
                    .or_insert_with(|| Interest::view(tasks::get(cx, scope.clone()), cx));
            }
        }
        let mut this = Removal {
            trees: vec![],
            skipped,
            reading: None,
            error: None,
            out,
            at: None,
            busy: false,
            stop: false,
            tasks,
            _activity: cx.observe(&Activity::global(cx), |this: &mut Removal, _, cx| {
                this.cancel(cx);
                cx.notify();
            }),
        };
        this.read(places, cx);
        this
    });
    window::float(SHEET, view, window, cx);
}

/// What is there now, and what would be lost with it.
async fn look(scope: &Scope, place: &Place, cx: &mut AsyncApp) -> error::Result<Vec<Tree>> {
    let tree = |place, (repo, path): (String, String), member, lost| Tree {
        scope: scope.clone(),
        place,
        repo,
        path,
        member,
        lost,
        ticked: true,
        error: None,
        gone: false,
    };
    match place {
        Place::Mission { id, name, only } => {
            let rows = cx.update(|cx| scope.inspect_worktrees(cx, id.clone()));
            let rows = rows.await?.into_iter();
            let rows = rows.filter(|(m, _)| only.as_ref().is_none_or(|repo| *repo == m.repo));
            let rows = rows.map(|(member, lost)| {
                let (id, name) = (id.clone(), name.clone());
                let only = Some(member.repo.clone());
                let at = (member.repo.clone(), member.path.clone());
                let gone = member.state.is_gone() && lost.is_err();
                let place = Place::Mission { id, name, only };
                Tree {
                    gone,
                    ..tree(place, at, Some(member), Some(lost))
                }
            });
            Ok(rows.collect())
        }
        Place::Folder { repo, path } => {
            let at = (repo.clone(), path.clone());
            let lost = cx.update(|cx| scope.inspect_worktree(cx, repo.clone(), path.clone()));
            let lost = lost.await.map_err(|e| e.to_string()).transpose();
            Ok(vec![tree(place.clone(), at, None, lost)])
        }
    }
}

/// Removes the worktree of a mission as it was when it was looked at. An error says why it stays.
pub(crate) fn remove_member(
    (scope, id): (&Scope, String),
    member: Member,
    (force, drop_member): (bool, bool),
    tag: String,
    cx: &mut App,
) -> Task<Result<(), String>> {
    let repo = member.repo.clone();
    let run = RunWorkset::Change {
        id,
        repos: vec![repo.clone()],
        action: Change::Remove {
            force,
            drop_member,
            expected: vec![member],
        },
    };
    let done = scope.run_workset(cx, tag, run);
    cx.spawn(async move |cx| {
        let done = done.await.map_err(|e| e.to_string())?;
        for branch in &done.kept {
            let words = stays("A task", branch);
            cx.update(|cx| kernel::activity::say(words, false, cx));
        }
        let left = done.set.members.into_iter().find(|m| m.repo == repo);
        match done.error.or(left.and_then(|m| m.error)) {
            Some(why) => Err(why),
            None if done.stopped => Err("Stopped.".into()),
            None => Ok(()),
        }
    })
}

impl Removal {
    fn read(&mut self, places: Vec<(Scope, Place)>, cx: &mut Context<Self>) {
        self.reading = Some(cx.spawn(async move |this, cx| {
            for (scope, place) in places {
                let found = look(&scope, &place, cx).await;
                let on = this.update(cx, |this, cx| {
                    match found {
                        Ok(trees) => this.trees.extend(trees),
                        Err(e) => this.error = Some(e.to_string()),
                    }
                    cx.notify();
                });
                if on.is_err() {
                    return;
                }
            }
            _ = this.update(cx, |this, cx| {
                this.reading = None;
                cx.notify();
            });
        }));
    }

    fn picked(&self) -> Vec<usize> {
        let trees = self.trees.iter().enumerate();
        let picked = trees.filter(|(_, tree)| tree.ticked && tree.clean());
        picked.map(|(at, _)| at).collect()
    }

    /// Removes those that are ticked, or the `forced` one with all that is in it.
    fn go(&mut self, forced: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let force = forced.is_some();
        let picked = forced.map_or_else(|| self.picked(), |at| vec![at]);
        if self.busy || self.reading.is_some() || picked.is_empty() {
            return;
        }
        (self.busy, self.stop) = (true, false);
        if self.out.is_some() {
            self.error = None;
        }
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let mut removed = 0;
            for at in &picked {
                let start = this.update(cx, |this, cx| {
                    let going = (!this.stop).then(|| this.remove(*at, force, cx));
                    let tree = &this.trees[*at];
                    going.map(|going| (going, tree.scope.clone(), tree.place.clone()))
                });
                let Ok(Some((going, scope, place))) = start else {
                    break;
                };
                let went = going.await;
                removed += usize::from(went.is_ok());
                let now = match &went {
                    Ok(()) => None,
                    Err(_) => look(&scope, &place, cx).await.ok(),
                };
                _ = this.update_in(cx, |this, window, cx| {
                    let tree = &mut this.trees[*at];
                    let close = cx.try_global::<Closer>().map(|c| c.0);
                    if let Some(close) = close.filter(|_| went.is_ok() && scope.id().is_local()) {
                        close(&[&tree.path], window, cx);
                    }
                    if let Some(now) = now.and_then(|mut trees| trees.pop()) {
                        *tree = now;
                    }
                    tree.gone |= went.is_ok();
                    tree.error = None;
                    cx.notify();
                });
                if let Err(why) = went {
                    crate::tell(&this, cx, why, |this, why, cx| {
                        this.trees[*at].error = Some(why.to_owned());
                        cx.notify();
                        window::in_sight(cx.entity_id(), cx)
                    });
                }
            }
            let all = removed == picked.len();
            _ = this.update_in(cx, |this, window, cx| this.done(removed, all, window, cx));
        })
        .detach();
        cx.notify();
    }

    fn remove(
        &mut self,
        at: usize,
        force: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let tag = random();
        self.at = Some((at, tag.clone()));
        cx.notify();
        let tree = &self.trees[at];
        let (scope, path) = (&tree.scope, tree.path.clone());
        // A host answers for its own.
        let here = scope.id().is_local();
        if let Some(why) = workset::blocker_in(scope.id(), &path, cx).filter(|_| here) {
            return Task::ready(Err(format!("Still at work: {why}")));
        }
        if let (Place::Mission { id, .. }, Some(member)) = (&tree.place, &tree.member) {
            let how = (force, self.out.is_some());
            return remove_member((scope, id.clone()), member.clone(), how, tag, cx);
        }
        let done = scope.edit_worktree(cx, tree.repo.clone(), WorktreeEdit::Remove { path, force });
        cx.spawn(async move |_, _| match done.await {
            WriteOutcome::Confirmed(_) => Ok(()),
            WriteOutcome::Refused(e) => Err(e.to_string()),
            WriteOutcome::Unknown => {
                Err("The machine did not say whether it is gone. Look before you try again.".into())
            }
        })
    }

    fn done(&mut self, removed: usize, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        (self.busy, self.at) = (false, None);
        if removed > 0 {
            let branches = match removed {
                1 => "Its branch stays",
                _ => "Their branches stay",
            };
            let trees = count(removed, "worktree", "worktrees");
            activity::say(format!("Removed {trees}. {branches}."), false, cx);
        }
        if all
            && self.reading.is_none()
            && self.error.is_none()
            && !self.trees.iter().any(Tree::stays)
        {
            window::sink_it(cx.entity_id(), window, cx);
        }
        cx.notify();
    }

    /// Takes the repository out of the mission and leaves its worktree.
    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(out) = self.out.as_ref().filter(|_| !self.busy) else {
            return;
        };
        let there = (self.trees.first()).filter(|tree| tree.scope.id().is_local() && !tree.gone);
        if let Some(why) = there.and_then(|t| workset::blocker_in(t.scope.id(), &t.path, cx)) {
            self.error = Some(format!("Still at work: {why}"));
            return cx.notify();
        }
        let (id, repo) = (out.id.clone(), out.repo.clone());
        let done = out.scope.edit_session(cx, EditSession::Drop { id, repo });
        (self.busy, self.error) = (true, None);
        crate::spawn_entity_in(window, cx, async move |this, cx| match done.await {
            Ok(_) => {
                _ = this.update_in(cx, |_, w, cx| window::sink_it(cx.entity_id(), w, cx));
            }
            Err(e) => crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                (this.busy, this.error) = (false, Some(why.to_owned()));
                cx.notify();
                window::in_sight(cx.entity_id(), cx)
            }),
        })
        .detach();
        cx.notify();
    }

    fn op<'a>(&self, cx: &'a App) -> Option<&'a Op> {
        let (at, tag) = self.at.as_ref()?;
        let tree = &self.trees[*at];
        let own = |op: &&Op| match &op.tag {
            Some(of) => of == tag,
            None => op.label == REMOVE && op.repo == tree.repo,
        };
        Activity::global(cx)
            .read(cx)
            .ops_in(tree.scope.id())
            .find(own)
    }

    fn cancel(&mut self, cx: &App) {
        if self.stop
            && let Some(op) = self.op(cx)
            && let Some((at, _)) = &self.at
        {
            Activity::cancel_in(&self.trees[*at].scope, op.id, cx);
            self.at = None;
        }
    }

    /// Stops what goes on, or closes.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            self.stop = true;
            self.cancel(cx);
        } else {
            window::sink(window, cx);
        }
        cx.notify();
    }
}
