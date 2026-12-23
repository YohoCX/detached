//! What can be done with a commit of the log.

use detached_core::error::Error;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::Escape;
use gpui_kit::{
    ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, ScrollStrategy,
    StatefulInteractiveElement, Styled, Window, div,
};
use kernel::activity::{Activity, Level, Notice};
use kernel::calls::{BranchEdit, BranchResult, CommitComparison};
use kernel::invalidate;
use kit::basis::{code, row, small};
use kit::controls::{Menu, button, checkbox, field, item, menu};
use kit::tokens::{space, width};

use super::Log;
use crate::history::Pick;
use crate::repos::{self, CheckoutTarget};

pub(super) struct NewBranch {
    pub(super) sha: String,
    pub(super) checkout: bool,
}

/// What an item of the menu does with the repo and the row's SHA.
type Act = fn(&mut Log, &str, &str, &mut Window, &mut Context<Log>);

impl Log {
    /// The selected row nearest to where the arrows start.
    pub(super) fn lit(&self) -> Option<usize> {
        let picked = (0..self.rows.len()).filter(|i| self.sel.contains(&self.rows[*i].sha));
        picked.min_by_key(|i| i.abs_diff(self.anchor))
    }

    pub(super) fn keyboard_menu(&mut self, cx: &mut Context<Self>) -> Menu {
        let Some(lit) = self.lit() else {
            return menu();
        };
        self.scroll.scroll_to_item(lit, ScrollStrategy::Nearest);
        let sha = self.rows[lit].sha.clone();
        self.menu(&sha, cx)
    }

    pub(super) fn menu(&mut self, sha: &str, cx: &mut Context<Self>) -> Menu {
        let (Some(repo), Some(i)) = (self.filters.repo.clone(), self.index(sha)) else {
            return menu();
        };
        if !self.sel.contains(sha) {
            self.choose(i, Pick::One, false, cx);
        }
        let sha = sha.to_string();
        let short = kit::fmt::short_sha(&sha, 8).to_owned();
        let scope = self.scope.id().clone();
        let log = cx.weak_entity();
        let act = move |id: &'static str, name: String, f: Act| {
            let (log, repo, sha) = (log.clone(), repo.clone(), sha.clone());
            let scope = scope.clone();
            item(id, name).on_click(move |window, cx| {
                log.update(cx, |this, cx| {
                    if this.scope.id() == &scope && this.filters.repo.as_ref() == Some(&repo) {
                        f(this, &repo, &sha, window, cx);
                    }
                })
                .ok();
            })
        };
        let branch = format!("New branch from {short}…");
        let local = format!("Compare {short} with local");
        let both = "Compare selected revisions".to_owned();
        menu()
            .item(act(
                "log.copy",
                format!("Copy revision {short}"),
                Self::copy,
            ))
            .item(act("log.newBranch", branch, Self::new_branch))
            .item(act(
                "log.check",
                format!("Checkout {short}"),
                Self::checkout,
            ))
            .item(act("log.compare", local, Self::compare))
            .item(
                act("log.compareBoth", both, Self::compare_selected).disabled(self.sel.len() != 2),
            )
            .line()
            .item(act(
                "log.browse",
                format!("Open {short} in browser"),
                Self::browse,
            ))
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

    pub(super) fn branch_bar(
        &self,
        b: &NewBranch,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let short = kit::fmt::short_sha(&b.sha, 10).to_string();
        let blank = self.name.read(cx).value().trim().is_empty();
        let what = row()
            .id("log.new")
            .test_support()
            .aria_label(format!("New branch at {short}"))
            .gap(space::XS)
            .child(small("New branch at").dim())
            .child(code(short).dim());
        let name = div()
            .flex_1()
            .min_w(width::letters(12))
            .max_w(width::letters(32))
            .child(field("log.branch", &self.name, "Branch name"));
        let this = cx.weak_entity();
        let checkout = checkbox("log.checkout", "Checkout")
            .checked(b.checkout)
            .on_change(move |on, _, cx| {
                _ = this.update(cx, |this, cx| {
                    if let Some(b) = &mut this.branch {
                        b.checkout = on;
                        cx.notify();
                    }
                });
            });
        let ends = row()
            .flex_none()
            .child(checkout)
            .child(
                button("log.cancel", "Cancel")
                    .quiet()
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            )
            .child(
                button("log.create", "Create")
                    .main()
                    .disabled(blank)
                    .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
            );
        row()
            .id("log.newBar")
            .test_support()
            .flex_none()
            .flex_wrap()
            .px(space::MD)
            .pb(space::SM)
            .on_action(cx.listener(|this, _: &Escape, _, cx| this.cancel(cx)))
            .child(what)
            .child(name)
            .child(ends)
    }
}
