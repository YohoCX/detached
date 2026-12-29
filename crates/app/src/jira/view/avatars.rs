use std::sync::Arc;

use detached_core::tracker::{Issue, TrackerSource};
use gpui_kit::{
    App, Context, Div, ElementId, Image, ImageFormat, InteractiveElement, ObjectFit, ParentElement,
    Stateful, StatefulInteractiveElement, Styled, StyledImage, div, img,
};
use kernel::calls::ScopeId;
use kernel::jira as kernel_jira;
use kit::basis::tiny;
use kit::colors;
use kit::tokens::height;

use super::super::board::initials;
use super::detail::IssueView;

pub(super) type AvatarKey = (ScopeId, Option<TrackerSource>, String);

pub(super) const AVATAR_CAP: usize = 128;

pub(super) enum AvatarState {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

impl IssueView {
    pub(super) fn sync_avatars(
        &mut self,
        issue: &Issue,
        source: Option<&TrackerSource>,
        cx: &mut Context<Self>,
    ) {
        if source.is_some_and(|s| !s.is_jira()) {
            return;
        }
        let mut urls: Vec<String> = Vec::new();
        if let Some(u) = &issue.reporter_avatar_url {
            urls.push(u.clone());
        }
        if let Some(u) = &issue.assignee_avatar_url {
            urls.push(u.clone());
        }
        for field in &issue.user_fields {
            for user in &field.users {
                if let Some(u) = &user.avatar_url {
                    urls.push(u.clone());
                }
            }
        }
        for comment in &issue.comments {
            if let Some(u) = &comment.author_avatar_url {
                urls.push(u.clone());
            }
        }
        for url in urls {
            if url.trim().is_empty() {
                continue;
            }
            let key: AvatarKey = (self.scope.id().clone(), source.cloned(), url.clone());
            if self.avatars.contains_key(&key) {
                continue;
            }
            self.avatars.insert(key.clone(), AvatarState::Loading);
            let done = kernel_jira::avatar(cx, &self.scope, source.cloned(), url);
            kernel::spawn_entity(cx, async move |this, cx| {
                let state = match done.await {
                    Ok(avatar) => ImageFormat::from_mime_type(&avatar.mime)
                        .filter(|_| !avatar.bytes.is_empty())
                        .map(|fmt| {
                            AvatarState::Ready(Arc::new(Image::from_bytes(fmt, avatar.bytes)))
                        })
                        .unwrap_or(AvatarState::Failed),
                    Err(_) => AvatarState::Failed,
                };
                let _ = this.update(cx, |this, cx| {
                    this.avatars.insert(key, state);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn render_avatar(
        &self,
        id: ElementId,
        name: &str,
        url: Option<&str>,
        cx: &App,
    ) -> Stateful<Div> {
        let source = self.effective_source(cx);
        let loaded = url.and_then(|u| {
            let key: AvatarKey = (self.scope.id().clone(), source.clone(), u.to_string());
            match self.avatars.get(&key) {
                Some(AvatarState::Ready(image)) => Some(image.clone()),
                _ => None,
            }
        });
        let base = div()
            .id(id)
            .aria_label(format!("{name} avatar"))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(height::words())
            .rounded_full()
            .overflow_hidden()
            .bg(colors(cx).at);
        match loaded {
            Some(image) => base.aria_description("image").child(
                img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded_full(),
            ),
            None => base
                .aria_description("initials")
                .child(tiny(initials(name)).strong()),
        }
    }
}
