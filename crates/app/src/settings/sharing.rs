mod council;
mod items;

use detached_core::council::marks::{self, Council};
use detached_core::store::{Item, ItemPreview, Kind, Scope};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use kernel::calls::{Machine, ScopeId};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::sharing::{RepoEdit, Sharing, SharingEdit};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::column;
use kit::controls::{Button, FieldState, button};
use kit::patterns::said;
use kit::tokens::space;

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let scope = Workspace::get(cx).scope().id().clone();
        let mut page = Page {
            email: cx.new(|cx| FieldState::new(window, cx).placeholder("you@example.com")),
            limits: limits(&council(cx, &scope))
                .map(|value| cx.new(|cx| FieldState::new(window, cx).default_value(value))),
            form_machine: scope.machine.clone(),
            target: (scope, None),
            data: None,
            busy: false,
            error: None,
            removing: None,
            preview: None,
            focus: None,
            check: None,
            _workspace: super::observe_repo(cx, |this: &mut Page, cx| this.follow(cx)),
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
        };
        page.follow(cx);
        page
    })
    .into()
}

#[derive(Clone)]
pub(super) struct CheckLink {
    pub(super) scope: ScopeId,
    pub(super) repo: String,
}

#[derive(Clone)]
pub(super) struct ItemFocus {
    pub(super) name: String,
    pub(super) scope: Scope,
}

struct Preview {
    item: Item,
    result: Option<Result<ItemPreview, String>>,
}

pub(super) struct Page {
    email: Entity<FieldState>,
    limits: [Entity<FieldState>; 3],
    form_machine: Machine,
    target: (ScopeId, Option<String>),
    data: Option<Interest<Sharing>>,
    busy: bool,
    error: Option<(&'static str, String)>,
    removing: Option<String>,
    preview: Option<Preview>,
    focus: Option<ItemFocus>,
    check: Option<CheckLink>,
    _workspace: Subscription,
    _settings: Subscription,
}

fn council(cx: &App, scope: &ScopeId) -> Council {
    Settings::in_scope(cx, scope)
        .and_then(|s| s.block(marks::BLOCK))
        .unwrap_or_default()
}

fn limits(p: &Council) -> [String; 3] {
    let cap = p.cap.map_or_else(String::new, |n| n.to_string());
    [cap, p.stall.to_string(), p.tool.to_string()]
}

impl Page {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let work = Workspace::get(cx);
        let scope = work.scope().clone();
        let target = (scope.id().clone(), super::target_repo(cx));
        if self.target != target {
            self.data = target
                .1
                .as_deref()
                .map(|repo| Interest::view(kernel::sharing::get(cx, scope, repo), cx));
            self.target = target;
            (self.error, self.removing) = (None, None);
            self.preview = None;
            self.focus = None;
            self.check = None;
        }
        cx.notify();
    }

    pub(super) fn focus_item(&mut self, focus: ItemFocus, cx: &mut Context<Self>) {
        self.follow(cx);
        if let Some(data) = &self.data {
            data.refresh(cx);
        }
        self.check = None;
        self.focus = Some(focus);
        self.preview = None;
        cx.notify();
    }

    pub(super) fn focus_check(&mut self, check: CheckLink, cx: &mut Context<Self>) {
        self.follow(cx);
        if self.target.0 == check.scope && self.target.1.as_ref() == Some(&check.repo) {
            self.focus = None;
            self.preview = None;
            self.check = Some(check);
            cx.notify();
        }
    }

    pub(super) fn clear_check(&mut self, cx: &mut Context<Self>) {
        if self.check.take().is_some() {
            cx.notify();
        }
    }

    fn review_item(&mut self, item: Item, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        let scope = workspace.scope();
        let Some(repo) = self.target.1.clone() else {
            return;
        };
        if self.busy
            || scope.id() != &self.target.0
            || Some(repo.as_str()) != super::target_repo(cx).as_deref()
        {
            return;
        }
        let task = scope.preview_sharing(cx, repo, item.clone());
        self.error = None;
        self.preview = Some(Preview {
            item: item.clone(),
            result: None,
        });
        cx.notify();
        let target = self.target.clone();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string());
            this.update(cx, |this, cx| {
                if this.target == target
                    && let Some(preview) = &mut this.preview
                    && preview.item.path == item.path
                    && preview.item.hash == item.hash
                {
                    preview.result = Some(result);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn edit_repo(&mut self, at: &'static str, cx: &mut Context<Self>, edit: RepoEdit) {
        let Some(repo) = self.target.1.clone() else {
            return;
        };
        self.write(at, cx, SharingEdit::Repo { repo, edit });
    }

    fn write(&mut self, at: &'static str, cx: &mut Context<Self>, edit: SharingEdit) {
        let work = Workspace::get(cx);
        let scope = work.scope();
        if self.busy
            || scope.id() != &self.target.0
            || super::target_repo(cx).as_deref() != self.target.1.as_deref()
        {
            return;
        }
        let accepted_recipe = matches!(
            &edit,
            SharingEdit::Repo { edit: RepoEdit::Accept(item), .. }
                if item.kind == Kind::Recipes && item.name == detached_core::git::worktree::RECIPE
        );
        let done = scope.edit_sharing(cx, edit);
        let target = self.target.clone();
        let data = self.data.as_ref().map(|i| i.resource().clone());
        self.busy = true;
        self.error = None;
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            if let Some(data) = data {
                data.update(cx, |data, cx| data.refresh(cx));
            }
            this.update(cx, |this, cx| {
                this.busy = false;
                if result.is_ok()
                    && accepted_recipe
                    && let Some(repo) = target.1.as_deref()
                {
                    crate::sessions::provision::recipe_accepted(&target.0, repo, cx);
                }
                if this.target == target {
                    this.error = result.err().map(|e| (at, e.to_string()));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn fail(&mut self, at: &'static str, why: &str, cx: &mut Context<Self>) {
        self.error = Some((at, why.into()));
        cx.notify();
    }

    fn fault(&self, at: &str) -> Option<impl IntoElement + use<>> {
        let (_, e) = self.error.as_ref().filter(|e| e.0 == at)?;
        let id = SharedString::from(format!("sharing.{at}.error"));
        Some(said(id, e.clone(), Tone::Bad))
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Button {
        button(id, label)
            .disabled(self.busy)
            .on_click(cx.listener(move |page, _, _, cx| f(page, cx)))
    }

    fn read_again(&mut self, cx: &mut Context<Self>) {
        if let Some(data) = &self.data {
            data.refresh(cx);
        }
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let council = council(cx, &self.target.0);
        if self.form_machine != self.target.0.machine {
            self.form_machine = self.target.0.machine.clone();
            (self.email).update(cx, |input, cx| input.set_value("", window, cx));
            for (input, value) in self.limits.iter().zip(limits(&council)) {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
        let resource = self.data.as_ref().map(|d| d.read(cx));
        let value = resource.and_then(|r| r.value.as_ref());
        let fault = resource.and_then(|r| r.error.clone());
        let failed = value.is_none() && fault.is_some();
        let waits = match (value, &self.data) {
            (Some(_), _) => None,
            (None, None) => Some(said(
                "sharing.empty",
                "Choose a repository in the menu",
                Tone::Dim,
            )),
            (None, Some(_)) => (!failed).then(|| said("sharing.loading", "Loading", Tone::Dim)),
        };
        let remotes = value.map_or(&[][..], |v| &v.remotes);
        column()
            .id("settings.sharing")
            .test_support()
            .aria_label("Sharing")
            .w_full()
            .gap(space::LG)
            .children(fault.map(|e| said("sharing.error", e, Tone::Bad)))
            .children(
                failed.then(|| self.button("sharing.retry", "Try again", Self::read_again, cx)),
            )
            .children(waits)
            .children(self.way_back(value, cx))
            .children(value.map(|v| self.kept(v, cx)))
            .children(value.map(|v| self.defaults(v, cx)))
            .children(self.trusted(&council, remotes, cx))
            .child(self.identities(&council, cx))
            .child(self.limits(cx))
            .children(self.accepted(cx))
    }
}
