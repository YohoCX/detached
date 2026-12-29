//! What a repository gives its agents, and what of it is shared.

mod council;
mod items;

use detached_core::council::marks::{self, Council};
use detached_core::store::{Item, ItemPreview, Kind, Scope as StoreScope};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, ElementId, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use kernel::calls::{Scope, ScopeId};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::sharing::{RepoEdit, Sharing, SharingEdit};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, title};
use kit::controls::{Button, button};
use kit::patterns::{page_body, said};
use kit::tokens::space;

pub fn tab(repo: &str, _: &mut Window, cx: &mut App) -> AnyView {
    page(repo, None, None, cx)
}

/// `title` is for a place that does not name the repository, `look_at` is the item it is opened for.
pub(super) fn page(
    repo: &str,
    title: Option<SharedString>,
    look_at: Option<LookAt>,
    cx: &mut App,
) -> AnyView {
    let scope = Workspace::get(cx).scope().clone();
    let data = kernel::sharing::get(cx, scope.clone(), repo);
    cx.new(|cx| Page {
        data: Interest::view(data, cx),
        scope,
        repo: repo.to_owned(),
        title,
        busy: false,
        error: None,
        preview: None,
        look_at,
        _settings: Settings::observe_shown(cx, |_, cx| cx.notify()),
    })
    .into()
}

#[derive(Clone)]
pub(super) enum LookAt {
    Check,
    Skill { name: String, scope: StoreScope },
}

struct Preview {
    item: Item,
    result: Option<Result<ItemPreview, String>>,
}

pub(super) struct Page {
    scope: Scope,
    repo: String,
    title: Option<SharedString>,
    data: Interest<Sharing>,
    busy: bool,
    error: Option<(&'static str, String)>,
    preview: Option<Preview>,
    look_at: Option<LookAt>,
    _settings: Subscription,
}

fn council(cx: &App, scope: &ScopeId) -> Council {
    Settings::in_scope(cx, scope)
        .and_then(|s| s.block(marks::BLOCK))
        .unwrap_or_default()
}

impl Page {
    pub(super) fn look_at(&mut self, item: LookAt, cx: &mut Context<Self>) {
        self.data.refresh(cx);
        self.look_at = Some(item);
        self.preview = None;
        cx.notify();
    }

    fn review_item(&mut self, item: Item, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let task = (self.scope).preview_sharing(cx, self.repo.clone(), item.clone());
        self.error = None;
        self.preview = Some(Preview {
            item: item.clone(),
            result: None,
        });
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string());
            this.update(cx, |this, cx| {
                if let Some(preview) = &mut this.preview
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
        let repo = self.repo.clone();
        self.write(at, cx, SharingEdit::Repo { repo, edit });
    }

    fn write(&mut self, at: &'static str, cx: &mut Context<Self>, edit: SharingEdit) {
        if self.busy {
            return;
        }
        let accepted_recipe = matches!(
            &edit,
            SharingEdit::Repo { edit: RepoEdit::Accept(item), .. }
                if item.kind == Kind::Recipes && item.name == detached_core::git::worktree::RECIPE
        );
        let done = self.scope.edit_sharing(cx, edit);
        let data = self.data.resource().clone();
        self.busy = true;
        self.error = None;
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            data.update(cx, |data, cx| data.refresh(cx));
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                if result.is_ok() && accepted_recipe {
                    crate::sessions::provision::recipe_accepted(this.scope.id(), &this.repo, cx);
                }
                cx.notify();
            });
            if let Err(e) = result {
                crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                    this.error = Some((at, why.to_owned()));
                    cx.notify();
                    crate::window::in_sight(cx.entity_id(), cx)
                });
            }
        })
        .detach();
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
            .disabled(self.waits(cx))
            .on_click(cx.listener(move |page, _, _, cx| f(page, cx)))
    }

    /// Nothing is pressed over what is being written or read again.
    fn waits(&self, cx: &App) -> bool {
        self.busy || self.data.read(cx).loading()
    }

    fn read_again(&mut self, cx: &mut Context<Self>) {
        self.data.refresh(cx);
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let council = council(cx, self.scope.id());
        let resource = self.data.read(cx);
        let value = resource.value.as_ref();
        let fault = resource.error.clone();
        let failed = value.is_none() && fault.is_some();
        let loads = value.is_none() && fault.is_none();
        let remotes = value.map(|v| &v.remotes[..]);
        let inner = column()
            .gap(space::LG)
            .children(self.title.clone().map(title))
            .children(fault.map(|e| said("sharing.error", e, Tone::Bad)))
            .children(
                failed.then(|| self.button("sharing.retry", "Try again", Self::read_again, cx)),
            )
            .children(loads.then(|| said("sharing.loading", "Loading", Tone::Dim)))
            .children(self.looked_at(value, cx))
            .children(value.map(|v| self.kept(v, cx)))
            .children(value.map(|v| self.defaults(v, cx)))
            .children(self.trusted(&council, remotes, cx))
            .children(self.accepted(cx));
        column()
            .id("settings.sharing")
            .test_support()
            .aria_label("Sharing")
            .size_full()
            .gap_0()
            .child(page_body("sharing.body", inner))
    }
}
