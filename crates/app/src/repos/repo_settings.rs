//! Settings that belong to one repository alone, on its own page under the Settings tab.

use detached_core::accounts;
use detached_core::settings::repo_defaults;
use detached_core::store::Kind;
use detached_core::types::Account;
use gpui_kit::{App, Context, IntoElement, ParentElement, Render, Styled, Task, Window};
use kernel::calls::{Scope, SettingsEdit, SettingsPage, WorkspaceEdit};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::sharing::Sharing;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::column;
use kit::controls::{button, select, toggle};
use kit::patterns::{Setting, page_body, said, setting, settings};
use kit::tokens::space;

use super::{take_off, workspace_then};
use crate::pages;
use crate::settings;

pub(super) struct SettingsTab {
    scope: Scope,
    repo: String,
    data: Option<SettingsPage>,
    load_error: Option<String>,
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
        Settings::observe_shown(cx, |tab: &mut Self, cx| tab.reload(cx)).detach();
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
            data: None,
            load_error: None,
            _load: Task::ready(()),
            sharing: Interest::view(sharing, cx),
        };
        tab.reload(cx);
        tab
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_error = None;
        let read = self.scope.read_settings(cx, Some(self.repo.clone()));
        self._load = kernel::spawn_entity(cx, async move |this, cx| {
            let read = read.await;
            _ = this.update(cx, |tab, cx| {
                match read {
                    Ok(data) => {
                        tab.load_error = None;
                        let fault = data.accounts_error.as_ref().or(data.repo_error.as_ref());
                        if let Some(e) = fault {
                            kernel::activity::say(e.clone(), true, cx);
                        }
                        tab.data = Some(data);
                    }
                    Err(e) => {
                        let why = e.to_string();
                        tab.load_error = Some(why.clone());
                        kernel::activity::say(why, true, cx);
                    }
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
        let stored = self.sharing.read(cx).value.as_ref().is_some_and(|s| {
            (s.items.iter()).any(|i| i.kind == Kind::Processes && i.name == "check.toml")
        });
        let line = eff
            .and_then(|e| e.summary())
            .unwrap_or_else(|| "As in every repository".into());
        let line = match stored {
            true => format!("{line}, the check from its own file"),
            false => line,
        };
        let repo = self.repo.clone();
        setting(
            "repository.settings.shared",
            "Check, fetching, finished work",
        )
        .says("repository.settings.shared.state", line)
        .control(
            button("repository.settings.shared.open", "Change")
                .quiet()
                .on_click(move |_, _, cx| {
                    settings::open_repositories(cx, Some(repo.clone()));
                }),
        )
    }

    fn overview(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repo = &self.repo;
        let read_only = Workspace::get(cx).is_read_only_in(self.scope.id(), repo);
        let place = setting("project.overview.place", "On the disk")
            .says("project.overview.path", repo.to_owned());

        let of = (self.scope.clone(), repo.to_owned());
        let base = toggle("settings.repo.knowledge", "Read only")
            .on(read_only)
            .disabled(settings::away(&self.scope).is_some())
            .on_change(move |read_only, _, cx| {
                let edit = WorkspaceEdit::SetReadOnly {
                    path: of.1.clone(),
                    read_only,
                };
                workspace_then(&of.0, edit, cx, |_, _| {}).detach();
            });

        settings().child(self.shared_row(cx)).child(place).child(
            setting("settings.knowledge.current", "Read only")
                .about("Agents read it and never write there")
                .control(base),
        )
    }

    fn accounts(&self, cx: &App) -> impl IntoElement + use<> {
        let data = self.data.as_ref();
        let accounts = data.map_or(&[][..], |d| &d.accounts);
        let scope = &self.scope;
        let repo = self.repo.as_str();
        let off = settings::away(scope).is_some();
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
                .disabled(off)
                .on_pick(move |n, _, cx| {
                    let account = n.checked_sub(1).map(|n| ids[n].clone());
                    let edit = edit(of.1.clone(), of.2.clone(), account);
                    crate::util::notice_failure(of.0.edit_settings(cx, edit), cx);
                })
        };
        let hosts = data.map_or(&[][..], |d| &d.hosts);
        let git: Vec<_> = (hosts.iter().enumerate())
            .map(|(n, h)| {
                let fits = accounts.iter().filter(|a| match &h.fits {
                    Some(ids) => ids.contains(&a.id),
                    None => accounts::parse_remote(&a.base_url).is_some_and(|b| b.host == h.host),
                });
                let first = if h.ambiguous {
                    "Choose an account"
                } else {
                    "Automatic"
                };
                let set = |repo, _, account| SettingsEdit::RepoAccount { repo, account };
                let id = ("settings.account", n);
                let chosen = data.and_then(|d| d.settings.repo_accounts.get(repo));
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
            let chosen =
                settings::kept_for(&data.settings.mr_remotes, (scope.id(), repo), cx).next();
            let at = chosen.and_then(|c| remotes.iter().position(|r| r == c));
            let names = std::iter::once(found).chain(remotes.clone());
            let of = (scope.clone(), repo.to_owned());
            let remote = select("settings.mrRemote", "Remote", names.collect::<Vec<_>>())
                .picked(at.map_or(0, |n| n + 1))
                .disabled(off)
                .on_pick(move |n, _, cx| {
                    let edit = SettingsEdit::MrRemote {
                        repo: of.1.clone(),
                        remote: n.checked_sub(1).map(|n| remotes[n].clone()),
                    };
                    crate::util::notice_failure(of.0.edit_settings(cx, edit), cx);
                });
            mrs.push(
                setting("settings.mrRemote.row", "Merge requests from")
                    .about("The remote they are read from")
                    .control(remote),
            );
            let own = &data.settings.forge_accounts;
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
                let chosen =
                    settings::kept_for(own, (scope.id(), repo), cx).find_map(|c| c.get(&h.host));
                let select = pick(id, &h.host, first, accounts.iter().collect(), chosen, set);
                setting(("settings.forge", n), format!("Merge requests, {}", h.host))
                    .about("Read and answered as this account")
                    .control(select)
            }));
        }
        let error = data
            .and_then(|d| d.accounts_error.as_deref().or(d.repo_error.as_deref()))
            .or(self.load_error.as_deref());
        let note = match error {
            Some(error) => Some(said("settings.repo.error", error.to_owned(), Tone::Bad)),
            None if data.is_none() => Some(said("settings.repo.loading", "Reading…", Tone::Dim)),
            None if git.is_empty() && mrs.is_empty() => Some(said(
                "settings.repo.none",
                "Git uses its own keys here, and no remote is on GitLab or GitHub",
                Tone::Dim,
            )),
            None => None,
        };
        settings()
            .title("Accounts")
            .children(note)
            .children(git)
            .children(mrs)
    }

    fn remove_row(&self) -> Setting {
        let (of, out) = (self.scope.clone(), self.repo.clone());
        let off = settings::away(&self.scope);
        setting("project.remove.row", "Take it off the list")
            .about("Its folder stays on the disk")
            .control(
                button("project.remove", "Remove")
                    .quiet()
                    .grey(off)
                    .on_click(move |_, window, cx| {
                        take_off(&of, out.clone(), cx);
                        pages::open(pages::REPOSITORIES, window, cx);
                    }),
            )
    }
}

impl Render for SettingsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = settings::on_host("repository.settings.host", self.scope.id(), cx);
        let inner = column()
            .gap(space::XL)
            .children(host)
            .child(self.overview(cx))
            .child(self.accounts(cx))
            .child(settings().child(self.remove_row()));
        page_body("repository.settings", inner)
    }
}
