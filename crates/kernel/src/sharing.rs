use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::council::marks;
use detached_core::error::Result;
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<store::Fault>,
}

#[derive(Serialize, Deserialize)]
pub enum SharingEdit {
    Repo { repo: String, edit: RepoEdit },
    RemoveBranch { repo: String, branch: String },
    Revoke(String),
}

#[derive(Serialize, Deserialize)]
pub enum RepoEdit {
    Default(Kind, StoreScope),
    Accept(Item),
    Move(Item),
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
        vec![
            On::Status(repo.clone()),
            On::ProcessDefinitions(repo.clone()),
        ],
        move |scope, cx| scope.read_sharing(cx, repo.clone()),
    )
}

pub(crate) fn read(core: &AppState, repo: &str) -> Result<Sharing> {
    let store = RepoStore::open(core, repo.as_ref())?;
    let (mut items, mut faults) = (vec![], vec![]);
    for kind in Kind::ALL {
        let (found, broken) = store.list_all(core, kind);
        items.extend(found);
        faults.extend(broken);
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
        faults,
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
        SharingEdit::RemoveBranch { repo, branch } => marks::change(core, |p| {
            p.branches.retain(|b| b.repo != repo || b.branch != branch)
        }),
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
    }
}
