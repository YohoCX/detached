//! Settings › Repositories: shared defaults for repositories in this workspace, and exceptions
//! for the repositories that differ.

use std::collections::{HashMap, HashSet};

use detached_core::secrets::Profiles;
use detached_core::sessions::tasks::Goes;
use detached_core::settings::repo_defaults::{
    self, DefaultEdit, DefaultsResolved, Effective, ExceptionEdit, Resolver, SkillsSetting,
    TrustSetting,
};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Scope, SettingsEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, heading, row};
use kit::controls::{button, icon_button, item, menu, menu_button, segmented, tip, toggle};
use kit::patterns::{Setting, said, setting, settings, settings_page};
use kit::tokens::space;

use super::check::{Check, CheckTarget};
use super::{env, notice_failure, on_host, skills};

const PLACES: [Goes; 2] = [Goes::MergeRequest, Goes::Main];

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        Workspace::observe(cx, |page: &mut Page, cx| page.follow(cx)).detach();
        cx.observe(&Settings::global(cx), |page: &mut Page, _, cx| {
            page.prune_drafts(cx);
            cx.notify();
        })
        .detach();
        let scope = Workspace::get(cx).scope().clone();
        let check = cx.new(|cx| Check::new(scope.clone(), CheckTarget::Default, cx));
        Page {
            scope,
            check,
            open_defaults: HashSet::new(),
            default_skills: None,
            default_env: None,
            drafts: Vec::new(),
            asked: None,
            expanded: HashSet::new(),
            exception_views: HashMap::new(),
        }
    })
    .into()
}

struct ExceptionViews {
    check: Entity<Check>,
    open: HashSet<&'static str>,
    skills: Option<AnyView>,
    env: Option<AnyView>,
}

pub(super) struct Page {
    scope: Scope,
    check: Entity<Check>,
    open_defaults: HashSet<&'static str>,
    default_skills: Option<AnyView>,
    default_env: Option<AnyView>,
    drafts: Vec<String>,
    /// The repository and the button that wait for a yes.
    asked: Option<(String, SharedString)>,
    expanded: HashSet<String>,
    exception_views: HashMap<String, ExceptionViews>,
}

fn skills_summary(skills: &SkillsSetting) -> String {
    if !skills.agents {
        "~/.agents/skills off".into()
    } else if !skills.disabled.is_empty() {
        format!("{} off", skills.disabled.len())
    } else {
        "All on".into()
    }
}

fn env_summary(envs: &Profiles) -> String {
    if envs.is_empty() {
        "None".into()
    } else {
        envs.keys().cloned().collect::<Vec<_>>().join(", ")
    }
}

impl Page {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        if scope.id() != self.scope.id() {
            self.scope = scope.clone();
            self.check = cx.new(|cx| Check::new(scope, CheckTarget::Default, cx));
            self.default_skills = None;
            self.default_env = None;
            self.drafts.clear();
            self.asked = None;
            self.expanded.clear();
            self.exception_views.clear();
        }
        cx.notify();
    }

    fn prune_drafts(&mut self, cx: &App) {
        let Some(saved) = Settings::in_scope(cx, self.scope.id()) else {
            return;
        };
        let saved = Resolver::new(saved, &self.scope.id().workspace);
        self.drafts.retain(|repo| !saved.of(repo).has_own());
    }

    pub(super) fn open_exception(&mut self, repo: String, cx: &mut Context<Self>) {
        let has_own = Settings::in_scope(cx, self.scope.id()).is_some_and(|s| {
            repo_defaults::effective(s, &self.scope.id().workspace, &repo).has_own()
        });
        if has_own {
            self.expanded.insert(repo);
            cx.notify();
        } else {
            self.add_draft(repo, cx);
        }
    }

    fn add_draft(&mut self, repo: String, cx: &mut Context<Self>) {
        if !self.drafts.contains(&repo) {
            self.drafts.push(repo.clone());
        }
        self.expanded.insert(repo);
        cx.notify();
    }

    fn edit_default(&self, edit: DefaultEdit, cx: &mut App) {
        let workspace = self.scope.id().workspace.clone();
        notice_failure(
            self.scope
                .edit_settings(cx, SettingsEdit::RepoDefault { workspace, edit }),
            cx,
        );
    }

    fn edit_exception(&self, repo: String, edit: ExceptionEdit, cx: &mut App) {
        let workspace = self.scope.id().workspace.clone();
        notice_failure(
            self.scope.edit_settings(
                cx,
                SettingsEdit::RepoException {
                    workspace,
                    repo,
                    edit,
                },
            ),
            cx,
        );
    }

    fn default_expandable(
        &mut self,
        key: &'static str,
        name: &'static str,
        summary: String,
        cx: &mut Context<Self>,
    ) -> Setting {
        let open = self.open_defaults.contains(key);
        let view = if open {
            match key {
                "skills" => self
                    .default_skills
                    .get_or_insert_with(|| skills::workspace_default_page(self.scope.clone(), cx))
                    .clone(),
                _ => self
                    .default_env
                    .get_or_insert_with(|| env::workspace_default_page(self.scope.clone(), cx))
                    .clone(),
            }
            .into()
        } else {
            None
        };
        setting(SharedString::from(format!("repos.default.{key}")), name)
            .says(
                SharedString::from(format!("repos.default.{key}.state")),
                summary,
            )
            .control(
                icon_button(
                    SharedString::from(format!("repos.default.{key}.toggle")),
                    if open { Icon::Down } else { Icon::Chevron },
                    name,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    if !page.open_defaults.remove(key) {
                        page.open_defaults.insert(key);
                    }
                    cx.notify();
                })),
            )
            .when(open, |r| r.under(div().py(space::SM).children(view)))
    }

    fn defaults_section(
        &mut self,
        defaults: &DefaultsResolved,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let fetch = toggle("repos.default.fetch", "Fetch in the background")
            .on(defaults.fetch)
            .on_change(cx.processor(|page, on, _, cx| {
                page.edit_default(DefaultEdit::Fetch(on), cx);
            }));
        let goes = segmented(
            "repos.default.goes",
            "Finished work",
            ["Merge request", "main"],
        )
        .picked(usize::from(defaults.work_goes == Goes::Main))
        .on_pick(cx.processor(|page, n, _, cx| {
            page.edit_default(DefaultEdit::WorkGoes(PLACES[n]), cx);
        }));
        let cur_trust = defaults.trust.clone();
        let trust = toggle("repos.default.trust", "Council trust")
            .on(cur_trust.trusted)
            .on_change(cx.processor(move |page, on, _, cx| {
                page.edit_default(
                    DefaultEdit::Trust(TrustSetting {
                        trusted: on,
                        ..cur_trust.clone()
                    }),
                    cx,
                );
            }));
        let cur_trust = defaults.trust.clone();
        let forks = cur_trust.trusted.then(|| {
            let toggle = toggle("repos.default.forks", "Include forks")
                .on(cur_trust.forks)
                .on_change(cx.processor(move |page, on, _, cx| {
                    page.edit_default(
                        DefaultEdit::Trust(TrustSetting {
                            forks: on,
                            ..cur_trust.clone()
                        }),
                        cx,
                    );
                }));
            setting("repos.default.forks.row", "Include forks")
                .about("Merge requests from forks too")
                .control(toggle)
        });
        let skills_row =
            self.default_expandable("skills", "Skills", skills_summary(&defaults.skills), cx);
        let env_row = self.default_expandable(
            "env",
            "Environments",
            env_summary(&defaults.environments),
            cx,
        );

        settings()
            .child(
                setting("repos.default.fetch.row", "Fetch in the background")
                    .about("Branches and merge requests stay fresh by themselves")
                    .control(fetch),
            )
            .child(
                setting("repos.default.goes.row", "Finished work")
                    .about(match defaults.work_goes {
                        Goes::MergeRequest => "It waits for you in a merge request",
                        Goes::Main => "It joins the local main after the check, nothing is pushed",
                    })
                    .control(goes),
            )
            .child(self.check.clone())
            .child(
                setting("repos.default.trust.row", "Council trust")
                    .about("Councils work without a sandbox")
                    .control(trust),
            )
            .children(forks)
            .child(skills_row)
            .child(env_row)
    }

    fn reset_button(
        &self,
        index: usize,
        what: &str,
        repo: &str,
        edit: ExceptionEdit,
        cx: &Context<Self>,
    ) -> Div {
        let repo = repo.to_owned();
        let label = match edit {
            ExceptionEdit::ResetAll => "Same as all repositories",
            _ => "Back to the default",
        };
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
            .child(button(id, label).quiet().on_click(reset))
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
        &self,
        index: usize,
        repo: &str,
        eff: &Effective,
        cx: &Context<Self>,
    ) -> (Setting, Option<Setting>) {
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
        let r_forks = repo.to_owned();
        let forks_row = cur.trusted.then(|| {
            let toggle = toggle(("repos.exception.forks", index), "Include forks")
                .on(cur.forks)
                .on_change(cx.processor(move |page, on, _, cx| {
                    page.edit_exception(
                        r_forks.clone(),
                        ExceptionEdit::Trust(Some(TrustSetting {
                            forks: on,
                            ..cur.clone()
                        })),
                        cx,
                    );
                }));
            setting(("repos.exception.forks.row", index), "Include forks").control(toggle)
        });
        (trust_row, forks_row)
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

    fn exception_controls(
        &mut self,
        index: usize,
        repo: &str,
        eff: &Effective,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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

        let (trust_row, forks_row) = self.exception_trust_rows(index, repo, eff, cx);
        let skills_row =
            self.exception_expandable(index, "skills", repo, eff, (skills_open, skills_view), cx);
        let env_row = self.exception_expandable(index, "env", repo, eff, (env_open, env_view), cx);

        div()
            .id(("repos.exception.body", index))
            .test_support()
            .pl(space::MD)
            .py(space::SM)
            .child(
                settings()
                    .child(fetch_row)
                    .child(goes_row)
                    .child(check_view)
                    .child(trust_row)
                    .children(forks_row)
                    .child(skills_row)
                    .child(env_row),
            )
    }

    fn exceptions_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let w = Workspace::get(cx);
        let scope = self.scope.id().clone();
        let saved = Settings::in_scope(cx, &scope).cloned().unwrap_or_default();
        let mains: Vec<(String, String)> = w
            .repos()
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .map(|r| (r.path.clone(), r.name.clone()))
            .collect();

        let mut shown: Vec<(String, String, Effective)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let resolver = Resolver::new(&saved, &scope.workspace);
        for (path, name) in &mains {
            let eff = resolver.of(path);
            if eff.has_own() || self.drafts.contains(path) {
                seen.insert(path.clone());
                shown.push((path.clone(), name.clone(), eff));
            }
        }
        let available: Vec<(String, String)> = mains
            .into_iter()
            .filter(|(p, _)| !seen.contains(p))
            .collect();

        let this = cx.weak_entity();
        let pick_list = available.clone();
        let add = menu_button(
            button("repos.exceptions.add", "Add an exception…")
                .opens()
                .disabled(available.is_empty()),
            move |_| {
                let mut m = menu();
                for (i, (path, name)) in pick_list.iter().enumerate() {
                    let this = this.clone();
                    let path = path.clone();
                    m = m.item(item(("repos.exceptions.pick", i), name.clone()).on_click(
                        move |_, cx| {
                            _ = this.update(cx, |page, cx| page.add_draft(path.clone(), cx));
                        },
                    ));
                }
                m
            },
        );
        let head = row()
            .pb(space::XS)
            .child(heading("Exceptions"))
            .child(div().flex_1())
            .child(add);

        let empty_note = shown.is_empty().then(|| {
            said(
                "repos.exceptions.empty",
                "Every repository uses these settings.",
                Tone::Dim,
            )
        });
        let rows: Vec<_> = shown
            .into_iter()
            .enumerate()
            .map(|(index, (path, name, eff))| {
                let open = self.expanded.contains(&path);
                let summary = eff
                    .summary()
                    .unwrap_or_else(|| "Choose a setting to override".into());
                let toggle_path = path.clone();
                let toggle_btn = icon_button(
                    ("repos.exception.toggle", index),
                    if open { Icon::Down } else { Icon::Chevron },
                    name.clone(),
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    if !page.expanded.remove(&toggle_path) {
                        page.expanded.insert(toggle_path.clone());
                    }
                    cx.notify();
                }));
                let same = (eff.has_own())
                    .then(|| self.reset_button(index, "all", &path, ExceptionEdit::ResetAll, cx));
                let body = open.then(|| self.exception_controls(index, &path, &eff, cx));
                div()
                    .id(("repos.exception.wrap", index))
                    .w_full()
                    .tooltip(tip(path))
                    .child(
                        setting(("repos.exception", index), name)
                            .says(("repos.exception.diff", index), summary)
                            .when_some(same, Setting::control)
                            .control(toggle_btn)
                            .when_some(body, Setting::under),
                    )
            })
            .collect();

        column()
            .id("repos.exceptions")
            .test_support()
            .w_full()
            .gap(space::XS / 2.)
            .child(head)
            .children(empty_note)
            .children(rows)
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = Settings::in_scope(cx, self.scope.id())
            .cloned()
            .unwrap_or_default();
        let defaults = repo_defaults::defaults_of(&saved, &self.scope.id().workspace);
        let host = on_host("settings.repositories.host", self.scope.id(), cx);
        settings_page("settings.repositories", "Repositories", [])
            .children(host)
            .child(self.defaults_section(&defaults, cx))
            .child(self.exceptions_section(cx))
    }
}
