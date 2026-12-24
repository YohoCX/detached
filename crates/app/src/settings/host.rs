//! Holds Settings while they are open, and keeps what was typed in them for the next time.

use std::collections::{HashMap, HashSet};

use gpui_kit::{
    AnyView, App, AppContext, Context, DismissEvent, Entity, FocusHandle, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, WindowId, div,
};
use kernel::calls::ScopeId;
use kernel::workspace::Workspace;
use kit::patterns::Sought;

use super::screen::Screen;
use super::{
    Close, GlobalOpener, Open, OpenTarget, RepoTarget, current_repo_target, set_active_pages,
    set_repo_target,
};
use crate::window;

/// Holds the screen while it is open; it takes no room.
pub(super) fn layer(window: &mut Window, cx: &mut App) -> AnyView {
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
                        focus.focus(window, cx);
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
        window::clear(window, cx);
        if e.1.is_some_and(|target| target != self.window) {
            return;
        }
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
                super::open_repository_page(&repo, window, cx);
            }
            return;
        }
        let keep_repo = matches!(
            e.2,
            Some(OpenTarget::KeepRepo | OpenTarget::Agent { .. } | OpenTarget::SharedSkill(_))
        );
        if let Some((screen, _)) = &self.screen
            && keep_repo
        {
            return screen.update(cx, |d, cx| d.open(e, window, cx));
        }
        let target = match &e.2 {
            Some(OpenTarget::Repo(repo)) => RepoTarget::Pinned(repo.clone()),
            Some(OpenTarget::SharingCheck(check)) => RepoTarget::Pinned(check.repo.clone()),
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
        screen.update(cx, |d, cx| d.open(e, window, cx));
        let closed = cx.subscribe_in(
            &screen,
            window,
            |host: &mut Host, screen, _: &DismissEvent, window, cx| {
                if let Some(focus) = screen.read(cx).return_focus.clone() {
                    focus.focus(window, cx);
                }
                host.close(cx);
            },
        );
        self.screen = Some((screen, closed));
        window::cover(self.window, true, cx);
        cx.notify();
    }

    fn save_open(&mut self, cx: &mut Context<Self>) -> Option<FocusHandle> {
        let (screen, _) = self.screen.take()?;
        cx.set_global(Sought::default());
        let (context, pages, agents, sharing, return_focus) = {
            let screen = screen.read(cx);
            let pages = screen
                .pages
                .iter()
                .filter(|(p, _)| {
                    matches!(
                        p.id,
                        "accounts" | "chat" | "agents" | "env" | "files" | "sharing"
                    )
                })
                .map(|(p, view)| (p.id, view.clone()))
                .collect();
            (
                screen.context.clone(),
                pages,
                screen.agent_pages.clone(),
                screen.sharing(),
                screen.return_focus.clone(),
            )
        };
        self.drafts.insert(context, Drafts { pages, agents });
        if let Some(sharing) = sharing {
            sharing.update(cx, |p, cx| p.clear_check(cx));
        }
        return_focus
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.screen.is_some() {
            set_active_pages(HashSet::new(), cx);
            set_repo_target(RepoTarget::Closed, cx);
            self.save_open(cx);
            window::cover(self.window, false, cx);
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
