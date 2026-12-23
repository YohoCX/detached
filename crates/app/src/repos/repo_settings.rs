//! Settings that belong to one repository alone, on its own page under the Settings tab.

use detached_core::settings::repo_defaults;
use detached_core::store::Kind;
use detached_core::types::Account;
use gpui_kit::{
    Context, IntoElement, ParentElement, Render, Styled, Task, Window, prelude::FluentBuilder,
};
use kernel::calls::{Scope, SettingsEdit, SettingsPage, WorkspaceEdit};
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::sharing::Sharing;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row, scroll};
use kit::controls::{button, select, tag, toggle};
use kit::patterns::{Setting, said, setting, settings};
use kit::tokens::{space, width};

use super::workspace_then;
use crate::pages;
use crate::settings;

pub(super) struct SettingsTab {
    scope: Scope,
    repo: String,
    removing: bool,
    data: Option<SettingsPage>,
    _load: Task<()>,
    sharing: Interest<Sharing>,
}

fn named(a: &Account) -> String {
    match a.label.is_empty() {
        true => a.username.clone(),
        false => a.label.clone(),
    }
}

impl SettingsTab {
    pub(super) fn new(repo: String, cx: &mut Context<Self>) -> Self {
        let scope = Workspace::get(cx).scope().clone();
        let sharing = kernel::sharing::get(cx, scope.clone(), &repo);
        cx.observe(&Settings::global(cx), |tab: &mut Self, _, cx| {
            tab.reload(cx)
        })
        .detach();
        Workspace::observe(cx, |tab: &mut Self, cx| {
            let next = Workspace::get(cx).scope().clone();
            if next.id() != tab.scope.id() {
                tab.scope = next.clone();
                let sharing = kernel::sharing::get(cx, next, &tab.repo);
                tab.sharing = Interest::view(sharing, cx);
                tab.reload(cx);
            }
            cx.notify();
        })
        .detach();
        let mut tab = Self {
            scope,
            repo,
            removing: false,
            data: None,
            _load: Task::ready(()),
            sharing: Interest::view(sharing, cx),
        };
        tab.reload(cx);
        tab
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let read = self.scope.read_settings(cx, Some(self.repo.clone()));
        self._load = kernel::spawn_entity(cx, async move |this, cx| {
            let read = read.await;
            _ = this.update(cx, |tab, cx| {
                match read {
                    Ok(data) => {
                        let fault = data.accounts_error.as_ref().or(data.repo_error.as_ref());
                        if let Some(e) = fault {
                            kernel::activity::say(e.clone(), true, cx);
                        }
                        tab.data = Some(data);
                    }
                    Err(e) => kernel::activity::say(e.to_string(), true, cx),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn shared_row(&self, cx: &Context<Self>) -> Setting {
        let saved = Settings::in_scope(cx, self.scope.id());
        let eff =
            saved.map(|s| repo_defaults::effective(s, &self.scope.id().workspace, &self.repo));
        let has_own = eff.as_ref().is_some_and(repo_defaults::Effective::has_own);
        let stored = self.sharing.read(cx).value.as_ref().is_some_and(|s| {
            (s.items.iter()).any(|i| i.kind == Kind::Processes && i.name == "check.toml")
        });
        let line = eff
            .and_then(|e| e.summary())
            .unwrap_or_else(|| "Uses the shared settings".into());
        let line = match stored {
            true => format!("{line}, the check from its own file"),
            false => line,
        };
        let repo = self.repo.clone();
        setting("repository.settings.shared", "Shared settings")
            .says("repository.settings.shared.state", line)
            .control(
                button("repository.settings.shared.open", "Shared settings")
                    .quiet()
                    .on_click(move |_, _, cx| {
                        settings::open_repositories(cx, has_own.then_some(repo.clone()));
                    }),
            )
    }

    fn overview(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repo = &self.repo;
        let read_only = Workspace::get(cx).is_read_only_in(self.scope.id(), repo);
        let remotes = self
            .sharing
            .read(cx)
            .value
            .as_ref()
            .map(|s| s.remotes.join(", "))
            .filter(|r| !r.is_empty());
        let branch = Repo::get(cx, repo)
            .and_then(|r| r.status())
            .and_then(|s| s.branch.clone());
        let place = setting("project.overview.place", "On the disk")
            .says("project.overview.path", repo.to_owned());
        let place = (branch.into_iter().chain(remotes)).fold(place, |r, w| r.control(tag(w)));

        let of = (self.scope.clone(), repo.to_owned());
        let base = toggle("settings.repo.knowledge", "Knowledge base")
            .on(read_only)
            .on_change(move |read_only, _, cx| {
                let edit = WorkspaceEdit::SetReadOnly {
                    path: of.1.clone(),
                    read_only,
                };
                workspace_then(&of.0, edit, cx, |_, _| {}).detach();
            });

        let proc_repo = repo.to_owned();
        let processes = setting("project.section.processes", "Processes")
            .about("Servers and watchers that run beside its missions")
            .control(
                button("project.processes.open", "Open").on_click(move |_, window, cx| {
                    super::repository::open_tab(&proc_repo, "processes", window, cx);
                }),
            );

        let wt_repo = repo.to_owned();
        let worktrees = setting("repository.settings.worktrees", "New worktrees")
            .about("Copied files, install and clean up for new worktrees")
            .control(
                button("repository.settings.worktrees.open", "Open")
                    .quiet()
                    .on_click(move |_, _, cx| {
                        settings::open_repo(cx, "worktrees", wt_repo.clone());
                    }),
            );

        let share_repo = repo.to_owned();
        let sharing = setting("repository.settings.sharing", "Sharing")
            .about("What is kept in the repository for the team, and what only here")
            .control(
                button("repository.settings.sharing.open", "Open")
                    .quiet()
                    .on_click(move |_, _, cx| {
                        settings::open_repo(cx, "sharing", share_repo.clone());
                    }),
            );

        settings()
            .child(self.shared_row(cx))
            .child(place)
            .child(
                setting("settings.knowledge.current", "Knowledge base")
                    .about("Agents read it, nothing writes to it")
                    .control(base),
            )
            .child(processes)
            .child(worktrees)
            .child(sharing)
    }

    fn accounts(&self) -> impl IntoElement + use<> {
        let data = self.data.as_ref();
        let accounts = data.map_or(&[][..], |d| &d.accounts);
        let scope = &self.scope;
        let repo = self.repo.as_str();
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
                    settings::notice_failure(of.0.edit_settings(cx, edit), cx);
                })
        };
        let hosts = data.map_or(&[][..], |d| &d.hosts);
        let git: Vec<_> = (hosts.iter().enumerate())
            .map(|(n, h)| {
                let fits = accounts.iter().filter(|a| a.base_url.contains(&h.host));
                let first = if h.ambiguous {
                    "Choose an account"
                } else {
                    "Automatic"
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
                    settings::notice_failure(of.0.edit_settings(cx, edit), cx);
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
        settings()
            .title("Accounts")
            .children(none)
            .children(git)
            .children(mrs)
    }

    fn remove_row(&self, cx: &Context<Self>) -> Setting {
        let ask = |id: &'static str, label: &'static str, on: bool| {
            button(id, label).on_click(cx.listener(move |tab, _, _, cx| {
                tab.removing = on;
                cx.notify();
            }))
        };
        let solo = Settings::in_scope(cx, self.scope.id()).is_some_and(|s| {
            s.workspaces
                .iter()
                .find(|w| w.id == self.scope.id().workspace)
                .is_some_and(|w| w.folders.contains(&self.repo))
        });
        let (of, out) = (self.scope.clone(), self.repo.clone());
        setting("project.remove.row", "Take it off the list")
            .about("Its folder stays on the disk")
            .map(|r| match self.removing {
                false => r.control(ask("project.remove", "Remove", true).quiet()),
                true => r
                    .control(ask("project.remove.cancel", "Keep it", false))
                    .control(button("project.remove.confirm", "Remove").bad().on_click(
                        move |_, window, cx| {
                            let edit = if solo {
                                WorkspaceEdit::RemoveFolder(out.clone())
                            } else {
                                WorkspaceEdit::ExcludeRepo(out.clone())
                            };
                            workspace_then(&of, edit, cx, |_, _| {}).detach();
                            pages::open(pages::REPOSITORIES, window, cx);
                        },
                    )),
            })
    }
}

impl Render for SettingsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inner = column()
            .w_full()
            .max_w(width::page())
            .gap(space::XL)
            .child(self.overview(cx))
            .child(self.accounts())
            .child(settings().child(self.remove_row(cx)));
        scroll(
            "repository.settings",
            row()
                .items_start()
                .justify_center()
                .p(space::XL)
                .child(inner),
        )
    }
}
