use detached_core::api;
use detached_core::asks::{self, Allowed, Row, Rule};
use detached_core::chat_settings::PresetEdit;
use detached_core::error::Result;
use detached_core::secrets;
use detached_core::settings::repo_defaults::{self, DefaultEdit, ExceptionEdit};
use detached_core::settings::{Settings, WorkLimit};
use detached_core::state::AppState;
use detached_core::types::{Account, AccountInput, EnvInfo, ForgeHosts, HostAccount, VerifyResult};
use detached_core::usage::ModelPrice;
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, invalid};
use crate::blocking;
use crate::workspace::Workspace;

#[derive(Default, Serialize, Deserialize)]
pub struct SettingsPage {
    pub settings: Settings,
    pub accounts: Vec<Account>,
    pub accounts_error: Option<String>,
    pub hosts: Vec<HostAccount>,
    pub forge: Option<ForgeHosts>,
    pub repo_error: Option<String>,
    pub env: Option<EnvInfo>,
}

#[derive(Serialize, Deserialize)]
pub enum SettingsEdit {
    SaveAccount(AccountInput),
    RemoveAccount(String),
    RepoAccount {
        repo: String,
        account: Option<String>,
    },
    ForgeAccount {
        repo: String,
        host: String,
        account: Option<String>,
    },
    MrRemote {
        repo: String,
        remote: Option<String>,
    },
    RemoteRelays(serde_json::Value),
    Workers(WorkLimit),
    /// Whether agents ask before a row of the list.
    Asks(Row, Rule),
    /// Whether agents may make and change environments.
    AgentEnvironments(bool),
    /// Takes an `Always` back.
    AskAgain(Allowed),
    NewMissions(PresetEdit),
    /// What a model costs; None takes the price given back.
    Price {
        model: String,
        price: Option<ModelPrice>,
    },
    RepoDefault {
        workspace: String,
        edit: DefaultEdit,
    },
    RepoException {
        workspace: String,
        repo: String,
        edit: ExceptionEdit,
    },
}

impl SettingsEdit {
    /// It asks a server, or touches what the workspaces show.
    pub(super) fn is_of_account(&self) -> bool {
        matches!(self, Self::SaveAccount(_) | Self::RemoveAccount(_))
    }

    pub(super) fn level(&self) -> u32 {
        match self {
            Self::Asks(..) | Self::AskAgain(_) | Self::NewMissions(_) | Self::Price { .. } => 1,
            Self::AgentEnvironments(_)
            | Self::RepoDefault {
                edit: DefaultEdit::TrustPart(_),
                ..
            }
            | Self::RepoException {
                edit: ExceptionEdit::TrustPart(_),
                ..
            } => 2,
            _ => 0,
        }
    }

    /// The same for a machine that knows only the whole of a trust.
    fn whole(self, settings: &Settings) -> Self {
        match self {
            Self::RepoDefault { workspace, edit } => Self::RepoDefault {
                edit: edit.whole(settings, &workspace),
                workspace,
            },
            Self::RepoException {
                workspace,
                repo,
                edit,
            } => Self::RepoException {
                edit: edit.whole(settings, &workspace, &repo),
                workspace,
                repo,
            },
            edit => edit,
        }
    }
}

impl Scope {
    pub fn read_settings(&self, cx: &App, repo: Option<String>) -> Task<Result<SettingsPage>> {
        self.query(cx, Call::ReadSettings { repo }, |reply| match reply {
            Reply::SettingsPage(page) => Ok(*page),
            _ => Err(invalid()),
        })
    }

    pub fn edit_settings(&self, cx: &App, edit: SettingsEdit) -> Task<Result<Option<Account>>> {
        let older = matches!(self.connection(), Ok(Some(c)) if c.version.level < edit.level());
        let edit = match crate::settings::Settings::in_scope(cx, self.id()) {
            Some(settings) if older => edit.whole(settings),
            _ => edit,
        };
        self.edit(cx, Call::EditSettings(edit), |reply| match reply {
            Reply::Written => Ok(None),
            Reply::AccountSaved(account) => Ok(Some(account)),
            _ => Err(invalid()),
        })
    }

    pub fn verify_account(&self, cx: &App, id: String) -> Task<Result<VerifyResult>> {
        self.query(cx, Call::VerifyAccount(id), |reply| match reply {
            Reply::AccountVerified(result) => Ok(result),
            _ => Err(invalid()),
        })
    }
}

pub(super) fn read(core: &AppState, repo: Option<&str>) -> Reply {
    let mut page = SettingsPage {
        settings: api::get_settings(core),
        env: Some(api::env_info(core)),
        ..SettingsPage::default()
    };
    match api::list_accounts(core) {
        Ok(accounts) => page.accounts = accounts,
        Err(error) => page.accounts_error = Some(error.to_string()),
    }
    if let Some(repo) = repo.filter(|_| page.accounts_error.is_none()) {
        let result = api::repo_accounts(core, repo).and_then(|hosts| {
            page.hosts = hosts;
            api::forge_hosts(core, repo)
        });
        match result {
            Ok(forge) => page.forge = Some(forge),
            Err(error) => page.repo_error = Some(error.to_string()),
        }
    }
    Reply::SettingsPage(Box::new(page))
}

pub(super) fn edit(edit: SettingsEdit, cx: &App) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    // The repositories whose merge requests may be read as someone else from now on.
    let read_anew: Vec<_> = match &edit {
        edit if edit.is_of_account() => {
            let repos = Workspace::all(cx).flat_map(|w| w.repos_in(w.local_id()));
            repos.map(|r| r.path.clone()).collect()
        }
        SettingsEdit::ForgeAccount { repo, .. } | SettingsEdit::RepoAccount { repo, .. } => {
            crate::invalidate::checkouts_of(cx, repo)
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    };
    let asks = edit.is_of_account();
    let work = move || {
        match edit {
            SettingsEdit::SaveAccount(input) => {
                return api::sign_in(&core, input).map(Reply::AccountSaved);
            }
            SettingsEdit::RemoveAccount(id) => api::remove_account(&core, &id)?,
            SettingsEdit::RepoAccount { repo, account } => {
                api::set_repo_account(&core, repo, account)?;
            }
            SettingsEdit::ForgeAccount {
                repo,
                host,
                account,
            } => {
                api::set_forge_account(&core, repo, host, account)?;
            }
            SettingsEdit::MrRemote { repo, remote } => {
                api::set_mr_remote(&core, repo, remote)?;
            }
            SettingsEdit::Workers(limit) => limit.save(&core)?,
            SettingsEdit::Asks(row, rule) => drop(asks::set_row(&core, row, rule)?),
            SettingsEdit::AgentEnvironments(open) => secrets::set_open_to_agents(&core, open)?,
            SettingsEdit::AskAgain(allowed) => drop(asks::disallow(&core, &allowed)?),
            SettingsEdit::NewMissions(edit) => edit.save(&core)?,
            SettingsEdit::Price { model, price } => core.edit_usage_pricing(|p| match price {
                Some(price) => _ = p.models.insert(model, price),
                None => _ = p.models.remove(&model),
            })?,
            SettingsEdit::RepoDefault { workspace, edit } => {
                drop(repo_defaults::edit_default(&core, &workspace, edit)?);
            }
            SettingsEdit::RepoException {
                workspace,
                repo,
                edit,
            } => {
                drop(repo_defaults::edit_exception(
                    &core, &workspace, &repo, edit,
                )?);
            }
            SettingsEdit::RemoteRelays(relays) => {
                core.set_block("remote_relays", relays)?;
            }
        }
        Ok(Reply::Written)
    };
    let done = match asks {
        true => blocking::run(cx, work),
        false => blocking::save(cx, work),
    };
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            if result.is_ok() {
                cx.update(|cx| {
                    for repo in read_anew {
                        crate::invalidate::mr_remote(cx, repo);
                    }
                });
            }
            result
        },
    )
}
