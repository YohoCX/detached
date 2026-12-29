//! The command finished work has to pass, shared by a workspace or set as a repo exception.

use detached_core::processes::scripts::Candidate;
use detached_core::processes::{Agents, Entry, gate};
use detached_core::settings::repo_defaults::{
    self, CheckException, CheckSpec, DefaultEdit, ExceptionEdit, Origin,
};
use detached_core::store::Scope as StoreScope;
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div, prelude::FluentBuilder,
};
use kernel::calls::{Scope, SettingsEdit};
use kernel::proc;
use kernel::resource::{Interest, Known};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row};
use kit::controls::{FieldEvent, FieldState, button, field, go_on};
use kit::patterns::{Setting, setting};
use kit::tokens::space;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum CheckTarget {
    Default,
    Exception { repo: String, index: usize },
}

pub(super) struct Check {
    scope: Scope,
    target: CheckTarget,
    defs: Option<Interest<Vec<Entry>>>,
    scripts: Option<Interest<Vec<Candidate>>>,
    writing: Option<Entity<FieldState>>,
    saving: bool,
}

impl Check {
    pub(super) fn new(scope: Scope, target: CheckTarget, cx: &mut Context<Self>) -> Self {
        cx.observe(&Settings::global(cx), |_, _, cx| cx.notify())
            .detach();
        Workspace::observe(cx, |_, cx| cx.notify()).detach();
        let (defs, scripts) = match &target {
            CheckTarget::Default => (None, None),
            CheckTarget::Exception { repo, .. } => {
                let defs = proc::definitions_in(cx, scope.clone(), repo);
                let scripts = proc::check_scripts(cx, scope.clone(), repo);
                (
                    Some(Interest::view(defs, cx)),
                    Some(Interest::view(scripts, cx)),
                )
            }
        };
        Self {
            scope,
            target,
            defs,
            scripts,
            writing: None,
            saving: false,
        }
    }

    pub(super) fn set_index(&mut self, index: usize) {
        if let CheckTarget::Exception { index: cur, .. } = &mut self.target {
            *cur = index;
        }
    }

    fn id(&self, what: &str) -> SharedString {
        match &self.target {
            CheckTarget::Default => SharedString::from(format!("repos.default.check.{what}")),
            CheckTarget::Exception { index, .. } => {
                SharedString::from(format!("repos.exception.{index}.check.{what}"))
            }
        }
    }

    fn write(&mut self, now: &str, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder("Example: make check")
                .default_value(now.to_owned())
        });
        cx.subscribe(&field, |check, _, e: &FieldEvent, cx| match e {
            FieldEvent::PressEnter { .. } => check.apply(cx),
            FieldEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        go_on(&field, window, cx);
        self.writing = Some(field);
        cx.notify();
    }

    /// The check of the repository's store, which goes before the settings.
    fn stored<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Entry> {
        let defs = self.defs.as_ref()?.read(cx).value.as_ref()?;
        let check = defs.iter().find(|e| e.name == gate::NAME)?;
        (!check.item.path.as_os_str().is_empty()).then_some(check)
    }

    /// One that only the repository's files or the Sharing page change.
    fn committed<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Entry> {
        self.stored(cx)
            .filter(|e| e.item.scope == StoreScope::Shared || !e.item.trusted)
    }

    fn current(&self, cx: &Context<Self>) -> (Option<CheckSpec>, Origin) {
        if let Some(own) = self.stored(cx).and_then(|e| e.def.as_ref().ok()) {
            return (Some(CheckSpec::from_def(own)), Origin::Own);
        }
        let saved = Settings::in_scope(cx, self.scope.id());
        let ws = &self.scope.id().workspace;
        match &self.target {
            CheckTarget::Default => (
                saved.and_then(|s| repo_defaults::defaults_of(s, ws).check),
                Origin::Default,
            ),
            CheckTarget::Exception { repo, .. } => match saved {
                Some(s) => {
                    let eff = repo_defaults::effective(s, ws, repo).check;
                    (eff.value, eff.origin)
                }
                None => (None, Origin::Default),
            },
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let typed = self.writing.as_ref().map(|f| f.read(cx).value());
        let command = typed.unwrap_or_default().trim().to_owned();
        if !command.is_empty() {
            let folder = self.current(cx).0.map(|d| d.folder).unwrap_or_default();
            self.set(command, folder, cx);
        }
    }

    fn set(&mut self, command: String, folder: String, cx: &mut Context<Self>) {
        let spec = CheckSpec {
            command,
            folder,
            ..self.current(cx).0.unwrap_or_default()
        };
        let workspace = self.scope.id().workspace.clone();
        let edit = match &self.target {
            CheckTarget::Default => SettingsEdit::RepoDefault {
                workspace,
                edit: DefaultEdit::Check(Some(spec)),
            },
            CheckTarget::Exception { repo, .. } => SettingsEdit::RepoException {
                workspace,
                repo: repo.clone(),
                edit: ExceptionEdit::Check(Some(CheckException::Set(spec))),
            },
        };
        self.send(edit, cx);
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let workspace = self.scope.id().workspace.clone();
        let edit = match &self.target {
            CheckTarget::Default => SettingsEdit::RepoDefault {
                workspace,
                edit: DefaultEdit::Check(None),
            },
            CheckTarget::Exception { repo, .. } => SettingsEdit::RepoException {
                workspace,
                repo: repo.clone(),
                edit: ExceptionEdit::Check(Some(CheckException::None)),
            },
        };
        self.send(edit, cx);
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        if let CheckTarget::Exception { repo, .. } = &self.target {
            let edit = SettingsEdit::RepoException {
                workspace: self.scope.id().workspace.clone(),
                repo: repo.clone(),
                edit: ExceptionEdit::Check(None),
            };
            self.send(edit, cx);
        }
    }

    /// The field stays until the machine has the check.
    fn send(&mut self, edit: SettingsEdit, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        cx.notify();
        let done = self.scope.edit_settings(cx, edit);
        kernel::spawn_entity(cx, async move |check, cx| {
            let done = done.await;
            _ = check.update(cx, |check, cx| {
                check.saving = false;
                if done.is_ok() {
                    check.writing = None;
                }
                cx.notify();
            });
            if let Err(e) = done {
                cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
            }
        })
        .detach();
    }

    fn form(&self, writing: &Entity<FieldState>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let away = super::away(&self.scope);
        let empty = writing.read(cx).value().trim().is_empty();
        let scripts = self
            .scripts
            .as_ref()
            .and_then(|s| s.read(cx).value.as_deref())
            .unwrap_or_default();
        let scripts: Vec<_> = scripts
            .iter()
            .enumerate()
            .map(|(n, script)| {
                let place = match script.folder.is_empty() {
                    true => script.command.clone(),
                    false => format!("{} in {}", script.command, script.folder),
                };
                let script = script.clone();
                button(self.id(&format!("script.{n}")), place)
                    .quiet()
                    .grey(away)
                    .on_click(cx.listener(move |check, _, _, cx| {
                        check.set(script.command.clone(), script.folder.clone(), cx);
                    }))
            })
            .collect();
        let (now, _) = self.current(cx);
        let clear = now.is_some().then(|| {
            let label = match self.target {
                CheckTarget::Default => "Remove",
                CheckTarget::Exception { .. } => "No check",
            };
            button(self.id("remove"), label)
                .quiet()
                .grey(away)
                .on_click(cx.listener(|check, _, _, cx| check.clear(cx)))
        });
        let command = row()
            .gap(space::SM)
            .child(
                div().flex_1().min_w_0().child(
                    field(self.id("command"), writing, "Command")
                        .disabled(self.saving || away.is_some()),
                ),
            )
            .children(clear)
            .child(
                button(self.id("cancel"), "Cancel")
                    .quiet()
                    .on_click(cx.listener(|check, _, _, cx| {
                        check.writing = None;
                        cx.notify();
                    })),
            )
            .child(
                button(self.id("save"), "Use it")
                    .main()
                    .busy(self.saving)
                    .grey(away.or_else(|| empty.then_some("Write a command first")))
                    .on_click(cx.listener(|check, _, _, cx| check.apply(cx))),
            );
        column()
            .gap(space::SM)
            .pb(space::MD)
            .child(command)
            .when(!scripts.is_empty(), |col| {
                col.child(row().flex_wrap().gap(space::XS).children(scripts))
            })
    }
}

impl Render for Check {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(defs) = &self.defs {
            match defs.read(cx).known() {
                Known::Reading => {
                    return setting(self.id("row"), "Check")
                        .says(self.id("state"), "Reading…")
                        .tone(Tone::Dim);
                }
                Known::Failed(why) => {
                    let retry = button(self.id("retry"), "Try again").on_click(cx.listener(
                        |check, _, _, cx| {
                            if let Some(defs) = &check.defs {
                                defs.refresh(cx);
                            }
                        },
                    ));
                    return setting(self.id("row"), "Check")
                        .says(self.id("state"), why.to_owned())
                        .tone(Tone::Bad)
                        .control(retry);
                }
                Known::Is(..) => {}
            }
        }
        if let Some(entry) = self.committed(cx) {
            let (line, tone) = match &entry.def {
                Err(why) => (why.to_string(), Tone::Waits),
                Ok(def) => (
                    format!("{} (from .detached/processes/check.toml)", def.command),
                    Tone::Dim,
                ),
            };
            return setting(self.id("row"), "Check")
                .says(self.id("state"), line)
                .tone(tone);
        }
        let (spec, origin) = self.current(cx);
        let (line, tone) = match &spec {
            None => (
                "None. Agents run it before finished work goes on".into(),
                Tone::Dim,
            ),
            Some(spec) if spec.agents != Agents::Start => (
                format!("{}, but you closed it to agents", spec.command),
                Tone::Waits,
            ),
            Some(spec) => (spec.command.clone(), Tone::Dim),
        };
        let away = super::away(&self.scope);
        let name = if spec.is_some() { "Change" } else { "Set up" };
        let now = spec.map(|s| s.command).unwrap_or_default();
        let change = button(self.id("change"), name)
            .grey(away)
            .on_click(cx.listener(move |check, _, window, cx| check.write(&now, window, cx)));
        let reset = (origin == Origin::Own).then(|| {
            button(self.id("reset"), "Back to the default")
                .quiet()
                .grey(away)
                .on_click(cx.listener(|check, _, _, cx| check.reset(cx)))
        });
        let row = setting(self.id("row"), "Check")
            .says(self.id("state"), line)
            .tone(tone);
        match &self.writing {
            Some(writing) => row.under(self.form(writing, cx)),
            None => row.when_some(reset, Setting::control).control(change),
        }
    }
}
