//! The skills agents get: the folders they are read from and every skill, with what overrides it.

use detached_core::settings::repo_defaults::{DefaultEdit, ExceptionEdit};
use detached_core::skills::{Folder, Skill, Skills, Source};
use detached_core::store::Scope as StoreScope;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
};
use kernel::calls::{Scope, SettingsEdit};
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, small};
use kit::controls::{button, toggle};
use kit::patterns::{Setting, said, setting, settings};
use kit::tokens::space;

/// The skills every repository of the workspace gets.
pub(super) fn workspace_default_page(scope: Scope, cx: &mut App) -> AnyView {
    page_in(scope, None, "ws.".into(), cx)
}

pub(super) fn repo_exception_page(
    scope: Scope,
    repo: String,
    index: usize,
    cx: &mut App,
) -> AnyView {
    page_in(scope, Some(repo), format!("ex.{index}."), cx)
}

fn page_in(scope: Scope, repo: Option<String>, prefix: String, cx: &mut App) -> AnyView {
    let data = kernel::skills::get(cx, scope.clone(), repo.clone());
    cx.new(|cx| {
        Workspace::observe(cx, |_, cx| cx.notify()).detach();
        Page {
            data: Interest::view(data, cx),
            scope,
            repo,
            prefix,
            busy: false,
            error: None,
        }
    })
    .into()
}

struct Page {
    scope: Scope,
    /// The one repository whose own skills these are.
    repo: Option<String>,
    prefix: String,
    data: Interest<Skills>,
    busy: bool,
    error: Option<String>,
}

impl Page {
    fn id(&self, name: &str) -> SharedString {
        super::prefixed(&self.prefix, name)
    }

    fn edit(&mut self, edit: SettingsEdit, cx: &mut Context<Self>) {
        let done = self.scope.edit_settings(cx, edit);
        (self.busy, self.error) = (true, None);
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.data.refresh(cx);
                cx.notify();
            });
            if let Err(e) = result {
                crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                    this.error = Some(why.to_owned());
                    cx.notify();
                    crate::window::in_sight(cx.entity_id(), cx)
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Changes what the repository shown has of its own, or what all share.
    fn change(&mut self, shared: DefaultEdit, own: ExceptionEdit, cx: &mut Context<Self>) {
        let workspace = self.scope.id().workspace.clone();
        let edit = match self.repo.clone() {
            Some(repo) => SettingsEdit::RepoException {
                workspace,
                repo,
                edit: own,
            },
            None => SettingsEdit::RepoDefault {
                workspace,
                edit: shared,
            },
        };
        self.edit(edit, cx);
    }

    fn read_agents(&mut self, on: bool, cx: &mut Context<Self>) {
        let (shared, own) = (
            DefaultEdit::SkillsAgents(on),
            ExceptionEdit::SkillsAgents(on),
        );
        self.change(shared, own, cx);
    }

    fn toggle_skill(&mut self, key: String, on: bool, cx: &mut Context<Self>) {
        let shared = DefaultEdit::SkillsToggle {
            key: key.clone(),
            on,
        };
        self.change(shared, ExceptionEdit::SkillsToggle { key, on }, cx);
    }
}

/// Its place among the elements: a plugin's skill is found by the plugin too.
fn place(source: Source, plugin: Option<&str>) -> String {
    match plugin {
        Some(id) => format!("Plugin.{id}"),
        None => format!("{source:?}"),
    }
}

/// Where a skill comes from, and why agents do not get it.
fn state(s: &Skill) -> (String, Tone) {
    let from = (s.plugin.as_ref()).map_or(s.source.title(), |p| p.name.as_str());
    let (why, tone) = match (&s.error, s.disabled, s.overridden, s.trusted, s.source) {
        (Some(e), ..) => (format!("agents do not get it: {e}"), Tone::Bad),
        (_, true, ..) => ("off".into(), Tone::Dim),
        (_, _, Some(by), ..) => (format!("the one of {} is used", by.title()), Tone::Dim),
        (_, _, _, false, Source::Project) => (
            "you have not accepted the agent settings of this repository".into(),
            Tone::Waits,
        ),
        (_, _, _, false, _) => ("waits for your yes".into(), Tone::Waits),
        _ => return (from.to_owned(), Tone::Dim),
    };
    (format!("{from}, {why}"), tone)
}

impl Page {
    fn skill(&self, s: &Skill, cx: &Context<Self>) -> Setting {
        let of = place(s.source, s.plugin.as_ref().map(|p| p.id.as_str()));
        let id = |what: &str| self.id(&format!("skills.{what}{of}.{}", s.name));
        let (line, tone) = state(s);
        let known = s.error.is_none() && s.trusted;
        let off = self.busy || super::away(&self.scope).is_some();
        let switch = (known && (s.overridden.is_none() || s.disabled)).then(|| {
            let key = s.key();
            toggle(id("toggle."), format!("Agents get {}", s.name))
                .on(!s.disabled)
                .disabled(off)
                .on_change(cx.processor(move |this, on, _, cx| {
                    this.toggle_skill(key.clone(), on, cx);
                }))
        });
        let kept = match s.source {
            Source::Local => Some(StoreScope::Local),
            Source::Shared => Some(StoreScope::Shared),
            _ => None,
        };
        let waits = !s.trusted && s.error.is_none() && s.overridden.is_none();
        let kept = kept.filter(|_| waits).zip(self.repo.clone());
        let review = kept.map(|(kept, repo)| {
            let name = s.name.clone();
            button(id("review."), "Look").on_click(move |_, window, cx| {
                super::open_shared_skill(&repo, name.clone(), kept, window, cx)
            })
        });
        let about = s.description.clone().filter(|d| !d.is_empty());
        setting(id(""), s.name.clone())
            .says(id("state."), line)
            .tone(tone)
            .when_some(review, Setting::control)
            .when_some(switch, Setting::control)
            .when_some(about, |row, about| row.under(small(about).faint()))
    }

    fn folder(&self, f: &Folder, cx: &Context<Self>) -> Setting {
        let of = place(f.source, f.plugin.as_ref().map(|p| p.id.as_str()));
        let title = (f.plugin.as_ref()).map_or(f.source.title(), |p| p.name.as_str());
        let id = self.id(&format!("skills.folder.{of}"));
        let off = self.busy || super::away(&self.scope).is_some();
        let switch = (f.source == Source::Agents).then(|| {
            toggle(self.id("skills.agents"), "Read ~/.agents/skills")
                .on(f.on)
                .disabled(off)
                .on_change(cx.processor(|this, on, _, cx| this.read_agents(on, cx)))
        });
        setting(id.clone(), title.to_owned())
            .says(format!("{id}.path"), f.path.display().to_string())
            .when_some(switch, Setting::control)
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = column()
            .id(self.id("settings.skills"))
            .test_support()
            .aria_label("Skills")
            .w_full()
            .gap(space::MD);
        let resource = self.data.read(cx);
        let away = super::away(&self.scope);
        let read = |id: &str, label: &'static str| {
            button(self.id(id), label)
                .quiet()
                .disabled(self.busy)
                .grey(away)
                .on_click(cx.listener(|this, _, _, cx| this.data.refresh(cx)))
        };
        if let Some(e) = &resource.error {
            let line = said(self.id("skills.error"), e.clone(), Tone::Bad);
            return page.child(line).child(read("skills.retry", "Try again"));
        }
        let Some(value) = &resource.value else {
            return page.child(said(self.id("skills.loading"), "Loading", Tone::Dim));
        };
        let none = (value.all.is_empty())
            .then(|| said(self.id("skills.empty"), "No skills yet", Tone::Dim));
        let fault =
            (self.error.clone()).map(|e| said(self.id("skills.sources.error"), e, Tone::Bad));
        let skills: Vec<_> = value.all.iter().map(|s| self.skill(s, cx)).collect();
        let folders: Vec<_> = (value.folders.iter())
            .filter(|f| (f.on && f.present) || f.source == Source::Agents)
            .map(|f| self.folder(f, cx))
            .collect();
        page.child(settings().children(none).children(skills))
            .children(fault)
            .child(
                settings()
                    .title("Read from")
                    .about("The first one wins a name")
                    .action(read("skills.refresh", "Read again"))
                    .children(folders),
            )
    }
}
