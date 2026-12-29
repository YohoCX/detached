//! Settings › Repositories: shared defaults for repositories in this workspace, and exceptions
//! for the repositories that differ.

mod exceptions;
mod trust;

use std::collections::{HashMap, HashSet};

use detached_core::secrets::Profiles;
use detached_core::sessions::tasks::Goes;
use detached_core::settings::repo_defaults::{
    self, DefaultEdit, DefaultsResolved, Effective, ExceptionEdit, Resolver, SkillsSetting,
    TrustPart,
};
use detached_core::types::RepoInfo;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder,
};
use kernel::calls::{Scope, SettingsEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, brings, column, heading, row, tiny};
use kit::controls::{icon_button, segmented, tip, toggle};
use kit::patterns::{Setting, said, setting, settings, settings_page};
use kit::tokens::{ICON_SMALL, space};

use super::check::{Check, CheckTarget};
use super::{env, on_host, skills};
use crate::util::notice_failure;
use crate::util::{GroupedRepo, group_repos};
use exceptions::Bucket;
pub(super) use trust::NAME;
pub(crate) use trust::{ABOUT, agents_may_work, let_agents_work};
use trust::{RemoteSlot, TrustIds, sync_remote_field, trust_detail_rows};

const PLACES: [Goes; 2] = [Goes::MergeRequest, Goes::Main];

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        Workspace::observe(cx, |page: &mut Page, cx| page.follow(cx)).detach();
        cx.observe(&Settings::global(cx), |_, _, cx| cx.notify())
            .detach();
        let scope = Workspace::get(cx).scope().clone();
        let check = cx.new(|cx| Check::new(scope.clone(), CheckTarget::Default, cx));
        Page {
            scope,
            check,
            default_remote: None,
            open_defaults: HashSet::new(),
            default_skills: None,
            default_env: None,
            drafts: Vec::new(),
            expanded: HashSet::new(),
            reveal: None,
            exception_views: HashMap::new(),
        }
    })
    .into()
}

struct ExceptionViews {
    check: Entity<Check>,
    remote: RemoteSlot,
    open: HashSet<&'static str>,
    skills: Option<AnyView>,
    env: Option<AnyView>,
}

pub(super) struct Page {
    scope: Scope,
    check: Entity<Check>,
    default_remote: RemoteSlot,
    open_defaults: HashSet<&'static str>,
    default_skills: Option<AnyView>,
    default_env: Option<AnyView>,
    /// The repositories opened here: they stay in the list also with nothing of their own.
    drafts: Vec<String>,
    expanded: HashSet<String>,
    /// The repository to bring to the top of what scrolls, once it is laid out.
    reveal: Option<(String, ScrollHandle)>,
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
    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if let Some(env) = &self.default_env {
            crate::seen::tell(env, seen, cx);
        }
        for views in self.exception_views.values() {
            if let Some(env) = &views.env {
                crate::seen::tell(env, seen, cx);
            }
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        if scope.id() != self.scope.id() {
            self.scope = scope.clone();
            self.check = cx.new(|cx| Check::new(scope, CheckTarget::Default, cx));
            self.default_remote = None;
            self.default_skills = None;
            self.default_env = None;
            self.drafts.clear();
            self.expanded.clear();
            self.reveal = None;
            self.exception_views.clear();
        }
        cx.notify();
    }

    pub(super) fn open_exception(
        &mut self,
        repo: String,
        scroll: ScrollHandle,
        cx: &mut Context<Self>,
    ) {
        self.reveal = Some((repo.clone(), scroll));
        self.add_draft(repo, cx);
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

    fn save_default_remote(&self, remote: Option<String>, cx: &mut Context<Self>) {
        let cur = Settings::in_scope(cx, self.scope.id())
            .map(|s| repo_defaults::defaults_of(s, &self.scope.id().workspace).trust)
            .unwrap_or_default();
        if cur.trusted && cur.remote != remote {
            self.edit_default(DefaultEdit::TrustPart(TrustPart::Remote(remote)), cx);
        }
    }

    fn save_exception_remote(&self, repo: String, remote: Option<String>, cx: &mut Context<Self>) {
        let cur = Settings::in_scope(cx, self.scope.id())
            .map(|s| {
                repo_defaults::effective(s, &self.scope.id().workspace, &repo)
                    .trust
                    .value
            })
            .unwrap_or_default();
        if cur.trusted && cur.remote != remote {
            self.edit_exception(
                repo,
                ExceptionEdit::TrustPart(TrustPart::Remote(remote)),
                cx,
            );
        }
    }

    fn defaults_section(
        &mut self,
        defaults: &DefaultsResolved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let away = super::away(&self.scope);
        let off = away.is_some();
        let fetch = toggle("repos.default.fetch", "Fetch in the background")
            .on(defaults.fetch)
            .disabled(off)
            .on_change(cx.processor(|page, on, _, cx| {
                page.edit_default(DefaultEdit::Fetch(on), cx);
            }));
        let goes = segmented(
            "repos.default.goes",
            "Finished work",
            ["Merge request", "main"],
        )
        .picked(usize::from(defaults.work_goes == Goes::Main))
        .disabled(off)
        .on_pick(cx.processor(|page, n, _, cx| {
            page.edit_default(DefaultEdit::WorkGoes(PLACES[n]), cx);
        }));
        let trust = toggle("repos.default.trust", trust::NAME)
            .on(defaults.trust.trusted)
            .disabled(off)
            .on_change(cx.processor(|page, on, _, cx| {
                page.edit_default(DefaultEdit::TrustPart(TrustPart::Trusted(on)), cx);
            }));
        let remote_state = sync_remote_field(
            &mut self.default_remote,
            &defaults.trust.remote,
            |page: &mut Self, remote, cx| page.save_default_remote(remote, cx),
            window,
            cx,
        );
        let trust_details = trust_detail_rows(
            TrustIds {
                forks_row: "repos.default.forks.row".into(),
                forks: "repos.default.forks".into(),
                remote_row: "repos.default.remote.row".into(),
                remote: "repos.default.remote".into(),
                remote_save: "repos.default.remote.save".into(),
            },
            (&defaults.trust, away),
            &remote_state,
            |page, on, cx| page.edit_default(DefaultEdit::TrustPart(TrustPart::Forks(on)), cx),
            |page, remote, cx| page.save_default_remote(remote, cx),
            cx,
        );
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
                setting("repos.default.trust.row", trust::NAME)
                    .about(trust::ABOUT)
                    .control(trust),
            )
            .children(trust_details)
            .child(skills_row)
            .child(env_row)
    }

    fn exception_row(
        &mut self,
        index: usize,
        r: GroupedRepo,
        eff: Effective,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = r.path;
        let name = format!("{}{}", r.parent, r.name);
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
        let same = (eff.has_own() && !open)
            .then(|| self.reset_button(index, "all", &path, ExceptionEdit::ResetAll, cx));
        let body = open.then(|| {
            div()
                .id(("repos.exception.body", index))
                .test_support()
                .pl(space::MD)
                .py(space::SM)
                .child(self.exception_settings(index, &path, &eff, window, cx))
        });
        let reveal = self.reveal.take_if(|(repo, _)| *repo == path);
        div()
            .id(("repos.exception.wrap", index))
            .relative()
            .w_full()
            .tooltip(tip(path))
            .child(
                setting(("repos.exception", index), name)
                    .says(("repos.exception.diff", index), summary)
                    .when_some(same, Setting::control)
                    .control(toggle_btn)
                    .when_some(body, Setting::under),
            )
            .children(
                reveal.map(|(_, scroll)| brings(scroll, |place, view| place.top() - view.top())),
            )
            .into_any_element()
    }

    fn exceptions_section(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let w = Workspace::get(cx);
        let scope = self.scope.id().clone();
        let saved = Settings::in_scope(cx, &scope).cloned().unwrap_or_default();
        let mains: Vec<RepoInfo> = w
            .repos()
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .cloned()
            .collect();
        let resolver = Resolver::new(&saved, &scope.workspace);

        let mut shown_groups: Vec<Bucket<(GroupedRepo, Effective)>> = Vec::new();
        let mut avail_groups: Vec<Bucket<GroupedRepo>> = Vec::new();
        for g in group_repos(&mains) {
            let mut shown = Vec::new();
            let mut avail = Vec::new();
            for r in g.repos {
                let eff = resolver.of(&r.path);
                if eff.has_own() || self.drafts.contains(&r.path) {
                    shown.push((r, eff));
                } else {
                    avail.push(r);
                }
            }
            if !shown.is_empty() {
                shown_groups.push(Bucket {
                    name: g.name.clone(),
                    has_folder: g.folder.is_some(),
                    items: shown,
                });
            }
            if !avail.is_empty() {
                avail_groups.push(Bucket {
                    name: g.name,
                    has_folder: g.folder.is_some(),
                    items: avail,
                });
            }
        }

        let head = row()
            .pb(space::XS)
            .child(heading("Exceptions"))
            .child(div().flex_1())
            .child(Self::add_exception_menu(
                avail_groups,
                !mains.is_empty(),
                super::away(&self.scope),
                cx,
            ));

        let empty_note = shown_groups.is_empty().then(|| {
            said(
                "repos.exceptions.empty",
                "Every repository uses these settings.",
                Tone::Dim,
            )
        });
        let show_headers = shown_groups.len() > 1 || shown_groups.iter().any(|g| g.has_folder);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut index = 0usize;
        for (g_ix, group) in shown_groups.into_iter().enumerate() {
            if show_headers {
                rows.push(
                    div()
                        .id(("repos.exceptions.group", g_ix))
                        .test_support()
                        .aria_label(group.name.clone())
                        .pt(space::SM)
                        .pb(space::XS / 2.)
                        .child(
                            row()
                                .gap(space::XS)
                                .child(Icon::Folder.size(ICON_SMALL))
                                .child(tiny(group.name).dim()),
                        )
                        .into_any_element(),
                );
            }
            for (r, eff) in group.items {
                rows.push(self.exception_row(index, r, eff, window, cx));
                index += 1;
            }
        }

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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = Settings::in_scope(cx, self.scope.id())
            .cloned()
            .unwrap_or_default();
        let defaults = repo_defaults::defaults_of(&saved, &self.scope.id().workspace);
        let host = on_host("settings.repositories.host", self.scope.id(), cx);
        let inside = self.exception_views.values();
        let inside = inside.flat_map(|v| [&v.skills, &v.env]);
        let inside = inside.chain([&self.default_skills, &self.default_env]);
        let inside = inside.flatten().map(AnyView::entity_id).collect();
        crate::window::shows(cx.entity_id(), inside, cx);
        settings_page("settings.repositories", "Repositories", [])
            .children(host)
            .child(self.defaults_section(&defaults, window, cx))
            .child(self.exceptions_section(window, cx))
    }
}
