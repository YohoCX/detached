use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::secrets::{self, Level, Place, Profiles};
use detached_core::state::AppState;
use gpui::{App, Entity};
use serde::{Deserialize, Serialize};

use crate::calls::Scope;
use crate::resource::{self, On, Policy, Resource};

/// A `new` environment replaces none of its name; of one that `was` there, a variable added since stays.
#[derive(Clone, Serialize, Deserialize)]
pub enum EnvEdit {
    SaveProfile {
        profile: String,
        vars: Vec<(String, String)>,
        #[serde(default)]
        new: bool,
        #[serde(default)]
        was: Option<Vec<String>>,
    },
    RemoveProfile(String),
    /// Of 0.11.3 alone, which had one for a repository in all workspaces and one for a checkout.
    SaveOverride {
        checkout: String,
        scope: OldScope,
        profile: String,
        vars: Vec<(String, String)>,
    },
    /// Shared by the workspace's repositories; without variables it goes.
    SaveShared {
        workspace: String,
        profile: String,
        vars: Vec<(String, String)>,
        #[serde(default)]
        new: bool,
        #[serde(default)]
        was: Option<Vec<String>>,
    },
    /// Of one repository alone; without variables it goes.
    SaveOwn {
        workspace: String,
        repo: String,
        profile: String,
        vars: Vec<(String, String)>,
        #[serde(default)]
        new: bool,
        #[serde(default)]
        was: Option<Vec<String>>,
    },
    /// Forgets one address a secret was allowed to go to.
    RemoveSecretHost(detached_core::plugins::host::SecretHost),
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum OldScope {
    Repository,
    Worktree,
}

impl EnvEdit {
    /// `was` are the names it had when the person began; None makes a new one.
    pub fn save(
        place: Place,
        profile: String,
        vars: Vec<(String, String)>,
        was: Option<Vec<String>>,
    ) -> Self {
        let new = was.is_none();
        match place {
            Place::Everywhere => Self::SaveProfile {
                profile,
                vars,
                new,
                was,
            },
            Place::Workspace(workspace) => Self::SaveShared {
                workspace,
                profile,
                vars,
                new,
                was,
            },
            Place::Repository(workspace, repo) => Self::SaveOwn {
                workspace,
                repo,
                profile,
                vars,
                new,
                was,
            },
        }
    }

    pub fn remove(place: Place, profile: String) -> Self {
        match place {
            Place::Everywhere => Self::RemoveProfile(profile),
            place => Self::save(place, profile, vec![], Some(vec![])),
        }
    }
}

pub(crate) fn edit(core: &AppState, workspace: &str, edit: EnvEdit) -> Result<()> {
    let (place, profile, vars, new, was) = match edit {
        EnvEdit::RemoveSecretHost(host) => {
            return detached_core::plugins::host::remove_secret_host(core, &host);
        }
        EnvEdit::RemoveProfile(profile) => {
            return secrets::remove(core, &Place::Everywhere, &profile);
        }
        EnvEdit::SaveProfile {
            profile,
            vars,
            new,
            was,
        } => (Place::Everywhere, profile, vars, new, was),
        EnvEdit::SaveOverride {
            scope: OldScope::Worktree,
            ..
        } => {
            let says =
                "A checkout has no environments of its own any more. Set them for its repository.";
            return Err(Error::Other(says.into()));
        }
        EnvEdit::SaveOverride {
            checkout,
            profile,
            vars,
            ..
        } => {
            let place = Place::repository(&core.get_settings(), workspace, checkout.as_ref())?;
            (place, profile, vars, false, None)
        }
        EnvEdit::SaveShared {
            workspace,
            profile,
            vars,
            new,
            was,
        } => (Place::Workspace(workspace), profile, vars, new, was),
        EnvEdit::SaveOwn {
            workspace,
            repo,
            profile,
            vars,
            new,
            was,
        } => {
            let place = Place::repository(&core.get_settings(), &workspace, repo.as_ref())?;
            (place, profile, vars, new, was)
        }
    };
    match was {
        _ if vars.is_empty() && !new && place != Place::Everywhere => {
            secrets::remove(core, &place, &profile)
        }
        Some(was) => secrets::save_over(core, &place, &profile, &vars, &was),
        None => secrets::save_in(core, &place, &profile, &vars, new),
    }
}

/// The names `checkout` has over those of everywhere: its repository's, then those of the plugin
/// that made it.
pub(crate) fn overrides(core: &AppState, workspace: &str, checkout: &str) -> Result<[Profiles; 2]> {
    let mut found = [Profiles::new(), Profiles::new()];
    for (profile, vars) in secrets::listed(core, (workspace, checkout))? {
        for (name, level) in vars {
            let at = match level {
                Level::Everywhere => continue,
                Level::Workspace | Level::Repository => 0,
                Level::Checkout => 1,
            };
            found[at].entry(profile.clone()).or_default().push(name);
        }
    }
    Ok(found)
}

pub fn overrides_in(cx: &mut App, scope: Scope, checkout: &str) -> Entity<Resource<[Profiles; 2]>> {
    let checkout = checkout.to_owned();
    resource::named_for_view(
        cx,
        scope,
        format!("env-overrides:{checkout}"),
        Policy {
            fresh_for: Some(Duration::from_secs(30)),
            poll: None,
        },
        vec![On::Environments],
        move |scope, cx| scope.env_overrides(cx, checkout.clone()),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use detached_core::accounts::store::{MemoryStore, TokenStore};
    use detached_core::git::testutil::Sandbox;
    use gpui::TestAppContext;

    use super::*;
    use crate::remote::{LinkState, Remote};
    use crate::settings::Settings;

    const VALUE: &str = "fixture-secret-809";

    #[derive(Default)]
    struct Keyring {
        locked: AtomicBool,
        store: MemoryStore,
    }

    impl TokenStore for Keyring {
        fn get(&self, id: &str) -> Result<Option<String>> {
            if self.locked.load(Ordering::Relaxed) {
                return Err(Error::Other(format!("backend details with {VALUE}")));
            }
            self.store.get(id)
        }

        fn set(&self, id: &str, token: &str) -> Result<()> {
            self.store.set(id, token)
        }

        fn delete(&self, id: &str) -> Result<()> {
            self.store.delete(id)
        }
    }

    #[gpui::test]
    fn env_edits_and_override_reads_resolve_on_the_host(cx: &mut TestAppContext) {
        let _client = crate::boot(cx);
        let host = cx.new_app();
        let mut sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let tree = sb.path("linked");
        let tree_path = tree.display().to_string();
        let repo_path = repo.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "side", &tree_path]);
        let (workspace, _) =
            detached_core::api::add_folder_in(&sb.state, None, repo_path.clone()).unwrap();
        let keyring = Arc::new(Keyring::default());
        sb.state.tokens = keyring.clone();
        let Sandbox { dir: _host, state } = sb;
        let core = Arc::new(state);
        host.update(|cx| crate::init(core.clone(), cx));
        let remote = host
            .read(|server| cx.update(|cx| Remote::loopback("home".into(), workspace, server, cx)));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let executor = cx.foreground_executor().clone();
        let write = |cx: &mut TestAppContext, edit| {
            executor.block_test(cx.update(|cx| scope.edit_env(cx, edit)))
        };
        let read = |cx: &mut TestAppContext, path: String| {
            executor.block_test(cx.update(|cx| scope.env_overrides(cx, path)))
        };
        let of = scope.id().workspace.clone();
        let save = |vars: &[(&str, &str)], new: bool| {
            let vars = vars.iter().map(|(n, v)| (n.to_string(), v.to_string()));
            let own = Place::Repository(of.clone(), tree_path.clone());
            EnvEdit::save(own, "dev".into(), vars.collect(), (!new).then(Vec::new))
        };

        write(
            cx,
            EnvEdit::SaveProfile {
                profile: "dev".into(),
                vars: vec![("TOKEN".into(), VALUE.into())],
                new: true,
                was: None,
            },
        )
        .unwrap();
        crate::wait_until(cx, |cx| {
            Settings::in_scope(cx, scope.id())
                .and_then(|s| s.block::<Profiles>(secrets::BLOCK))
                .is_some_and(|p| p.get("dev").is_some_and(|names| names == &["TOKEN"]))
        });
        write(cx, save(&[("API", "repo"), ("PORT", "9100")], true)).unwrap();
        let again = write(cx, save(&[("API", "other")], true)).unwrap_err();
        assert_eq!(again.to_string(), "dev is there already.");

        let names = read(cx, tree_path.clone()).unwrap();
        assert_eq!(names[0]["dev"], ["API", "PORT"]);
        assert!(names[1].is_empty());
        assert_eq!(read(cx, repo_path).unwrap(), names);
        assert_eq!(
            secrets::values_for(&core, "dev", (&*scope.id().workspace, &tree)).unwrap(),
            [
                ("API".into(), "repo".into()),
                ("PORT".into(), "9100".into()),
                ("TOKEN".into(), VALUE.into()),
            ]
        );
        cx.read(|cx| {
            assert!(secrets::profiles(crate::core(cx)).is_empty());
            let settings =
                serde_json::to_string(Settings::in_scope(cx, scope.id()).unwrap()).unwrap();
            assert!(!settings.contains(VALUE));
        });

        keyring.locked.store(true, Ordering::Relaxed);
        for error in [
            read(cx, tree_path.clone()).unwrap_err(),
            write(cx, save(&[("PORT", "9200")], false)).unwrap_err(),
            write(cx, EnvEdit::RemoveProfile("dev".into())).unwrap_err(),
        ] {
            let error = error.to_string();
            assert!(error.contains("unlocked"));
            assert!(!error.contains(VALUE));
        }
        keyring.locked.store(false, Ordering::Relaxed);
        assert_eq!(
            secrets::values_for(&core, "dev", &tree).unwrap()[1].1,
            "9100"
        );
        // As 0.11.3 says it.
        let old = |scope: &str, port: &str| -> EnvEdit {
            serde_json::from_value(serde_json::json!({"SaveOverride": {
                "checkout": tree_path, "scope": scope, "profile": "dev", "vars": [["PORT", port]],
            }}))
            .unwrap()
        };
        write(cx, old("Repository", "9300")).unwrap();
        assert_eq!(read(cx, tree_path.clone()).unwrap()[0]["dev"], ["PORT"]);
        assert!(write(cx, old("Worktree", "1")).is_err());
        write(cx, save(&[], false)).unwrap();
        assert!(read(cx, tree_path).unwrap()[0].is_empty());
        write(cx, EnvEdit::RemoveProfile("dev".into())).unwrap();
        assert!(secrets::profiles(&core).is_empty());
    }

    #[gpui::test]
    fn overrides_reload_after_env_writes_locally_and_on_a_host(cx: &mut TestAppContext) {
        use detached_core::settings::repo_defaults::ExceptionEdit;

        use crate::calls::SettingsEdit;
        use crate::resource::Interest;

        let _client = crate::boot(cx);
        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let tree = sb.path("linked");
        let repo_path = repo.display().to_string();
        let tree_path = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "side", &tree_path]);
        let (workspace, _) =
            detached_core::api::add_folder_in(&sb.state, None, repo_path.clone()).unwrap();
        let Sandbox { dir: _host, state } = sb;
        host.update(|cx| crate::init(Arc::new(state), cx));
        crate::wait_until(&mut host, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("home".into(), workspace.clone(), server, cx))
        });
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let local_scope = Scope::local(workspace.clone());
        let remote_scope = cx.read(|cx| remote.read(cx).scope().clone());
        crate::wait_until(cx, |cx| Settings::in_scope(cx, remote_scope.id()).is_some());
        let local =
            host.update(|cx| Interest::new(overrides_in(cx, local_scope.clone(), &tree_path), cx));
        let mirrored =
            cx.update(|cx| Interest::new(overrides_in(cx, remote_scope.clone(), &tree_path), cx));
        let names = |i: &Interest<[Profiles; 2]>, cx: &App| {
            let r = i.read(cx);
            r.value
                .as_ref()
                .filter(|_| !r.loading())
                .map(|layers| layers[0].clone())
        };
        let expect = |host: &mut TestAppContext, cx: &mut TestAppContext, want: Profiles| {
            crate::wait_on(
                host,
                Duration::from_secs(10),
                |cx| names(&local, cx),
                |got| got.as_ref() == Some(&want),
            );
            crate::wait_on(
                cx,
                Duration::from_secs(10),
                |cx| names(&mirrored, cx),
                |got| got.as_ref() == Some(&want),
            );
        };
        expect(&mut host, cx, Profiles::new());

        let host_exec = host.foreground_executor().clone();
        let client_exec = cx.foreground_executor().clone();
        let repo_env = EnvEdit::save(
            Place::Repository(workspace.clone(), repo_path.clone()),
            "dev".into(),
            vec![("PORT".into(), "9100".into())],
            None,
        );
        host_exec
            .block_test(host.update(|cx| local_scope.edit_env(cx, repo_env)))
            .unwrap();
        expect(&mut host, cx, [("dev".into(), vec!["PORT".into()])].into());

        let ws_env = EnvEdit::save(
            Place::Workspace(workspace.clone()),
            "dev".into(),
            vec![("API".into(), "ws".into())],
            None,
        );
        client_exec
            .block_test(cx.update(|cx| remote_scope.edit_env(cx, ws_env)))
            .unwrap();
        expect(
            &mut host,
            cx,
            [("dev".into(), vec!["API".into(), "PORT".into()])].into(),
        );

        let off = SettingsEdit::RepoException {
            workspace,
            repo: repo_path,
            edit: ExceptionEdit::EnvironmentsOff,
        };
        host_exec
            .block_test(host.update(|cx| local_scope.edit_settings(cx, off)))
            .unwrap();
        expect(&mut host, cx, Profiles::new());
    }
}
