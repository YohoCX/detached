//! What a repository's agents are given: each item, where it is kept, and the version waiting for a
//! yes.

use detached_core::store::{Item, Kind, Scope};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, prelude::FluentBuilder,
};
use kernel::sharing::{RepoEdit, Sharing};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{code, column, scroll, small, surface};
use kit::controls::toggle;
use kit::patterns::{Setting, said, setting, settings};
use kit::tokens::{space, width};

use super::Page;

impl Page {
    fn read_only(&self, cx: &Context<Self>) -> bool {
        let repo = self.target.1.as_deref();
        repo.is_some_and(|r| Workspace::get(cx).is_read_only_in(&self.target.0, r))
    }

    fn checks(&self) -> bool {
        self.check.as_ref().is_some_and(|check| {
            self.target.0 == check.scope && self.target.1.as_ref() == Some(&check.repo)
        })
    }

    /// The one item another page sent here for, with the way back to it.
    pub(super) fn way_back(
        &self,
        value: Option<&Sharing>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.checks() {
            let of_check =
                |i: &&Item| i.kind == Kind::Processes && i.name == "check.toml" && !i.overridden;
            let entry = value.and_then(|v| v.items.iter().find(of_check));
            let line = match entry {
                Some(entry) if entry.trusted => "Accepted",
                Some(_) => "Look at what it runs, then accept it below",
                None => "The repository has no check",
            };
            let back = self.button(
                "sharing.backToReview",
                "Back to Review",
                |_, cx| crate::settings::close(cx),
                cx,
            );
            return Some(
                setting("sharing.check", "The check")
                    .about(line)
                    .control(back),
            );
        }
        let focus = self.focus.as_ref()?;
        let entry = value.and_then(|v| {
            (v.items.iter())
                .find(|i| i.kind == Kind::Skills && i.name == focus.name && i.scope == focus.scope)
        });
        let back = |p: &mut Self, cx: &mut Context<Self>| {
            (p.focus, p.preview) = (None, None);
            crate::settings::switch_page(cx, "skills");
        };
        let row = setting("sharing.focus", focus.name.clone()).control(self.button(
            "sharing.backToSkills",
            "Back to Skills",
            back,
            cx,
        ));
        Some(match entry {
            Some(entry) if !entry.trusted => {
                let id = format!("sharing.focus.{}.{:?}", entry.name, entry.scope);
                let item = entry.clone();
                let look =
                    move |p: &mut Self, cx: &mut Context<Self>| p.review_item(item.clone(), cx);
                row.about("Agents get it once you accept this version")
                    .control(self.button("sharing.focus.review", "Look", look, cx).main())
                    .when_some(self.version(&id, entry, cx), Setting::under)
            }
            Some(_) => row.about("Accepted"),
            None if value.is_none() => row,
            None => row.about("It is not in this repository any more"),
        })
    }

    pub(super) fn kept(&self, value: &Sharing, cx: &Context<Self>) -> impl IntoElement + use<> {
        let read_only = self.read_only(cx);
        let about = match read_only {
            true => "A knowledge base: nothing here is moved",
            false => "What is shared goes to git with your next commit, the rest stays here",
        };
        let rows: Vec<_> = (value.items.iter())
            .map(|entry| self.item(entry, read_only, cx))
            .collect();
        settings()
            .title("Given to agents here")
            .about(about)
            .action(
                self.button("sharing.refresh", "Read again", Self::read_again, cx)
                    .quiet(),
            )
            .children(rows)
            .children(self.fault("items"))
            .child(
                setting("sharing.local.row", "Kept here")
                    .says("sharing.local", value.local.clone()),
            )
    }

    fn item(&self, entry: &Item, read_only: bool, cx: &Context<Self>) -> Setting {
        let id = format!(
            "sharing.{}.{}.{:?}",
            entry.kind.dir(),
            entry.name,
            entry.scope
        );
        let of = |what| SharedString::from(format!("{id}.{what}"));
        let place = match entry.scope {
            Scope::Local => "only here",
            Scope::Shared => "shared",
            Scope::Personal => "yours, everywhere",
        };
        let state = match (entry.trusted, entry.overridden) {
            (false, _) => ", waits for your yes",
            (true, true) => ", another of this name is used",
            (true, false) => "",
        };
        let moves = (!read_only && entry.scope != Scope::Personal).then(|| {
            let item = entry.clone();
            let label = match entry.scope {
                Scope::Local => "Share",
                _ => "Keep only here",
            };
            let edit = move |p: &mut Self, cx: &mut Context<Self>| {
                p.edit_repo("items", cx, RepoEdit::Move(item.clone()));
            };
            self.button(of("move"), label, edit, cx)
                .quiet()
                .disabled(self.busy || !entry.trusted)
        });
        let look = (!entry.trusted).then(|| {
            let item = entry.clone();
            let look = move |p: &mut Self, cx: &mut Context<Self>| p.review_item(item.clone(), cx);
            self.button(of("accept"), "Look", look, cx)
        });
        let focused = (self.focus.as_ref()).is_some_and(|f| {
            entry.kind == Kind::Skills && entry.name == f.name && entry.scope == f.scope
        });
        let version = (!focused && !entry.trusted)
            .then(|| self.version(&id, entry, cx))
            .flatten();
        setting(SharedString::from(id.clone()), entry.name.clone())
            .says(
                of("state"),
                format!("{}, {place}{state}", entry.kind.title()),
            )
            .tone(if entry.trusted {
                Tone::Dim
            } else {
                Tone::Waits
            })
            .when_some(moves, Setting::control)
            .when_some(look, Setting::control)
            .when_some(version, Setting::under)
    }

    /// The very version that would be accepted.
    fn version(
        &self,
        id: &str,
        entry: &Item,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let shown = (self.preview.as_ref())
            .filter(|p| p.item.path == entry.path && p.item.hash == entry.hash)?;
        let item = entry.clone();
        let (body, act) = match &shown.result {
            None => (vec![small("Loading").dim().into_any_element()], None),
            Some(Err(why)) => {
                let again =
                    move |p: &mut Self, cx: &mut Context<Self>| p.review_item(item.clone(), cx);
                (
                    vec![said("sharing.preview.error", why.clone(), Tone::Bad).into_any_element()],
                    Some(self.button("sharing.preview.retry", "Try again", again, cx)),
                )
            }
            Some(Ok(preview)) => {
                let accept = move |p: &mut Self, cx: &mut Context<Self>| {
                    p.edit_repo("items", cx, RepoEdit::Accept(item.clone()));
                };
                let text = preview.text.clone().map(|text| {
                    column()
                        .id("sharing.preview.content")
                        .test_support()
                        .aria_label(text.clone())
                        .w_full()
                        .max_h(width::letters(30))
                        .child(scroll("sharing.preview.scroll", code(text).wraps()))
                        .into_any_element()
                });
                let files = preview
                    .members
                    .iter()
                    .map(|m| code(m.clone()).into_any_element());
                let mut body: Vec<_> = text.into_iter().chain(files).collect();
                if body.is_empty() {
                    body.push(small("It has no text to show").dim().into_any_element());
                }
                let id = SharedString::from(format!("{id}.confirm"));
                let act = self.button(id, "Accept this version", accept, cx).main();
                (body, Some(act))
            }
        };
        let close = |p: &mut Self, cx: &mut Context<Self>| {
            p.preview = None;
            cx.notify();
        };
        let acts = kit::basis::row()
            .justify_end()
            .child(
                self.button("sharing.preview.close", "Close", close, cx)
                    .quiet(),
            )
            .children(act);
        Some(
            surface(cx)
                .w_full()
                .flex()
                .flex_col()
                .gap(space::SM)
                .p(space::MD)
                .child(small(entry.path.display().to_string()).dim().wraps())
                .child(small(format!("Version {}", entry.hash)).faint().wraps())
                .children(body)
                .child(acts),
        )
    }

    pub(super) fn defaults(&self, value: &Sharing, cx: &Context<Self>) -> impl IntoElement + use<> {
        let off = self.busy || self.read_only(cx);
        let rows = Kind::ALL.map(|kind| {
            let id = SharedString::from(format!("sharing.default.{}", kind.dir()));
            let switch = toggle(id, format!("Share new {}", kind.title().to_lowercase()))
                .on(value.defaults.get(&kind) == Some(&Scope::Shared))
                .disabled(off)
                .on_change(cx.processor(move |p, on, _, cx| {
                    let to = if on { Scope::Shared } else { Scope::Local };
                    p.edit_repo("defaults", cx, RepoEdit::Default(kind, to));
                }));
            let row = SharedString::from(format!("sharing.default.{}.row", kind.dir()));
            setting(row, kind.title()).control(switch)
        });
        settings()
            .title("Share new ones at once")
            .about("They go to a folder of the repository, for everyone who has it")
            .children(rows)
            .children(self.fault("defaults"))
    }
}
