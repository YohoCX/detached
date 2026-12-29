//! What a mission is at right now, shared by the menu, Home and readiness checks.

use std::collections::{HashMap, HashSet};

use detached_core::processes::gate::Status;
use detached_core::sessions::acceptance::{Merge, Row};
use detached_core::sessions::tasks::State as TaskState;
use detached_core::sessions::{MAIN, Member, MemberState, Workset};
use gpui_kit::{App, Entity, Global};
use kernel::calls::ScopeId;
use kernel::council::owner::{council_mission, fix_mission};
use kernel::council::{fixes, live};
use kernel::repo::Repo;
use kernel::waiting::{Kind, waits_in};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::fmt::count;

use super::pipeline::{self, Pipe};
use crate::chat;
use crate::council::{council_active, council_paused, council_progress};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MissionState {
    Waiting(String),
    Failed(String),
    Working(String),
    Ready,
    Quiet,
}

impl MissionState {
    pub(crate) fn signal(&self) -> Tone {
        match self {
            Self::Waiting(_) => Tone::Waits,
            Self::Failed(_) => Tone::Bad,
            Self::Working(_) => Tone::Runs,
            Self::Ready => Tone::Good,
            Self::Quiet => Tone::Dim,
        }
    }

    pub(crate) fn words(&self) -> Option<String> {
        match self {
            Self::Waiting(s) | Self::Failed(s) | Self::Working(s) => Some(s.clone()),
            Self::Ready | Self::Quiet => None,
        }
    }
}

pub(crate) fn has_commits_ahead(set: &Workset, cx: &App) -> bool {
    set.members
        .iter()
        .any(|m| m.state.usable() && kernel::workset::has_commits_ahead(cx, m))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Preview {
    Unknown,
    Ready,
    NotReady,
}

type Stamp = Vec<(String, String, String, Option<String>)>;

/// Last acceptance verdict per mission, keyed by its members' checkout and main heads.
#[derive(Default)]
struct Previews(HashMap<(ScopeId, String), (Stamp, Preview)>);

impl Global for Previews {}

pub(super) fn verdict_of(rows: &[Row]) -> Preview {
    let landed = !rows.is_empty()
        && rows
            .iter()
            .all(|row| matches!(row.merge, Ok(Merge::AlreadyMerged | Merge::NoCommits)));
    let failed = rows
        .iter()
        .any(|row| matches!(row.gate, Ok(Status::Failed(_))));
    if rows.is_empty() || landed || failed {
        Preview::NotReady
    } else {
        Preview::Ready
    }
}

fn stamp(set: &Workset, cx: &App) -> Option<Stamp> {
    set.members
        .iter()
        .filter(|m| m.state.usable())
        .map(|m| {
            let head = Repo::get(cx, &m.path)?.status()?.head.clone()?;
            let main = Repo::get(cx, &m.repo)
                .and_then(Repo::status)
                .and_then(|s| s.head.clone());
            Some((m.repo.clone(), m.path.clone(), head, main))
        })
        .collect()
}

/// Keeps the last acceptance verdict of `set` for its current heads; whether that is news.
pub(super) fn keep_preview(set: &Workset, at: Preview, cx: &mut App) -> bool {
    let Some(stamp) = stamp(set, cx) else {
        return false;
    };
    let key = (Workspace::get(cx).scope().id().clone(), set.id.clone());
    let new = (stamp, at);
    cx.default_global::<Previews>()
        .0
        .insert(key, new.clone())
        .as_ref()
        != Some(&new)
}

fn preview(set: &Workset, cx: &App) -> Preview {
    if let Some(rows) = kernel::workset::acceptance::loaded_preview(cx, set) {
        return verdict_of(rows);
    }
    let Some(stamp) = stamp(set, cx) else {
        return Preview::Unknown;
    };
    let key = (Workspace::get(cx).scope().id().clone(), set.id.clone());
    cx.try_global::<Previews>()
        .and_then(|seen| seen.0.get(&key))
        .filter(|(at, _)| *at == stamp)
        .map_or(Preview::Unknown, |(_, verdict)| *verdict)
}

/// All that goes on in a mission.
#[derive(Default)]
struct Work {
    asks: usize,
    fixes_ready: usize,
    /// Of Councils that the person started.
    findings: usize,
    councils_paused: usize,
    tasks_waiting: usize,
    chats_failed: usize,
    /// How many have reported, of how many.
    councils: Vec<(usize, usize)>,
    fixes: usize,
    agents: usize,
    tasks: usize,
    pipelines: usize,
    /// Tasks that are to be done and do not run.
    tasks_left: usize,
}

impl Work {
    /// `finished`: its commits wait to be shipped.
    fn state(&self, finished: impl FnOnce() -> bool) -> MissionState {
        if let Some(words) = self.waits() {
            MissionState::Waiting(words)
        } else if self.chats_failed > 0 {
            MissionState::Failed("Chat failed".into())
        } else if let Some(words) = self.runs() {
            MissionState::Working(words)
        } else if self.tasks_left == 0 && finished() {
            MissionState::Ready
        } else {
            MissionState::Quiet
        }
    }

    /// What the person can answer now.
    fn waits(&self) -> Option<String> {
        Some(match () {
            _ if self.asks > 0 => count(self.asks, "ask", "asks"),
            _ if self.fixes_ready > 0 => "Fix ready".into(),
            _ if self.findings > 0 => {
                format!("Council: {}", count(self.findings, "finding", "findings"))
            }
            _ if self.councils_paused > 0 => "Council paused".into(),
            _ if self.tasks_waiting > 0 => {
                count(self.tasks_waiting, "task waits", "tasks wait") + " for you"
            }
            _ => return None,
        })
    }

    fn runs(&self) -> Option<String> {
        Some(match (&*self.councils, self.fixes) {
            ([(_, 0)], _) => "Council".into(),
            ([(done, all)], _) => format!("Council {done} of {all}"),
            ([_, ..], _) => format!("{} Councils", self.councils.len()),
            ([], 1) => "Fix".into(),
            ([], n) if n > 0 => format!("{n} fixes"),
            _ if self.agents > 0 => count(self.agents, "agent", "agents"),
            _ if self.tasks > 0 => count(self.tasks, "task", "tasks"),
            _ if self.pipelines > 0 => "Pipeline".into(),
            _ => return None,
        })
    }
}

fn work(set: Option<&Workset>, id: &str, cx: &App) -> Work {
    let w = Workspace::get(cx);
    let scope = w.scope().id();
    let mut work = Work::default();
    let runs = |m: &&Member| m.state.usable() && matches!(pipeline::of(&m.path, cx), Pipe::Runs(_));
    work.pipelines = set.map_or(0, |set| set.members.iter().filter(runs).count());
    for entry in waits_in(&scope.workspace, id, cx) {
        match entry.kind {
            Kind::Ask { .. } => work.asks += 1,
            Kind::Fix { .. } => work.fixes_ready += 1,
            Kind::Council { count, .. } => work.findings += count,
        }
    }
    for run in live::all_in(scope, cx) {
        let c = run.read(cx);
        if council_mission(scope, c, cx).0 != id {
            continue;
        }
        if council_paused(c) {
            work.councils_paused += 1;
        } else if council_active(c) {
            work.councils.push(council_progress(c));
        }
    }
    let mut chats = HashSet::new();
    for chat in kernel::chat::all(scope, cx) {
        let chat = chat.read(cx);
        if !chat.owned_by(&scope.workspace, id) {
            continue;
        }
        let run = chat.current().map(|s| s.read(cx));
        chats.extend(run.map(|s| s.entry_id()));
        match chat.state(cx) {
            chat::State::Failed => work.chats_failed += 1,
            chat::State::Waiting => {}
            // A message it has not read yet wakes it.
            at if at == chat::State::Working || run.is_some_and(|s| !s.quiet()) => {
                work.agents += 1;
            }
            _ => {}
        }
    }
    let workers = kernel::inbox::workers(scope, cx).filter(|s| {
        let s = s.read(cx);
        s.workspace() == scope
            && s.who
                .workset
                .as_ref()
                .map_or(MAIN, |(_, session)| session.as_str())
                == id
            && s.busy()
            && !chats.contains(s.entry_id())
    });
    work.agents += workers.count();
    let fixes = fixes::all_in(scope, cx).map(|fix| fix.read(cx));
    work.fixes = fixes
        .filter(|f| f.phase.active() && fix_mission(scope, f, cx).0 == id)
        .count();
    let tasks = kernel::workset::tasks::loaded(cx, scope, id);
    for task in tasks.into_iter().flat_map(|list| &list.tasks) {
        match task.state {
            TaskState::Now => work.tasks += 1,
            TaskState::Waiting => work.tasks_waiting += 1,
            TaskState::Next | TaskState::Stuck => work.tasks_left += 1,
            TaskState::Later | TaskState::Done => {}
        }
    }
    work
}

/// Its work is committed, whole and not shipped yet.
fn finished(set: &Workset, cx: &App) -> bool {
    let calm = |m: &Member| {
        let status = Repo::get(cx, &m.path).and_then(Repo::status);
        m.state == MemberState::Ready
            && status.is_some_and(|s| s.in_progress.is_none() && s.changes.is_empty())
            && matches!(pipeline::of(&m.path, cx), Pipe::Calm | Pipe::Unknown)
    };
    set.visible()
        && !set.worktrees_gone()
        && set.members.iter().all(calm)
        && has_commits_ahead(set, cx)
        && preview(set, cx) == Preview::Ready
}

/// What a loose chat on MAIN is at, including pending wakes, its workers and its Councils.
pub(crate) fn chat_state(live: Option<&Entity<chat::Chat>>, key: &str, cx: &App) -> MissionState {
    let scope = Workspace::get(cx).scope().id();
    let mut work = Work::default();
    let mut own = None;
    if let Some(chat) = live {
        let c = chat.read(cx);
        let run = c.current().map(|s| s.read(cx));
        own = run.map(|s| s.entry_id());
        match c.state(cx) {
            chat::State::Waiting => work.asks += 1,
            chat::State::Failed => work.chats_failed += 1,
            at if at == chat::State::Working || run.is_some_and(|s| !s.quiet()) => {
                work.agents += 1;
            }
            _ => {}
        }
    }
    let messages = kernel::inbox::Messages::in_scope(scope, cx);
    for worker in kernel::inbox::workers(scope, cx) {
        let s = worker.read(cx);
        if s.workspace() != scope || own == Some(s.entry_id()) {
            continue;
        }
        let wid = s.id.as_deref().unwrap_or(s.entry_id());
        let mine = messages
            .and_then(|m| m.saved.dispatches.get(wid))
            .is_some_and(|d| d.conductor == key);
        if !mine {
            continue;
        }
        if s.is_waiting() {
            work.asks += 1;
        } else if s.busy() {
            work.agents += 1;
        }
    }
    for run in live::all_in(scope, cx) {
        let c = run.read(cx);
        if !c.askers.iter().any(|a| a == key) {
            continue;
        }
        if council_paused(c) {
            work.councils_paused += 1;
        } else if council_active(c) {
            work.councils.push(council_progress(c));
        }
    }
    work.state(|| false)
}

/// Non-chat work on MAIN (tasks, Councils, fixes, or unowned workers) not already shown on a
/// loose chat row in the menu.
pub(crate) fn main_extra_state(chats: &[chat::SessionChat], cx: &App) -> MissionState {
    let scope = Workspace::get(cx).scope().id();
    let keys: HashSet<String> = chats.iter().map(|c| c.key(cx)).collect();
    let entries: HashSet<&str> = chats
        .iter()
        .filter_map(|c| Some(c.tab.chat.as_ref()?.read(cx).current()?.read(cx).entry_id()))
        .collect();
    let messages = kernel::inbox::Messages::in_scope(scope, cx);
    let owned_worker = |id: &str| {
        messages
            .and_then(|m| m.saved.dispatches.get(id))
            .is_some_and(|d| keys.contains(&d.conductor))
    };
    let mut work = Work::default();
    for entry in waits_in(&scope.workspace, MAIN, cx) {
        match &entry.kind {
            Kind::Ask { session, .. } => {
                let shown = session.upgrade().is_some_and(|s| {
                    let s = s.read(cx);
                    entries.contains(s.entry_id())
                        || owned_worker(s.id.as_deref().unwrap_or(s.entry_id()))
                });
                if !shown {
                    work.asks += 1;
                }
            }
            Kind::Fix { .. } => work.fixes_ready += 1,
            Kind::Council { count, .. } => work.findings += *count,
        }
    }
    for run in live::all_in(scope, cx) {
        let c = run.read(cx);
        if council_mission(scope, c, cx).0 != MAIN || c.askers.iter().any(|a| keys.contains(a)) {
            continue;
        }
        if council_paused(c) {
            work.councils_paused += 1;
        } else if council_active(c) {
            work.councils.push(council_progress(c));
        }
    }
    for s in kernel::inbox::workers(scope, cx) {
        let s = s.read(cx);
        let wid = s.id.as_deref().unwrap_or(s.entry_id());
        if s.workspace() == scope
            && s.who.workset.as_ref().map_or(MAIN, |(_, id)| id.as_str()) == MAIN
            && s.busy()
            && !entries.contains(s.entry_id())
            && !owned_worker(wid)
        {
            work.agents += 1;
        }
    }
    let fixes = fixes::all_in(scope, cx).map(|fix| fix.read(cx));
    work.fixes = fixes
        .filter(|f| f.phase.active() && fix_mission(scope, f, cx).0 == MAIN)
        .count();
    let tasks = kernel::workset::tasks::loaded(cx, scope, MAIN);
    for task in tasks.into_iter().flat_map(|list| &list.tasks) {
        match task.state {
            TaskState::Now => work.tasks += 1,
            TaskState::Waiting => work.tasks_waiting += 1,
            TaskState::Next | TaskState::Stuck => work.tasks_left += 1,
            TaskState::Later | TaskState::Done => {}
        }
    }
    work.state(|| false)
}

/// What `id` is at in the current workspace, in order: waiting, failed, working, ready, quiet.
pub(crate) fn mission_state(set: Option<&Workset>, id: &str, cx: &App) -> MissionState {
    work(set, id, cx).state(|| set.is_some_and(|set| finished(set, cx)))
}

/// Whether an agent of the mission works or waits for an answer in the middle of it.
pub(super) fn agents_work(set: Option<&Workset>, id: &str, cx: &App) -> bool {
    let work = work(set, id, cx);
    work.asks + work.agents + work.tasks + work.fixes + work.councils.len() > 0
}

/// Its work is committed and nothing of it runs, waits or is broken.
pub(crate) fn is_ready(set: &Workset, cx: &App) -> bool {
    mission_state(Some(set), &set.id, cx) == MissionState::Ready
}

/// Working and waiting missions in the current workspace.
pub(super) fn workspace_activity(cx: &App) -> (usize, usize) {
    let w = Workspace::get(cx);
    let (mut working, mut waits) = (0, 0);
    let missions = w
        .sessions()
        .iter()
        .filter(|s| s.visible())
        .map(|s| (Some(s), s.id.as_str()))
        .chain(std::iter::once((None, MAIN)));
    for (set, id) in missions {
        match mission_state(set, id, cx) {
            MissionState::Waiting(_) | MissionState::Failed(_) => waits += 1,
            MissionState::Working(_) => working += 1,
            MissionState::Ready | MissionState::Quiet => {}
        }
    }
    (working, waits)
}

#[cfg(test)]
mod tests {
    use super::{MissionState, Work};

    /// Every mission here has commits to ship, so that `ready` shows where nothing else holds.
    #[test]
    fn a_mission_says_what_the_person_can_do_then_what_runs() {
        let waits = |s: &str| MissionState::Waiting(s.into());
        let works = |s: &str| MissionState::Working(s.into());
        let failed = || MissionState::Failed("Chat failed".into());
        let ready = || MissionState::Ready;
        let quiet = || MissionState::Quiet;
        macro_rules! at {
            ($($field:ident: $value:expr),*) => { Work { $($field: $value,)* ..Work::default() } };
        }
        let table = [
            ("the lead ended, all merged", at!(), ready()),
            (
                "the lead or a worker runs",
                at!(agents: 1),
                works("1 agent"),
            ),
            (
                "the lead and a worker run",
                at!(agents: 2),
                works("2 agents"),
            ),
            ("the lead or a worker asks", at!(asks: 1), waits("1 ask")),
            (
                "a worker asks, the lead runs",
                at!(asks: 1, agents: 1),
                waits("1 ask"),
            ),
            (
                "the lead asks, a Council runs",
                at!(asks: 2, councils: vec![(1, 2)]),
                waits("2 asks"),
            ),
            ("the lead failed", at!(chats_failed: 1), failed()),
            (
                "the lead failed, a worker runs",
                at!(chats_failed: 1, agents: 1),
                failed(),
            ),
            (
                "the lead failed, a worker asks",
                at!(chats_failed: 1, asks: 1),
                waits("1 ask"),
            ),
            ("a task runs", at!(tasks: 1), works("1 task")),
            (
                "a task runs with its worker",
                at!(tasks: 1, agents: 1),
                works("1 agent"),
            ),
            (
                "a task waits",
                at!(tasks_waiting: 1),
                waits("1 task waits for you"),
            ),
            (
                "a task waits, another runs",
                at!(tasks_waiting: 2, tasks: 1),
                waits("2 tasks wait for you"),
            ),
            ("a task is stuck or comes next", at!(tasks_left: 1), quiet()),
            (
                "a task is stuck, the lead takes it",
                at!(tasks_left: 1, agents: 1),
                works("1 agent"),
            ),
            (
                "a Council prepares",
                at!(councils: vec![(0, 0)]),
                works("Council"),
            ),
            (
                "a Council runs",
                at!(councils: vec![(1, 2)]),
                works("Council 1 of 2"),
            ),
            (
                "Councils run",
                at!(councils: vec![(1, 2), (0, 2)]),
                works("2 Councils"),
            ),
            (
                "a Council is paused",
                at!(councils_paused: 1),
                waits("Council paused"),
            ),
            ("a fix runs", at!(fixes: 1), works("Fix")),
            ("fixes run", at!(fixes: 2, agents: 1), works("2 fixes")),
            (
                "a fix can be taken",
                at!(fixes_ready: 1),
                waits("Fix ready"),
            ),
            ("an MR pipeline runs", at!(pipelines: 1), works("Pipeline")),
            (
                "an MR pipeline runs while an agent works",
                at!(pipelines: 1, agents: 1),
                works("1 agent"),
            ),
            (
                "an MR pipeline runs while an ask waits",
                at!(pipelines: 1, asks: 1),
                waits("1 ask"),
            ),
        ];
        for (name, work, want) in table {
            assert_eq!(work.state(|| true), want, "{name}");
            let shipped = if want == ready() { quiet() } else { want };
            assert_eq!(
                work.state(|| false),
                shipped,
                "{name}, with nothing to ship"
            );
        }
    }

    #[test]
    fn verdict_of_distinguishes_ready_from_failed_and_already_landed() {
        use detached_core::processes::Unusable;
        use detached_core::processes::gate::Status;
        use detached_core::sessions::ComparisonBase;
        use detached_core::sessions::acceptance::{Commit, Merge};

        let row = |merge: Merge, gate: Result<Status, Unusable>| super::Row {
            repo: "/r/api".into(),
            checkout: "/w/api".into(),
            base: ComparisonBase::Unavailable(String::new()),
            commit: Ok(Commit {
                branch: "retry".into(),
                sha: "abc".into(),
                ahead: Ok(1),
                clean: true,
            }),
            gate,
            gate_log: None,
            target: Ok("main".into()),
            behind: None,
            merge: Ok(merge),
            staged: Ok(None),
            merged: false,
            loose: false,
            barred: None,
        };
        let forward = || Merge::FastForward {
            head: "abc".into(),
            tree: None,
        };
        let ready = || row(forward(), Ok(Status::Passed));
        assert_eq!(super::verdict_of(&[]), super::Preview::NotReady);
        assert_eq!(super::verdict_of(&[ready()]), super::Preview::Ready);
        assert_eq!(
            super::verdict_of(&[row(forward(), Err(Unusable::NotAccepted))]),
            super::Preview::Ready
        );
        assert_eq!(
            super::verdict_of(&[row(forward(), Ok(Status::Failed("lint".into())))]),
            super::Preview::NotReady
        );
        assert_eq!(
            super::verdict_of(&[row(Merge::AlreadyMerged, Ok(Status::Passed))]),
            super::Preview::NotReady
        );
        assert_eq!(
            super::verdict_of(&[row(Merge::AlreadyMerged, Ok(Status::Passed)), ready()]),
            super::Preview::Ready
        );
    }

    #[gpui_kit::test]
    fn unheld_preview_requires_known_ready_and_keeps_last_verdict_while_running(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use std::sync::Arc;

        use detached_core::git::testutil::Sandbox;
        use detached_core::{api, sessions};

        cx.executor().allow_parking();
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let (ws, _) = api::add_folder_in(&sb.state, None, repo.display().to_string()).unwrap();
        let tree = sb.path("retry");
        let checkout = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "retry", &checkout]);
        sb.commit(&tree, "work.txt", "done\n", "Work");
        let set =
            sessions::adopt(&sb.state, &ws, "Retry", std::slice::from_ref(&checkout)).unwrap();
        let clean = api::repo_status(&sb.state, &checkout).unwrap();
        let main_status = api::repo_status(&sb.state, &repo.display().to_string()).unwrap();
        let compared = api::compare_session_base(&sb.state, &set.members[0]).unwrap();

        cx.update(|cx| {
            kernel::init(Arc::new(sb.state), cx);
            let scope = kernel::calls::Scope::remote("host".into(), ws, std::future::pending);
            let w = kernel::workspace::Workspace::global(cx);
            let mut work = detached_core::types::RepoInfo::at(&checkout);
            work.name = "api".into();
            work.worktree_of = Some(repo.display().to_string());
            let mut base = detached_core::types::RepoInfo::at(&repo.display().to_string());
            base.name = "api".into();
            let listed = vec![base, work];
            w.update(cx, |w, cx| {
                w.open_scope(scope.clone(), cx);
                w.project(
                    scope.clone(),
                    listed,
                    Default::default(),
                    vec![set.clone()],
                    cx,
                );
                w.project_status(scope.id(), &checkout, Ok(clean.clone()), cx);
                w.project_status(scope.id(), &repo.display().to_string(), Ok(main_status), cx);
            });
            let session_base = kernel::workset::compare_base(cx, &set.members[0]);
            session_base.update(cx, |r, _| r.value = Some(compared));
            assert!(super::has_commits_ahead(&set, cx));
            // Without any preview loaded or kept, the mission is Quiet, not Ready.
            assert_eq!(
                super::mission_state(Some(&set), &set.id, cx),
                MissionState::Quiet
            );

            // A failed or landed verdict stays NotReady when preview is unheld or while a run goes on.
            assert!(super::keep_preview(&set, super::Preview::NotReady, cx));
            assert_eq!(
                super::mission_state(Some(&set), &set.id, cx),
                MissionState::Quiet
            );
            let run = kernel::workset::acceptance::run(cx, scope.id(), &set.id);
            run.update(cx, |r, _| r.running = true);
            assert_eq!(
                super::mission_state(Some(&set), &set.id, cx),
                MissionState::Quiet
            );

            // A known Ready verdict holds across unheld preview and while a merge runs.
            assert!(super::keep_preview(&set, super::Preview::Ready, cx));
            assert_eq!(
                super::mission_state(Some(&set), &set.id, cx),
                MissionState::Ready
            );
            run.update(cx, |r, _| r.running = false);
            assert_eq!(
                super::mission_state(Some(&set), &set.id, cx),
                MissionState::Ready
            );

            // Moving HEAD invalidates the kept Ready verdict until a new preview is read.
            let mut moved = clean;
            moved.head = Some("new-commit-sha".into());
            w.update(cx, |w, cx| {
                w.project_status(scope.id(), &checkout, Ok(moved), cx);
            });
            assert_eq!(
                super::mission_state(Some(&set), &set.id, cx),
                MissionState::Quiet
            );
        });
    }
}
