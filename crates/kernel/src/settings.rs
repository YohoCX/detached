//! A read-only snapshot of core's settings for the main thread. A `blocking::run` that returns
//! after core's revision moved reloads it on a worker.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Deref;
use std::rc::Rc;

use detached_core::{api, settings};
use futures::StreamExt;
use gpui::{App, AppContext, AsyncApp, Context, Entity, Global, Subscription};
use serde::de::DeserializeOwned;

use crate::activity::{Activity, Level, Notice};
use crate::blocking;
use crate::calls::{Machine, ScopeId};
use crate::resource::{self, Input, On};
use crate::workspace::Workspace;

fn extension_changes(before: &settings::Settings, after: &settings::Settings) -> BTreeSet<On> {
    let mut changes = BTreeSet::new();
    if before.other.get(detached_core::plugins::BLOCK)
        != after.other.get(detached_core::plugins::BLOCK)
    {
        changes.insert(On::Plugins);
    }
    if before.other.get(detached_core::jira::BLOCK) != after.other.get(detached_core::jira::BLOCK) {
        changes.insert(On::Jira);
    }
    let key = detached_core::skills::BLOCK;
    let shared = settings::repo_defaults::BLOCK;
    let shared_changed = before.other.get(shared) != after.other.get(shared);
    if before.block::<detached_core::skills::Config>(key)
        != after.block::<detached_core::skills::Config>(key)
        || shared_changed
    {
        changes.insert(On::Skills);
    }
    if before.other.get(detached_core::secrets::BLOCK)
        != after.other.get(detached_core::secrets::BLOCK)
        || shared_changed
    {
        changes.insert(On::Environments);
    }
    changes
}

pub struct Settings {
    value: settings::Settings,
    /// Core's revision when `value` was read; None before the first load.
    revision: Option<u64>,
    /// The blocks of the file that could not be read, as they were told of.
    invalid: Vec<String>,
    extra_invalid: HashSet<String>,
    loading: bool,
    reloading: usize,
    host_boot: Option<String>,
}

struct Snapshot(Entity<Settings>);

impl Global for Snapshot {}

#[derive(Default)]
struct HostSettings(HashMap<String, Entity<Settings>>);

impl Global for HostSettings {}

impl Deref for Settings {
    type Target = settings::Settings;

    fn deref(&self) -> &settings::Settings {
        &self.value
    }
}

impl Settings {
    pub fn global(cx: &App) -> Entity<Settings> {
        cx.global::<Snapshot>().0.clone()
    }

    pub fn entity_in(cx: &App, scope: &ScopeId) -> Option<Entity<Settings>> {
        match &scope.machine {
            Machine::Local => Some(Self::global(cx)),
            Machine::Host(host) => cx.try_global::<HostSettings>()?.0.get(host).cloned(),
        }
    }

    pub fn in_scope<'a>(cx: &'a App, scope: &ScopeId) -> Option<&'a settings::Settings> {
        match &scope.machine {
            Machine::Local => Some(Self::get(cx)),
            Machine::Host(host) => Some(cx.try_global::<HostSettings>()?.0.get(host)?.read(cx)),
        }
    }

    /// Calls `f` when other settings hold in the window: they were changed, or it shows another
    /// machine now.
    pub fn observe_shown<V: 'static>(
        cx: &mut Context<V>,
        f: impl Fn(&mut V, &mut Context<V>) + 'static,
    ) -> Subscription {
        let shown = |cx: &App| {
            let scope = Workspace::get(cx).scope().id();
            let settings = Self::entity_in(cx, scope);
            (
                scope.machine.clone(),
                settings.and_then(|s| s.read(cx).revision),
            )
        };
        let was = RefCell::new(shown(cx));
        let changed = Rc::new(move |v: &mut V, cx: &mut Context<V>| {
            let now = shown(cx);
            if was.replace(now.clone()) != now {
                f(v, cx);
            }
        });
        let same = changed.clone();
        Subscription::join(
            cx.observe(&Self::global(cx), move |v, _, cx| changed(v, cx)),
            Workspace::observe(cx, move |v, cx| same(v, cx)),
        )
    }

    /// Applies a host snapshot in the order established by its subscription.
    pub fn project(cx: &mut App, machine: &Machine, revision: u64, value: settings::Settings) {
        Self::project_snapshot(cx, machine, None, revision, value);
    }

    pub(crate) fn project_remote(
        cx: &mut App,
        machine: &Machine,
        boot: &str,
        revision: u64,
        value: settings::Settings,
        opening: bool,
    ) {
        Self::project_snapshot(cx, machine, Some((boot, opening)), revision, value);
    }

    pub(crate) fn clear_remote(cx: &mut App, machine: &Machine) {
        if let Machine::Host(host) = machine
            && let Some(entity) = cx.default_global::<HostSettings>().0.remove(host)
        {
            entity.update(cx, |settings, cx| {
                settings.value = Default::default();
                settings.revision = None;
                cx.notify();
            });
        }
    }

    fn project_snapshot(
        cx: &mut App,
        machine: &Machine,
        remote: Option<(&str, bool)>,
        revision: u64,
        value: settings::Settings,
    ) {
        let Machine::Host(host) = machine else {
            return;
        };
        let snapshot = cx.default_global::<HostSettings>().0.get(host).cloned();
        if let Some((boot, opening)) = remote
            && let Some(snapshot) = &snapshot
        {
            let snapshot = snapshot.read(cx);
            if snapshot.host_boot.as_deref() == Some(boot) {
                if snapshot.revision > Some(revision)
                    || (!opening && snapshot.revision == Some(revision))
                {
                    return;
                }
            } else if !opening {
                return;
            }
        }
        let next = Settings {
            value,
            revision: Some(revision),
            invalid: vec![],
            extra_invalid: HashSet::new(),
            loading: false,
            reloading: 0,
            host_boot: remote.map(|(boot, _)| boot.to_owned()),
        };
        if let Some(snapshot) = snapshot {
            let changes = extension_changes(snapshot.read(cx), &next);
            snapshot.update(cx, |s, cx| {
                *s = next;
                cx.notify();
            });
            if !changes.is_empty() {
                resource::input(cx, Input::Machine(machine, &changes));
            }
        } else {
            let snapshot = cx.new(|_| next);
            cx.global_mut::<HostSettings>()
                .0
                .insert(host.clone(), snapshot);
        }
        let machine = machine.clone();
        cx.defer(move |cx| Workspace::redraw(cx, |w| w.scope_id().machine == machine));
    }

    /// Shows an edit that is on its way to the disk of the machine.
    pub(crate) fn show(cx: &mut App, scope: &ScopeId, edit: impl FnOnce(&mut settings::Settings)) {
        if let Some(settings) = Self::entity_in(cx, scope) {
            settings.update(cx, |s, cx| {
                edit(&mut s.value);
                cx.notify();
            });
        }
    }

    pub fn revision(&self) -> Option<u64> {
        self.revision
    }

    pub fn ready(cx: &App) -> bool {
        cx.global::<Snapshot>().0.read(cx).revision.is_some()
    }

    /// Waits until the local settings snapshot has loaded once.
    pub(crate) async fn when_ready(cx: &AsyncApp) {
        let mut wait = cx.update(|cx| {
            if Self::ready(cx) {
                return None;
            }
            let (tx, rx) = futures::channel::mpsc::unbounded();
            let sub = cx.observe(&Self::global(cx), move |_, _| _ = tx.unbounded_send(()));
            Some((rx, sub))
        });
        if let Some((ref mut rx, _sub)) = wait {
            while !cx.update(|cx| Self::ready(cx)) {
                if rx.next().await.is_none() {
                    return;
                }
            }
        }
    }

    /// Core's settings as last loaded.
    pub fn get(cx: &App) -> &settings::Settings {
        cx.global::<Snapshot>().0.read(cx)
    }

    /// Warns once while `name` in `settings.json` cannot be read as `T`.
    pub fn check_block<T: DeserializeOwned>(name: &str, cx: &mut App) {
        let Some(snapshot) = cx.try_global::<Snapshot>().map(|s| s.0.clone()) else {
            return;
        };
        let warn = snapshot.update(cx, |s, _| {
            if s.revision.is_none() {
                return false;
            }
            if s.value.invalid::<T>(name) {
                s.extra_invalid.insert(name.into())
            } else {
                s.extra_invalid.remove(name);
                false
            }
        });
        if warn {
            warn_block(name, cx);
        }
    }
}

fn warn_block(name: &str, cx: &mut App) {
    let file = crate::core(cx).config_dir.join("settings.json");
    crate::activity::notify(
        Notice {
            level: Level::Warn,
            title: format!("Could not read \"{name}\" in settings.json"),
            body: Some(
                "Using defaults for this block. Its saved value is kept until the block is edited."
                    .into(),
            ),
            reveal: Some(file),
            ..Notice::default()
        },
        cx,
    );
}

pub(crate) fn init(cx: &mut App) {
    let s = cx.new(|_| Settings {
        value: Default::default(),
        revision: None,
        invalid: vec![],
        extra_invalid: HashSet::new(),
        loading: false,
        reloading: 0,
        host_boot: None,
    });
    cx.set_global(Snapshot(s));
    refresh(cx);
}

/// Reads the snapshot anew, as it shows what was not saved.
pub(crate) fn reload(cx: &mut App) {
    Settings::global(cx).update(cx, |s, _| s.revision = None);
    refresh(cx);
}

/// Re-reads local `settings.json` from disk and reloads the snapshot.
pub fn reload_from_disk(cx: &mut App) {
    let Some(snapshot) = cx.try_global::<Snapshot>().map(|s| s.0.clone()) else {
        return;
    };
    let core = crate::core(cx).clone();
    snapshot.update(cx, |s, cx| {
        s.revision = None;
        s.reloading += 1;
        cx.notify();
    });
    let task = blocking::run(cx, move || core.reload_settings());
    crate::spawn(cx, async move |cx| {
        task.await;
        cx.update(|cx| {
            snapshot.update(cx, |s, _| s.reloading = s.reloading.saturating_sub(1));
            reload(cx);
        });
    })
    .detach();
}

/// Reloads the snapshot when core's revision moved since its last load.
pub(crate) fn refresh(cx: &mut App) {
    let Some(snapshot) = cx.try_global::<Snapshot>().map(|s| s.0.clone()) else {
        return;
    };
    let core = crate::core(cx).clone();
    let s = snapshot.read(cx);
    if s.loading || s.reloading > 0 || s.revision == Some(core.revision()) {
        return;
    }
    snapshot.update(cx, |s, _| s.loading = true);
    // The revision first: a save in between only reloads once more.
    let load = blocking::run(cx, move || {
        let revision = core.revision();
        let value = api::get_settings(&core);
        let issues: Vec<_> = (value.invalid_blocks().into_iter())
            .map(str::to_string)
            .collect();
        (revision, value, issues, core.take_set_aside())
    });
    crate::spawn(cx, async move |cx| {
        let (revision, value, issues, aside) = load.await;
        cx.update(|cx| {
            if snapshot.read(cx).reloading > 0 {
                for problem in aside {
                    Activity::config_problem(&problem, cx);
                }
                snapshot.update(cx, |s, _| s.loading = false);
                return;
            }
            let was = snapshot.read(cx);
            let problem = value
                .file_problem()
                .filter(|p| was.file_problem() != Some(p));
            let new = |name: &&String| !was.invalid.contains(name);
            let new: Vec<_> = issues.iter().filter(new).cloned().collect();
            for problem in aside.iter().chain(problem) {
                Activity::config_problem(problem, cx);
            }
            for name in new {
                warn_block(&name, cx);
            }
            let before = &snapshot.read(cx).mr_remotes;
            let remotes = before
                .keys()
                .filter(|repo| before.get(*repo) != value.mr_remotes.get(*repo))
                .chain(
                    value
                        .mr_remotes
                        .keys()
                        .filter(|repo| !before.contains_key(*repo)),
                )
                .cloned()
                .collect::<Vec<_>>();
            let shared = settings::repo_defaults::BLOCK;
            let checks_changed = snapshot.read(cx).other.get(shared) != value.other.get(shared);
            let changes = extension_changes(snapshot.read(cx), &value);
            let was_broken = crate::session::work::settings_broken_in(snapshot.read(cx));
            let now_broken = crate::session::work::settings_broken_in(&value);
            let work_changed = was_broken != now_broken
                || snapshot.read(cx).other.get(detached_core::adapters::BLOCK)
                    != value.other.get(detached_core::adapters::BLOCK)
                || snapshot
                    .read(cx)
                    .other
                    .get(detached_core::council::marks::BLOCK)
                    != value.other.get(detached_core::council::marks::BLOCK);
            snapshot.update(cx, |s, cx| {
                s.value = value;
                s.revision = Some(revision);
                s.invalid = issues;
                s.loading = false;
                cx.notify();
            });
            if !changes.is_empty() {
                resource::input(cx, Input::Machine(&Machine::Local, &changes));
            }
            if checks_changed {
                crate::invalidate::checks_changed(cx);
            }
            if was_broken && !now_broken {
                crate::session::plan::recover(cx);
            } else if work_changed {
                crate::session::plan::settings_changed(cx);
            }
            let checkouts = |repo: &String| crate::invalidate::checkouts_of(cx, repo);
            let checkouts: BTreeSet<_> = remotes.iter().flat_map(checkouts).collect();
            for repo in checkouts {
                crate::invalidate::mr_remote(cx, repo);
            }
            refresh(cx);
        })
    })
    .detach();
}

/// Whether the snapshot holds what core holds now.
#[cfg(test)]
pub(crate) fn loaded(cx: &App) -> bool {
    let s = Settings::global(cx).read(cx);
    s.revision == Some(crate::core(cx).revision())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use detached_core::state::AppState;
    use gpui::TestAppContext;

    use super::*;
    use crate::calls::SettingsEdit;
    use crate::remote::{LinkState, Remote};
    use crate::wait_until;

    /// Runs `write` on a worker as a view would, and waits for the snapshot to reload.
    fn write(cx: &mut TestAppContext, write: impl FnOnce(&AppState) + Send + 'static) {
        let core = cx.update(|cx| crate::core(cx).clone());
        let task = cx.update(|cx| blocking::run(cx, move || write(&core)));
        cx.foreground_executor().block_test(task);
        wait_until(cx, loaded);
    }

    #[gpui::test]
    fn the_snapshot_follows_each_writer_and_a_removed_account(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        wait_until(cx, loaded);
        fn named(s: &AppState, name: &str) -> String {
            let ws = api::get_settings(s).workspaces;
            ws.into_iter().find(|w| w.name == name).unwrap().id
        }
        let writers: [fn(&AppState); 12] = [
            |s| drop(api::add_folder(s, None, "/a".into()).unwrap()),
            |s| drop(api::save_workspace(s, "Home".into(), None).unwrap()),
            |s| drop(api::exclude_repo(s, named(s, "Default"), "/a/b".into()).unwrap()),
            |s| drop(api::include_repo(s, named(s, "Default"), "/a/b".into()).unwrap()),
            |s| drop(api::remove_folder(s, named(s, "Default"), "/a".into()).unwrap()),
            |s| api::remove_workspace(s, named(s, "Home")).unwrap(),
            |s| drop(api::set_repo_account(s, "/r".into(), Some("a1".into())).unwrap()),
            |s| {
                drop(api::set_forge_account(s, "/r".into(), "h".into(), Some("a1".into())).unwrap())
            },
            |s| drop(api::set_mr_remote(s, "/r".into(), Some("origin".into())).unwrap()),
            |s| drop(api::set_git_path(s, Some("/x/git".into())).unwrap()),
            |s| drop(s.set_block("mine", 1).unwrap()),
            |s| api::remove_account(s, "a1").unwrap(),
        ];
        for w in writers {
            let before = cx.read(|cx| Settings::get(cx).clone());
            write(cx, w);
            cx.read(|cx| {
                let now = Settings::get(cx);
                assert_ne!(*now, before);
                assert_eq!(*now, crate::core(cx).get_settings());
            });
        }
        cx.read(|cx| {
            let s = Settings::get(cx);
            assert!(s.repo_accounts.is_empty() && s.forge_accounts.is_empty());
        });
    }

    #[gpui::test]
    fn equal_settings_revisions_are_independent_on_each_machine(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let [home, office] = ["home", "office"].map(|host| ScopeId {
            machine: Machine::Host(host.into()),
            workspace: "same".into(),
        });
        let (first, other) = cx.update(|cx| {
            for (scope, path) in [(&home, "/home/git"), (&office, "/office/git")] {
                Settings::project(
                    cx,
                    &scope.machine,
                    1,
                    settings::Settings {
                        git_path: Some(path.into()),
                        ..Default::default()
                    },
                );
            }
            (
                Settings::entity_in(cx, &home).unwrap(),
                Settings::entity_in(cx, &office).unwrap(),
            )
        });
        write(cx, |state| {
            api::set_git_path(state, Some("/local/git".into())).unwrap();
        });
        cx.update(|cx| {
            Settings::project(
                cx,
                &home.machine,
                2,
                settings::Settings {
                    git_path: Some("/home/new-git".into()),
                    ..Default::default()
                },
            );
            assert_eq!(Settings::entity_in(cx, &home), Some(first.clone()));
            assert_eq!(first.read(cx).revision(), Some(2));
            assert_eq!(other.read(cx).revision(), Some(1));
            assert_eq!(
                Settings::in_scope(cx, &home).unwrap().git_path.as_deref(),
                Some("/home/new-git")
            );
            assert_eq!(
                Settings::in_scope(cx, &office).unwrap().git_path.as_deref(),
                Some("/office/git")
            );
            assert_eq!(Settings::get(cx).git_path.as_deref(), Some("/local/git"));
        });
    }

    #[gpui::test]
    fn host_account_and_git_edits_revise_only_the_serving_settings(cx: &mut TestAppContext) {
        use detached_core::git::pull::auto_fetch_seconds;
        use detached_core::said::Denied;
        use detached_core::types::{AccountInput, Provider, VerifyResult};

        const MISSING_GIT: &str = "/no/such/git";

        let _client = crate::boot(cx);
        let host = cx.new_app();
        let sandbox = Sandbox::new();
        sandbox.git(sandbox.dir.path(), &["init", "-q", "repo"]);
        let repo = sandbox.path("repo");
        sandbox.commit(&repo, "README.md", "host\n", "initial");
        sandbox.git(
            &repo,
            &["remote", "add", "origin", "https://github.com/a/b"],
        );
        api::add_folder(
            &sandbox.state,
            None,
            sandbox.dir.path().display().to_string(),
        )
        .unwrap();
        let repo = repo.display().to_string();
        let workspace = sandbox.state.get_settings().workspaces[0].id.clone();
        let Sandbox { dir: _host, state } = sandbox;
        let core = Arc::new(state);
        host.update(|cx| crate::init(core.clone(), cx));
        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("home".into(), workspace.clone(), server, cx))
        });
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let local_revision = cx.read(|cx| Settings::global(cx).read(cx).revision());
        let before = core.revision();
        let foreground = cx.foreground_executor().clone();
        let edit = |cx: &mut TestAppContext, edit| {
            let task = cx.update(|cx| scope.edit_settings(cx, edit));
            foreground.block_test(task).unwrap()
        };
        let account = edit(
            cx,
            SettingsEdit::SaveAccount(AccountInput {
                id: None,
                provider: Provider::Github,
                base_url: "https://github.com".into(),
                username: "user".into(),
                label: "Home".into(),
                token: None,
            }),
        )
        .unwrap();
        wait_until(cx, |cx| {
            Settings::entity_in(cx, scope.id())
                .is_some_and(|s| s.read(cx).revision() == Some(before + 1))
        });
        let verify = cx.update(|cx| scope.verify_account(cx, account.id.clone()));
        assert!(matches!(
            foreground.block_test(verify).unwrap(),
            VerifyResult::Failed {
                error: Denied::NoToken(_),
                ..
            }
        ));

        for change in [
            SettingsEdit::RepoAccount {
                repo: repo.clone(),
                account: Some(account.id.clone()),
            },
            SettingsEdit::ForgeAccount {
                repo: repo.clone(),
                host: "github.com".into(),
                account: Some(account.id.clone()),
            },
            SettingsEdit::MrRemote {
                repo: repo.clone(),
                remote: Some("origin".into()),
            },
        ] {
            assert!(edit(cx, change).is_none());
        }
        let page = cx.update(|cx| scope.read_settings(cx, Some(repo.clone())));
        let page = foreground.block_test(page).unwrap();
        assert_eq!(page.accounts.as_slice(), std::slice::from_ref(&account));
        assert_eq!(page.hosts[0].account_id.as_ref(), Some(&account.id));
        let forge = page.forge.unwrap();
        assert_eq!(forge.mr_remote.as_deref(), Some("origin"));
        assert_eq!(forge.hosts[0].account_id.as_ref(), Some(&account.id));

        let on_host = |write: fn(&AppState)| {
            let core = core.clone();
            foreground.block_test(host.read(|cx| blocking::run(cx, move || write(&core))));
        };
        on_host(|core| {
            drop(
                core.set_block("git", serde_json::json!({"autoFetchSeconds": 0}))
                    .unwrap(),
            )
        });
        wait_until(cx, |cx| {
            Settings::in_scope(cx, scope.id()).is_some_and(|s| auto_fetch_seconds(s) == 0)
        });
        edit(cx, SettingsEdit::RemoveAccount(account.id));
        wait_until(cx, |cx| {
            Settings::in_scope(cx, scope.id())
                .is_some_and(|s| s.repo_accounts.is_empty() && s.forge_accounts.is_empty())
        });

        on_host(|core| drop(api::set_git_path(core, Some(MISSING_GIT.into())).unwrap()));
        wait_until(cx, |cx| {
            Settings::in_scope(cx, scope.id())
                .is_some_and(|s| s.git_path.as_deref() == Some(MISSING_GIT))
        });
        let page = cx.update(|cx| scope.read_settings(cx, None));
        assert_eq!(
            foreground.block_test(page).unwrap().env.unwrap().git_path,
            MISSING_GIT
        );
        cx.read(|cx| {
            assert_eq!(Settings::global(cx).read(cx).revision(), local_revision);
            assert_eq!(auto_fetch_seconds(Settings::get(cx)), 300);
            assert!(Settings::get(cx).git_path.is_none());
            assert!(api::list_accounts(crate::core(cx)).unwrap().is_empty());
        });
    }

    #[gpui::test]
    fn what_breaks_while_the_app_runs_is_told_of_once(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let file = cx.read(|cx| crate::core(cx).config_dir.join("settings.json"));
        write(cx, |s| drop(s.set_block("mine", 9).unwrap()));
        for (text, title) in [
            (
                "{broken",
                "settings.json could not be read and was moved aside",
            ),
            (
                r#"{"appearance": 7}"#,
                "Could not read \"appearance\" in settings.json",
            ),
        ] {
            std::fs::write(&file, text).unwrap();
            for n in 0..3 {
                write(cx, move |s| drop(s.set_block("mine", n).unwrap()));
            }
            cx.read(|cx| {
                let told = &Activity::global(cx).read(cx).notices;
                let times = told.iter().filter(|n| n.title == title).count();
                assert_eq!(times, 1, "{title}");
            });
        }
    }

    #[gpui::test]
    fn a_failed_save_leaves_the_snapshot_as_it_was(cx: &mut TestAppContext) {
        let Sandbox { dir: _dir, state } = Sandbox::new();
        std::fs::write(&state.config_dir, "").unwrap();
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| loaded(cx) && !crate::invalidate::rescanning(cx));
        let core = cx.update(|cx| crate::core(cx).clone());
        let task =
            cx.update(|cx| blocking::run(cx, move || api::set_mr_remote(&core, "/r".into(), None)));
        assert!(cx.foreground_executor().block_test(task).is_err());
        cx.read(|cx| {
            let s = Settings::global(cx).read(cx);
            assert_eq!((s.revision, s.loading), (Some(0), false));
            assert_eq!(s.value, settings::Settings::default());
        });
    }

    #[test]
    fn extension_changes_emits_plugins_only_when_plugins_block_changes() {
        let with_plugins = |v: serde_json::Value| {
            let mut s = settings::Settings::default();
            s.other.insert(detached_core::plugins::BLOCK.into(), v);
            s
        };
        let a = with_plugins(serde_json::json!({"items": [{"id": "a"}]}));
        let mut b = a.clone();
        b.git_path = Some("/usr/bin/git".into());
        assert!(!extension_changes(&a, &b).contains(&On::Plugins));

        let c = with_plugins(serde_json::json!({"items": [{"id": "a"}, {"id": "b"}]}));
        assert!(extension_changes(&a, &c).contains(&On::Plugins));
        assert!(extension_changes(&settings::Settings::default(), &a).contains(&On::Plugins));
        assert!(extension_changes(&a, &settings::Settings::default()).contains(&On::Plugins));
    }

    #[test]
    fn extension_changes_emits_jira_when_jira_block_changes() {
        let with_jira = |v: serde_json::Value| {
            let mut s = settings::Settings::default();
            s.other.insert(detached_core::jira::BLOCK.into(), v);
            s
        };
        let a = with_jira(serde_json::json!({"accounts": [{"id": "j1"}]}));
        let mut b = a.clone();
        b.git_path = Some("/usr/bin/git".into());
        assert!(!extension_changes(&a, &b).contains(&On::Jira));

        let c = with_jira(serde_json::json!({"accounts": []}));
        assert!(extension_changes(&a, &c).contains(&On::Jira));
        assert!(extension_changes(&settings::Settings::default(), &a).contains(&On::Jira));
        assert!(extension_changes(&a, &settings::Settings::default()).contains(&On::Jira));
    }
}
