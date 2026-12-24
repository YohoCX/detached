//! What a mission is at right now, shared by the menu, Today and readiness checks.

use std::collections::HashSet;

use detached_core::processes::gate::Status;
use detached_core::sessions::acceptance::Merge;
use detached_core::sessions::tasks::State as TaskState;
use detached_core::sessions::{MAIN, Member, MemberState, Workset};
use gpui_kit::App;
use kernel::council::owner::{council_mission, fix_mission};
use kernel::council::{fixes, live};
use kernel::repo::Repo;
use kernel::session::plan_loop::{self, StepState};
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

/// All of it is in the main branches of this machine, which the remote's may not have yet, or a
/// check has failed.
fn landed_or_failed(set: &Workset, cx: &App) -> bool {
    let rows = kernel::workset::acceptance::loaded_preview(cx, set);
    rows.is_some_and(|rows| {
        rows.iter()
            .all(|row| matches!(row.merge, Ok(Merge::AlreadyMerged | Merge::NoCommits)))
            || rows
                .iter()
                .any(|row| matches!(row.gate, Ok(Status::Failed(_))))
    })
}

/// All that goes on in a mission.
#[derive(Default)]
struct Work {
    asks: usize,
    fixes_ready: usize,
    /// Of Councils that the person started.
    findings: usize,
    councils_paused: usize,
    plans_paused: usize,
    tasks_waiting: usize,
    chats_failed: usize,
    /// How many have reported, of how many.
    councils: Vec<(usize, usize)>,
    fixes: usize,
    plans: usize,
    agents: usize,
    tasks: usize,
    pipelines: usize,
    /// Plans that go on by themselves once a limit is over.
    plans_asleep: usize,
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
            _ if self.plans_paused > 0 => "Plan paused".into(),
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
            _ if self.plans > 0 => "Plan".into(),
            _ if self.agents > 0 => count(self.agents, "agent", "agents"),
            _ if self.tasks > 0 => count(self.tasks, "task", "tasks"),
            _ if self.pipelines > 0 => "Pipeline".into(),
            _ if self.plans_asleep > 0 => "Waits for a limit".into(),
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
    for plan in plan_loop::plans(scope, cx).filter(|p| p.workset == id) {
        match plan.state {
            StepState::Paused(_) => work.plans_paused += 1,
            StepState::Sleeping(_) => work.plans_asleep += 1,
            StepState::Settled(_) => {}
            _ => work.plans += 1,
        }
    }
    let mut chats = HashSet::new();
    for chat in kernel::chat::all(scope, cx) {
        let chat = chat.read(cx);
        if !chat.owned_by(&scope.workspace, id) {
            continue;
        }
        let run = chat.current().map(|s| s.read(cx));
        match chat.state(cx) {
            chat::State::Failed => work.chats_failed += 1,
            chat::State::Waiting => {}
            // A message it has not read yet wakes it.
            at if at == chat::State::Working || run.is_some_and(|s| !s.quiet()) => {
                work.agents += 1;
                chats.extend(run.map(|s| s.entry_id()));
            }
            _ => {}
        }
    }
    let workers = kernel::inbox::workers(scope, cx).filter(|s| {
        let s = s.read(cx);
        s.workspace() == scope
            && (s.who.workset.as_ref()).is_some_and(|(_, session)| session == id)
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
            && status.is_none_or(|s| s.in_progress.is_none() && s.changes.is_empty())
            && pipeline::of(&m.path, cx) == Pipe::Calm
    };
    set.visible()
        && !set.worktrees_gone()
        && set.members.iter().all(calm)
        && has_commits_ahead(set, cx)
        && !landed_or_failed(set, cx)
}

/// What `id` is at in the current workspace, in order: waiting, failed, working, ready, quiet.
pub(crate) fn mission_state(set: Option<&Workset>, id: &str, cx: &App) -> MissionState {
    work(set, id, cx).state(|| set.is_some_and(|set| finished(set, cx)))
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
            ("a plan runs", at!(plans: 1, agents: 1), works("Plan")),
            (
                "a plan is paused",
                at!(plans_paused: 1),
                waits("Plan paused"),
            ),
            (
                "a plan sleeps",
                at!(plans_asleep: 1),
                works("Waits for a limit"),
            ),
            (
                "a plan sleeps, the lead runs",
                at!(plans_asleep: 1, agents: 1),
                works("1 agent"),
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
}
