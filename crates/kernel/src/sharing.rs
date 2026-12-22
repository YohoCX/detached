use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::council::marks::{self, Mark};
use detached_core::error::{Error, Result};
use detached_core::git::remotes;
use detached_core::state::AppState;
use detached_core::store::{self, Item, Kind, RepoStore, Scope as StoreScope};
use gpui::{App, Entity};
use serde::{Deserialize, Serialize};

use crate::calls::Scope;
use crate::resource::{self, On, Policy, Resource};

#[derive(Serialize, Deserialize)]
pub struct Sharing {
    pub local: String,
    pub remotes: Vec<String>,
    pub defaults: BTreeMap<Kind, StoreScope>,
    pub items: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
pub enum SharingEdit {
    Repo {
        repo: String,
        edit: RepoEdit,
    },
    Trust {
        target: TrustTarget,
        edit: TrustEdit,
    },
    RemoveBranch {
        repo: String,
        branch: String,
    },
    AddIdentity(String),
    RemoveIdentity(String),
    Limits {
        cap: Option<usize>,
        stall: u64,
        tool: u64,
    },
    Revoke(String),
}

#[derive(Serialize, Deserialize)]
pub enum RepoEdit {
    Default(Kind, StoreScope),
    Accept(Item),
    Move(Item),
}

#[derive(Clone, Serialize, Deserialize)]
pub enum TrustTarget {
    Repo(String),
    Workspace(String),
}

#[derive(Serialize, Deserialize)]
pub enum TrustEdit {
    Trusted(bool),
    Remote(Option<String>),
    Forks(bool),
}

impl SharingEdit {
    pub(crate) fn repo(&self) -> Option<&str> {
        match self {
            Self::Repo { repo, .. } => Some(repo),
            _ => None,
        }
    }
}

pub fn get(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<Sharing>> {
    let repo = repo.to_owned();
    resource::named_for_view(
        cx,
        scope,
        format!("sharing:{repo}"),
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: None,
        },
        vec![On::Status(repo.clone())],
        move |scope, cx| scope.read_sharing(cx, repo.clone()),
    )
}

pub(crate) fn read(core: &AppState, repo: &str) -> Result<Sharing> {
    let store = RepoStore::open(core, repo.as_ref())?;
    let mut items = vec![];
    for kind in Kind::ALL {
        items.extend(store.list(core, kind)?);
    }
    let mut remotes: Vec<_> = remotes::remotes(&core.env(), repo.as_ref())?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    remotes.sort_unstable();
    remotes.dedup();
    Ok(Sharing {
        local: store.local.display().to_string(),
        remotes,
        defaults: store.defaults()?,
        items,
    })
}

pub(crate) fn edit(core: &AppState, edit: SharingEdit) -> Result<()> {
    match edit {
        SharingEdit::Repo { repo, edit } => {
            let store = RepoStore::open(core, repo.as_ref())?;
            match edit {
                RepoEdit::Default(kind, scope) => store.set_default(core, kind, scope),
                RepoEdit::Accept(item) => store.accept(core, &item),
                RepoEdit::Move(item) => store.move_item(core, &item),
            }
        }
        SharingEdit::Trust { target, edit } => marks::change(core, |council| {
            let (name, marks) = match target {
                TrustTarget::Repo(name) => (name, &mut council.repos),
                TrustTarget::Workspace(name) => (name, &mut council.workspaces),
            };
            match (edit, marks.iter().position(|mark| mark.name == name)) {
                (TrustEdit::Trusted(true), None) => marks.push(Mark {
                    name,
                    ..Mark::default()
                }),
                (TrustEdit::Trusted(false), Some(i)) => _ = marks.remove(i),
                (TrustEdit::Remote(remote), Some(i)) => marks[i].remote = remote,
                (TrustEdit::Forks(forks), Some(i)) => marks[i].forks = forks,
                _ => {}
            }
        }),
        SharingEdit::RemoveBranch { repo, branch } => marks::change(core, |p| {
            p.branches.retain(|b| b.repo != repo || b.branch != branch)
        }),
        SharingEdit::AddIdentity(email) => {
            if !email
                .split_once('@')
                .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'))
                || email.chars().any(char::is_whitespace)
            {
                return Err(Error::Other("Enter a commit email address.".into()));
            }
            marks::change(core, |p| {
                if !p.identities.contains(&email) {
                    p.identities.push(email);
                }
            })
        }
        SharingEdit::RemoveIdentity(email) => {
            marks::change(core, |p| p.identities.retain(|e| *e != email))
        }
        SharingEdit::Limits { cap, stall, tool } => {
            marks::change(core, |p| (p.cap, p.stall, p.tool) = (cap, stall, tool))
        }
        SharingEdit::Revoke(path) => store::revoke(core, &path),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;

    use super::*;
    use crate::remote::{LinkState, Remote};
    use crate::settings::Settings;

    #[gpui::test]
    fn sharing_edits_use_the_host_store_and_recheck_the_item(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let host = cx.new_app();
        let sb = Sandbox::new();
        let main = sb.clone_pair("repo");
        let tree = sb.path("linked");
        let repo = tree.display().to_string();
        sb.git(&main, &["worktree", "add", "-qb", "side", &repo]);
        let (workspace, _) =
            detached_core::api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
        let store = RepoStore::open(&sb.state, &tree).unwrap();
        let item = store
            .path(&sb.state, Kind::Roles, StoreScope::Shared, "review.md")
            .unwrap();
        std::fs::create_dir_all(item.parent().unwrap()).unwrap();
        std::fs::write(&item, "review").unwrap();
        let Sandbox { dir: _host, state } = sb;
        let core = Arc::new(state);
        host.update(|cx| crate::init(core.clone(), cx));
        let remote = host
            .read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let executor = cx.foreground_executor().clone();
        let write = |cx: &mut TestAppContext, edit| {
            executor.block_test(cx.update(|cx| scope.edit_sharing(cx, edit)))
        };
        let edit_repo = |cx: &mut TestAppContext, edit| {
            write(
                cx,
                SharingEdit::Repo {
                    repo: repo.clone(),
                    edit,
                },
            )
        };
        let read = |cx: &mut TestAppContext| {
            executor
                .block_test(cx.update(|cx| scope.read_sharing(cx, repo.clone())))
                .unwrap()
        };
        let data = read(cx);
        assert_eq!(data.local, store.local.display().to_string());
        assert_eq!(data.remotes, ["origin"]);
        assert!(!data.items[0].trusted);
        std::fs::write(&item, "new review").unwrap();
        let err = edit_repo(cx, RepoEdit::Accept(data.items[0].clone())).unwrap_err();
        assert!(err.to_string().contains("Item changed"));

        let current = read(cx).items.remove(0);
        edit_repo(cx, RepoEdit::Accept(current)).unwrap();
        let accepted = read(cx).items.remove(0);
        assert!(accepted.trusted);
        edit_repo(cx, RepoEdit::Move(accepted)).unwrap();
        let local = read(cx).items.remove(0);
        assert_eq!(local.scope, StoreScope::Local);
        assert!(!item.exists());
        edit_repo(cx, RepoEdit::Default(Kind::Roles, StoreScope::Shared)).unwrap();
        let main_store = RepoStore::open(&core, &main).unwrap();
        assert_eq!(
            main_store.defaults().unwrap()[&Kind::Roles],
            StoreScope::Shared
        );
        write(cx, SharingEdit::Revoke(local.path.display().to_string())).unwrap();
        assert!(!read(cx).items[0].trusted);

        write(cx, SharingEdit::AddIdentity("host@example.com".into())).unwrap();
        write(
            cx,
            SharingEdit::Trust {
                target: TrustTarget::Repo(repo.clone()),
                edit: TrustEdit::Trusted(true),
            },
        )
        .unwrap();
        crate::wait_until(cx, |cx| {
            Settings::in_scope(cx, scope.id())
                .and_then(|s| s.block::<marks::Council>(marks::BLOCK))
                .is_some_and(|p| {
                    p.identities == ["host@example.com"] && p.repos.iter().any(|m| m.name == repo)
                })
        });
        cx.read(|cx| assert!(marks::load(crate::core(cx)).identities.is_empty()));
    }
}
