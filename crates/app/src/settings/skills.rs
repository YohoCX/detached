//! The Skills page: the folder list and every skill in it, with its source and what overrides it.

use detached_core::skills::{Folder, Skill, Skills, Source};
use detached_core::store::Scope as StoreScope;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, prelude::FluentBuilder,
};
use kernel::calls::Scope;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, small};
use kit::controls::{button, toggle};
use kit::patterns::{Setting, said, setting, settings};
use kit::tokens::space;

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    let scope = Workspace::get(cx).scope().clone();
    cx.new(|cx| {
        let mut page = Page {
            scope,
            repo: None,
            data: None,
            busy: false,
            error: None,
            _workspace: super::observe_repo(cx, |this: &mut Page, cx| this.follow(cx)),
        };
        page.follow(cx);
        page
    })
    .into()
}

struct Page {
    scope: Scope,
    repo: Option<String>,
    data: Option<Interest<Skills>>,
    busy: bool,
    error: Option<String>,
    _workspace: Subscription,
}

impl Page {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        if workspace.scope().id() != self.scope.id() {
            return;
        }
        let repo = super::target_repo(cx);
        if self.data.is_none() || self.repo != repo {
            let skills = kernel::skills::get(cx, self.scope.clone(), repo.clone());
            (self.repo, self.error) = (repo, None);
            self.data = Some(Interest::view(skills, cx));
            cx.notify();
        }
    }

    fn edit(
        &mut self,
        done: gpui_kit::Task<detached_core::error::Result<()>>,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.error = result.err().map(|e| e.to_string());
                if let Some(data) = &this.data {
                    data.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn read_agents(&mut self, on: bool, cx: &mut Context<Self>) {
        let done = self.scope.read_agents_skills(cx, on);
        self.edit(done, cx);
    }

    fn toggle_skill(&mut self, key: String, on: bool, cx: &mut Context<Self>) {
        let done = self.scope.toggle_skill(cx, key, on);
        self.edit(done, cx);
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
        (_, _, _, false, Source::Project) => ("the repository is not trusted".into(), Tone::Waits),
        (_, _, _, false, _) => ("waits for your yes".into(), Tone::Waits),
        _ => return (from.to_owned(), Tone::Dim),
    };
    (format!("{from}, {why}"), tone)
}

impl Page {
    fn skill(&self, s: &Skill, cx: &Context<Self>) -> Setting {
        let of = place(s.source, s.plugin.as_ref().map(|p| p.id.as_str()));
        let id = |what: &str| SharedString::from(format!("skills.{what}{of}.{}", s.name));
        let (line, tone) = state(s);
        let known = s.error.is_none() && s.trusted;
        let switch = (known && (s.overridden.is_none() || s.disabled)).then(|| {
            let key = s.key();
            toggle(id("toggle."), format!("Agents get {}", s.name))
                .on(!s.disabled)
                .disabled(self.busy)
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
        let review = kept.filter(|_| waits).map(|kept| {
            let name = s.name.clone();
            button(id("review."), "Look")
                .on_click(move |_, _, cx| super::open_shared_skill(name.clone(), kept, cx))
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
        let id = SharedString::from(format!("skills.folder.{of}"));
        let switch = (f.source == Source::Agents).then(|| {
            toggle("skills.agents", "Read ~/.agents/skills")
                .on(f.on)
                .disabled(self.busy)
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
            .id("settings.skills")
            .test_support()
            .aria_label("Skills")
            .w_full()
            .gap(space::MD);
        let Some(data) = &self.data else {
            return page;
        };
        let resource = data.read(cx);
        let read = |id: &'static str, label: &'static str| {
            button(id, label)
                .quiet()
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(data) = &this.data {
                        data.refresh(cx);
                    }
                }))
        };
        if let Some(e) = &resource.error {
            let line = said("skills.error", e.clone(), Tone::Bad);
            return page.child(line).child(read("skills.retry", "Try again"));
        }
        let Some(value) = &resource.value else {
            return page.child(said("skills.loading", "Loading", Tone::Dim));
        };
        let none = (value.all.is_empty()).then(|| said("skills.empty", "No skills yet", Tone::Dim));
        let fault = (self.error.clone()).map(|e| said("skills.sources.error", e, Tone::Bad));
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
