//! The sheets of the next step: merge requests to open, several to merge, how the work stands on
//! this disk and a commit message.

use std::collections::BTreeSet;

use detached_core::processes::gate::Status;
use detached_core::sessions::acceptance::{Action, Merge, Outcome, Row};
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Window, div,
};
use kernel::workset::acceptance::{self, Draft};
use kernel::workspace::Workspace;
use kit::TestSupportExt;
use kit::basis::{code, column, row as hrow, small, tiny};
use kit::controls::{AreaState, Button, FieldState, button, checkbox, field};
use kit::patterns::{Sheet, empty, sheet};
use kit::tokens::space;

use super::super::tell::tell;
use super::Mission;
use super::acts::accept;
use super::facts::{RepoFacts, set};
use super::next::plural;
use crate::forge;

const COMMIT: &str =
    "Commit the work that is not committed yet, in every repository of this mission.";

pub(super) struct Request {
    title: Entity<FieldState>,
    text: Entity<AreaState>,
    draft: bool,
    /// The checkouts left out.
    without: BTreeSet<String>,
}

pub(super) enum Open {
    Request(Request),
    Merge(BTreeSet<String>),
    Local,
    Message,
}

fn uncommitted(repo: &RepoFacts, cx: &App) -> usize {
    let status = kernel::repo::Repo::get(cx, &repo.path).and_then(kernel::repo::Repo::status);
    status.map_or(0, |s| s.changes.len())
}

/// The title, text and draft of the requests that could not be opened.
fn unsent(changed: &[(&RepoFacts, &Row)], cx: &App) -> Option<(String, String, bool)> {
    let w = Workspace::get(cx);
    let run = acceptance::peek(cx, w.scope().id(), w.session_id())?;
    run.results.iter().find_map(|(of, action, outcome)| {
        let Action::Publish { title, text, draft } = action else {
            return None;
        };
        let failed = matches!(outcome, Outcome::Failed(_) | Outcome::Published(Err(_)));
        let waits = changed.iter().any(|(r, _)| r.path == of.checkout);
        (failed && waits).then(|| (title.clone(), text.clone(), *draft))
    })
}

impl Mission {
    /// Opens the merge requests, or first asks for their words and repositories.
    pub(super) fn request(&mut self, ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        let facts = self.facts.read(cx);
        let changed: Vec<_> = (facts.repos.iter())
            .filter(|r| r.mr(cx).is_none())
            .filter_map(|r| Some((r, facts.row(&r.path, cx)?)))
            .filter(|(_, row)| !matches!(row.merge, Ok(Merge::AlreadyMerged)))
            .collect();
        let clear = |(r, row): &(&RepoFacts, &Row)| row.can_publish() && uncommitted(r, cx) == 0;
        let name = set(cx).map_or_else(String::new, |set| set.name.clone());
        let (title, text, draft) =
            unsent(&changed, cx).unwrap_or_else(|| (name, String::new(), false));
        if let [one] = &changed[..]
            && !ask
            && clear(one)
        {
            accept(
                facts,
                Action::Publish { title, text, draft },
                Row::can_publish,
                cx,
            );
            return;
        }
        let title = cx.new(|cx| {
            let field = FieldState::new(window, cx).placeholder("Title");
            field.default_value(title)
        });
        let text = cx.new(|cx| {
            let area = AreaState::new(window, cx).placeholder("What changed and why");
            area.auto_grow(3, 10).default_value(text)
        });
        self.show(
            Open::Request(Request {
                title,
                text,
                draft,
                without: BTreeSet::new(),
            }),
            cx,
        );
    }

    /// Has a message written for each repository with staged files.
    pub(super) fn write_message(&mut self, cx: &mut Context<Self>) {
        let Some(id) = set(cx).map(|set| set.id.clone()) else {
            return;
        };
        let scope = Workspace::get(cx).scope().clone();
        let facts = self.facts.read(cx);
        for row in facts.repos.iter().filter_map(|r| facts.row(&r.path, cx)) {
            if let (Ok(Some(staged)), Some(selection)) = (&row.staged, row.selection()) {
                let done = scope.draft_commit_message(cx, id.clone(), selection, staged.clone());
                super::acts::report(done, cx);
            }
        }
        self.show(Open::Message, cx);
    }

    pub(super) fn sheet(&self, cx: &Context<Self>) -> Option<Sheet> {
        Some(match self.sheet.as_ref()? {
            Open::Request(request) => self.request_sheet(request, cx),
            Open::Merge(picked) => self.merge_sheet(picked, cx),
            Open::Local => self.local_sheet(cx),
            Open::Message => self.message_sheet(cx),
        })
    }

    fn window(&self, id: &'static str, name: &'static str, cx: &Context<Self>) -> Sheet {
        let view = cx.entity();
        sheet(id, name, move |_, cx| {
            view.update(cx, |this, cx| {
                this.sheet = None;
                cx.notify();
            });
        })
    }

    fn done(&mut self, cx: &mut Context<Self>) {
        self.sheet = None;
        cx.notify();
    }

    fn ticked(
        &self,
        cx: &Context<Self>,
        f: impl Fn(&mut Self, bool) + 'static,
    ) -> impl Fn(bool, &mut Window, &mut App) + 'static {
        let view = cx.entity();
        move |on, _, cx| {
            view.update(cx, |this, cx| {
                f(this, on);
                cx.notify();
            });
        }
    }

    fn request_sheet(&self, request: &Request, cx: &Context<Self>) -> Sheet {
        let facts = self.facts.read(cx);
        let mut waits = false;
        let mut n = 0;
        let mut rows = Vec::new();
        for (i, repo) in facts.repos.iter().enumerate() {
            let Some(row) = facts.row(&repo.path, cx).filter(|_| repo.mr(cx).is_none()) else {
                continue;
            };
            let dirty = uncommitted(repo, cx);
            if dirty == 0 && matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged)) {
                continue;
            }
            waits |= dirty > 0;
            let ready = row.can_publish();
            let picked = ready && !request.without.contains(&repo.path);
            n += usize::from(picked);
            let path = repo.path.clone();
            let tick = checkbox(("request.repo", i), repo.name.clone())
                .checked(picked)
                .disabled(!ready)
                .on_change(self.ticked(cx, move |this, on| {
                    if let Some(Open::Request(r)) = &mut this.sheet {
                        match on {
                            true => r.without.remove(&path),
                            false => r.without.insert(path.clone()),
                        };
                    }
                }));
            let not = match dirty {
                0 => unready(row),
                n => Some(format!("{} not committed", plural(n, "file"))),
            };
            rows.push(line(tick, way(row), not));
        }
        let draft = checkbox("request.draft", "As a draft")
            .checked(request.draft)
            .on_change(self.ticked(cx, |this, on| {
                if let Some(Open::Request(r)) = &mut this.sheet {
                    r.draft = on;
                }
            }));
        let name = if n > 1 {
            "Open merge requests"
        } else {
            "Open merge request"
        };
        let title = request.title.read(cx).value();
        let open = button("request.open", name)
            .main()
            .disabled(n == 0 || title.trim().is_empty())
            .on_click(cx.listener(|this, _, _, cx| this.open_requests(cx)));
        let sheet = self
            .window("mission.request", name, cx)
            .child(column().gap(space::XS).children(rows))
            .child(field("request.title", &request.title, "Title"))
            .child(field("request.text", &request.text, "What changed and why"))
            .child(draft);
        match waits {
            true => sheet.act(self.commit("request.commit", cx)),
            false => sheet,
        }
        .act(open)
    }

    /// Asks the agent for the commits that are missing.
    fn commit(&self, id: &'static str, cx: &Context<Self>) -> Button {
        button(id, "Ask the agent to commit").on_click(cx.listener(|this, _, _, cx| {
            if tell(COMMIT.into(), cx) {
                this.done(cx);
            }
        }))
    }

    fn open_requests(&mut self, cx: &mut Context<Self>) {
        let Some(Open::Request(request)) = &self.sheet else {
            return;
        };
        let new = Action::Publish {
            title: request.title.read(cx).value().trim().into(),
            text: request.text.read(cx).value().trim().into(),
            draft: request.draft,
        };
        let facts = self.facts.read(cx);
        let without = &request.without;
        let open: BTreeSet<_> = (facts.repos.iter())
            .filter(|r| r.mr(cx).is_none() && !without.contains(&r.path))
            .map(|r| r.path.as_str())
            .collect();
        let ready = |row: &Row| row.can_publish() && open.contains(row.checkout.as_str());
        accept(facts, new, ready, cx);
        self.done(cx);
    }

    fn merge_sheet(&self, picked: &BTreeSet<String>, cx: &Context<Self>) -> Sheet {
        let facts = self.facts.read(cx);
        let open = facts.repos.iter().enumerate();
        let rows = open.filter_map(|(i, repo)| {
            let mr = repo.mr(cx)?;
            let path = repo.path.clone();
            let name = format!("{} {}", repo.name, forge::number(mr));
            let tick = checkbox(("merge.repo", i), name)
                .checked(picked.contains(&path))
                .on_change(self.ticked(cx, move |this, on| {
                    if let Some(Open::Merge(picked)) = &mut this.sheet {
                        match on {
                            true => picked.insert(path.clone()),
                            false => picked.remove(&path),
                        };
                    }
                }));
            let way = format!("{} → {}", mr.source_branch, mr.target_branch);
            Some(line(tick, way, mr.blocking.clone()))
        });
        let merge = button("merge.go", "Merge")
            .main()
            .disabled(picked.is_empty() || self.busy)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(Open::Merge(picked)) = this.sheet.take() {
                    let (picked, how) = (Vec::from_iter(picked), this.how.clone());
                    this.merge(&picked, &how, cx);
                }
            }));
        self.window("mission.merges", "Merge", cx)
            .child(column().gap(space::XS).children(rows))
            .act(merge)
    }

    /// Each repository's commit, check and target, and what the last act made of them.
    fn local_sheet(&self, cx: &Context<Self>) -> Sheet {
        let facts = self.facts.read(cx);
        let w = Workspace::get(cx);
        let run = acceptance::peek(cx, w.scope().id(), w.session_id());
        let mut can = false;
        let mut dirty = false;
        let rows: Vec<_> = (facts.repos.iter().enumerate())
            .filter_map(|(i, repo)| Some((i, repo, facts.row(&repo.path, cx)?)))
            .map(|(i, repo, row)| {
                can |= row.can_merge() || row.can_rebase();
                dirty |= uncommitted(repo, cx) > 0;
                let last = run.and_then(|run| {
                    let done = run
                        .results
                        .iter()
                        .filter(|(s, ..)| s.checkout == row.checkout);
                    done.filter_map(|(.., outcome)| fault(outcome)).next_back()
                });
                let why = last.unwrap_or_else(|| stands(row));
                column()
                    .id(("local.repo", i))
                    .test_support()
                    .aria_label(format!("{}: {why}", repo.name))
                    .gap_0()
                    .child(
                        hrow()
                            .justify_between()
                            .child(small(repo.name.clone()).strong())
                            .child(tiny(way(row)).faint()),
                    )
                    .child(small(why).dim().wraps())
            })
            .collect();
        let sheet = self.window("mission.local", "Merge on this computer", cx);
        let sheet = match rows.is_empty() {
            true => sheet.child(empty("Looking at the repositories…")),
            false => sheet.child(column().children(rows)),
        };
        let sheet = match dirty {
            true if can => sheet.act(self.commit("local.commit", cx)),
            true => return sheet.act(self.commit("local.commit", cx).main()),
            false => sheet,
        };
        let merge = cx.listener(|this, _, _, cx| {
            super::card::join(this.facts.read(cx), cx);
            this.done(cx);
        });
        sheet.act(
            button("local.merge", "Merge")
                .main()
                .disabled(!can)
                .on_click(merge),
        )
    }

    fn message_sheet(&self, cx: &Context<Self>) -> Sheet {
        let w = Workspace::get(cx);
        let run = acceptance::peek(cx, w.scope().id(), w.session_id());
        let mut bodies: Vec<AnyElement> = Vec::new();
        for repo in &self.facts.read(cx).repos {
            let Some(draft) = run.and_then(|run| run.drafts.get(&repo.path)) else {
                continue;
            };
            let body = match draft {
                Draft::Running(op) => {
                    let (path, op) = (repo.path.clone(), *op);
                    let stop = button(("message.stop", op as usize), "Stop").on_click(
                        move |_, _, cx: &mut App| {
                            let w = Workspace::get(cx);
                            let (scope, id) = (w.scope(), w.session_id().to_owned());
                            let done = scope.cancel_commit_draft(cx, id, path.clone(), op);
                            super::acts::report(done, cx);
                        },
                    );
                    column()
                        .child(small("Reading the staged files…").dim())
                        .child(div().child(stop))
                }
                Draft::Ready(message) => {
                    let words = message.text.clone();
                    let copy =
                        button("message.copy", "Copy").on_click(move |_, _, cx: &mut App| {
                            cx.write_to_clipboard(ClipboardItem::new_string(words.clone()));
                        });
                    let old = message
                        .stale
                        .then(|| small("The staged files have changed since.").dim());
                    column()
                        .child(code(message.text.clone()).wraps())
                        .children(old)
                        .child(div().child(copy))
                }
            };
            let named = column()
                .child(small(repo.name.clone()).strong())
                .child(body);
            bodies.push(named.into_any_element());
        }
        if bodies.is_empty() {
            bodies.push(empty("Nothing was written.").into_any_element());
        }
        let again = cx.listener(|this, _, _, cx| this.write_message(cx));
        self.window("mission.message", "Commit message", cx)
            .children(bodies)
            .act(button("message.again", "Write again").on_click(again))
    }
}

/// A repository to choose, where its work goes and what is in the way.
fn line(tick: impl IntoElement, way: String, not: Option<String>) -> impl IntoElement {
    column().gap(space::XS).child(tick).child(
        div()
            .pl(space::XL)
            .child(small(not.map_or(way.clone(), |not| format!("{way} · {not}"))).dim()),
    )
}

/// Why there can be no merge request for it.
fn unready(row: &Row) -> Option<String> {
    let commit = row.commit.as_ref().err();
    let ahead = || row.commit.as_ref().ok()?.ahead.as_ref().err();
    row.target.as_ref().err().or(commit).or_else(ahead).cloned()
}

/// The branch and where it goes.
fn way(row: &Row) -> String {
    let branch = row.commit.as_ref().map_or("", |c| c.branch.as_str());
    match &row.target {
        Ok(target) => format!("{branch} → {target}"),
        Err(_) => branch.to_owned(),
    }
}

/// Why the work cannot go to the local target yet, or that it can.
fn stands(row: &Row) -> String {
    let into = row.target.as_deref().unwrap_or("the target");
    if let Err(why) = &row.commit {
        return why.clone();
    }
    match (&row.gate, &row.merge) {
        (_, Ok(Merge::NoCommits)) => "No commits yet".into(),
        (_, Ok(Merge::AlreadyMerged)) => format!("In {into}"),
        (Ok(Status::Needed), _) => "Its check has not run on this commit".into(),
        (Ok(Status::Failed(_)), _) => "Its check failed".into(),
        (Err(why), _) | (_, Err(why)) => why.clone(),
        (_, Ok(Merge::FastForward { .. })) => format!("Ready for {into}"),
        (_, Ok(Merge::Rebase { .. })) => format!("{into} has moved: goes on top of it"),
    }
}

fn fault(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Failed(why) | Outcome::Published(Err(why)) => {
            Some(detached_core::git::error_summary(why))
        }
        Outcome::Checked {
            passed: false,
            summary,
        } => Some(format!("The check failed: {summary}")),
        _ => None,
    }
}
