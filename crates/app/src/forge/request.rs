//! The form that opens merge requests: of one repository, or of several in the same words.

mod view;

use std::collections::{BTreeMap, BTreeSet};

use detached_core::error::Error;
use detached_core::jira as core_jira;
use detached_core::sessions::acceptance::{Action, Merge, Row, Selection};
use detached_core::sessions::{MAIN, Workset};
use detached_core::tracker::{TrackerSource, Transition};
use detached_core::types::{CreateMr, MergeRequest, NewMr};
use gpui_kit::{App, AppContext, Context, Entity, Subscription, Task, Window};
use kernel::activity::{self, Notice, ToastAction, ToastSignal};
use kernel::calls::{ForgeRead, ForgeView, JiraEdit, Scope};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::{Interest, Known};
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workset::acceptance;
use kernel::workset::requests::{self, Opened};
use kernel::workspace::Workspace;
use kit::controls::{AreaState, FieldEvent, FieldState};
use kit::fmt::count;
use serde::{Deserialize, Serialize};

use super::failed;
use super::mr::show_mr;
use crate::{jira, window};

pub(super) const FORM: &str = "mr.form";
pub(super) const NOT_PUSHED: &str = "Push this branch first, then create its merge request";
pub(crate) const COMMIT: &str =
    "Commit the work that is not committed yet, in every repository of this mission.";

/// What was written for the requests of a mission or of a branch.
#[derive(Default, Serialize, Deserialize)]
struct Words {
    title: String,
    text: String,
    draft: bool,
    /// The checkouts left out.
    without: BTreeSet<String>,
    /// The requests of a mission's checkouts then: a newer one has used the words.
    seen: BTreeMap<String, u64>,
    #[serde(default)]
    targets: BTreeMap<String, String>,
}

/// A repository that can have a request.
struct Line {
    repo: String,
    ticked: bool,
    /// Its branch, and what a request from it would be, when it is not a mission's to send.
    new: Option<(String, Result<NewMr, String>)>,
    reading: Option<Task<bool>>,
    target: Option<String>,
    /// Why its request could not be opened.
    error: Option<String>,
}

struct JiraMove {
    key: String,
    project: String,
    source: Option<TrackerSource>,
    transitions: Vec<Transition>,
    enabled: bool,
    to: usize,
}

/// How a request of a repository is made.
enum Way<'a> {
    Reading,
    /// The mission sends the commits it has looked at, and opens the request.
    Work(&'a Row),
    /// Its branch is on the server; where it goes is asked once it is ticked.
    Unread,
    Pushed(&'a NewMr),
    No(String),
}

pub(super) struct Form {
    scope: Scope,
    session: String,
    rows: Option<Interest<Vec<Row>>>,
    asked: String,
    lines: Vec<Line>,
    /// Where its words are kept until they are used.
    key: String,
    title: Entity<FieldState>,
    text: Entity<AreaState>,
    draft: bool,
    /// The title nobody has typed; none once it is a person's.
    suggested: Option<String>,
    jira: jira::JiraKeyCache,
    jira_move: Option<JiraMove>,
    jira_error: Option<(String, String)>,
    pub pending: bool,
    _typed: [Subscription; 2],
    _workspace: Subscription,
}

/// Why there can be no request for it.
fn unready(row: &Row) -> Option<String> {
    let commit = row.commit.as_ref().err();
    let ahead = || row.commit.as_ref().ok()?.ahead.as_ref().err();
    row.target.as_ref().err().or(commit).or_else(ahead).cloned()
}

/// How many files of `repo` are not committed.
pub(crate) fn uncommitted(repo: &str, cx: &App) -> usize {
    let status = Repo::get(cx, repo).and_then(Repo::status);
    status.map_or(0, |s| s.changes.len())
}

fn mission(cx: &App) -> Option<&Workset> {
    let w = Workspace::get(cx);
    let id = w.session_id();
    (w.sessions().iter()).find(|set| id != MAIN && set.id == id)
}

/// The merge request each checkout of a mission had when one was last seen open.
pub(crate) fn seen_mrs(mission: &str, cx: &App) -> BTreeMap<String, u64> {
    ui_state::get(&seen_key(mission, cx), cx).unwrap_or_default()
}

pub(crate) fn seen_key(mission: &str, cx: &App) -> String {
    let scope = Workspace::get(cx).scope().id();
    scope.ui_key("mission.mrs", &[mission])
}

fn words_key(of: &[&str], cx: &App) -> String {
    let scope = Workspace::get(cx).scope().id();
    scope.ui_key("mission.request", of)
}

/// What was written and not used yet: none of `repos` has a request that is newer than the words.
fn kept(key: &str, repos: &[String], seen: &BTreeMap<String, u64>, cx: &App) -> Option<Words> {
    ui_state::get::<Words>(key, cx)
        .filter(|words| repos.iter().all(|r| words.seen.get(r) == seen.get(r)))
}

impl Form {
    /// For `asked`, the first of which is what it is of; the others of `repos` wait for a tick.
    pub fn new(
        asked: Vec<String>,
        repos: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = Workspace::get(cx).scope().clone();
        let set = mission(cx).cloned();
        let branch = |repo| Repo::get(cx, repo)?.branch();
        let branch = branch(&asked[0]).unwrap_or_default();
        let key = match &set {
            Some(set) => words_key(&[&set.id], cx),
            None => words_key(&[&asked[0], &branch], cx),
        };
        let seen = set.as_ref().map(|set| seen_mrs(&set.id, cx));
        let kept = kept(&key, &asked, &seen.unwrap_or_default(), cx);
        let suggested = set
            .as_ref()
            .map_or_else(String::new, |set| set.name.clone());
        let (suggested, title) = match &kept {
            Some(words) => (None, words.title.clone()),
            None => (Some(suggested.clone()), suggested),
        };
        let words = kept.unwrap_or_default();
        let left = |repo: &str| asked.len() > 1 && words.without.contains(repo);
        let lines = repos.into_iter().map(|repo| Line {
            ticked: asked.contains(&repo) && !left(&repo),
            target: words.targets.get(&repo).cloned(),
            new: None,
            reading: None,
            error: None,
            repo,
        });
        let mut lines: Vec<_> = lines.collect();
        let asked = asked[0].clone();
        lines.sort_by_key(|line| line.repo != asked);
        let title = cx.new(|cx| FieldState::new(window, cx).default_value(title));
        if suggested.is_some() {
            title.update(cx, |title, cx| title.select_all(window, cx));
        }
        let text = cx.new(|cx| {
            let area = AreaState::new(window, cx).placeholder("What changed and why");
            area.auto_grow(4, 10).default_value(words.text)
        });
        let typed = |this: &mut Self, e: &FieldEvent, cx: &mut Context<Self>| {
            let own = this.suggested.as_ref() == Some(&this.title.read(cx).value().to_string());
            if matches!(e, FieldEvent::Change) && !(own && this.text.read(cx).value().is_empty()) {
                this.keep(cx);
            }
            cx.notify();
        };
        Self {
            rows: set.map(|set| {
                let rows = acceptance::preview(cx, scope.clone(), &set);
                Interest::view(rows, cx)
            }),
            session: Workspace::get(cx).session_id().to_owned(),
            scope,
            asked,
            lines,
            key,
            draft: words.draft,
            suggested,
            jira: jira::JiraKeyCache::default(),
            jira_move: None,
            jira_error: None,
            pending: false,
            _typed: [
                cx.subscribe(&title, move |this, _, e, cx| typed(this, e, cx)),
                cx.subscribe(&text, move |this, _, e, cx| typed(this, e, cx)),
            ],
            _workspace: Workspace::observe(cx, |_, cx| cx.notify()),
            title,
            text,
        }
    }

    /// Whether the mission it is of is not on screen any more.
    fn stale(&self, cx: &App) -> bool {
        let w = Workspace::get(cx);
        w.scope().id() != self.scope.id()
            || w.session_id() != self.session
            || !w.repos_at_hand().iter().any(|r| r.path == self.asked)
    }

    fn keep(&self, cx: &mut Context<Self>) {
        let left = self.lines.iter().filter(|line| !line.ticked);
        let targets = self.lines.iter();
        let words = Words {
            title: self.title.read(cx).value().to_string(),
            text: self.text.read(cx).value().to_string(),
            draft: self.draft,
            without: left.map(|line| line.repo.clone()).collect(),
            seen: match self.rows {
                Some(_) => seen_mrs(&self.session, cx),
                None => BTreeMap::new(),
            },
            targets: targets
                .filter_map(|line| Some((line.repo.clone(), line.target.clone()?)))
                .collect(),
        };
        ui_state::set(&self.key, words, cx);
    }

    fn way<'a>(&'a self, line: &'a Line, cx: &'a App) -> Way<'a> {
        let status = match Repo::get(cx, &line.repo).and_then(|r| r.status.as_ref()) {
            Some(Ok(status)) => status,
            Some(Err(why)) => return Way::No(why.clone()),
            None => return Way::Reading,
        };
        let pushed = status.upstream.is_some();
        let rows = self.rows.as_ref().map(|rows| rows.read(cx).known());
        match rows {
            Some(Known::Reading) => return Way::Reading,
            Some(Known::Is(all, _)) => {
                let row = all.iter().find(|row| row.checkout == line.repo);
                let work = |row: &&Row| !pushed || row.commit.is_ok() && row.target.is_ok();
                if let Some(row) = row.filter(work) {
                    return Way::Work(row);
                }
            }
            _ => {}
        }
        if !pushed {
            let why = rows.and_then(Known::error).unwrap_or(NOT_PUSHED);
            return Way::No(why.into());
        }
        if status.ahead > 0 {
            let commits = count(status.ahead as usize, "commit is", "commits are");
            return Way::No(format!("{commits} not pushed"));
        }
        match &line.new {
            Some((branch, new)) if Some(branch) == status.branch.as_ref() => match new {
                Ok(new) => match &new.open {
                    Some(mr) => Way::No(format!("{mr} is open already for this branch")),
                    None => Way::Pushed(new),
                },
                Err(why) => Way::No(why.clone()),
            },
            _ => Way::Unread,
        }
    }

    /// Where the request of `line` goes.
    fn target(&self, line: &Line, cx: &App) -> Option<String> {
        let own = || match self.way(line, cx) {
            Way::Work(row) => row.target.as_ref().ok().cloned(),
            Way::Pushed(new) => Some(new.target_branch.clone()),
            _ => None,
        };
        line.target.clone().or_else(own)
    }

    /// Whether `line` is worth a place: it has work, or it is what the form was asked for.
    fn listed(&self, line: &Line, cx: &App) -> bool {
        if line.repo == self.asked || line.error.is_some() {
            return true;
        }
        match self.way(line, cx) {
            Way::Work(row) => {
                let none = matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged));
                uncommitted(&line.repo, cx) > 0 || !none
            }
            Way::Pushed(_) => true,
            Way::Unread => line.ticked || !self.on_main(line, cx),
            Way::Reading | Way::No(_) => line.ticked || self.rows.is_some(),
        }
    }

    /// Whether it stands on the branch that the first request goes into.
    fn on_main(&self, line: &Line, cx: &App) -> bool {
        let branch = Repo::get(cx, &line.repo).and_then(Repo::branch);
        let first = self.lines.first().and_then(|first| self.target(first, cx));
        first.is_some() && branch == first
    }

    fn goes(&self, line: &Line, cx: &App) -> bool {
        line.ticked
            && match self.way(line, cx) {
                Way::Work(row) => row.can_publish(),
                Way::Pushed(_) => true,
                _ => false,
            }
    }

    /// Why it cannot be sent yet.
    fn lacks(&self, cx: &App) -> Option<&'static str> {
        let waits =
            |line: &Line| line.ticked && matches!(self.way(line, cx), Way::Reading | Way::Unread);
        match () {
            _ if self.lines.iter().any(waits) => Some("Reading…"),
            _ if !self.lines.iter().any(|line| self.goes(line, cx)) => {
                Some("No repository is ready and chosen")
            }
            _ if self.title.read(cx).value().trim().is_empty() => Some("Write a title first"),
            _ => None,
        }
    }

    /// Whether it could be read; what stands in the way of a request is no failure.
    fn read_new(&mut self, at: usize, cx: &mut Context<Self>) -> Task<bool> {
        let repo = self.lines[at].repo.clone();
        let branch = Repo::get(cx, &repo).and_then(Repo::branch);
        let new = |view| match view {
            ForgeView::NewMr(new) => Some(new),
            _ => None,
        };
        let new = (self.scope).forge_read(cx, repo.clone(), ForgeRead::NewMr, new);
        cx.spawn(async move |this, cx| {
            let new = new.await;
            let read = new.is_ok();
            let new = new.map_err(|e| e.to_string()).flatten();
            _ = this.update(cx, |this, cx| {
                if let Some(line) = this.lines.iter_mut().find(|line| line.repo == repo) {
                    (line.new, line.reading) = (branch.map(|branch| (branch, new)), None);
                }
                cx.notify();
            });
            read
        })
    }

    /// Done once it is known whether the repository it was asked for can have a request. If not:
    /// why, and whether that is a failure.
    pub fn known(&mut self, cx: &mut Context<Self>) -> Task<Result<(), (String, bool)>> {
        let unread = self
            .lines
            .first()
            .is_some_and(|line| matches!(self.way(line, cx), Way::Unread));
        let read = unread.then(|| self.read_new(0, cx));
        let form = cx.entity();
        cx.spawn(async move |_, cx| {
            let failed = match read {
                Some(read) => Some(!read.await),
                None => None,
            };
            form.read_with(cx, |form, cx| match form.way(&form.lines[0], cx) {
                Way::No(why) => {
                    let failed = failed.unwrap_or(why != NOT_PUSHED);
                    Err((why, failed))
                }
                _ => Ok(()),
            })
        })
    }

    fn publish(&self, cx: &App) -> Action {
        Action::Publish {
            title: self.title.read(cx).value().trim().into(),
            text: self.text.read(cx).value().trim().into(),
            draft: self.draft,
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending || self.lacks(cx).is_some() {
            return;
        }
        let publish = self.publish(cx);
        let Action::Publish { title, text, draft } = &publish else {
            return;
        };
        let mut work: Vec<Selection> = Vec::new();
        let mut made = Vec::new();
        for line in self.lines.iter().filter(|line| self.goes(line, cx)) {
            let target = self.target(line, cx);
            match self.way(line, cx) {
                Way::Work(row) => work.extend(row.selection().map(|mut row| {
                    row.target = target;
                    row
                })),
                Way::Pushed(new) => {
                    let input = CreateMr {
                        title: title.clone(),
                        description: text.clone(),
                        target_branch: target.unwrap_or_default(),
                        draft: *draft,
                    };
                    let done = (self.scope).create_mr(cx, line.repo.clone(), input, new.clone());
                    made.push((line.repo.clone(), done));
                }
                _ => {}
            }
        }
        let asked: Vec<_> = work.iter().map(|row| row.checkout.clone()).collect();
        let work = (!work.is_empty())
            .then(|| requests::open_requests(cx, &self.scope, &self.session, work, publish));
        self.pending = true;
        for line in &mut self.lines {
            line.error = None;
        }
        // It outlives its sheet and its window until the requests are made.
        let form = cx.entity();
        let handle = window.window_handle();
        kernel::spawn(cx, async move |cx| {
            let mut went: Vec<Opened> = Vec::new();
            for (repo, done) in made {
                went.push((repo, done.await.map_err(|e| e.to_string())));
            }
            if let Some(work) = work {
                went.extend(work.await.unwrap_or_else(|e| {
                    let all = asked.into_iter();
                    all.map(|repo| (repo, Err(e.to_string()))).collect()
                }));
            }
            cx.update(|cx| {
                let shown = handle
                    .update(cx, |_, window, cx| {
                        window::afloat(window, cx) == Some(FORM) && !form.read(cx).stale(cx)
                    })
                    .unwrap_or(false);
                let ok = form.update(cx, |form, cx| form.landed(&went, shown, cx));
                if ok && shown {
                    _ = handle.update(cx, |_, window, cx| {
                        window::sink(window, cx);
                        if let [(repo, Ok(mr))] = &went[..] {
                            show_mr(cx, window, repo.clone(), mr.number);
                        }
                    });
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn landed(&mut self, went: &[Opened], shown: bool, cx: &mut Context<Self>) -> bool {
        self.pending = false;
        let failed = went.iter().any(|(_, went)| went.is_err());
        let several = went.len() > 1;
        if went.iter().any(|(_, went)| went.is_ok()) {
            self.move_issue(cx);
        }
        for (repo, went) in went {
            match went {
                Ok(mr) => {
                    self.lines.retain(|line| line.repo != *repo);
                    if !shown || several {
                        created(&self.scope, &self.session, repo, mr, several, cx);
                    }
                }
                Err(why) => {
                    if let Some(line) = self.lines.iter_mut().find(|line| line.repo == *repo) {
                        line.error = Some(why.clone());
                    }
                    if !shown {
                        failed_to_create(&self.scope, repo, several, why, cx);
                    }
                }
            }
        }
        cx.notify();
        if failed {
            return false;
        }
        ui_state::remove(&self.key, cx);
        true
    }

    /// Moves the issue on, as it was asked to, and remembers where for the next request.
    fn move_issue(&mut self, cx: &mut Context<Self>) {
        let Some(to) = self.jira_move.take().filter(|to| to.enabled) else {
            return;
        };
        let Some(transition) = to.transitions.get(to.to) else {
            return;
        };
        let name = transition.name.clone();
        let edit = JiraEdit::RememberMrTransition {
            project: to.project,
            transition_name: Some(name.clone()),
        };
        self.scope.edit_jira(cx, edit).detach();
        let id = jira::transition_target(to.source.as_ref(), transition);
        jira::apply_transition(self.scope.clone(), to.source, to.key, id, name, cx);
    }

    /// Asks what a ticked repository needs, and takes the title and the issue from the first.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for at in 0..self.lines.len() {
            let line = &self.lines[at];
            if line.ticked && line.reading.is_none() && matches!(self.way(line, cx), Way::Unread) {
                self.lines[at].reading = Some(self.read_new(at, cx));
            }
        }
        let first = self.lines.iter().find(|line| self.goes(line, cx));
        let Some((branch, title)) = first.and_then(|line| match self.way(line, cx) {
            Way::Work(row) => Some((row.commit.as_ref().ok()?.branch.clone(), None)),
            Way::Pushed(new) => Some((new.source_branch.clone(), Some(new.title.clone()))),
            _ => None,
        }) else {
            return;
        };
        let now = self.title.read(cx).value().to_string();
        if let Some(title) = title
            && self
                .suggested
                .as_ref()
                .is_some_and(|s| *s == now && *s != title)
        {
            self.suggested = Some(title.clone());
            self.title.update(cx, |field, cx| {
                field.set_value(title, window, cx);
                field.select_all(window, cx);
            });
        }
        self.follow_issue([&branch, &now], cx);
    }

    /// Offers to move the issue the branch names, once its next states are known.
    fn follow_issue(&mut self, of: [&str; 2], cx: &mut Context<Self>) {
        let scope = self.scope.clone();
        let Some((key, chip)) = self.jira.key_for(&scope, of, cx) else {
            self.jira_move = None;
            self.jira_error = None;
            return;
        };
        if self.jira_move.as_ref().is_some_and(|to| to.key == key) {
            self.jira_error = None;
            return;
        }
        self.jira_move = None;
        self.jira_error = None;
        let Some(detail) = chip.detail else {
            return;
        };
        if detail.transitions.is_empty() {
            if let Some(err) = detail.transitions_error {
                self.jira_error = Some((key, err));
            }
            return;
        }
        let project = detail.issue.project.clone();
        let last = Settings::in_scope(cx, scope.id())
            .and_then(|s| core_jira::remembered_mr_transition(s, &project));
        let to = last.and_then(|name| detail.transitions.iter().position(|t| t.name == name));
        self.jira_move = Some(JiraMove {
            key,
            project,
            source: chip.source,
            transitions: detail.transitions,
            enabled: false,
            to: to.unwrap_or(0),
        });
    }
}

fn failed_to_create(scope: &Scope, repo: &str, several: bool, why: &str, cx: &mut App) {
    let title = match several {
        true => format!(
            "Could not create merge request in {}",
            Workspace::get(cx).name_of_in(scope.id(), repo)
        ),
        false => "Could not create merge request".into(),
    };
    failed(&title, &Error::Other(why.into()), cx);
}

fn created(
    scope: &Scope,
    session: &str,
    repo: &str,
    mr: &MergeRequest,
    several: bool,
    cx: &mut App,
) {
    let number = super::mr::number(mr);
    let w = Workspace::get(cx);
    let place = match several {
        true => format!(" in {}", w.name_of_in(scope.id(), repo)),
        false => String::new(),
    };
    let doc = Doc::Mr {
        repo: repo.into(),
        number: mr.number,
    };
    let open = ToastAction::Doc {
        scope: scope.id().clone(),
        session: session.into(),
        doc,
    };
    let notice = Notice {
        title: format!("Merge request {number} created{place}"),
        body: Some(mr.title.clone()),
        signal: Some(ToastSignal::Ready),
        action: Some((format!("Open {number}"), open)),
        ..Notice::default()
    };
    activity::notify(notice, cx);
}
