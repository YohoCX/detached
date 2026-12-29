use std::collections::{HashMap, HashSet};

use detached_core::error::Error;
use detached_core::git::worktree::Preview;
use detached_core::said::Refusal;
use detached_core::sessions::{Candidate, Member, Request, Stage, Workset};
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, IntoElement, Render, Task, WeakEntity, Window,
};
use kernel::activity::{Activity, Level, Notice, ToastAction};
use kernel::calls::{EditSession, RunWorkset, Scope, ScopeId, WorksetRun};
use kernel::own::{owned, set_own};
use kernel::workset::Change;
use kernel::workspace::Workspace;
use kit::controls::{FieldEvent, FieldState};

use super::away::{archive_now, at_work};

mod view;
pub(crate) use super::away::{archive, archive_set};

/// A sheet for each workspace: one at work does not stand in the way of another.
#[derive(Default)]
struct Sheets(HashMap<ScopeId, Entity<Sheet>>);

impl Render for Sheets {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let here = Workspace::get(cx).scope().id().clone();
        self.0.retain(|id, sheet| {
            let sheet = sheet.read(cx);
            *id == here || sheet.busy || sheet.dialog.is_some()
        });
        let sheet = self.0.entry(here.clone());
        sheet
            .or_insert_with(|| Sheet::new(here, window, cx))
            .clone()
    }
}

pub fn overlay(_: &mut Window, cx: &mut App) -> AnyView {
    let sheets = cx.new(|_| Sheets::default());
    set_own(sheets.downgrade(), cx);
    sheets.into()
}

impl Sheet {
    fn new(owner: ScopeId, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let branch = cx.new(|cx| FieldState::new(window, cx));
            cx.subscribe(&branch, |s: &mut Sheet, _, e: &FieldEvent, cx| {
                if matches!(e, FieldEvent::Change) {
                    s.preview(cx);
                }
            })
            .detach();
            let activity = Activity::global(cx);
            cx.observe(&activity, |s, _, cx| {
                s.cancel_op(cx);
                cx.notify();
            })
            .detach();
            Sheet {
                owner,
                branch,
                dialog: None,
                loading: None,
                candidates: None,
                op: None,
                busy: false,
                stop: false,
                error: None,
                looks_away: false,
                retries: HashMap::new(),
            }
        })
    }
}

/// The sheet of the workspace `of`, made when the window has none yet.
fn sheet(of: &ScopeId, window: &mut Window, cx: &mut App) -> Option<Entity<Sheet>> {
    let sheets = sheets(cx)?;
    if let Some(sheet) = sheets.read(cx).0.get(of) {
        return Some(sheet.clone());
    }
    let sheet = Sheet::new(of.clone(), window, cx);
    sheets.update(cx, |all, _| all.0.insert(of.clone(), sheet.clone()));
    Some(sheet)
}

fn sheets(cx: &App) -> Option<Entity<Sheets>> {
    owned::<WeakEntity<Sheets>>(cx).and_then(WeakEntity::upgrade)
}

pub(crate) fn recipe_accepted(scope: &ScopeId, repo: &str, cx: &mut App) {
    let sheet = sheets(cx).and_then(|all| all.read(cx).0.get(scope).cloned());
    if let Some(sheet) = sheet {
        sheet.update(cx, |s, cx| {
            if matches!(&s.dialog, Some(Dialog::Form(form))
                if form.scope.id() == scope && form.rows.iter().any(|row| row.checked && row.repo.path == repo))
            {
                s.preview(cx);
            }
        });
    }
}

pub fn add(window: &mut Window, cx: &mut App) {
    if let Some(set) = selected(cx) {
        form(set, window, cx);
    }
}

pub(crate) fn add_to(set: Workset, window: &mut Window, cx: &mut App) {
    form(set, window, cx);
}

pub(super) fn selected(cx: &App) -> Option<Workset> {
    let w = Workspace::get(cx);
    w.sessions()
        .iter()
        .find(|s| s.id == w.session_id())
        .cloned()
}

fn form(set: Workset, window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    if w.id().is_none() {
        return;
    }
    let scope = w.scope().clone();
    let repos: Vec<_> = w
        .repos()
        .iter()
        .filter(|r| {
            r.worktree_of.is_none() && !r.read_only && !set.members.iter().any(|m| m.repo == r.path)
        })
        .cloned()
        .collect();
    if let Some(sheet) = sheet(scope.id(), window, cx) {
        sheet.update(cx, |s, cx| {
            if s.busy {
                return;
            }
            s.dialog = None;
            s.candidates = None;
            let branch = set.default_branch().unwrap_or("");
            s.branch
                .update(cx, |input, cx| input.set_value(branch, window, cx));
            let rows = repos
                .into_iter()
                .enumerate()
                .map(|(i, repo)| {
                    let branch =
                        cx.new(|cx| FieldState::new(window, cx).placeholder("The branch above"));
                    cx.subscribe(&branch, |s: &mut Sheet, _, e: &FieldEvent, cx| {
                        if matches!(e, FieldEvent::Change) {
                            s.preview(cx);
                        }
                    })
                    .detach();
                    Row {
                        repo,
                        i,
                        branch,
                        base: String::new(),
                        checked: false,
                        customize: false,
                        preview: None,
                        adopt: false,
                    }
                })
                .collect();
            s.error = None;
            s.loading = None;
            s.dialog = Some(Dialog::Form(Form {
                scope,
                set,
                rows,
                existing: vec![],
                fetched: HashSet::new(),
            }));
            cx.refresh_windows();
        });
    }
}

fn manage(at: &ScopeId, scope: Scope, mode: Manage, window: &mut Window, cx: &mut App) {
    if let Some(sheet) = sheet(at, window, cx) {
        sheet.update(cx, |s, cx| {
            if s.busy {
                return;
            }
            s.loading = None;
            s.candidates = None;
            s.error = None;
            s.dialog = Some(Dialog::Manage(Management { scope, mode }));
            cx.refresh_windows();
        });
    }
}

/// Says why the mission cannot be put in History yet.
pub(super) fn ask_to_stop(
    scope: Scope,
    set: Workset,
    why: String,
    window: &mut Window,
    cx: &mut App,
) {
    let of = scope.id().clone();
    manage(&of, scope, Manage::Archive(set), window, cx);
    if let Some(sheet) = sheet(&of, window, cx) {
        sheet.update(cx, |s, _| s.error = Some(why));
    }
}

pub(crate) fn drop_members_now(scope: Scope, id: String, repos: Vec<String>, cx: &mut App) {
    if repos.is_empty() {
        return;
    }
    kernel::spawn(cx, async move |cx| {
        for repo in repos {
            let task = cx.update(|cx| {
                scope.edit_session(
                    cx,
                    EditSession::Drop {
                        id: id.clone(),
                        repo,
                    },
                )
            });
            if let Err(e) = task.await {
                cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
                break;
            }
        }
    })
    .detach();
}

pub fn resume(scope: Scope, set: Workset, window: &mut Window, cx: &mut App) {
    let recreate = set
        .members
        .iter()
        .any(|m| m.stage != Stage::Pending && !m.state.usable());
    let mode = Manage::Resume {
        id: set.id,
        name: set.name,
        members: set.members,
        recreate,
    };
    resume_mode(scope, mode, window, cx);
}

pub(super) fn resume_recreate(
    scope: Scope,
    id: String,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    let mode = Manage::Resume {
        id,
        name,
        members: vec![],
        recreate: true,
    };
    resume_mode(scope, mode, window, cx);
}

fn resume_mode(scope: Scope, mode: Manage, window: &mut Window, cx: &mut App) {
    let auto = matches!(
        mode,
        Manage::Resume {
            recreate: false,
            ..
        }
    );
    let at = Workspace::get(cx).scope().id().clone();
    manage(&at, scope, mode, window, cx);
    if auto && let Some(sheet) = sheet(&at, window, cx) {
        sheet.update(cx, |s, cx| s.commit_manage(window, cx));
    }
}

/// The run that makes worktrees of the mission `id` again.
pub(crate) fn again(id: &str) -> String {
    format!("again.{id}")
}

/// Makes the worktrees of `repos` again. What could not be made is told by the sheet.
pub(crate) fn make_again(set: &Workset, repos: Vec<String>, window: &mut Window, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let run = RunWorkset::Change {
        id: set.id.clone(),
        repos: repos.clone(),
        action: Change::Provision(None),
    };
    let task = scope.run_workset(cx, again(&set.id), run);
    crate::spawn_window(window, cx, async move |cx| {
        let ran = task.await;
        _ = cx.update(|window, cx| match ran {
            Ok(run) => {
                let left = |m: &Member| repos.contains(&m.repo) && m.stage != Stage::Ready;
                if run.error.is_none() && (run.stopped || !run.set.members.iter().any(left)) {
                    return;
                }
                match run.error {
                    Some(e) if Workspace::get(cx).scope().id() != scope.id() => {
                        tell_trees(&run.set.name, Some(e), cx);
                    }
                    _ => recover(scope, run.set, window, cx),
                }
            }
            Err(e) => kernel::activity::say(e.to_string(), true, cx),
        });
    })
    .detach();
}

pub(crate) fn recover(scope: Scope, set: Workset, window: &mut Window, cx: &mut App) {
    if Workspace::get(cx).scope().id() != scope.id() {
        let body = set.members.iter().find_map(|m| m.error.clone());
        return tell_trees(&set.name, body, cx);
    }
    if let Some(sheet) = sheet(scope.id(), window, cx) {
        sheet.update(cx, |s, cx| {
            if !s.busy {
                s.error = None;
                s.loading = None;
                s.candidates = None;
                s.result(scope, set, window, cx);
                cx.refresh_windows();
            }
        });
    }
}

fn tell_trees(name: &str, body: Option<String>, cx: &mut App) {
    let notice = Notice {
        level: Level::Error,
        title: format!("Could not make worktrees for {name}"),
        body,
        ..Notice::default()
    };
    kernel::activity::notify(notice, cx);
}

enum Dialog {
    Form(Form),
    Manage(Management),
    Result(Scope, Workset),
}

struct Form {
    scope: Scope,
    set: Workset,
    rows: Vec<Row>,
    existing: Vec<Candidate>,
    fetched: HashSet<String>,
}

struct Row {
    repo: RepoInfo,
    i: usize,
    branch: Entity<FieldState>,
    /// What Git starts it from; empty for the usual one.
    base: String,
    checked: bool,
    customize: bool,
    preview: Option<Result<Preview, Refusal>>,
    adopt: bool,
}

impl Row {
    fn request(&self, branch: &str, cx: &App) -> Request {
        let value = self.branch.read(cx).value();
        Request {
            repo: self.repo.path.clone(),
            branch: if value.is_empty() {
                branch.into()
            } else {
                value.to_string()
            },
            base: (!self.base.is_empty()).then(|| self.base.clone()),
        }
    }
}

#[derive(Clone)]
enum Manage {
    Archive(Workset),
    Resume {
        id: String,
        name: String,
        members: Vec<Member>,
        recreate: bool,
    },
}

struct Management {
    scope: Scope,
    mode: Manage,
}

struct Sheet {
    owner: ScopeId,
    branch: Entity<FieldState>,
    dialog: Option<Dialog>,
    loading: Option<Task<()>>,
    candidates: Option<(String, Task<()>)>,
    op: Option<(Scope, String)>,
    busy: bool,
    stop: bool,
    error: Option<String>,
    /// It makes room for what it has shown over the page.
    looks_away: bool,
    retries: HashMap<String, Entity<FieldState>>,
}

impl Sheet {
    fn in_scope(&self, cx: &App) -> bool {
        self.owner == *Workspace::get(cx).scope().id()
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Form(form)) = &mut self.dialog else {
            return;
        };
        if self.busy {
            return;
        }
        self.error = None;
        let branch = self.branch.read(cx).value();
        for row in form.rows.iter_mut().filter(|r| r.adopt) {
            let request = row.request(&branch, cx);
            row.adopt = form.existing.iter().any(|c| {
                c.repo == row.repo.path
                    && c.branch.as_deref() == Some(&request.branch)
                    && c.refusal.is_none()
            });
        }
        let checked_repo = form
            .rows
            .iter()
            .find(|r| r.checked)
            .map(|r| r.repo.path.clone());
        let (cand_scope, cand_id, load_repo) = match checked_repo {
            Some(repo)
                if !form.fetched.contains(&repo)
                    && self
                        .candidates
                        .as_ref()
                        .is_none_or(|(in_flight, _)| *in_flight != repo) =>
            {
                (
                    Some(form.scope.clone()),
                    Some(form.set.id.clone()),
                    Some(repo),
                )
            }
            _ => (None, None, None),
        };
        let requests: Vec<_> = form
            .rows
            .iter_mut()
            .filter(|r| r.checked && !r.adopt)
            .filter_map(|row| {
                row.preview = None;
                let request = row.request(&branch, cx);
                (!request.branch.trim().is_empty()).then_some((row.i, request))
            })
            .collect();
        self.loading = None;
        if let (Some(scope), Some(id), Some(repo)) = (cand_scope, cand_id, load_repo) {
            let task = scope.worktree_candidates(cx, Some(repo.clone()));
            let key = repo.clone();
            let load = cx.spawn(async move |this, cx| {
                let result = task.await;
                _ = this.update(cx, |s, cx| {
                    if let Some(Dialog::Form(f)) = &mut s.dialog
                        && f.scope.id() == scope.id()
                        && f.set.id == id
                    {
                        match result {
                            Ok(rows) => {
                                f.existing.retain(|c| {
                                    c.repo != repo && !rows.iter().any(|r| r.path == c.path)
                                });
                                f.existing.extend(rows);
                                f.fetched.insert(repo);
                            }
                            Err(e) => s.error = Some(e.to_string()),
                        }
                        cx.notify();
                    }
                    s.candidates = None;
                });
            });
            self.candidates = Some((key, load));
        }
        if !requests.is_empty() {
            let (indices, requests): (Vec<_>, _) = requests.into_iter().unzip();
            let task = form.scope.preview_provision(cx, None, requests);
            self.loading = Some(cx.spawn(async move |this, cx| {
                let result = task.await;
                _ = this.update(cx, |s, cx| {
                    if let Some(Dialog::Form(f)) = &mut s.dialog {
                        match result {
                            Ok(preview) => {
                                for (i, p) in indices.into_iter().zip(preview.rows) {
                                    f.rows[i].preview = Some(p);
                                }
                            }
                            Err(e) => s.error = Some(e.to_string()),
                        }
                    }
                    s.loading = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Form(f)) = &self.dialog else {
            return;
        };
        let branch = self.branch.read(cx).value().to_string();
        if self.busy || !valid(f) {
            return;
        }
        let scope = f.scope.clone();
        let selected: Vec<_> = f.rows.iter().filter(|r| r.checked).collect();
        let adopt = selected.first().filter(|r| r.adopt).and_then(|r| {
            existing(f, &r.repo.path, &r.request(&branch, cx).branch).map(|c| c.path.clone())
        });
        let request = selected.first().map(|r| r.request(&branch, cx));
        let id = f.set.id.clone();
        if let Some(path) = adopt {
            self.commit(scope, EditSession::AddExisting { id, path }, window, cx);
        } else if let Some(request) = request {
            self.run(scope, RunWorkset::Add { id, request }, window, cx);
        }
    }

    fn commit_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Manage(m)) = &self.dialog else {
            return;
        };
        if self.busy {
            return;
        }
        self.stop = false;
        let (scope, mode) = (m.scope.clone(), m.mode.clone());
        match mode {
            Manage::Resume {
                id, recreate: true, ..
            } => self.run(scope, RunWorkset::Resume(id), window, cx),
            Manage::Resume {
                id,
                recreate: false,
                ..
            } => self.commit(scope, EditSession::Resume(id), window, cx),
            Manage::Archive(set) => match at_work(&scope, &set, cx) {
                Some(why) => {
                    self.error = Some(why);
                    cx.notify();
                }
                None => {
                    self.close(cx);
                    archive_now(scope, set, window, cx);
                }
            },
        }
    }

    fn commit(
        &mut self,
        scope: Scope,
        edit: EditSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let resume = matches!(edit, EditSession::Resume(_));
        let task = scope.edit_session(cx, edit);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let result = task.await;
            _ = this.update_in(cx, |s, _, cx| {
                s.busy = false;
                match result {
                    Ok(Some(set)) => {
                        s.close(cx);
                        if resume {
                            finish_resume(&scope, &set, cx);
                        }
                    }
                    Ok(None) => s.close(cx),
                    Err(e) => {
                        if matches!(e, Error::Refused(Refusal::Recreate(_)))
                            && let Some(Dialog::Manage(m)) = &mut s.dialog
                            && let Manage::Resume { recreate, .. } = &mut m.mode
                            && !*recreate
                        {
                            *recreate = true;
                        }
                        s.fail(e, cx);
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn run(&mut self, scope: Scope, run: RunWorkset, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.stop = false;
        self.error = None;
        let reopening = matches!(run, RunWorkset::Resume(_))
            || matches!(&self.dialog, Some(Dialog::Result(_, set)) if set.archived.is_some());
        let changed: Vec<_> = match &run {
            RunWorkset::Add { request, .. } => vec![request.repo.clone()],
            RunWorkset::Create { .. } | RunWorkset::Resume(_) => vec![],
            RunWorkset::Change { repos, .. } => repos.clone(),
        };
        let tag = detached_core::backend::random();
        self.op = Some((scope.clone(), tag.clone()));
        let task = scope.run_workset(cx, tag, run);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let outcome = task.await;
            _ = this.update_in(cx, |s, window, cx| {
                s.op = None;
                s.busy = false;
                let WorksetRun {
                    set,
                    stopped,
                    error,
                    ..
                } = match outcome {
                    Ok(outcome) => outcome,
                    Err(e) => {
                        s.fail(e, cx);
                        return;
                    }
                };
                let resumes = |m: &Management| matches!(m.mode, Manage::Resume { .. });
                if matches!(&s.dialog, Some(Dialog::Form(_)))
                    || matches!(&s.dialog, Some(Dialog::Manage(m)) if resumes(m))
                {
                    s.result(scope.clone(), set.clone(), window, cx);
                } else {
                    s.replace(set.clone());
                    s.sync_retry_inputs(&set, window, cx);
                }
                if let Some(e) = error {
                    s.fail(e, cx);
                    return;
                }
                if stopped {
                    s.error = Some("Cancelled. No further worktrees were changed.".into());
                }
                if reopening && set.archived.is_none() {
                    s.close(cx);
                    finish_resume(&scope, &set, cx);
                    return;
                }
                match &s.dialog {
                    Some(Dialog::Result(..))
                        if !reopening
                            && !stopped
                            && set
                                .members
                                .iter()
                                .all(|m| !changed.contains(&m.repo) || m.stage == Stage::Ready) =>
                    {
                        s.close(cx);
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn result(&mut self, scope: Scope, set: Workset, window: &mut Window, cx: &mut Context<Self>) {
        self.retries.clear();
        self.sync_retry_inputs(&set, window, cx);
        self.dialog = Some(Dialog::Result(scope, set));
    }

    fn sync_retry_inputs(&mut self, set: &Workset, window: &mut Window, cx: &mut Context<Self>) {
        for member in set.members.iter().filter(|m| m.stage == Stage::Pending) {
            self.retries.entry(member.repo.clone()).or_insert_with(|| {
                cx.new(|cx| {
                    FieldState::new(window, cx)
                        .default_value(member.branch.clone().unwrap_or_default())
                })
            });
        }
    }

    fn replace(&mut self, value: Workset) {
        match &mut self.dialog {
            Some(Dialog::Result(_, set)) => *set = value,
            Some(Dialog::Manage(m)) => match &mut m.mode {
                Manage::Archive(set) => *set = value,
                Manage::Resume {
                    id, name, members, ..
                } => {
                    *id = value.id;
                    *name = value.name;
                    *members = value.members;
                }
            },
            _ => {}
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            self.stop = true;
            self.cancel_op(cx);
        } else {
            self.loading = None;
            self.candidates = None;
            self.dialog = None;
        }
        cx.refresh_windows();
    }

    fn cancel_op(&mut self, cx: &App) {
        if !self.stop {
            return;
        }
        let (Some((scope, _)), Some(op)) = (&self.op, self.current_op(cx)) else {
            return;
        };
        Activity::cancel_in(scope, op.id, cx);
        self.op = None;
    }

    fn fail(&mut self, error: impl ToString, cx: &mut Context<Self>) {
        (self.busy, self.op) = (false, None);
        if !self.in_scope(cx) {
            kernel::activity::say(error.to_string(), true, cx);
        }
        self.error = Some(error.to_string());
        cx.notify();
    }
}

fn existing<'a>(f: &'a Form, repo: &str, branch: &str) -> Option<&'a Candidate> {
    f.existing
        .iter()
        .find(|c| c.repo == repo && c.branch.as_deref() == Some(branch) && c.refusal.is_none())
}

fn valid(f: &Form) -> bool {
    f.rows.iter().any(|r| r.checked)
        && f.rows
            .iter()
            .filter(|r| r.checked)
            .all(|r| r.adopt || matches!(r.preview, Some(Ok(_))))
}

pub(super) fn finish_resume(scope: &Scope, set: &Workset, cx: &mut App) {
    if Workspace::get(cx).scope().id() == scope.id() {
        select(scope, &set.id, cx);
    } else {
        let open = ToastAction::Place {
            scope: scope.id().clone(),
            session: Some(set.id.clone()),
        };
        let notice = Notice {
            title: format!("{} is back", set.name),
            action: Some(("Open".into(), open)),
            duration_ms: Some(10_000),
            ..Notice::default()
        };
        kernel::activity::notify(notice, cx);
    }
}

fn select(scope: &Scope, id: &str, cx: &mut App) {
    Workspace::global(cx).update(cx, |w, cx| w.select_saved_session(scope.id(), id, cx));
}
