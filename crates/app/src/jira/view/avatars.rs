use std::sync::Arc;

use detached_core::tracker::{Issue, TrackerSource};
use gpui_kit::{
    App, Context, Div, ElementId, FontWeight, Image, ImageFormat, InteractiveElement, ObjectFit,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, StyledImage, div, img,
};
use kernel::calls::ScopeId;
use kernel::jira as kernel_jira;
use ui::{text, theme};

use super::super::board::initials;
use super::JiraView;

pub(super) type AvatarKey = (ScopeId, Option<TrackerSource>, String);

pub(super) const AVATAR_CAP: usize = 128;

pub(super) enum AvatarState {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

impl JiraView {
    pub(super) fn sync_avatars(&mut self, issue: &Issue, cx: &mut Context<Self>) {
        if !self.is_jira_source() {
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
            let key: AvatarKey = (self.scope.id().clone(), self.source.clone(), url.clone());
            if self.avatars.contains_key(&key) {
                continue;
            }
            self.avatars.insert(key.clone(), AvatarState::Loading);
            let done = kernel_jira::avatar(cx, &self.scope, self.source.clone(), url);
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

    pub(in super::super) fn render_avatar(
        &self,
        id: ElementId,
        name: &str,
        url: Option<&str>,
        cx: &App,
    ) -> Stateful<Div> {
        let t = theme(cx);
        let loaded = url.and_then(|u| {
            let key: AvatarKey = (self.scope.id().clone(), self.source.clone(), u.to_string());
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
            .size(theme::jira::avatar())
            .rounded_full()
            .overflow_hidden()
            .bg(t.card_inset);
        match loaded {
            Some(image) => base.aria_description("image").child(
                img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded_full(),
            ),
            None => base
                .aria_description("initials")
                .text_size(text::letter())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(initials(name)),
        }
    }
}
