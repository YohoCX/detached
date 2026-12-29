use std::collections::HashMap;

use detached_core::types::MergeRequest;
use gpui_kit::{
    App, AppContext, Context, Entity, Global, IntoElement, Render, Styled, Subscription, Task,
    WeakEntity, Window, WindowId, div,
};

use super::mr::show_mr;
use super::request::{FORM, Form, NOT_PUSHED};
use crate::actions::{self, Registration};
use crate::{dock, window};
use kernel::activity;
use kernel::calls::Scope;
use kernel::forge;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::basis::Icon;
use kit::controls::button;
use kit::tokens::width;

#[derive(Default)]
struct ActiveChips(HashMap<WindowId, WeakEntity<MrChip>>);

impl Global for ActiveChips {}

fn with_chip(
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut MrChip, &mut Window, &mut Context<MrChip>),
) {
    let id = window.window_handle().window_id();
    let chips = cx.try_global::<ActiveChips>();
    if let Some(chip) = chips.and_then(|c| c.0.get(&id)?.upgrade()) {
        chip.update(cx, |this, cx| {
            this.sync(cx);
            f(this, window, cx);
        });
    }
}

/// Opens the form for `repo` without changing `Workspace::current()`.
pub fn create_mr_for(repo: String, window: &mut Window, cx: &mut App) {
    with_chip(window, cx, |this, window, cx| {
        this.open_form_for(Some(repo), window, cx);
    });
}

/// Opens the form for the work of a mission in `repos`, each with a tick.
pub(crate) fn create_mrs_for(repos: Vec<String>, window: &mut Window, cx: &mut App) {
    with_chip(window, cx, |this, window, cx| {
        if this.show_pending(window, cx) {
            return;
        }
        let mut repos = repos.into_iter();
        let Some(first) = repos.next() else {
            return activity::say("No new commits for a merge request", false, cx);
        };
        this.open_form(first, repos.collect(), window, cx);
    });
}

pub(super) fn branch_key(repo: &str, cx: &App) -> Option<String> {
    let st = Repo::get(cx, repo)?.status()?;
    let (branch, upstream) = (st.branch.as_ref()?, st.upstream.as_ref()?);
    Some(format!("{branch}\0{upstream}"))
}

/// The request of the checked out branch, and the form of new ones.
pub struct MrChip {
    scope: Scope,
    repo: Option<String>,
    /// None without a branch with an upstream.
    key: Option<String>,
    mr: Option<Interest<Option<MergeRequest>>>,
    form: WeakEntity<Form>,
    opening: Option<Task<()>>,
    _create: Registration,
    _subscriptions: Vec<Subscription>,
}

impl MrChip {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        cx.default_global::<ActiveChips>()
            .0
            .insert(window.window_handle().window_id(), this.clone());
        let create = actions::register(cx, "mr.create", move |window, cx| {
            if dock::repo_ambiguous(cx) {
                crate::search::choose_checkout("Create Merge Request", create_mr_for, window, cx);
                return;
            }
            let target = dock::active_repo(cx);
            this.update(cx, |this, cx| {
                this.sync(cx);
                this.open_form_for(target, window, cx);
            })
            .ok();
        });
        let subscriptions = vec![Workspace::observe(cx, |this, cx| {
            this.sync(cx);
            cx.notify();
        })];
        let mut this = MrChip {
            scope: Workspace::get(cx).scope().clone(),
            repo: None,
            key: None,
            mr: None,
            form: WeakEntity::new_invalid(),
            opening: None,
            _create: create,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repo = w.session_current().map(String::from);
        let key = repo.as_deref().and_then(|r| branch_key(r, cx));
        let scope_changed = scope.id() != self.scope.id();
        if scope_changed || (&repo, &key) != (&self.repo, &self.key) {
            if scope_changed {
                self.opening = None;
            }
            self.scope = scope.clone();
            (self.repo, self.key) = (repo, key);
            self.mr = self
                .repo
                .as_ref()
                .zip(self.key.as_ref())
                .map(|(repo, key)| Interest::view(forge::current_mr(cx, scope, repo, key), cx));
            cx.notify();
        }
    }

    fn mr(&self, cx: &App) -> Option<Option<MergeRequest>> {
        let r = self.mr.as_ref()?.read(cx);
        r.value.clone().filter(|_| r.error.is_none())
    }

    fn show(&mut self, form: &Entity<Form>, window: &mut Window, cx: &mut Context<Self>) {
        self.form = form.downgrade();
        let known = form.update(cx, |form, cx| form.known(cx));
        let form = form.clone();
        // A newer one takes its place.
        self.opening = Some(crate::spawn_entity_in(window, cx, async move |_, cx| {
            let known = known.await;
            _ = cx.update(|window, cx| match known {
                Ok(()) => window::float(FORM, form, window, cx),
                Err((why, failed)) => activity::say(why, failed, cx),
            });
        }));
    }

    /// Shows the requests that are being made, if there are any.
    fn show_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let form = self.form.upgrade().filter(|form| form.read(cx).pending);
        if let Some(form) = &form {
            window::float(FORM, form.clone(), window, cx);
        }
        form.is_some()
    }

    fn open_form_for(
        &mut self,
        target: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_pending(window, cx) {
            return;
        }
        let Some(repo) = target.or_else(|| self.repo.clone()) else {
            return activity::say(NOT_PUSHED, false, cx);
        };
        if self.repo.as_deref() == Some(repo.as_str())
            && let Some(Some(mr)) = self.mr(cx)
        {
            return show_mr(cx, window, repo, mr.number);
        }
        if Repo::get(cx, &repo).is_some_and(|r| r.status.is_none()) {
            return self.open_once_read(repo, window, cx);
        }
        self.open_form(repo, Vec::new(), window, cx);
    }

    fn open_form(
        &mut self,
        first: String,
        rest: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asked = |path: &String| *path == first || rest.contains(path);
        let at_hand = Workspace::get(cx).repos_at_hand().iter();
        let mut repos: Vec<_> = (at_hand.filter(|r| !r.read_only || asked(&r.path)))
            .map(|r| r.path.clone())
            .collect();
        if !repos.contains(&first) {
            repos.push(first.clone());
        }
        let form = cx.new(|cx| Form::new(first, rest, repos, window, cx));
        self.show(&form, window, cx);
    }

    fn open_once_read(&mut self, repo: String, window: &mut Window, cx: &mut Context<Self>) {
        let read = kernel::invalidate::status_in(cx, self.scope.id(), &repo);
        self.opening = Some(crate::spawn_entity_in(window, cx, async move |this, cx| {
            read.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.sync(cx);
                match Repo::get(cx, &repo).is_some_and(|r| r.status.is_none()) {
                    true => activity::say("The repository's status did not load", true, cx),
                    false => this.open_form_for(Some(repo), window, cx),
                }
            });
        }));
    }
}

impl Render for MrChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(repo), Some(Some(mr))) = (self.repo.clone(), self.mr(cx)) else {
            return div().hidden().into_any_element();
        };
        let w = Workspace::get(cx);
        let repo_name = (w.repos_at_hand().len() >= 2).then(|| w.name_of(&repo).to_string());
        let (sign, title) = (super::mr::number(&mr), super::mr::bare_title(&mr));
        let draft = if mr.draft { "Draft " } else { "" };
        let tip = match &repo_name {
            Some(name) => format!("{draft}{sign} {title} · {name}"),
            None => format!("{draft}{sign} {title}"),
        };
        let chip = match repo_name {
            Some(name) => button("mr.chip", name).aside(sign).shrinks(width::tag()),
            None => button("mr.chip", sign),
        };
        let number = mr.number;
        chip.quiet()
            .icon(Icon::Mr)
            .tip(tip)
            .on_click(move |_, window, cx| show_mr(cx, window, repo.clone(), number))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::{TestAppContext, WindowOptions};

    use super::*;

    struct Host(Entity<MrChip>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.clone()
        }
    }

    #[gpui_kit::test]
    fn create_mrs_for_empty_list_does_not_panic(cx: &mut TestAppContext) {
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.update(|cx| {
            gpui_kit::init(cx);
            kit::init(cx);
            kernel::init(Arc::new(state), cx);
            window::register(cx);
        });
        let handle = cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let chip = cx.new(|cx| MrChip::new(window, cx));
                cx.new(|_| Host(chip))
            })
            .unwrap()
        });
        handle
            .update(cx, |_, window, cx| {
                create_mrs_for(Vec::new(), window, cx);
                assert_eq!(window::afloat(window, cx), None);
                let notices = &activity::Activity::global(cx).read(cx).notices;
                assert!(
                    notices
                        .iter()
                        .any(|n| n.title == "No new commits for a merge request"),
                    "{notices:?}"
                );
            })
            .unwrap();
        cx.update(kernel::end);
        cx.run_until_parked();
    }
}
