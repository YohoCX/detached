//! What is left of a mission when it is finished, and what happens to each thing.

use std::collections::BTreeSet;

use detached_core::git::worktree::Cleanup;
use detached_core::sessions::acceptance::{Merge, Row};
use detached_core::sessions::finish::{Job, Target};
use detached_core::sessions::{Member, Workset};
use detached_core::types::{MergeRequest, MrState, RepoStatus};
use gpui_kit::{App, Context, SharedString};
use kernel::calls::{MrDetail, Scope};
use kernel::repo::Repo;
use kernel::resource::{Interest, Known};
use kernel::workspace::Workspace;
use kernel::{forge as kforge, workset::acceptance};
use kit::basis::Icon;
use kit::fmt::count;

use super::super::mission::facts::{seen_mrs, took};
use super::drafts::Unseen;
use super::{Sheet, plan};
use crate::forge;
use crate::repos::status::not_committed;

pub(super) struct Left {
    pub icon: Icon,
    pub repo: Option<String>,
    pub what: SharedString,
    pub then: &'static str,
}

struct Checkout {
    member: Member,
    mr: Option<Interest<Option<MergeRequest>>>,
    /// The one it had before.
    last: Option<Interest<MrDetail>>,
}

/// The checkouts of the missions and how their work stands.
#[derive(Default)]
pub(super) struct Stock {
    pub missions: Vec<Workset>,
    checkouts: Vec<Checkout>,
    rows: Vec<Interest<Vec<Row>>>,
}

fn landed(sheet: &mut Sheet, cx: &mut Context<Sheet>) {
    sheet.landed(cx);
}

type Status = Result<RepoStatus, String>;

fn status<'a>(scope: &Scope, path: &str, cx: &'a App) -> Option<&'a Status> {
    Repo::get_in(cx, scope.id(), path)?.status.as_ref()
}

impl Stock {
    pub fn new(scope: &Scope, missions: Vec<Workset>, cx: &mut Context<Sheet>) -> Self {
        let mut stock = Self::default();
        for set in missions.iter().filter(|set| !set.members.is_empty()) {
            let rows = acceptance::preview(cx, scope.clone(), set);
            stock
                .rows
                .push(Interest::observe_view(rows, true, landed, cx));
            let seen = seen_mrs(&set.id, cx);
            for member in set.members.iter().filter(|m| m.state.usable()) {
                let last = seen.get(&member.path).map(|number| {
                    let mr = kforge::mr(cx, scope.clone(), &member.path, *number);
                    Interest::observe_view(mr, true, landed, cx)
                });
                stock.checkouts.push(Checkout {
                    member: member.clone(),
                    mr: None,
                    last,
                });
            }
        }
        stock.missions = missions;
        stock.follow(scope, cx);
        stock
    }

    /// Asks for the merge requests of the checkouts read since.
    pub fn follow(&mut self, scope: &Scope, cx: &mut Context<Sheet>) {
        for Checkout { member, mr, .. } in self.checkouts.iter_mut().filter(|c| c.mr.is_none()) {
            let of = status(scope, &member.path, cx)
                .and_then(|s| s.as_ref().ok())
                .and_then(|s| Some(format!("{}\0{}", s.branch.as_ref()?, s.upstream.as_ref()?)));
            *mr = of.map(|of| {
                let mr = kforge::current_mr(cx, scope.clone(), &member.path, &of);
                Interest::observe_view(mr, true, landed, cx)
            });
        }
    }

    /// Whether everything that may be left is known.
    pub fn ready(&self, scope: &Scope, cx: &App) -> bool {
        let read = |c: &Checkout| {
            status(scope, &c.member.path, cx).is_some()
                && (c.mr.as_ref()).is_none_or(|mr| mr.loaded(cx).is_some())
                && (c.last.as_ref()).is_none_or(|mr| mr.loaded(cx).is_some())
        };
        self.compared(cx) && self.checkouts.iter().all(read)
    }

    /// Whether the commits of the branches were counted.
    pub fn compared(&self, cx: &App) -> bool {
        self.rows.iter().all(|rows| rows.loaded(cx).is_some())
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
        for Checkout { member, mr, last } in &self.checkouts {
            let name = Workspace::get(cx)
                .name_of_in(scope.id(), &member.repo)
                .to_owned();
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
            let Ok(status) = status else {
                let what = "its files could not be read".into();
                add(Icon::Warning, what, "they stay in the worktree");
                continue;
            };
            if !status.changes.is_empty() {
                let files = not_committed(status.changes.len());
                add(Icon::File, files, "kept in the worktree");
            }
            let mr = mr.as_ref().and_then(|mr| mr.loaded(cx)?.value.as_ref());
            let open = (mr.and_then(|mr| mr.as_ref())).filter(|mr| mr.state == MrState::Open);
            let last = last.as_ref().map(|mr| mr.known(cx));
            let unread = open.is_none() && matches!(last, Some(Known::Failed(_)));
            let last = last.and_then(|mr| match mr {
                Known::Is(mr, _) => Some(mr),
                _ => None,
            });
            let open = open.or_else(|| Some(&last?.mr).filter(|mr| mr.state == MrState::Open));
            let work = Work {
                status,
                row: self.row(&member.path, cx),
                compared: self.compared(cx),
                open: open.is_some(),
                merged: last.map(|mr| took(mr, status)),
            };
            if let Some(what) = work.left() {
                add(Icon::Up, what, "kept on the branch");
            }
            if let Some(mr) = open {
                let what = format!("{} is not merged", forge::number(mr));
                add(Icon::Mr, what, "stays open");
            }
            if unread {
                let what = "its merge request could not be read".into();
                add(Icon::Mr, what, "stays as it is");
            }
        }
        left
    }

    /// The merged work that is in a local branch and not on the server, in words.
    pub fn unpushed(&self, scope: &Scope, cx: &App) -> Vec<String> {
        let rows = self
            .rows
            .iter()
            .filter_map(|rows| rows.loaded(cx)?.value.as_ref());
        let took = |row: &&Row| row.merged || matches!(row.merge, Ok(Merge::AlreadyMerged));
        let said = rows.flatten().filter(took).filter_map(|row| {
            let target = row.target.as_ref().ok()?;
            let status = status(scope, &row.repo, cx)?.as_ref().ok()?;
            let here = status.branch.as_ref() == Some(target) && status.ahead > 0;
            let commits = count(status.ahead as usize, "commit is", "commits are");
            let name = Workspace::get(cx).name_of_in(scope.id(), &row.repo);
            here.then(|| format!("In {target} of {name}, {commits} not pushed."))
        });
        said.collect::<BTreeSet<_>>().into_iter().collect()
    }

    pub fn trees(&self) -> usize {
        let mut paths: Vec<_> = self.checkouts.iter().map(|c| &c.member.path).collect();
        paths.dedup();
        paths.len()
    }
}

/// What is known of the commits of a checkout.
struct Work<'a> {
    status: &'a RepoStatus,
    row: Option<&'a Row>,
    /// Whether the rows were read; without its own one the commits could not be compared.
    compared: bool,
    /// Whether its merge request is open.
    open: bool,
    /// Whether its last merge request took them; None without one.
    merged: Option<bool>,
}

impl Work<'_> {
    /// The commits that are nowhere but on the branch here.
    fn left(&self) -> Option<String> {
        let status = self.status;
        let joined = |row: &Row| {
            row.merged || matches!(row.merge, Ok(Merge::AlreadyMerged | Merge::NoCommits))
        };
        if self.row.is_some_and(joined) {
            return None;
        }
        let commits = |n: u32, what| format!("{} {what}", count(n as usize, "commit", "commits"));
        if status.upstream.is_some() && !status.upstream_gone && status.ahead > 0 {
            return Some(commits(status.ahead, "not pushed"));
        }
        if self.open || self.merged.unwrap_or(status.upstream_gone) {
            return None;
        }
        let ahead = |row: &Row| row.commit.as_ref().ok()?.ahead.as_ref().ok().copied();
        match self.row.and_then(ahead) {
            Some(0) => None,
            Some(ahead) => Some(commits(ahead, "not merged")),
            None => self.compared.then(|| "commits may not be merged".into()),
        }
    }
}

/// A worktree without changes, which goes, and what goes with it.
#[derive(Clone)]
pub(super) struct Tree {
    pub path: String,
    pub repo: String,
    pub goes: Option<String>,
    /// Copied files, such as `.env`, that are not as in the main checkout.
    pub edited: Vec<String>,
}

impl Tree {
    pub fn of(member: &Member, lost: &Cleanup) -> Option<Self> {
        lost.clean().then(|| Self {
            path: member.path.clone(),
            repo: member.repo.clone(),
            goes: lost.goes(),
            edited: lost.edited.clone(),
        })
    }
}

pub(super) fn edited(scope: &Scope, trees: &[Tree], cx: &App) -> Vec<Left> {
    let of = |tree: &Tree| {
        let repo = Workspace::get(cx)
            .name_of_in(scope.id(), &tree.repo)
            .to_owned();
        let left = |file: &String| Left {
            icon: Icon::File,
            repo: Some(repo.clone()),
            what: format!("{file} was changed there").into(),
            then: "goes with the worktree",
        };
        tree.edited.iter().map(left).collect::<Vec<_>>()
    };
    trees.iter().flat_map(of).collect()
}

/// Work that goes on, and files that are not saved.
pub(super) fn running(scope: &Scope, target: &Target, unseen: &[Unseen], cx: &App) -> Vec<Left> {
    let mut rows: Vec<_> = plan::blockers(scope.id(), target, cx)
        .into_iter()
        .map(|why| Left {
            icon: Icon::Terminal,
            repo: None,
            what: why.into(),
            then: "end it first",
        })
        .collect();
    let jobs = plan::jobs(scope.id(), target, unseen, cx);
    rows.extend(jobs.iter().filter_map(|job| {
        let (icon, then) = match job {
            Job::Draft { .. } => (Icon::Edit, "kept as a draft"),
            Job::Agent { .. } => (Icon::Agent, "stops"),
            Job::Process { .. } => (Icon::Server, "stops"),
            Job::Archive { .. } | Job::Tabs { .. } => return None,
        };
        Some(Left {
            icon,
            repo: plan::owner(scope.id(), target, job, &jobs, cx),
            what: plan::label(job).into(),
            then,
        })
    }));
    rows
}
