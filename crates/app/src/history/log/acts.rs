//! What can be done with a commit of the log.

use detached_core::error::Error;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Escape;
use gpui_kit::{
    App, ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult, CommitComparison};
use kernel::invalidate;
use ui::key_hints::{HintChange, HintClick};
use ui::{self, space, text, theme};

use super::Log;
use crate::history::Pick;
use crate::history::graph::ROW;
use crate::repos::{self, CheckoutTarget};

pub(super) struct NewBranch {
    pub(super) sha: String,
    pub(super) checkout: bool,
}

/// What a context menu item does with the repo and the row's SHA.
type Item = fn(&mut Log, &str, &str, &mut Window, &mut Context<Log>);

impl Log {
    pub(super) fn keyboard_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((index, row)) = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| self.sel.contains(&row.sha))
            .min_by_key(|(index, _)| index.abs_diff(self.anchor))
        else {
            return;
        };
        let sha = row.sha.clone();
        let at = ui::menu::list_anchor(&self.scroll, index, theme::scale(px(ROW)));
        self.menu(&sha, at, window, cx);
    }

    pub(super) fn menu(
        &mut self,
        sha: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(repo), Some(i)) = (self.filters.repo.clone(), self.index(sha)) else {
            return;
        };
        if !self.sel.contains(sha) {
            self.choose(i, Pick::One, false, cx);
        }
        let sha = sha.to_string();
        let short = ui::fmt::short_sha(&sha, 8).to_owned();
        let scope = self.scope.id().clone();
        let log = cx.weak_entity();
        let item = move |f: Item| {
            let (log, repo, sha) = (log.clone(), repo.clone(), sha.clone());
            let scope = scope.clone();
            move |window: &mut Window, cx: &mut App| {
                log.update(cx, |this, cx| {
                    if this.scope.id() == &scope && this.filters.repo.as_ref() == Some(&repo) {
                        f(this, &repo, &sha, window, cx);
                    }
                })
                .ok();
            }
        };
        ui::Menu::default()
            .item(format!("Copy revision {short}"), item(Self::copy))
            .item(format!("New branch from {short}…"), item(Self::new_branch))
            .item(format!("Checkout {short}"), item(Self::checkout))
            .item(format!("Compare {short} with local"), item(Self::compare))
            .item_if(
                self.sel.len() == 2,
                "Compare Selected Revisions",
                item(Self::compare_selected),
            )
            .separator()
            .item(format!("Open {short} in browser"), item(Self::browse))
            .show(at, window, cx);
    }

    fn copy(&mut self, _: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(sha.into()));
        kernel::activity::say(format!("Copied {sha}"), false, cx);
    }

    fn new_branch(&mut self, _: &str, sha: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.branch = Some(NewBranch {
            sha: sha.into(),
            checkout: true,
        });
        self.name.update(cx, |name, cx| {
            name.set_value("", window, cx);
            name.focus(window, cx);
        });
        cx.notify();
    }

    fn checkout(&mut self, repo: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        repos::checkout_in(
            cx,
            &self.scope,
            repo,
            CheckoutTarget::Rev { sha: sha.into() },
        )
        .detach();
    }

    fn compare(&mut self, _: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.index(sha) {
            self.choose(i, Pick::One, true, cx);
        }
    }

    fn compare_selected(&mut self, _: &str, _: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.sel.len() == 2 {
            self.comparison = CommitComparison::Between;
            self.show(cx);
        }
    }

    fn browse(&mut self, repo: &str, sha: &str, _: &mut Window, cx: &mut Context<Self>) {
        let url = self.scope.commit_url(cx, repo.into(), sha.into());
        kernel::spawn(cx, async move |cx| {
            let url = url.await;
            cx.update(|cx| match url {
                Ok(Some(url)) => crate::util::open_link(&url, cx),
                Ok(None) => {
                    kernel::activity::say("No web page is known for this repository", true, cx)
                }
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            })
        })
        .detach();
    }

    pub(super) fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let (Some(repo), Some(NewBranch { sha, checkout })) =
            (self.filters.repo.clone(), self.branch.take())
        else {
            return;
        };
        cx.notify();
        let scope = self.scope.id().clone();
        let from = repos::branch_before(cx, &scope, &repo);
        let made = self.scope.edit_branch(
            cx,
            repo.clone(),
            BranchEdit::Create {
                name: name.clone(),
                start: sha,
                checkout,
            },
        );
        kernel::spawn_entity(cx, async move |this, cx| {
            let made = made.await.and_then(|reply| match reply {
                BranchResult::Created(checkout) => Ok(checkout),
                _ => Err(Error::Other("Invalid branch creation result".into())),
            });
            cx.update(|cx| match made {
                Ok(checkout) => {
                    kernel::activity::say(format!("Created branch {name}"), false, cx);
                    if let Some(result) = checkout {
                        repos::finish_checkout(
                            cx,
                            &scope,
                            &repo,
                            &name,
                            from,
                            false,
                            result.map_err(Error::Other),
                        );
                    }
                    if !scope.is_local() {
                        invalidate::status_in(cx, &scope, &repo).detach();
                    }
                    this.update(cx, |this, cx| {
                        if this.scope.id() == &scope && this.filters.repo.as_ref() == Some(&repo) {
                            this.refresh(cx);
                        }
                    })
                    .ok();
                }
                Err(e) => {
                    let details = e.to_string();
                    let failed = Notice {
                        level: Level::Error,
                        title: format!("New branch {name} failed"),
                        body: Some(detached_core::git::error_summary(&details)),
                        ..Default::default()
                    };
                    Activity::global(cx)
                        .update(cx, |a, cx| a.notify_with_details(failed, Some(details), cx));
                }
            })
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.branch = None;
        cx.notify();
    }

    pub(super) fn bar(&self, b: &NewBranch, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let short = ui::fmt::short_sha(&b.sha, 10).to_string();
        let blank = self.name.read(cx).value().trim().is_empty();
        div()
            .id("log.newBar")
            .test_support()
            .flex()
            .flex_none()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .border_b_1()
            .border_color(t.line)
            .text_size(text::small())
            .on_action(cx.listener(|this, _: &Escape, _, cx| this.cancel(cx)))
            .child(
                div()
                    .id("log.new")
                    .test_support()
                    .aria_label(format!("New branch at {short}"))
                    .flex()
                    .flex_none()
                    .whitespace_nowrap()
                    .gap(space::XS)
                    .text_color(t.muted)
                    .child("New branch at")
                    .child(div().font_family(theme::mono(cx)).child(short)),
            )
            .child(
                ui::input(&self.name, cx)
                    .id("log.branch")
                    .flex_1()
                    .min_w(theme::history::BRANCH_MIN)
                    .max_w(theme::history::branch_max()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        Checkbox::new("log.checkout")
                            .checked(b.checkout)
                            .label("Checkout")
                            .text_size(text::small())
                            .on_hint_change(
                                true,
                                cx.listener(|this, on: &bool, _, cx| {
                                    if let Some(b) = &mut this.branch {
                                        b.checkout = *on;
                                        cx.notify();
                                    }
                                }),
                            ),
                    )
                    .child(
                        ui::primary_button("log.create", "Create", cx)
                            .test_support()
                            .when(blank, |b| b.opacity(0.5))
                            .on_hint_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    )
                    .child(
                        ui::button("log.cancel", "Cancel", cx)
                            .test_support()
                            .on_hint_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    ),
            )
    }
}
