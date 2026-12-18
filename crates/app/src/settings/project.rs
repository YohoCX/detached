//! The Project settings page: one unified page per project, embedding existing views as sections
//! with a small "Changed" badge on sections that differ from defaults.

use std::collections::HashSet;
use std::time::Duration;

use detached_core::council::marks::{self, Council};
use detached_core::git::files::TreeSettings;
use detached_core::processes::Entry as ProcessEntry;
use detached_core::secrets::Profiles;
use detached_core::skills::{self as core_skills, Skills, Source as SkillSource};
use detached_core::store::Scope as StoreScope;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::calls::{Machine, ScopeId, WorkspaceEdit, WorktreeRecipe};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy};
use kernel::settings::Settings;
use kernel::sharing::{Sharing, SharingEdit, TrustEdit, TrustTarget};
use kernel::workspace::Workspace;

use ui::key_hints::HintClick;
use ui::page::{Tone, button, card, heading, item, layout, muted, path, state, tag};
use ui::{self, Icon, space, text, theme};

pub(super) struct Embedded {
    pub(super) repository: Option<AnyView>,
    pub(super) worktrees: Option<AnyView>,
    pub(super) env: AnyView,
    pub(super) files: Option<AnyView>,
    pub(super) skills: Option<AnyView>,
    pub(super) sharing: Option<AnyView>,
}

pub(super) struct Page {
    target: Option<(ScopeId, String)>,
    embedded: Embedded,
    focus_section: Option<&'static str>,
    collapsed: HashSet<&'static str>,
    busy: bool,
    sharing: Option<Interest<Sharing>>,
    recipe: Option<Interest<Option<WorktreeRecipe>>>,
    env_layers: Option<Interest<[Profiles; 2]>>,
    processes: Option<Interest<Vec<ProcessEntry>>>,
    skills: Option<Interest<Skills>>,
    _workspace: Subscription,
    _settings: Subscription,
}

impl Page {
    pub(super) fn new(embedded: Embedded, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            target: None,
            embedded,
            focus_section: None,
            collapsed: HashSet::new(),
            busy: false,
            sharing: None,
            recipe: None,
            env_layers: None,
            processes: None,
            skills: None,
            _workspace: super::observe_repo(cx, |this: &mut Page, cx| this.follow(cx)),
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
        };
        page.follow(cx);
        page
    }

    pub(super) fn env_entity_id(&self) -> gpui_kit::EntityId {
        self.embedded.env.entity_id()
    }

    pub(super) fn set_focus_section(
        &mut self,
        section: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        if let Some(sec) = section {
            self.collapsed.remove(sec);
        }
        self.focus_section = section;
        self.follow(cx);
        cx.notify();
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let target = super::target_repo(cx).map(|repo| (scope.id().clone(), repo));
        if self.target != target {
            self.sharing = target
                .as_ref()
                .map(|(_, repo)| Interest::view(kernel::sharing::get(cx, scope.clone(), repo), cx));
            self.recipe = target.as_ref().map(|(_, repo)| {
                let repo = repo.clone();
                let res = resource::named(
                    cx,
                    scope.clone(),
                    format!("worktree recipe:{repo}"),
                    Policy {
                        fresh_for: Some(Duration::ZERO),
                        poll: None,
                    },
                    vec![On::Status(repo.clone())],
                    move |scope, cx| scope.worktree_recipe(cx, repo.clone()),
                );
                Interest::view(res, cx)
            });
            self.env_layers = target.as_ref().map(|(_, repo)| {
                Interest::view(kernel::secrets::overrides_in(cx, scope.clone(), repo), cx)
            });
            self.processes = target.as_ref().map(|(_, repo)| {
                Interest::view(kernel::proc::definitions_in(cx, scope.clone(), repo), cx)
            });
            self.skills = target.as_ref().map(|(_, repo)| {
                Interest::view(
                    kernel::skills::get(cx, scope.clone(), Some(repo.clone())),
                    cx,
                )
            });
            self.target = target;
        }
        cx.notify();
    }

    fn toggle_trust(&mut self, repo: String, trusted: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let done = scope.edit_sharing(
            cx,
            SharingEdit::Trust {
                target: TrustTarget::Repo(repo),
                edit: TrustEdit::Trusted(!trusted),
            },
        );
        self.busy = true;
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                if let Err(e) = result {
                    Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn section_block(
        &self,
        id: &'static str,
        title: &'static str,
        changed: bool,
        body: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let collapsed = self.collapsed.contains(id);
        let header = ui::pressable(SharedString::from(format!("project.section.{id}.toggle")))
            .test_support()
            .role(Role::Button)
            .aria_label(title)
            .aria_expanded(!collapsed)
            .flex()
            .items_center()
            .gap(space::SM)
            .py(space::XS)
            .on_hint_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(id) {
                    this.collapsed.insert(id);
                }
                cx.notify();
            }))
            .child(ui::tree::chevron(!collapsed))
            .child(heading(title, cx))
            .when(changed, |d| {
                d.child(
                    ui::badge("Changed", t.accent, cx)
                        .id(SharedString::from(format!("project.changed.{id}")))
                        .test_support()
                        .aria_label("Changed"),
                )
            })
            .when(id == "overview", |d| {
                d.relative().child(ui::anchor("project.overview"))
            });
        div()
            .id(SharedString::from(format!("project.section.{id}")))
            .test_support()
            .flex()
            .flex_col()
            .gap(space::SM)
            .pt(space::MD)
            .border_t_1()
            .border_color(t.line)
            .child(header)
            .when(!collapsed, |d| d.child(body))
            .into_any_element()
    }

    fn overview_body(&self, scope: &ScopeId, repo: &str, cx: &Context<Self>) -> (AnyElement, bool) {
        let t = theme(cx);
        let w = Workspace::get(cx);
        let read_only = w.is_read_only_in(scope, repo);
        let remotes = self
            .sharing
            .as_ref()
            .and_then(|s| s.read(cx).value.as_ref())
            .map(|v| v.remotes.clone())
            .unwrap_or_default();
        let remotes_text = if remotes.is_empty() {
            "None".to_owned()
        } else {
            remotes.join(", ")
        };
        let branch = Repo::get(cx, repo)
            .and_then(|r| r.status())
            .and_then(|s| s.branch.clone());
        let council: Council = Settings::in_scope(cx, scope)
            .and_then(|s| s.block(marks::BLOCK))
            .unwrap_or_default();
        let trusted = council.repos.iter().any(|m| m.name == repo);

        let path_row = item(
            "Path",
            branch.map(|b| SharedString::from(format!("Branch {b}"))),
            cx,
        )
        .child(path("project.overview.path", repo.to_owned(), cx));

        let remote_row = item("Remotes", None, cx).child(
            div()
                .id("project.overview.remotes")
                .test_support()
                .aria_label(remotes_text.clone())
                .font_family(theme::mono(cx))
                .text_size(text::small())
                .text_color(t.muted)
                .child(remotes_text),
        );

        let kb_label = div()
            .flex()
            .items_center()
            .gap(space::SM)
            .when(read_only, |d| {
                d.child(
                    div()
                        .text_color(t.muted)
                        .child(Icon::Book.size(ui::theme::control::ICON)),
                )
            })
            .child("Knowledge base")
            .when(read_only, |d| d.child(ui::badge("Read only", t.muted, cx)));
        let kb_about = if read_only {
            "Read-only knowledge base: agents can read it; Detached and agents never write to it."
        } else {
            "Writable repository: mark as knowledge base to keep it read-only for agents."
        };
        let kb_path = repo.to_owned();
        let kb_scope = w.scope().clone();
        let kb_row = item(kb_label, Some(kb_about.into()), cx)
            .id("settings.knowledge.current")
            .test_support()
            .child(button(
                "settings.repo.knowledge",
                if read_only {
                    "Make writable"
                } else {
                    "Use as knowledge base"
                },
                true,
                cx,
                move |_, _, cx| {
                    let edit = WorkspaceEdit::SetReadOnly {
                        path: kb_path.clone(),
                        read_only: !read_only,
                    };
                    crate::repos::workspace_then(&kb_scope, edit, cx, |_, _| {}).detach();
                },
            ));

        let trust_repo = repo.to_owned();
        let trust_row = item(
            "Council trust",
            Some("Trusted repositories run councils unsandboxed.".into()),
            cx,
        )
        .child(if trusted {
            state("trusted", Tone::Good, cx)
        } else {
            state("not trusted", Tone::Muted, cx)
        })
        .child(button(
            "project.overview.trust",
            if trusted { "Stop trusting" } else { "Trust" },
            !self.busy,
            cx,
            move |this, _, cx| this.toggle_trust(trust_repo.clone(), trusted, cx),
        ));

        let changed = read_only || trusted;
        let el = card(
            None,
            None,
            [
                path_row.into_any_element(),
                remote_row.into_any_element(),
                kb_row.into_any_element(),
                trust_row.into_any_element(),
            ],
            cx,
        )
        .id("project.overview")
        .test_support()
        .into_any_element();
        (el, changed)
    }

    fn processes_body(&self, repo: &str, cx: &Context<Self>) -> (AnyElement, bool) {
        let entries = self
            .processes
            .as_ref()
            .and_then(|p| p.read(cx).value.as_ref())
            .cloned()
            .unwrap_or_default();
        let changed = !entries.is_empty();
        let mut rows: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let scope_tag = format!("{:?}", e.item.scope).to_lowercase();
                let detail = match &e.def {
                    Ok(def) => def.command.clone(),
                    Err(why) => why.clone(),
                };
                let label = div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(e.name.clone()),
                    )
                    .child(tag(("project.proc.scope", i), scope_tag, cx));
                item(label, Some(detail.into()), cx)
                    .id(("project.proc", i))
                    .test_support()
                    .aria_label(e.name.clone())
                    .into_any_element()
            })
            .collect();
        let prompt = if rows.is_empty() {
            "No defined processes for this repository."
        } else {
            "Manage definitions and logs in the Processes tab."
        };
        let open_repo = repo.to_owned();
        rows.push(
            item(muted(prompt, cx), None, cx)
                .child(button(
                    "project.processes.open",
                    "Open Processes…",
                    true,
                    cx,
                    move |_, window, cx| {
                        super::close(cx);
                        crate::dock::open_doc(
                            Doc::Process {
                                repo: open_repo.clone(),
                            },
                            true,
                            window,
                            cx,
                        );
                    },
                ))
                .into_any_element(),
        );
        (
            card(None, None, rows, cx)
                .id("project.processes")
                .test_support()
                .into_any_element(),
            changed,
        )
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((scope, repo)) = self.target.clone() else {
            return layout(
                "settings.project",
                "Project",
                "Select a project from the sidebar to configure it.",
                None,
                cx,
            )
            .child(
                div()
                    .relative()
                    .child(muted("No project selected.", cx))
                    .child(ui::anchor("project.overview")),
            );
        };
        let w = Workspace::get(cx);
        let name = w.name_of_in(&scope, &repo).to_owned();
        let settings = Settings::in_scope(cx, &scope);

        let (overview_el, overview_changed) = self.overview_body(&scope, &repo, cx);

        let repo_changed = settings.is_some_and(|s| {
            s.repo_accounts.contains_key(&repo)
                || s.mr_remotes.contains_key(&repo)
                || s.forge_accounts
                    .get(&repo)
                    .is_some_and(|hosts| !hosts.is_empty())
        });

        let has_recipe = self
            .recipe
            .as_ref()
            .and_then(|r| r.read(cx).value.as_ref())
            .is_some_and(Option::is_some);
        let main = w
            .repos()
            .iter()
            .find(|r| r.path == repo)
            .map(|r| r.worktree_of.as_ref().unwrap_or(&r.path));
        let has_worktrees = w
            .repos()
            .iter()
            .any(|r| main.is_some() && r.worktree_of.as_ref() == main);
        let worktrees_changed = has_recipe || has_worktrees;

        let env_changed = self
            .env_layers
            .as_ref()
            .and_then(|l| l.read(cx).value.as_ref())
            .is_some_and(|layers| !layers[0].is_empty() || !layers[1].is_empty());

        let (processes_el, processes_changed) = self.processes_body(&repo, cx);

        let files_changed = settings.is_some_and(|s| {
            s.block::<TreeSettings>("files")
                .is_some_and(|f| !f.hidden.is_empty())
                || !s.file_nesting.is_empty()
        });

        let skills_cfg: core_skills::Config = settings
            .and_then(|s| s.block(core_skills::BLOCK))
            .unwrap_or_default();
        let skills_changed = !skills_cfg.agents
            || self
                .skills
                .as_ref()
                .and_then(|s| s.read(cx).value.as_ref())
                .is_some_and(|skills| {
                    skills.all.iter().any(|sk| {
                        matches!(
                            sk.source,
                            SkillSource::Local | SkillSource::Shared | SkillSource::Project
                        )
                    })
                });

        let council: Council = settings
            .and_then(|s| s.block(marks::BLOCK))
            .unwrap_or_default();
        let sharing_changed = council.repos.iter().any(|m| m.name == repo)
            || council.branches.iter().any(|b| b.repo == repo)
            || self
                .sharing
                .as_ref()
                .and_then(|s| s.read(cx).value.as_ref())
                .is_some_and(|v| {
                    !v.items.is_empty() || v.defaults.values().any(|s| *s == StoreScope::Shared)
                });

        let mut sections: Vec<(&'static str, &'static str, bool, AnyElement)> =
            vec![("overview", "Overview", overview_changed, overview_el)];
        if let Some(view) = &self.embedded.repository {
            sections.push((
                "repository",
                "Accounts & Merge requests",
                repo_changed,
                view.clone().into_any_element(),
            ));
        }
        if let Some(view) = &self.embedded.worktrees {
            sections.push((
                "worktrees",
                "Worktrees",
                worktrees_changed,
                view.clone().into_any_element(),
            ));
        }
        sections.push((
            "env",
            "Env profiles",
            env_changed,
            self.embedded.env.clone().into_any_element(),
        ));
        sections.push((
            "processes",
            "Defined processes",
            processes_changed,
            processes_el,
        ));
        if let Some(view) = &self.embedded.files {
            sections.push((
                "files",
                "Hidden files",
                files_changed,
                view.clone().into_any_element(),
            ));
        }
        if let Some(view) = &self.embedded.skills {
            sections.push((
                "skills",
                "Skills",
                skills_changed,
                view.clone().into_any_element(),
            ));
        }
        if let Some(view) = &self.embedded.sharing {
            sections.push((
                "sharing",
                "Sharing",
                sharing_changed,
                view.clone().into_any_element(),
            ));
        }

        // Deep-linked sections (e.g. from Worktrees… or Review in Sharing) surface first.
        if let Some(focus) = self.focus_section
            && let Some(pos) = sections.iter().position(|(id, ..)| *id == focus)
        {
            let focused = sections.remove(pos);
            let at = if focus == "repository" { 1 } else { 0 };
            sections.insert(at.min(sections.len()), focused);
        }

        let mut page = layout(
            "settings.project",
            &name,
            "Project settings and overrides for this repository.",
            None,
            cx,
        )
        .aria_label(format!("Project · {name}"));
        if let Machine::Host(host) = &scope.machine {
            page = page.child(tag("settings.project.host", host.clone(), cx));
        }
        page.children(
            sections
                .into_iter()
                .map(|(id, title, changed, body)| self.section_block(id, title, changed, body, cx)),
        )
    }
}
