//! Per-repository exception controls and menu builder.

use std::collections::HashSet;

use detached_core::sessions::tasks::Goes;
use detached_core::settings::repo_defaults::{Effective, ExceptionEdit, TrustSetting};
use gpui_kit::{
    AnyView, AppContext, Context, Div, Entity, IntoElement, ParentElement, SharedString, Styled,
    Window, div, prelude::FluentBuilder,
};
use kit::basis::{Icon, row};
use kit::controls::{button, icon_button, item, menu, menu_button, segmented, toggle};
use kit::patterns::{Setting, Settings, setting, settings};
use kit::tokens::space;

use super::super::check::{Check, CheckTarget};
use super::super::{env, skills};
use super::trust::{TrustIds, sync_remote_field, trust_detail_rows};
use super::{ExceptionViews, PLACES, Page, env_summary, skills_summary};
use crate::util::GroupedRepo;

pub(super) struct Bucket<T> {
    pub name: String,
    pub has_folder: bool,
    pub items: Vec<T>,
}

impl Page {
    pub(super) fn reset_button(
        &self,
        index: usize,
        what: &str,
        repo: &str,
        edit: ExceptionEdit,
        cx: &Context<Self>,
    ) -> Div {
        let repo = repo.to_owned();
        let id = SharedString::from(format!("repos.exception.{index}.{what}.reset"));
        let asked = (repo.clone(), id.clone());
        let asking = self.asked.as_ref() == Some(&asked);
        let reset = cx.listener(move |page, _, _, cx| {
            let ask = !asking && env::clears(&page.scope, &repo, &edit, cx);
            page.asked = ask.then(|| asked.clone());
            if !ask {
                page.drafts.retain(|r| *r != repo);
                page.edit_exception(repo.clone(), edit.clone(), cx);
            }
            cx.notify();
        });
        if asking {
            let keep = cx.listener(|page, _, _, cx| {
                page.asked = None;
                cx.notify();
            });
            return env::sure(&id, reset, keep);
        }
        row()
            .flex_none()
            .child(button(id, "Back to the default").quiet().on_click(reset))
    }

    fn ensure_exception_views(
        &mut self,
        index: usize,
        repo: &str,
        cx: &mut Context<Self>,
    ) -> (Entity<Check>, bool, Option<AnyView>, bool, Option<AnyView>) {
        let views = self
            .exception_views
            .entry(repo.to_owned())
            .or_insert_with(|| ExceptionViews {
                check: cx.new(|cx| {
                    Check::new(
                        self.scope.clone(),
                        CheckTarget::Exception {
                            repo: repo.to_owned(),
                            index,
                        },
                        cx,
                    )
                }),
                remote: None,
                open: HashSet::new(),
                skills: None,
                env: None,
            });
        views.check.update(cx, |c, _| c.set_index(index));
        let skills_open = views.open.contains("skills");
        let env_open = views.open.contains("env");
        if skills_open && views.skills.is_none() {
            views.skills = Some(skills::repo_exception_page(
                self.scope.clone(),
                repo.to_owned(),
                index,
                cx,
            ));
        }
        if env_open && views.env.is_none() {
            views.env = Some(env::repo_exception_page(
                self.scope.clone(),
                repo.to_owned(),
                index,
                cx,
            ));
        }
        (
            views.check.clone(),
            skills_open,
            views.skills.clone(),
            env_open,
            views.env.clone(),
        )
    }

    fn exception_trust_rows(
        &mut self,
        index: usize,
        repo: &str,
        eff: &Effective,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Setting, Option<Setting>, Option<Setting>) {
        let cur = eff.trust.value.clone();
        let r_trust = repo.to_owned();
        let trust = toggle(("repos.exception.trust", index), "Council trust")
            .on(cur.trusted)
            .on_change(cx.processor(move |page, on, _, cx| {
                page.edit_exception(
                    r_trust.clone(),
                    ExceptionEdit::Trust(Some(TrustSetting {
                        trusted: on,
                        ..cur.clone()
                    })),
                    cx,
                );
            }));
        let trust_row = setting(("repos.exception.trust.row", index), "Council trust")
            .when(eff.trust.is_own(), |r| {
                r.control(self.reset_button(index, "trust", repo, ExceptionEdit::Trust(None), cx))
            })
            .control(trust);
        let cur = eff.trust.value.clone();
        if !cur.trusted {
            if let Some(views) = self.exception_views.get_mut(repo) {
                views.remote = None;
            }
            return (trust_row, None, None);
        }
        let mut slot = self
            .exception_views
            .get_mut(repo)
            .and_then(|v| v.remote.take());
        let r_enter = repo.to_owned();
        let remote_state = sync_remote_field(
            &mut slot,
            &eff.trust.value.remote,
            move |page: &mut Self, remote, cx| {
                page.save_exception_remote(r_enter.clone(), remote, cx)
            },
            window,
            cx,
        );
        if let Some(views) = self.exception_views.get_mut(repo) {
            views.remote = slot;
        }
        let r_forks = repo.to_owned();
        let r_save = repo.to_owned();
        let (forks_row, remote_row) = trust_detail_rows(
            TrustIds {
                forks_row: ("repos.exception.forks.row", index).into(),
                forks: ("repos.exception.forks", index).into(),
                remote_row: ("repos.exception.remote.row", index).into(),
                remote: ("repos.exception.remote", index).into(),
                remote_save: ("repos.exception.remote.save", index).into(),
            },
            &eff.trust.value,
            &remote_state,
            None,
            move |page, on, cx| {
                page.edit_exception(
                    r_forks.clone(),
                    ExceptionEdit::Trust(Some(TrustSetting {
                        forks: on,
                        ..cur.clone()
                    })),
                    cx,
                );
            },
            move |page, remote, cx| page.save_exception_remote(r_save.clone(), remote, cx),
            cx,
        );
        (trust_row, Some(forks_row), Some(remote_row))
    }

    fn exception_expandable(
        &self,
        index: usize,
        key: &'static str,
        repo: &str,
        eff: &Effective,
        state: (bool, Option<AnyView>),
        cx: &Context<Self>,
    ) -> Setting {
        let (open, view) = state;
        let (name, summary, is_own, reset_edit) = if key == "skills" {
            (
                "Skills",
                skills_summary(&eff.skills.value),
                eff.skills.is_own(),
                ExceptionEdit::SkillsDefault,
            )
        } else {
            (
                "Environments",
                env_summary(&eff.environments.value),
                eff.environments.is_own(),
                ExceptionEdit::EnvironmentsDefault,
            )
        };
        let r = repo.to_owned();
        setting(
            (
                if key == "skills" {
                    "repos.exception.skills"
                } else {
                    "repos.exception.env"
                },
                index,
            ),
            name,
        )
        .says(
            (
                if key == "skills" {
                    "repos.exception.skills.state"
                } else {
                    "repos.exception.env.state"
                },
                index,
            ),
            summary,
        )
        .when(is_own, |row| {
            row.control(self.reset_button(index, key, repo, reset_edit, cx))
        })
        .control(
            icon_button(
                (
                    if key == "skills" {
                        "repos.exception.skills.toggle"
                    } else {
                        "repos.exception.env.toggle"
                    },
                    index,
                ),
                if open { Icon::Down } else { Icon::Chevron },
                name,
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                if let Some(v) = page.exception_views.get_mut(&r)
                    && !v.open.remove(key)
                {
                    v.open.insert(key);
                }
                cx.notify();
            })),
        )
        .when(open, |row| row.under(div().py(space::SM).children(view)))
    }

    pub(super) fn exception_settings(
        &mut self,
        index: usize,
        repo: &str,
        eff: &Effective,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Settings {
        let (check_view, skills_open, skills_view, env_open, env_view) =
            self.ensure_exception_views(index, repo, cx);

        let r_fetch = repo.to_owned();
        let fetch = toggle(("repos.exception.fetch", index), "Fetch in the background")
            .on(eff.fetch.value)
            .on_change(cx.processor(move |page, on, _, cx| {
                page.edit_exception(r_fetch.clone(), ExceptionEdit::Fetch(Some(on)), cx);
            }));
        let fetch_row = setting(
            ("repos.exception.fetch.row", index),
            "Fetch in the background",
        )
        .when(eff.fetch.is_own(), |r| {
            r.control(self.reset_button(index, "fetch", repo, ExceptionEdit::Fetch(None), cx))
        })
        .control(fetch);

        let r_goes = repo.to_owned();
        let goes = segmented(
            ("repos.exception.goes", index),
            "Finished work",
            ["Merge request", "main"],
        )
        .picked(usize::from(eff.work_goes.value == Goes::Main))
        .on_pick(cx.processor(move |page, n, _, cx| {
            page.edit_exception(r_goes.clone(), ExceptionEdit::WorkGoes(Some(PLACES[n])), cx);
        }));
        let goes_row = setting(("repos.exception.goes.row", index), "Finished work")
            .when(eff.work_goes.is_own(), |r| {
                r.control(self.reset_button(index, "goes", repo, ExceptionEdit::WorkGoes(None), cx))
            })
            .control(goes);

        let (trust_row, forks_row, remote_row) =
            self.exception_trust_rows(index, repo, eff, window, cx);
        let skills_row =
            self.exception_expandable(index, "skills", repo, eff, (skills_open, skills_view), cx);
        let env_row = self.exception_expandable(index, "env", repo, eff, (env_open, env_view), cx);

        settings()
            .child(fetch_row)
            .child(goes_row)
            .child(check_view)
            .child(trust_row)
            .children(forks_row)
            .children(remote_row)
            .child(skills_row)
            .child(env_row)
    }

    pub(super) fn add_exception_menu(
        avail_groups: Vec<Bucket<GroupedRepo>>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let empty = avail_groups.is_empty();
        let show_headers = avail_groups.len() > 1 || avail_groups.iter().any(|g| g.has_folder);
        menu_button(
            button("repos.exceptions.add", "Add an exception…")
                .opens()
                .disabled(empty),
            move |_| {
                let mut m = menu().search_over(8);
                let mut i = 0usize;
                for group in &avail_groups {
                    if show_headers {
                        m = m.group(group.name.clone());
                    }
                    for r in &group.items {
                        let this = this.clone();
                        let path = r.path.clone();
                        let label = format!("{}{}", r.parent, r.name);
                        m = m.item(item(("repos.exceptions.pick", i), label).on_click(
                            move |_, cx| {
                                _ = this.update(cx, |page, cx| page.add_draft(path.clone(), cx));
                            },
                        ));
                        i += 1;
                    }
                }
                m
            },
        )
    }
}
