//! A repository's page: where it is, what fetches and trusts it, whose accounts it uses; the
//! longer lists open under their rows.

use std::collections::HashSet;
use std::time::Duration;

use detached_core::council::marks::{self, Council};
use detached_core::git::pull::auto_fetches;
use detached_core::secrets::Profiles;
use detached_core::sessions::tasks::Goes;
use detached_core::skills::{self as core_skills, Skills, Source as SkillSource};
use detached_core::store::Scope as StoreScope;
use detached_core::types::Account;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, AppContext, Context, Entity, EntityId, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::{Scope, SettingsEdit, SettingsPage, WorkspaceEdit, WorktreeRecipe};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy};
use kernel::settings::Settings;
use kernel::sharing::{Sharing, SharingEdit, TrustEdit, TrustTarget};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::controls::{button, icon_button, segmented, select, tag, toggle};
use kit::patterns::{Setting, empty, said, setting, settings, settings_page};
use kit::tokens::space;

use super::check::Check;
use super::{notice_failure, on_host};
use crate::repos::workspace_then;

/// The parts of the page that are views of their own.
pub(super) struct Embedded {
    pub(super) worktrees: Option<AnyView>,
    pub(super) env: AnyView,
    pub(super) skills: Option<AnyView>,
    pub(super) sharing: Option<AnyView>,
}

pub(super) struct Page {
    target: Option<(Scope, String)>,
    embedded: Embedded,
    /// The part a link led to, first on the page.
    first: Option<&'static str>,
    open: HashSet<&'static str>,
    removing: bool,
    data: Option<SettingsPage>,
    _load: Task<()>,
    check: Option<Entity<Check>>,
    sharing: Option<Interest<Sharing>>,
    recipe: Option<Interest<Option<WorktreeRecipe>>>,
    env: Option<Interest<[Profiles; 2]>>,
    skills: Option<Interest<Skills>>,
}

impl Page {
    pub(super) fn new(embedded: Embedded, cx: &mut Context<Self>) -> Self {
        super::observe_repo(cx, |page: &mut Page, cx| page.follow(cx)).detach();
        cx.observe(&Settings::global(cx), |page, _, cx| page.reload(cx))
            .detach();
        let mut page = Self {
            target: None,
            embedded,
            first: None,
            open: HashSet::new(),
            removing: false,
            data: None,
            _load: Task::ready(()),
            check: None,
            sharing: None,
            recipe: None,
            env: None,
            skills: None,
        };
        page.follow(cx);
        page
    }

    pub(super) fn env_entity_id(&self) -> EntityId {
        self.embedded.env.entity_id()
    }

    pub(super) fn set_focus_section(
        &mut self,
        section: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.first = section;
        self.open.extend(section);
        self.follow(cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let repo = super::target_repo(cx);
        let same = |(s, r): &(Scope, String)| s.id() == scope.id() && Some(r) == repo.as_ref();
        if !self.target.as_ref().is_some_and(same) || repo.is_none() {
            self.target = repo.map(|repo| (scope, repo));
            self.watch(cx);
            self.data = None;
            self.removing = false;
            self.reload(cx);
        }
        cx.notify();
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let Some((scope, repo)) = self.target.clone() else {
            self.check = None;
            (self.sharing, self.recipe, self.env, self.skills) = (None, None, None, None);
            return;
        };
        self.check = Some(cx.new(|cx| Check::new(scope.clone(), repo.clone(), cx)));
        let of = repo.clone();
        let recipe = resource::named(
            cx,
            scope.clone(),
            format!("worktree recipe:{repo}"),
            Policy {
                fresh_for: Some(Duration::ZERO),
                poll: None,
            },
            vec![On::Status(repo.clone())],
            move |scope, cx| scope.worktree_recipe(cx, of.clone()),
        );
        self.recipe = Some(Interest::view(recipe, cx));
        let sharing = kernel::sharing::get(cx, scope.clone(), &repo);
        self.sharing = Some(Interest::view(sharing, cx));
        let env = kernel::secrets::overrides_in(cx, scope.clone(), &repo);
        self.env = Some(Interest::view(env, cx));
        let skills = kernel::skills::get(cx, scope, Some(repo));
        self.skills = Some(Interest::view(skills, cx));
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some((scope, repo)) = &self.target else {
            return;
        };
        let read = scope.read_settings(cx, Some(repo.clone()));
        self._load = kernel::spawn_entity(cx, async move |this, cx| {
            let read = read.await;
            _ = this.update(cx, |page, cx| {
                match read {
                    Ok(data) => {
                        let fault = data.accounts_error.as_ref().or(data.repo_error.as_ref());
                        if let Some(e) = fault {
                            kernel::activity::say(e.clone(), true, cx);
                        }
                        page.data = Some(data);
                    }
                    Err(e) => kernel::activity::say(e.to_string(), true, cx),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn overview(&self, scope: &Scope, repo: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
        let read_only = Workspace::get(cx).is_read_only_in(scope.id(), repo);
        let saved = Settings::in_scope(cx, scope.id());
        let remotes = (self.sharing.as_ref())
            .and_then(|s| Some(s.read(cx).value.as_ref()?.remotes.join(", ")))
            .filter(|remotes| !remotes.is_empty());
        let branch = Repo::get(cx, repo)
            .and_then(|r| r.status())
            .and_then(|s| s.branch.clone());
        let council: Council = saved
            .and_then(|s| s.block(marks::BLOCK))
            .unwrap_or_default();
        let mark = council.repos.iter().find(|m| m.name == repo);

        let place = setting("project.overview.place", "On the disk")
            .says("project.overview.path", repo.to_owned());
        let place = (branch.into_iter().chain(remotes)).fold(place, |row, w| row.control(tag(w)));
        let of = (scope.clone(), repo.to_owned());
        let fetch = toggle("project.fetch", "Fetch in the background")
            .on(saved.is_some_and(|s| auto_fetches(s, repo)))
            .on_change(move |on, _, cx| {
                let edit = SettingsEdit::AutoFetch {
                    repo: of.1.clone(),
                    on,
                };
                notice_failure(of.0.edit_settings(cx, edit), cx);
            });
        let of = (scope.clone(), repo.to_owned());
        let base = toggle("settings.repo.knowledge", "Knowledge base")
            .on(read_only)
            .on_change(move |read_only, _, cx| {
                let path = of.1.clone();
                let edit = WorkspaceEdit::SetReadOnly { path, read_only };
                workspace_then(&of.0, edit, cx, |_, _| {}).detach();
            });
        let trust = |id: &'static str, name, on, edit: fn(bool) -> TrustEdit| {
            let of = (scope.clone(), repo.to_owned());
            toggle(id, name).on(on).on_change(move |on, _, cx| {
                let edit = SharingEdit::Trust {
                    target: TrustTarget::Repo(of.1.clone()),
                    edit: edit(on),
                };
                notice_failure(of.0.edit_sharing(cx, edit), cx);
            })
        };
        let trusted = trust(
            "project.overview.trust",
            "Council trust",
            mark.is_some(),
            TrustEdit::Trusted,
        );
        let forks = mark.map(|mark| {
            let forks = trust(
                "project.overview.forks",
                "Include forks",
                mark.forks,
                TrustEdit::Forks,
            );
            setting("project.overview.forks.row", "Include forks")
                .about("Merge requests from forks too")
                .control(forks)
        });
        let rows = settings()
            .child(place)
            .child(
                setting("project.fetch.row", "Fetch in the background")
                    .about("Its branches and merge requests stay fresh by themselves")
                    .control(fetch),
            )
            .child(
                setting("settings.knowledge.current", "Knowledge base")
                    .about("Agents read it, nothing writes to it")
                    .control(base),
            )
            .child(
                setting("project.overview.trust.row", "Council trust")
                    .about("Councils here work without a sandbox")
                    .control(trusted),
            )
            .children(forks);
        div()
            .id("project.overview")
            .test_support()
            .relative()
            .child(rows)
            .child(ui::anchor("project.overview"))
    }

    /// What finished work passes and where it goes.
    fn work(&self, scope: &Scope, repo: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
        const PLACES: [Goes; 2] = [Goes::MergeRequest, Goes::Main];
        let saved = Settings::in_scope(cx, scope.id());
        let goes = saved.map_or(Goes::default(), |s| Goes::of(s, repo));
        let of = (scope.clone(), repo.to_owned());
        let place = segmented("project.goes", "Finished work", ["Merge request", "main"])
            .picked(usize::from(goes == Goes::Main))
            .on_pick(move |n, _, cx| {
                let edit = SettingsEdit::WorkGoes {
                    repo: of.1.clone(),
                    goes: PLACES[n],
                };
                notice_failure(of.0.edit_settings(cx, edit), cx);
            });
        settings()
            .child(
                setting("project.goes.row", "Finished work")
                    .about(match goes {
                        Goes::MergeRequest => "It waits for you in a merge request",
                        Goes::Main => "It joins the local main after the check, nothing is pushed",
                    })
                    .control(place),
            )
            .children(self.check.clone())
    }

    /// Whose accounts git and the merge requests use.
    fn accounts(&self, scope: &Scope, repo: &str) -> impl IntoElement + use<> {
        let data = self.data.as_ref();
        let accounts = data.map_or(&[][..], |d| &d.accounts);
        let pick = |id: (&'static str, usize),
                    host: &str,
                    first: String,
                    fits: Vec<&Account>,
                    chosen: Option<&String>,
                    edit: fn(String, String, Option<String>) -> SettingsEdit| {
            let ids: Vec<_> = fits.iter().map(|a| a.id.clone()).collect();
            let at = chosen.and_then(|c| ids.iter().position(|id| id == c));
            let names = std::iter::once(first).chain(fits.iter().map(|a| named(a)));
            let of = (scope.clone(), repo.to_owned(), host.to_owned());
            select(id, "Account", names.collect::<Vec<_>>())
                .picked(at.map_or(0, |n| n + 1))
                .on_pick(move |n, _, cx| {
                    let account = n.checked_sub(1).map(|n| ids[n].clone());
                    let edit = edit(of.1.clone(), of.2.clone(), account);
                    notice_failure(of.0.edit_settings(cx, edit), cx);
                })
        };
        let hosts = data.map_or(&[][..], |d| &d.hosts);
        let git: Vec<_> = (hosts.iter().enumerate())
            .map(|(n, h)| {
                let fits = accounts.iter().filter(|a| a.base_url.contains(&h.host));
                let first = match h.ambiguous {
                    true => "Choose an account",
                    false => "Automatic",
                };
                let set = |repo, _, account| SettingsEdit::RepoAccount { repo, account };
                let id = ("settings.account", n);
                let chosen = h.account_id.as_ref();
                let select = pick(id, &h.host, first.into(), fits.collect(), chosen, set);
                setting(("settings.host", n), format!("Git over https, {}", h.host))
                    .about(h.remotes.join(", "))
                    .control(select)
            })
            .collect();
        let forge = data.and_then(|d| Some((d, d.forge.as_ref().filter(|f| !f.hosts.is_empty())?)));
        let mut mrs: Vec<Setting> = vec![];
        if let Some((data, forge)) = forge {
            let found = (forge.mr_remote.as_ref())
                .map_or("Choose a remote".into(), |r| format!("Automatic ({r})"));
            let remotes: Vec<_> = (forge.hosts.iter())
                .flat_map(|h| h.remotes.clone())
                .collect();
            let chosen = data.settings.mr_remotes.get(repo);
            let at = chosen.and_then(|c| remotes.iter().position(|r| r == c));
            let names = std::iter::once(found).chain(remotes.clone());
            let of = (scope.clone(), repo.to_owned());
            let remote = select("settings.mrRemote", "Remote", names.collect::<Vec<_>>())
                .picked(at.map_or(0, |n| n + 1))
                .on_pick(move |n, _, cx| {
                    let edit = SettingsEdit::MrRemote {
                        repo: of.1.clone(),
                        remote: n.checked_sub(1).map(|n| remotes[n].clone()),
                    };
                    notice_failure(of.0.edit_settings(cx, edit), cx);
                });
            mrs.push(
                setting("settings.mrRemote.row", "Merge requests from")
                    .about("The remote they are read from")
                    .control(remote),
            );
            let own = data.settings.forge_accounts.get(repo);
            mrs.extend(forge.hosts.iter().enumerate().map(|(n, h)| {
                let auto = accounts
                    .iter()
                    .find(|a| h.account_id.as_ref() == Some(&a.id));
                let first = match auto {
                    _ if h.ambiguous => "Choose an account".into(),
                    Some(a) => format!("Automatic ({})", named(a)),
                    None => "No account fits".into(),
                };
                let set = |repo, host, account| SettingsEdit::ForgeAccount {
                    repo,
                    host,
                    account,
                };
                let id = ("settings.forgeAccount", n);
                let chosen = own.and_then(|c| c.get(&h.host));
                let select = pick(id, &h.host, first, accounts.iter().collect(), chosen, set);
                setting(("settings.forge", n), format!("Merge requests, {}", h.host))
                    .about("Read and answered as this account")
                    .control(select)
            }));
        }
        let none = data.is_some() && git.is_empty() && mrs.is_empty();
        let none = none.then(|| {
            said(
                "settings.repo.none",
                "Git uses its own keys here, and no remote is on GitLab or GitHub",
                Tone::Dim,
            )
        });
        let group = settings()
            .title("Accounts")
            .children(none)
            .children(git)
            .children(mrs);
        div().id("settings.repo").test_support().child(group)
    }

    /// A row whose list opens under it.
    fn part(
        &self,
        id: &'static str,
        name: &'static str,
        about: &'static str,
        own: bool,
        view: Option<AnyView>,
        cx: &Context<Self>,
    ) -> Option<Setting> {
        let view = view?;
        let open = self.open.contains(id);
        let show = icon_button(
            SharedString::from(format!("project.section.{id}.toggle")),
            if open { Icon::Down } else { Icon::Chevron },
            name,
        )
        .on_click(cx.listener(move |page, _, _, cx| {
            if !page.open.remove(id) {
                page.open.insert(id);
            }
            cx.notify();
        }));
        let own = own.then(|| {
            div()
                .id(SharedString::from(format!("project.changed.{id}")))
                .test_support()
                .aria_label("Set here")
                .child(tag("Set here"))
        });
        let row = setting(SharedString::from(format!("project.section.{id}")), name)
            .about(about)
            .when_some(own, Setting::control)
            .control(show);
        Some(row.when(open, |row| row.under(div().py(space::SM).child(view))))
    }

    fn parts(&self, scope: &Scope, repo: &str, cx: &Context<Self>) -> Vec<Setting> {
        let recipe = (self.recipe.as_ref()).and_then(|r| r.read(cx).value.as_ref());
        let env = (self.env.as_ref()).and_then(|l| l.read(cx).value.as_ref());
        let sharing = (self.sharing.as_ref()).and_then(|s| s.read(cx).value.as_ref());
        let skills = (self.skills.as_ref()).and_then(|s| s.read(cx).value.as_ref());
        let saved = Settings::in_scope(cx, scope.id());
        let council: Council = saved
            .and_then(|s| s.block(marks::BLOCK))
            .unwrap_or_default();
        let config: core_skills::Config = saved
            .and_then(|s| s.block(core_skills::BLOCK))
            .unwrap_or_default();
        let shares = sharing.is_some_and(|v| {
            !v.items.is_empty() || v.defaults.values().any(|s| *s == StoreScope::Shared)
        });
        let of_its_own = |s: &SkillSource| {
            use SkillSource::*;
            matches!(s, Local | Shared | Project)
        };
        let teaches = skills.is_some_and(|s| s.all.iter().any(|s| of_its_own(&s.source)));
        let mut parts = vec![
            self.part(
                "env",
                "Environments",
                "The variables and secrets its missions and terminals get",
                env.is_some_and(|layers| layers.iter().any(|l| !l.is_empty())),
                Some(self.embedded.env.clone()),
                cx,
            ),
            self.part(
                "worktrees",
                "New worktrees",
                "What a new worktree is given: copied files, an install, a clean up",
                recipe.is_some_and(Option::is_some),
                self.embedded.worktrees.clone(),
                cx,
            ),
            self.part(
                "skills",
                "Skills",
                "What its agents know how to do",
                !config.agents || teaches,
                self.embedded.skills.clone(),
                cx,
            ),
            self.part(
                "sharing",
                "Sharing",
                "What is kept in the repository for the team, and what only here",
                shares || council.branches.iter().any(|b| b.repo == repo),
                self.embedded.sharing.clone(),
                cx,
            ),
        ];
        let first = ["env", "worktrees", "skills", "sharing"]
            .iter()
            .position(|id| Some(*id) == self.first);
        if let Some(n) = first {
            parts[..=n].rotate_right(1);
        }
        parts.into_iter().flatten().collect()
    }
}

fn named(a: &Account) -> String {
    match a.label.is_empty() {
        true => a.username.clone(),
        false => a.label.clone(),
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((scope, repo)) = self.target.clone() else {
            return settings_page("settings.project", "Repository", []).child(
                div()
                    .relative()
                    .child(empty("Choose a repository in the menu"))
                    .child(ui::anchor("project.overview")),
            );
        };
        let name = Workspace::get(cx).name_of_in(scope.id(), &repo).to_owned();
        let host = on_host("settings.project.host", scope.id(), cx);
        let of = repo.clone();
        let processes = setting("project.section.processes", "Processes")
            .about("Servers and watchers that run beside its missions")
            .control(
                button("project.processes.open", "Open").on_click(move |_, window, cx| {
                    super::close(cx);
                    let doc = Doc::Process { repo: of.clone() };
                    crate::dock::open_doc(doc, true, window, cx);
                }),
            );
        let ask = |id: &'static str, label: &'static str, on: bool| {
            button(id, label).on_click(cx.listener(move |page, _, _, cx| {
                page.removing = on;
                cx.notify();
            }))
        };
        let (of, out) = (scope.clone(), repo.clone());
        let remove = setting("project.remove.row", "Take it off the list")
            .about("Its folder stays on the disk")
            .map(|row| match self.removing {
                false => row.control(ask("project.remove", "Remove", true).quiet()),
                true => row
                    .control(ask("project.remove.cancel", "Keep it", false))
                    .control(button("project.remove.confirm", "Remove").bad().on_click(
                        move |_, _, cx| {
                            let edit = WorkspaceEdit::ExcludeRepo(out.clone());
                            workspace_then(&of, edit, cx, |_, cx| {
                                super::switch_page(cx, "workspace");
                            })
                            .detach();
                        },
                    )),
            });
        let parts = settings().children(self.parts(&scope, &repo, cx));
        let page = settings_page("settings.project", name, []).children(host);
        let (over, work, accounts) = (
            self.overview(&scope, &repo, cx),
            self.work(&scope, &repo, cx),
            self.accounts(&scope, &repo),
        );
        match self.first.is_some_and(|f| f != "repository") {
            true => page.child(parts).child(over).child(work).child(accounts),
            false => page.child(over).child(work).child(accounts).child(parts),
        }
        .child(settings().child(processes).child(remove))
    }
}
