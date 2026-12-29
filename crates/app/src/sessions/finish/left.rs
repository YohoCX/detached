//! What is left of a mission when it is finished, and what happens to each thing.

use detached_core::sessions::acceptance::{Merge, Row};
use detached_core::sessions::finish::{Job, Target};
use detached_core::sessions::{Member, Workset};
use detached_core::types::{MergeRequest, MrState, RepoStatus};
use gpui_kit::{App, Context, SharedString};
use kernel::calls::{MrDetail, PipelineHosts, Scope};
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
    hosts: Option<Interest<PipelineHosts>>,
    mr: Option<Interest<Option<MergeRequest>>>,
    /// The one it had before.
    last: Option<Interest<MrDetail>>,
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
            let seen = seen_mrs(&set.id, cx);
            for member in set.members.iter().filter(|m| m.state.usable()) {
                let last = seen.get(&member.path).map(|number| {
                    let mr = kforge::mr(cx, scope.clone(), &member.path, *number);
                    Interest::observe_view(mr, true, landed, cx)
                });
                stock.checkouts.push(Checkout {
                    member: member.clone(),
                    hosts: None,
                    mr: None,
                    last,
                });
            }
        }
        stock.follow(scope, cx);
        stock
    }

    /// Asks for the hosts and merge requests of the checkouts read since.
    pub fn follow(&mut self, scope: &Scope, cx: &mut Context<Sheet>) {
        for c in &mut self.checkouts {
            let Some(of) = status(scope, &c.member.path, cx)
                .and_then(|s| Some(format!("{}\0{}", s.branch.as_ref()?, s.upstream.as_ref()?)))
            else {
                continue;
            };
            let hosts = c.hosts.get_or_insert_with(|| {
                let hosts = kforge::pipeline_hosts(cx, scope.clone(), &c.member.path);
                Interest::observe_view(hosts, true, landed, cx)
            });
            let hosted = matches!(hosts.known(cx), Known::Is(h, _) if h.setup.is_none());
            if c.mr.is_none() && hosted {
                let mr = kforge::current_mr(cx, scope.clone(), &c.member.path, &of);
                c.mr = Some(Interest::observe_view(mr, true, landed, cx));
            }
        }
    }

    /// Whether everything that may be left is known.
    pub fn ready(&self, scope: &Scope, cx: &App) -> bool {
        fn settled<T: Send + 'static>(i: &Interest<T>, cx: &App) -> bool {
            !matches!(i.known(cx), Known::Reading)
        }
        let read = |c: &Checkout| {
            let Some(status) =
                Repo::get_in(cx, scope.id(), &c.member.path).and_then(|r| r.status.as_ref())
            else {
                return false;
            };
            let Ok(status) = status else {
                return true;
            };
            let pushed = status.branch.is_some() && status.upstream.is_some();
            let mr_done = !pushed
                || match c.hosts.as_ref().map(|h| h.known(cx)) {
                    None | Some(Known::Reading) => false,
                    Some(Known::Failed(_)) => true,
                    Some(Known::Is(h, _)) if h.setup.is_some() => true,
                    Some(Known::Is(..)) => c.mr.as_ref().is_some_and(|mr| settled(mr, cx)),
                };
            mr_done && c.last.as_ref().is_none_or(|mr| settled(mr, cx))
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
        for Checkout {
            member,
            hosts,
            mr,
            last,
        } in &self.checkouts
        {
            let name = Workspace::get(cx).name_of(&member.repo).to_owned();
            let mut add = |icon, what: String, then| {
                left.push(Left {
                    icon,
                    repo: Some(name.clone()),
                    what: what.into(),
                    then,
                })
            };
            let Some(status) =
                Repo::get_in(cx, scope.id(), &member.path).and_then(|r| r.status.as_ref())
            else {
                continue;
            };
            let Ok(status) = status else {
                add(
                    Icon::Warning,
                    "its files could not be read".into(),
                    "they stay in the worktree",
                );
                continue;
            };
            if !status.changes.is_empty() {
                let files = not_committed(status.changes.len());
                add(Icon::File, files, "kept in the worktree");
            }
            let mr_known = mr.as_ref().map(|mr| mr.known(cx));
            let last_known = last.as_ref().map(|mr| mr.known(cx));
            let open = match mr_known {
                Some(Known::Is(Some(mr), _)) if mr.state == MrState::Open => Some(mr),
                _ => None,
            };
            let last_detail = match last_known {
                Some(Known::Is(detail, _)) => Some(detail),
                _ => None,
            };
            let open = open.or_else(|| {
                last_detail
                    .map(|d| &d.mr)
                    .filter(|mr| mr.state == MrState::Open)
            });
            let hosts_failed = hosts
                .as_ref()
                .is_some_and(|h| matches!(h.known(cx), Known::Failed(_)));
            let mr_unread = open.is_none()
                && (hosts_failed
                    || mr_known.and_then(Known::error).is_some()
                    || last_known.and_then(Known::error).is_some());
            let work = Work {
                status,
                row: self.row(&member.path, cx),
                compared: self.compared(cx),
                open: open.is_some(),
                merged: last_detail.map(|mr| took(mr, status)),
            };
            if let Some(what) = work.left() {
                add(Icon::Up, what, "kept on the branch");
            }
            if let Some(mr) = open {
                let what = format!("{} is not merged", forge::number(mr));
                add(Icon::Mr, what, "stays open");
            } else if mr_unread {
                add(
                    Icon::Mr,
                    "its merge request could not be checked".into(),
                    "stays open",
                );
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

/// Work that goes on, and files that are not saved.
pub(super) fn running(scope: &Scope, target: &Target, unseen: &[Unseen], cx: &App) -> Vec<Left> {
    let row = |icon, what: String, then| Left {
        icon,
        repo: None,
        what: what.into(),
        then,
    };
    let jobs = plan::jobs(scope.id(), target, unseen, cx).into_iter();
    jobs.filter_map(|job| {
        let (icon, then) = match &job {
            Job::Draft { .. } => (Icon::Edit, "kept as a draft"),
            Job::Agent { .. } => (Icon::Agent, "stops"),
            Job::Process { .. } => (Icon::Server, "stops"),
            Job::Archive { .. } | Job::Tabs { .. } => return None,
        };
        Some(row(icon, plan::label(&job), then))
    })
    .collect()
}
