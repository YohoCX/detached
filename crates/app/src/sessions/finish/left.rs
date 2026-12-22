//! What is left of a mission when it is finished, and what happens to each thing.

use detached_core::sessions::acceptance::{Merge, Row};
use detached_core::sessions::finish::{Job, Target};
use detached_core::sessions::{Member, Workset};
use detached_core::types::{MergeRequest, MrState, RepoStatus};
use gpui_kit::{App, Context, SharedString};
use kernel::calls::Scope;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kernel::{forge as kforge, workset::acceptance};
use kit::basis::Icon;

use super::{Sheet, plan};
use crate::forge;

pub(super) struct Left {
    pub icon: Icon,
    pub repo: Option<String>,
    pub what: SharedString,
    pub then: &'static str,
}

struct Checkout {
    member: Member,
    mr: Option<Interest<Option<MergeRequest>>>,
}

/// The checkouts of the missions and how their work stands.
#[derive(Default)]
pub(super) struct Stock {
    checkouts: Vec<Checkout>,
    rows: Vec<Interest<Vec<Row>>>,
}

fn landed(sheet: &mut Sheet, cx: &mut Context<Sheet>) {
    sheet.landed(cx);
}

fn status<'a>(scope: &Scope, path: &str, cx: &'a App) -> Option<&'a RepoStatus> {
    Repo::get_in(cx, scope.id(), path)?.status()
}

impl Stock {
    pub fn new(scope: &Scope, sets: &[Workset], cx: &mut Context<Sheet>) -> Self {
        let mut stock = Self::default();
        for set in sets.iter().filter(|set| !set.members.is_empty()) {
            let rows = acceptance::preview(cx, scope.clone(), set);
            stock
                .rows
                .push(Interest::observe_view(rows, true, landed, cx));
            for member in set.members.iter().filter(|m| m.state.usable()) {
                let of = status(scope, &member.path, cx).and_then(|s| {
                    Some(format!("{}\0{}", s.branch.as_ref()?, s.upstream.as_ref()?))
                });
                let mr = of.map(|of| {
                    let mr = kforge::current_mr(cx, scope.clone(), &member.path, &of);
                    Interest::observe_view(mr, true, landed, cx)
                });
                stock.checkouts.push(Checkout {
                    member: member.clone(),
                    mr,
                });
            }
        }
        stock
    }

    /// Whether everything that may be left is known.
    pub fn ready(&self, cx: &App) -> bool {
        let mut mrs = self.checkouts.iter().filter_map(|c| c.mr.as_ref());
        self.rows.iter().all(|rows| rows.loaded(cx).is_some())
            && mrs.all(|mr| mr.loaded(cx).is_some())
    }

    fn row<'a>(&self, path: &str, cx: &'a App) -> Option<&'a Row> {
        let mut rows = self.rows.iter();
        rows.find_map(|rows| {
            let rows = rows.loaded(cx)?.value.as_ref()?;
            rows.iter().find(|row| row.checkout == path)
        })
    }

    pub fn left(&self, scope: &Scope, cx: &App) -> Vec<Left> {
        let mut left = Vec::new();
        for Checkout { member, mr } in &self.checkouts {
            let name = Workspace::get(cx).name_of(&member.repo).to_owned();
            let mut add = |icon, what: String, then| {
                left.push(Left {
                    icon,
                    repo: Some(name.clone()),
                    what: what.into(),
                    then,
                })
            };
            let Some(status) = status(scope, &member.path, cx) else {
                continue;
            };
            if !status.changes.is_empty() {
                let files = plural(status.changes.len(), "file");
                add(
                    Icon::File,
                    format!("{files} not committed"),
                    "stay in the worktree",
                );
            }
            if let Some(what) = not_pushed(status, self.row(&member.path, cx)) {
                add(Icon::Up, what, "stay on the branch");
            }
            let mr = mr.as_ref().and_then(|mr| mr.loaded(cx)?.value.as_ref());
            if let Some(mr) = mr.and_then(|mr| mr.as_ref())
                && mr.state == MrState::Open
            {
                let what = format!("{} is not merged", forge::number(mr));
                add(Icon::Mr, what, "stays open");
            }
        }
        left
    }

    pub fn trees(&self) -> usize {
        let mut paths: Vec<_> = self.checkouts.iter().map(|c| &c.member.path).collect();
        paths.dedup();
        paths.len()
    }
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn not_pushed(status: &RepoStatus, row: Option<&Row>) -> Option<String> {
    let joined =
        row.is_some_and(|r| matches!(r.merge, Ok(Merge::AlreadyMerged | Merge::NoCommits)));
    if joined || status.upstream_gone {
        return None;
    }
    if status.upstream.is_some() {
        let ahead = status.ahead as usize;
        return (ahead > 0).then(|| format!("{} not pushed", plural(ahead, "commit")));
    }
    let ahead = row.and_then(|r| r.commit.as_ref().ok()?.ahead.as_ref().ok().copied());
    match ahead {
        Some(0) | None => None,
        Some(ahead) => Some(format!("{} not pushed", plural(ahead as usize, "commit"))),
    }
}

/// Work that goes on, and files that are not saved.
pub(super) fn running(scope: &Scope, target: &Target, cx: &App) -> Vec<Left> {
    let row = |icon, what: String, then| Left {
        icon,
        repo: None,
        what: what.into(),
        then,
    };
    let steps = plan::steps(scope.id(), target, cx).into_iter();
    let steps = steps.map(|step| row(Icon::Conductor, step, "stops"));
    let jobs = plan::jobs(scope.id(), target, cx).into_iter();
    let jobs = jobs.filter_map(|job| {
        let (icon, then) = match &job {
            Job::Draft { .. } => (Icon::Edit, "kept as a draft"),
            Job::Agent { .. } => (Icon::Agent, "stops"),
            Job::Process { .. } => (Icon::Server, "stops"),
            Job::Archive { .. } | Job::Tabs { .. } => return None,
        };
        Some(row(icon, plan::label(&job), then))
    });
    jobs.chain(steps).collect()
}
