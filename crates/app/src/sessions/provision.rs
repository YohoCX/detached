use std::collections::HashMap;

use detached_core::git::worktree::{Cleanup, Preview};
use detached_core::sessions::{Candidate, MAIN, Request, Stage, Workset};
use detached_core::types::RepoInfo;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, Global, IntoElement, Render, Task,
    WeakEntity, Window,
};
use kernel::activity::Activity;
use kernel::calls::{EditSession, InspectWorktrees, RunWorkset, Scope, ScopeId, WorksetRun};
use kernel::workset::{self, Change};
use kernel::workspace::Workspace;

use crate::dock;

mod view;
pub(super) use view::cleanup_text;

struct Controller(WeakEntity<Sheet>);
impl Global for Controller {}

pub fn overlay(window: &mut Window, cx: &mut App) -> AnyView {
    let sheet = cx.new(|cx| {
        let name = cx.new(|cx| InputState::new(window, cx));
        let branch = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(
            &name,
            window,
            |s: &mut Sheet, _, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    s.name_changed(window, cx);
                }
            },
        )
        .detach();
        cx.subscribe(&branch, |s: &mut Sheet, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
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
            focus: cx.focus_handle(),
            name,
            branch,
            dialog: None,
            loading: None,
            candidates: None,
            op: None,
            busy: false,
            stop: false,
            error: None,
            retries: HashMap::new(),
            chat_repo: None,
        }
    });
    cx.set_global(Controller(sheet.downgrade()));
    cx.new(|_| Overlay(sheet)).into()
}

struct Overlay(Entity<Sheet>);

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.0.read(cx).page_mode() {
            gpui_kit::Empty.into_any_element()
        } else {
            self.0.clone().into_any_element()
        }
    }
}

pub(crate) fn page(cx: &App) -> Option<AnyView> {
    let sheet = sheet(cx)?;
    (sheet.read(cx).page_mode() && sheet.read(cx).in_scope(cx)).then(|| sheet.into())
}

pub(crate) fn new_page(cx: &App) -> Option<(String, Option<String>)> {
    let sheet = sheet(cx)?;
    let s = sheet.read(cx);
    if !s.in_scope(cx) {
        return None;
    }
    match &s.dialog {
        Some(Dialog::Form(Form { set: None, .. })) => {
            let name = s.name.read(cx).value();
            Some((
                if name.trim().is_empty() {
                    "New session".into()
                } else {
                    name.trim().to_owned()
                },
                None,
            ))
        }
        Some(Dialog::Result(_, set, true)) => Some((set.name.clone(), Some(set.id.clone()))),
        _ => None,
    }
}

fn sheet(cx: &App) -> Option<Entity<Sheet>> {
    cx.try_global::<Controller>().and_then(|c| c.0.upgrade())
}

pub fn new(window: &mut Window, cx: &mut App) {
    new_named("", window, cx);
}

pub(crate) fn new_for_issue(name: &str, branch: &str, window: &mut Window, cx: &mut App) {
    crate::shell::enter_session(window, cx);
    form(None, name, Some(branch), None, window, cx);
}

pub(crate) fn new_named(name: &str, window: &mut Window, cx: &mut App) {
    crate::shell::enter_session(window, cx);
    if let Some(sheet) = sheet(cx)
        && sheet.read(cx).new_form()
        && sheet.read(cx).in_scope(cx)
    {
        if !name.is_empty() && !sheet.read(cx).busy {
            let input = sheet.read(cx).name.clone();
            input.update(cx, |input, cx| {
                input.set_value(name, window, cx);
                input.focus(window, cx);
            });
        }
        return;
    }
    form(None, name, None, None, window, cx);
}

pub(crate) fn dismiss_new(cx: &mut App) -> bool {
    if let Some(sheet) = sheet(cx)
        && sheet.read(cx).page_mode()
        && sheet.read(cx).in_scope(cx)
    {
        return sheet.update(cx, |s, cx| {
            if s.busy {
                return false;
            }
            s.close(cx);
            true
        });
    }
    true
}

pub(super) fn focus_new(window: &mut Window, cx: &mut App) {
    if let Some(sheet) = sheet(cx)
        && sheet.read(cx).new_form()
        && sheet.read(cx).in_scope(cx)
    {
        let name = sheet.read(cx).name.clone();
        name.update(cx, |input, cx| input.focus(window, cx));
    }
}

pub(crate) fn recipe_accepted(scope: &ScopeId, repo: &str, cx: &mut App) {
    if let Some(sheet) = sheet(cx) {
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
        form(Some(set), "", None, None, window, cx);
    }
}

fn selected(cx: &App) -> Option<Workset> {
    let w = Workspace::get(cx);
    w.sessions()
        .iter()
        .find(|s| s.id == w.session_id())
        .cloned()
}

pub(crate) fn new_chat(repo: String, window: &mut Window, cx: &mut App) {
    crate::shell::enter_session(window, cx);
    form(None, "", None, Some(repo), window, cx);
}

fn form(
    set: Option<Workset>,
    name: &str,
    branch_override: Option<&str>,
    chat_repo: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let w = Workspace::get(cx);
    if w.id().is_none() {
        return;
    }
    let scope = w.scope().clone();
    let repos: Vec<_> = w
        .repos()
        .iter()
        .filter(|r| {
            r.worktree_of.is_none()
                && !r.read_only
                && chat_repo.as_ref().is_none_or(|p| *p == r.path)
                && !set
                    .as_ref()
                    .is_some_and(|s| s.members.iter().any(|m| m.repo == r.path))
        })
        .cloned()
        .collect();
    if let Some(sheet) = sheet(cx) {
        sheet.update(cx, |s, cx| {
            if s.busy {
                return;
            }
            s.dialog = None;
            s.candidates = None;
            s.chat_repo = chat_repo.clone();
            let branch = branch_override
                .or_else(|| set.as_ref().and_then(Workset::default_branch))
                .unwrap_or("");
            s.branch
                .update(cx, |input, cx| input.set_value(branch, window, cx));
            s.name.update(cx, |input, cx| {
                input.set_value(name, window, cx);
                if set.is_none() {
                    input.focus(window, cx);
                }
            });
            let rows = repos
                .into_iter()
                .enumerate()
                .map(|(i, repo)| {
                    let branch = cx.new(|cx| InputState::new(window, cx));
                    let base = cx.new(|cx| InputState::new(window, cx));
                    for state in [&branch, &base] {
                        cx.subscribe(state, |s: &mut Sheet, _, e: &InputEvent, cx| {
                            if matches!(e, InputEvent::Change) {
                                s.preview(cx);
                            }
                        })
                        .detach();
                    }
                    Row {
                        repo,
                        i,
                        branch,
                        base,
                        checked: chat_repo.is_some(),
                        customize: false,
                        preview: None,
                        adopt: false,
                    }
                })
                .collect();
            if set.is_some() {
                window.focus(&s.focus, cx);
            }
            s.error = None;
            s.loading = None;
            let adding = set.as_ref().map(|s| s.id.clone());
            s.dialog = Some(Dialog::Form(Form {
                scope: scope.clone(),
                set,
                rows,
                generated: branch_override.unwrap_or("").to_string(),
                edit_branch: branch_override.is_some(),
                shared_preview: None,
                existing: vec![],
                failures: HashMap::new(),
            }));
            if branch_override.is_some() {
                s.preview(cx);
            } else if !name.is_empty() {
                s.name_changed(window, cx);
            }
            if let Some(id) = adding {
                let task = scope.worktree_candidates(cx);
                s.candidates = Some(cx.spawn(async move |this, cx| {
                    let result = task.await;
                    _ = this.update(cx, |s, cx| {
                        if let Some(Dialog::Form(f)) = &mut s.dialog
                            && f.scope.id() == scope.id()
                            && f.set.as_ref().is_some_and(|s| s.id == id)
                        {
                            match result {
                                Ok(rows) => f.existing = rows,
                                Err(e) => s.error = Some(e.to_string()),
                            }
                            cx.notify();
                        }
                        s.candidates = None;
                    });
                }));
            }
            cx.refresh_windows();
        });
    }
}

fn manage(scope: Scope, set: Workset, mode: Manage, window: &mut Window, cx: &mut App) {
    if let Some(sheet) = sheet(cx) {
        sheet.update(cx, |s, cx| {
            if s.busy {
                return;
            }
            s.loading = None;
            s.candidates = None;
            s.error = None;
            s.chat_repo = None;
            window.focus(&s.focus, cx);
            s.dialog = Some(Dialog::Manage(Management {
                scope,
                set,
                mode,
                rows: vec![],
                confirm: None,
            }));
            s.load_cleanup(cx);
            cx.refresh_windows();
        });
    }
}

pub fn archive(window: &mut Window, cx: &mut App) {
    if let Some(set) = selected(cx) {
        manage(
            Workspace::get(cx).scope().clone(),
            set,
            Manage::Archive,
            window,
            cx,
        );
    }
}

pub(crate) fn archive_now(id: String, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    let task = scope.edit_session(cx, EditSession::Archive(id));
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = task.await {
            cx.update(|cx| Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx)));
        }
    })
    .detach();
}

pub(crate) fn drop_members_now(id: String, repos: Vec<String>, cx: &mut App) {
    if repos.is_empty() {
        return;
    }
    let scope = Workspace::get(cx).scope().clone();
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
                cx.update(|cx| {
                    Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx))
                });
                break;
            }
        }
    })
    .detach();
}

pub fn cleanup(set: Workset, window: &mut Window, cx: &mut App) {
    manage(
        Workspace::get(cx).scope().clone(),
        set,
        Manage::Cleanup(None),
        window,
        cx,
    );
}

pub fn remove_member(repo: String, window: &mut Window, cx: &mut App) {
    if let Some(set) = selected(cx) {
        manage(
            Workspace::get(cx).scope().clone(),
            set,
            Manage::Cleanup(Some(repo)),
            window,
            cx,
        );
    }
}

pub fn resume(set: Workset, window: &mut Window, cx: &mut App) {
    let recreate = set
        .members
        .iter()
        .any(|m| m.stage != Stage::Pending && !m.state.usable());
    manage(
        Workspace::get(cx).scope().clone(),
        set,
        Manage::Resume(recreate),
        window,
        cx,
    );
    if !recreate && let Some(sheet) = sheet(cx) {
        sheet.update(cx, |s, cx| s.commit_manage(window, cx));
    }
}

pub(crate) fn recover(set: Workset, window: &mut Window, cx: &mut App) {
    if let Some(sheet) = sheet(cx) {
        let scope = Workspace::get(cx).scope().clone();
        sheet.update(cx, |s, cx| {
            if !s.busy {
                s.chat_repo = None;
                let open = set.draft;
                s.error = None;
                s.loading = None;
                s.candidates = None;
                s.result(scope, set, open, window, cx);
                cx.refresh_windows();
            }
        });
    }
}

enum Dialog {
    Form(Form),
    Manage(Management),
    Result(Scope, Workset, bool),
}

struct Form {
    scope: Scope,
    set: Option<Workset>,
    rows: Vec<Row>,
    generated: String,
    edit_branch: bool,
    shared_preview: Option<Result<(), String>>,
    existing: Vec<Candidate>,
    failures: HashMap<String, String>,
}

struct Row {
    repo: RepoInfo,
    i: usize,
    branch: Entity<InputState>,
    base: Entity<InputState>,
    checked: bool,
    customize: bool,
    preview: Option<Result<Preview, String>>,
    adopt: bool,
}

impl Row {
    fn request(&self, branch: &str, cx: &App) -> Request {
        let value = self.branch.read(cx).value();
        let base = self.base.read(cx).value().trim().to_owned();
        Request {
            repo: self.repo.path.clone(),
            branch: if value.is_empty() {
                branch.into()
            } else {
                value.to_string()
            },
            base: (!base.is_empty()).then_some(base),
        }
    }
}

#[derive(Clone)]
enum Manage {
    Archive,
    Cleanup(Option<String>),
    Resume(bool),
}

struct Management {
    scope: Scope,
    set: Workset,
    mode: Manage,
    rows: InspectWorktrees,
    confirm: Option<String>,
}

struct Sheet {
    focus: FocusHandle,
    name: Entity<InputState>,
    branch: Entity<InputState>,
    dialog: Option<Dialog>,
    loading: Option<Task<()>>,
    candidates: Option<Task<()>>,
    op: Option<(Scope, String)>,
    busy: bool,
    stop: bool,
    error: Option<String>,
    retries: HashMap<String, Entity<InputState>>,
    chat_repo: Option<String>,
}

impl Sheet {
    fn in_scope(&self, cx: &App) -> bool {
        let scope = match &self.dialog {
            Some(Dialog::Form(form)) => &form.scope,
            Some(Dialog::Manage(m)) => &m.scope,
            Some(Dialog::Result(scope, ..)) => scope,
            None => return true,
        };
        scope.id() == Workspace::get(cx).scope().id()
    }

    fn new_form(&self) -> bool {
        matches!(&self.dialog, Some(Dialog::Form(Form { set: None, .. })))
    }

    fn name_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::Form(form)) = &mut self.dialog
            && !self.busy
            && form.set.is_none()
        {
            let name = self.name.read(cx).value();
            let generated = suggested_branch(&name);
            if self.branch.read(cx).value().as_ref() == form.generated {
                self.branch
                    .update(cx, |input, cx| input.set_value(&generated, window, cx));
            }
            form.generated = generated;
            self.preview(cx);
            cx.refresh_windows();
        }
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Form(form)) = &mut self.dialog else {
            return;
        };
        if self.busy {
            return;
        }
        let branch = self.branch.read(cx).value();
        for row in form.rows.iter_mut().filter(|r| r.adopt) {
            let request = row.request(&branch, cx);
            row.adopt = form.existing.iter().any(|c| {
                c.repo == row.repo.path
                    && c.branch.as_deref() == Some(&request.branch)
                    && c.refusal.is_none()
            });
        }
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
        form.shared_preview = None;
        self.loading = None;
        if let Some((_, first)) = requests.first() {
            let shared = (form.set.is_none()
                && !branch.trim().is_empty()
                && !requests
                    .iter()
                    .any(|(_, r)| r.branch.as_str() == branch.as_ref()))
            .then(|| (first.repo.clone(), branch.to_string()));
            let (indices, requests): (Vec<_>, _) = requests.into_iter().unzip();
            let task = form.scope.preview_provision(cx, shared, requests);
            self.loading = Some(cx.spawn(async move |this, cx| {
                let result = task.await;
                _ = this.update(cx, |s, cx| {
                    if let Some(Dialog::Form(f)) = &mut s.dialog {
                        match result {
                            Ok(preview) => {
                                f.shared_preview = Some(preview.shared);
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
        let name = self.name.read(cx).value().trim().to_owned();
        let branch = self.branch.read(cx).value().to_string();
        if self.busy || !valid(f, &name, &branch) {
            return;
        }
        let scope = f.scope.clone();
        let selected: Vec<_> = f.rows.iter().filter(|r| r.checked).collect();
        let adopt = selected.first().filter(|r| r.adopt).and_then(|r| {
            existing(f, &r.repo.path, &r.request(&branch, cx).branch).map(|c| c.path.clone())
        });
        let requests: Vec<_> = selected.iter().map(|r| r.request(&branch, cx)).collect();
        let run = if let Some(set) = &f.set {
            if let Some(path) = adopt {
                self.commit(
                    scope,
                    EditSession::AddExisting {
                        id: set.id.clone(),
                        path,
                    },
                    window,
                    cx,
                );
                return;
            }
            let Some(request) = requests.into_iter().next() else {
                return;
            };
            RunWorkset::Add {
                id: set.id.clone(),
                request,
            }
        } else {
            RunWorkset::Create {
                name,
                branch,
                requests,
            }
        };
        self.run(scope, run, window, cx);
    }

    fn load_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Manage(m)) = &self.dialog else {
            return;
        };
        if !matches!(m.mode, Manage::Cleanup(_)) {
            return;
        }
        let task = m.scope.inspect_worktrees(cx, m.set.id.clone());
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            _ = this.update(cx, |s, cx| {
                s.loading = None;
                match result {
                    Ok(rows) => {
                        if let Some(Dialog::Manage(m)) = &mut s.dialog {
                            m.rows = rows;
                        }
                    }
                    Err(e) => s.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn commit_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Manage(m)) = &self.dialog else {
            return;
        };
        if self.busy {
            return;
        }
        self.stop = false;
        let (scope, set, mode) = (m.scope.clone(), m.set.clone(), m.mode.clone());
        match mode {
            Manage::Cleanup(filter) => {
                let force = m.confirm.is_some();
                let expected: Vec<_> = m
                    .rows
                    .iter()
                    .filter(|(member, p)| match &m.confirm {
                        Some(repo) => &member.repo == repo,
                        None => {
                            filter.as_ref().is_none_or(|r| r == &member.repo)
                                && p.as_ref().is_ok_and(Cleanup::clean)
                        }
                    })
                    .map(|(m, _)| m.clone())
                    .collect();
                let repos: Vec<_> = expected.iter().map(|m| m.repo.clone()).collect();
                let drop_member = filter.is_some() && set.archived.is_none();
                if repos.is_empty() || self.refuse(&scope, &set, Some(&repos), cx) {
                    return;
                }
                let Some(Dialog::Manage(m)) = &mut self.dialog else {
                    return;
                };
                m.confirm = None;
                let run = RunWorkset::Change {
                    id: set.id,
                    repos,
                    action: Change::Remove {
                        force,
                        drop_member,
                        expected,
                    },
                };
                self.run(scope, run, window, cx);
            }
            Manage::Resume(true) => self.run(scope, RunWorkset::Resume(set.id), window, cx),
            Manage::Resume(false) => self.commit(scope, EditSession::Resume(set.id), window, cx),
            Manage::Archive => {
                if !self.refuse(&scope, &set, None, cx) {
                    self.commit(scope, EditSession::Archive(set.id), window, cx);
                }
            }
        }
    }

    fn refuse(
        &mut self,
        scope: &Scope,
        set: &Workset,
        repos: Option<&[String]>,
        cx: &mut Context<Self>,
    ) -> bool {
        if scope.id().is_local()
            && let Some(reason) = workset::blocker(scope.id(), set, repos, cx)
        {
            self.error = Some(format!("Refused: {reason}"));
            cx.notify();
            true
        } else {
            false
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
        let archive = matches!(edit, EditSession::Archive(_));
        let task = scope.edit_session(cx, edit);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let result = task.await;
            _ = this.update_in(cx, |s, window, cx| {
                s.busy = false;
                match result {
                    Ok(Some(set)) => {
                        s.close(cx);
                        if Workspace::get(cx).scope().id() != scope.id() {
                            return;
                        }
                        if resume {
                            resumed(&scope, &set, window, cx);
                        }
                        if archive {
                            Workspace::global(cx).update(cx, |w, cx| {
                                if w.session_id() == set.id {
                                    w.switch_session(MAIN, cx);
                                }
                            });
                            super::open_archive(window, cx);
                        }
                    }
                    Ok(None) => s.close(cx),
                    Err(e) => {
                        if e.to_string()
                            .contains("Confirm recreating the missing worktrees")
                            && let Some(Dialog::Manage(m)) = &mut s.dialog
                            && matches!(m.mode, Manage::Resume(false))
                        {
                            m.mode = Manage::Resume(true);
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
            || matches!(&self.dialog, Some(Dialog::Result(_, set, _)) if set.archived.is_some());
        let changed: Vec<_> = match &run {
            RunWorkset::Create { requests, .. } => {
                requests.iter().map(|r| r.repo.clone()).collect()
            }
            RunWorkset::Add { request, .. } => vec![request.repo.clone()],
            RunWorkset::Resume(_) => vec![],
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
                    discarded,
                    stopped,
                    error,
                } = match outcome {
                    Ok(outcome) => outcome,
                    Err(e) => {
                        s.fail(e, cx);
                        return;
                    }
                };
                if discarded && let Some(Dialog::Form(form)) = &mut s.dialog {
                    form.failures = set
                        .members
                        .into_iter()
                        .filter_map(|m| m.error.map(|error| (m.repo, error)))
                        .collect();
                    s.preview(cx);
                    if stopped {
                        s.error = Some("Cancelled before creating a worktree.".into());
                    } else if let Some(e) = error {
                        s.fail(e, cx);
                    }
                    return;
                }
                if let Some(Dialog::Form(form)) = &s.dialog {
                    let open = form.set.is_none();
                    s.result(scope.clone(), set.clone(), open, window, cx);
                } else if matches!(&s.dialog, Some(Dialog::Manage(m)) if matches!(m.mode, Manage::Resume(_))) {
                    s.result(scope.clone(), set.clone(), false, window, cx);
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
                if !stopped
                    && scope.id().is_local()
                    && Workspace::get(cx).scope().id() == scope.id()
                    && let Some(repo) = &s.chat_repo
                    && let Some(member) = set
                        .members
                        .iter()
                        .find(|m| &m.repo == repo && m.stage == Stage::Ready)
                {
                    let path = member.path.clone();
                    select(&scope, &set.id, cx);
                    s.close(cx);
                    crate::chat::new_chat(path, cx);
                    return;
                }
                if reopening && set.archived.is_none() {
                    s.close(cx);
                    if Workspace::get(cx).scope().id() == scope.id() {
                        resumed(&scope, &set, window, cx);
                    }
                    return;
                }
                match &s.dialog {
                    Some(Dialog::Manage(m)) => {
                        if matches!(m.mode, Manage::Cleanup(Some(_)))
                            && !set.members.iter().any(|m| m.error.is_some())
                        {
                            s.close(cx);
                        } else {
                            s.load_cleanup(cx);
                        }
                    }
                    Some(Dialog::Result(_, _, false))
                        if !reopening
                            && !stopped
                            && set.members.iter()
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

    fn result(
        &mut self,
        scope: Scope,
        set: Workset,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.retries.clear();
        self.sync_retry_inputs(&set, window, cx);
        self.dialog = Some(Dialog::Result(scope, set, open));
    }

    fn sync_retry_inputs(&mut self, set: &Workset, window: &mut Window, cx: &mut Context<Self>) {
        for member in set.members.iter().filter(|m| m.stage == Stage::Pending) {
            self.retries.entry(member.repo.clone()).or_insert_with(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(member.branch.clone().unwrap_or_default())
                })
            });
        }
    }

    fn replace(&mut self, value: Workset) {
        match &mut self.dialog {
            Some(Dialog::Result(_, set, _)) => *set = value,
            Some(Dialog::Manage(m)) => m.set = value,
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
            self.chat_repo = None;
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
        if scope.id().is_local() {
            Activity::cancel_op(op.id, cx);
        } else if let Some((boot, _)) = Activity::global(cx).read(cx).host_ops(scope.id()) {
            Activity::cancel_host_op(scope, boot, op.id, cx).detach();
        }
        self.op = None;
    }

    fn fail(&mut self, error: impl ToString, cx: &mut Context<Self>) {
        self.busy = false;
        self.op = None;
        self.error = Some(error.to_string());
        cx.notify();
    }
}

fn existing<'a>(f: &'a Form, repo: &str, branch: &str) -> Option<&'a Candidate> {
    f.existing
        .iter()
        .find(|c| c.repo == repo && c.branch.as_deref() == Some(branch) && c.refusal.is_none())
}

fn suggested_branch(name: &str) -> String {
    let name = name.trim();
    if name.contains('/')
        && !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .chars()
            .any(|c| c.is_ascii_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
    {
        return name.to_owned();
    }
    let lower = name.to_lowercase();
    let slug = lower
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '_' | '.'))
        .map(|part| part.trim_matches(['-', '.']))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = slug
        .split('.')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(".");
    if slug.is_empty() {
        return String::new();
    }
    if let Some(base) = slug.strip_suffix(".lock") {
        return format!("feature/{base}-lock");
    }
    format!("feature/{slug}")
}

fn valid(f: &Form, name: &str, branch: &str) -> bool {
    let name = name.trim();
    (f.set.is_some()
        || !name.is_empty()
            && !name.eq_ignore_ascii_case("Main checkouts")
            && !name.chars().any(char::is_control)
            && !branch.trim().is_empty()
            && f.shared_preview.as_ref().is_some_and(Result::is_ok))
        && f.rows.iter().any(|r| r.checked)
        && f.rows
            .iter()
            .filter(|r| r.checked)
            .all(|r| r.adopt || matches!(r.preview, Some(Ok(_))))
}

fn resumed(scope: &Scope, set: &Workset, window: &mut Window, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| {
        a.say(format!("Resumed {} as you left it.", set.name), false, cx)
    });
    select(scope, &set.id, cx);
    let scope = scope.id().clone();
    window.defer(cx, move |window, cx| {
        if Workspace::get(cx).scope().id() == &scope {
            crate::files::choose_explorer(crate::files::ExplorerMode::Files, window, cx);
        }
    });
}

fn select(scope: &Scope, id: &str, cx: &mut App) {
    Workspace::global(cx).update(cx, |w, cx| w.select_saved_session(scope.id(), id, cx));
}

#[cfg(test)]
mod tests {
    use super::suggested_branch;

    #[test]
    fn branch_suggestions_keep_refs_and_make_valid_slugs_from_titles() {
        for (name, expected) in [
            ("", ""),
            (" ? ... ", ""),
            ("App maintenance", "feature/app-maintenance"),
            (
                "APP-123: Показать статус?",
                "feature/app-123-показать-статус",
            ),
            ("Release 0.6.1", "feature/release-0.6.1"),
            ("..Ship..0.6.lock...", "feature/ship.0.6-lock"),
            ("feature/foo.lock", "feature/feature-foo-lock"),
            ("feature/.hidden", "feature/feature-hidden"),
            ("Feature/App-maintenance", "Feature/App-maintenance"),
        ] {
            assert_eq!(suggested_branch(name), expected, "{name}");
        }
    }
}
