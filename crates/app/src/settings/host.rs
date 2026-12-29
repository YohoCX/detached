//! Holds Settings while they are open, and keeps what was typed in them for the next time.

use std::collections::{HashMap, HashSet};

use gpui_kit::{
    AnyView, App, AppContext, Context, DismissEvent, Entity, FocusHandle, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, WindowId, div,
};
use kernel::calls::ScopeId;
use kernel::own::set_own;
use kernel::workspace::Workspace;
use kit::basis::give_back;
use kit::patterns::seek;

use super::screen::Screen;
use super::{
    Close, GlobalOpener, Open, OpenTarget, PinnedRepo, RepoTarget, current_repo_target,
    set_active_pages, set_repo_target,
};
use crate::window;

/// Holds the screen while it is open; it takes no room.
pub(super) fn layer(window: &mut Window, cx: &mut App) -> AnyView {
    let pinned = cx.new(|_| PinnedRepo {
        target: RepoTarget::Closed,
        active_pages: HashSet::new(),
    });
    set_own(pinned, cx);
    cx.new(|cx| {
        let id = window.window_handle().window_id();
        let opener = cx.global::<GlobalOpener>().0.clone();
        let _open = cx.subscribe_in(
            &opener,
            window,
            move |host: &mut Host, _, e: &Open, window, cx| host.open(e, window, cx),
        );
        let _close = cx.subscribe_in(
            &opener,
            window,
            move |host: &mut Host, _, e: &Close, window, cx| {
                if e.0.is_none_or(|target| target == id) {
                    let focus = host.screen.as_ref().and_then(|(screen, _)| {
                        let screen = screen.read(cx);
                        screen
                            .focus
                            .contains_focused(window, cx)
                            .then(|| screen.return_focus.clone())
                            .flatten()
                    });
                    if let Some(focus) = focus {
                        give_back(focus, window, cx);
                    }
                    host.close(cx);
                }
            },
        );
        Host {
            window: id,
            screen: None,
            drafts: HashMap::new(),
            _open,
            _close,
        }
    })
    .into()
}

pub(super) type DraftContext = (ScopeId, Option<String>);
pub(super) type AgentPageKey = (ScopeId, &'static str);

#[derive(Default)]
pub(super) struct Drafts {
    pub(super) pages: HashMap<&'static str, AnyView>,
    pub(super) agents: HashMap<AgentPageKey, AnyView>,
}

struct Host {
    window: WindowId,
    drafts: HashMap<DraftContext, Drafts>,
    screen: Option<(Entity<Screen>, Subscription)>,
    _open: Subscription,
    _close: Subscription,
}

impl Host {
    fn open(&mut self, e: &Open, window: &mut Window, cx: &mut Context<Self>) {
        if e.1.is_some_and(|target| target != self.window) {
            return;
        }
        window::clear(window, cx);
        if e.0 == super::REPOSITORY_TARGET {
            let repo = match &e.2 {
                Some(OpenTarget::Repo(repo)) => Some(repo.clone()),
                _ => super::target_repo(cx).or_else(|| {
                    Workspace::get(cx)
                        .repos()
                        .iter()
                        .find(|r| r.worktree_of.is_none())
                        .map(|r| r.path.clone())
                }),
            };
            self.close(cx);
            if let Some(repo) = repo {
                let repo = super::project_of(repo, cx);
                super::open_repository_tab(&repo, "settings", window, cx);
            }
            return;
        }
        if let Some((screen, _)) = &self.screen
            && matches!(e.2, Some(OpenTarget::Agent { .. }))
        {
            return screen.update(cx, |d, cx| d.open(e, window, cx));
        }
        let target = match &e.2 {
            Some(OpenTarget::Repo(repo) | OpenTarget::Skills(repo)) => {
                RepoTarget::Pinned(repo.clone())
            }
            _ => match crate::dock::active_repo(cx) {
                Some(repo) if Some(repo.as_str()) != Workspace::get(cx).session_current() => {
                    RepoTarget::Pinned(repo)
                }
                _ => RepoTarget::Unpinned,
            },
        };
        let key_repo = match &target {
            RepoTarget::Pinned(repo) => Some(repo.clone()),
            _ => crate::dock::active_repo(cx),
        };
        let key = (Workspace::get(cx).scope().id().clone(), key_repo);
        if let Some((screen, _)) = &self.screen
            && screen.read(cx).context == key
            && current_repo_target(cx).as_ref() == Some(&target)
        {
            return screen.update(cx, |d, cx| d.open(e, window, cx));
        }
        let return_focus = self.save_open(cx).or_else(|| window.focused(cx));
        set_active_pages(HashSet::new(), cx);
        set_repo_target(target, cx);
        let drafts = self.drafts.remove(&key).unwrap_or_default();
        let screen = cx.new(|cx| Screen::new(e.0, key, drafts, return_focus, window, cx));
        set_active_pages(screen.read(cx).page_ids(cx), cx);
        let views: Vec<_> = screen
            .read(cx)
            .pages
            .iter()
            .map(|(_, v)| v.clone())
            .collect();
        for view in &views {
            crate::seen::tell(view, true, cx);
        }
        screen.update(cx, |d, cx| d.open(e, window, cx));
        let closed = cx.subscribe_in(
            &screen,
            window,
            |host: &mut Host, screen, _: &DismissEvent, window, cx| {
                if let Some(focus) = screen.read(cx).return_focus.clone() {
                    give_back(focus, window, cx);
                }
                host.close(cx);
            },
        );
        let id = screen.entity_id();
        self.screen = Some((screen, closed));
        window::cover(self.window, Some(id), cx);
        cx.notify();
    }

    fn save_open(&mut self, cx: &mut Context<Self>) -> Option<FocusHandle> {
        let (screen, _) = self.screen.take()?;
        seek("", self.window, cx);
        let (context, pages, agents, return_focus) = {
            let screen = screen.read(cx);
            let pages: HashMap<_, _> = screen
                .pages
                .iter()
                .filter(|(p, _)| {
                    matches!(
                        p.id,
                        "accounts" | "chat" | "agents" | "env" | "files" | "repositories"
                    )
                })
                .map(|(p, view)| (p.id, view.clone()))
                .collect();
            (
                screen.context.clone(),
                pages,
                screen.agent_pages.clone(),
                screen.return_focus.clone(),
            )
        };
        if let Some(view) = pages.get("agents") {
            super::agents::reset_scan(view, cx);
        }
        for view in agents.values() {
            super::agents::reset_scan(view, cx);
        }
        for view in pages.values() {
            crate::seen::tell(view, false, cx);
        }
        self.drafts.insert(context, Drafts { pages, agents });
        return_focus
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.screen.is_some() {
            set_active_pages(HashSet::new(), cx);
            set_repo_target(RepoTarget::Closed, cx);
            self.save_open(cx);
            window::cover(self.window, None, cx);
            cx.notify();
        }
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .children(self.screen.as_ref().map(|d| d.0.clone()))
    }
}
