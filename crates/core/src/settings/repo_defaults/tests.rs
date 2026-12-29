use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::git::testutil::Sandbox;
use crate::processes;
use crate::secrets::{self, Place};
use crate::settings::kept;

const FILE: &str = "settings.json";

fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    (pairs.iter())
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect()
}

fn name(path: &Path) -> String {
    path.display().to_string()
}

/// Repositories that no workspace has yet: what is set for them now is kept as earlier versions did.
fn repos(sb: &Sandbox, count: usize) -> Vec<PathBuf> {
    (0..count)
        .map(|n| {
            let repo = sb.path(&format!("work/r{n:02}"));
            sb.git(sb.dir.path(), &["init", "-q", &name(&repo)]);
            repo
        })
        .collect()
}

/// The workspace `Work` with all of them.
fn open(sb: &Sandbox) -> String {
    let ws = sb.state.save_workspace("Work".into(), None).unwrap();
    let folder = name(&sb.path("work"));
    sb.state.add_folder(Some(ws.clone()), folder).unwrap();
    ws
}

fn check(command: &str) -> Definition {
    Definition {
        name: gate::NAME.into(),
        command: command.into(),
        agents: Agents::Start,
        ..Definition::default()
    }
}

fn commit_check(sb: &Sandbox, repo: &Path, command: &str, accept: bool) {
    let file = repo.join(".detached/processes/check.toml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, format!("command = \"{command}\"\n")).unwrap();
    if accept {
        let store = RepoStore::open(&sb.state, repo).unwrap();
        let item = store.item(&sb.state, Kind::Processes, Scope::Shared, gate::FILE);
        store.accept(&sb.state, &item.unwrap()).unwrap();
    }
}

fn fetches(s: &Settings, path: &str) -> bool {
    match effective_at(s, Path::new(path)) {
        Some(own) => own.fetch.value,
        None => (pull::own(s).get(path).copied()).unwrap_or(pull::auto_fetch_seconds(s) > 0),
    }
}

/// Repositories that fetch, or do not, unlike the rest, as earlier versions kept them.
fn save_fetch(sb: &Sandbox, path: String, on: Option<bool>) {
    let mut own = pull::own(&sb.state.get_settings());
    match on {
        Some(on) => own.insert(path, on),
        None => own.remove(&path),
    };
    let block = json!({"autoFetchRepos": own});
    sb.state.set_block(pull::BLOCK, block).unwrap();
}

/// What each repository really gets, asked the way the app's work asks.
#[derive(Debug, PartialEq)]
struct InForce {
    fetch: bool,
    goes: Goes,
    check: Option<std::result::Result<Definition, processes::Unusable>>,
    trust: Option<(bool, Option<String>)>,
    skills: skills::Config,
}

fn in_force(sb: &Sandbox, repo: &Path) -> InForce {
    let (s, path) = (sb.state.get_settings(), name(repo));
    InForce {
        fetch: fetches(&s, &path),
        goes: Goes::of(&s, &path),
        check: (processes::entry(&sb.state, repo, gate::NAME).unwrap()).map(|e| e.def),
        trust: trust_for(&sb.state, &marks::load(&sb.state), &path)
            .map(|(mark, _)| (mark.forks, mark.remote)),
        skills: skills_for(&sb.state, None, Some(&path)),
    }
}

fn all(sb: &Sandbox, repos: &[PathBuf]) -> Vec<InForce> {
    repos.iter().map(|r| in_force(sb, r)).collect()
}

fn file(sb: &Sandbox) -> serde_json::Value {
    let bytes = std::fs::read(sb.state.config_dir.join(FILE)).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// Everything earlier versions kept for a repository, the same for each.
fn customize(sb: &Sandbox, repo: &Path) {
    let path = name(repo);
    save_fetch(sb, path.clone(), Some(false));
    Goes::Main.set(&sb.state, path.clone()).unwrap();
    let def = Definition {
        folder: "web".into(),
        profile: Some("dev".into()),
        ..check("make test")
    };
    processes::save(&sb.state, repo, &def).unwrap();
    marks::change(&sb.state, |c| {
        c.repos.push(Mark {
            name: path.clone(),
            remote: Some("upstream".into()),
            forks: true,
            ..Mark::default()
        });
    })
    .unwrap();
    let remote = Some("upstream".into());
    sb.state.set_mr_remote(path.clone(), remote).unwrap();
    let account = Some("work".into());
    sb.state.set_repo_account(path, account).unwrap();
}

#[test]
fn forty_customized_repositories_become_defaults_and_a_few_exceptions() {
    let sb = Sandbox::new();
    let repos = repos(&sb, 40);
    for repo in &repos[..37] {
        customize(&sb, repo);
    }
    // 3 to 5 differ in one thing each, 37 and 38 have nothing of their own, 39 has a committed check.
    let path = |n: usize| name(&repos[n]);
    save_fetch(&sb, path(3), None);
    processes::save(&sb.state, &repos[4], &check("cargo test")).unwrap();
    marks::change(&sb.state, |c| c.repos.retain(|m| m.name != path(5))).unwrap();
    commit_check(&sb, &repos[39], "committed test", true);
    let off = ["user:docs".to_string(), format!("local:{}:deploy", path(7))];
    let skills = skills::Config {
        agents: false,
        disabled: off.into(),
    };
    sb.state.set_block(skills::BLOCK, skills).unwrap();
    let ws = open(&sb);

    let (before, old) = (all(&sb, &repos), file(&sb));
    upgrade(&sb.state).unwrap();
    assert_eq!(all(&sb, &repos), before);

    let s = sb.state.get_settings();
    let shared = Resolver::new(&s, &ws);
    let differ: Vec<_> = (0..40).filter(|n| shared.of(&path(*n)).has_own()).collect();
    assert_eq!(differ, [3, 4, 5, 37, 38, 39]);
    let command = shared.defaults.check.as_ref().map(|c| c.command.as_str());
    assert_eq!(command, Some("make test"));
    let summary = |n| shared.of(&path(n)).summary().unwrap();
    assert_eq!(summary(3), "Fetch on");
    assert_eq!(summary(4), "Check: cargo test");
    assert_eq!(summary(5), "Agents may not work here");

    let backup = sb.state.config_dir.join("settings.json.before-0.11.1");
    let backup: serde_json::Value =
        serde_json::from_slice(&std::fs::read(backup).unwrap()).unwrap();
    assert_eq!(backup, old);
    let now = file(&sb);
    for key in ["mrRemotes", "repoAccounts", "skills", "workspaces"] {
        assert_eq!(now[key], old[key], "{key}");
    }

    upgrade(&sb.state).unwrap();
    assert_eq!(file(&sb), now, "it runs once");

    // The shared values reach who has none of its own, and only them.
    edit_default(&sb.state, &ws, DefaultEdit::Fetch(true)).unwrap();
    edit_default(&sb.state, &ws, DefaultEdit::Check(None)).unwrap();
    let after = all(&sb, &repos);
    assert!(after[0].fetch && after[0].check.is_none());
    assert_eq!(after[4].check, before[4].check);
}

#[test]
fn an_older_app_keeps_the_new_keys() {
    let sb = Sandbox::new();
    let repos = repos(&sb, 2);
    repos.iter().for_each(|r| customize(&sb, r));
    open(&sb);
    upgrade(&sb.state).unwrap();
    let new = file(&sb)[BLOCK].clone();
    // An older build knows this block as any other key.
    marks::change(&sb.state, |c| c.stall = 7).unwrap();
    let older = json!({"autoFetchSeconds": 60});
    sb.state.set_block("git", older).unwrap();
    assert_eq!(file(&sb)[BLOCK], new);
    upgrade(&sb.state).unwrap();
    assert_eq!(file(&sb)[BLOCK], new);
}

#[test]
fn a_cut_upgrade_changes_nothing_and_runs_again() {
    let sb = Sandbox::new();
    let repos = repos(&sb, 3);
    repos[..2].iter().for_each(|r| customize(&sb, r));
    let ws = open(&sb);
    let before = all(&sb, &repos);

    // Cut after the shared values are saved, before the settings say who gets them.
    let backup = sb.state.config_dir.join("settings.json.before-0.11.1");
    std::fs::create_dir(&backup).unwrap();
    upgrade(&sb.state).unwrap_err();
    assert!(!file(&sb).to_string().contains("upgraded"));
    assert_eq!(all(&sb, &repos), before);

    // Cut again before the repositories' stores are cleared.
    std::fs::remove_dir(&backup).unwrap();
    let checks = |repo| stored_checks(&sb.state, repo).unwrap().len();
    upgrade(&sb.state).unwrap();
    processes::save(&sb.state, &repos[2], &check("own")).unwrap();
    let store = RepoStore::open(&sb.state, &repos[0]).unwrap();
    let text = toml::to_string(&before[0].check.clone().unwrap().unwrap()).unwrap();
    let files = [(PathBuf::new(), text.into_bytes())].into();
    store
        .write(&sb.state, Kind::Processes, gate::FILE, &files)
        .unwrap();
    let moved = |block: &mut Block| block.moved = vec![name(&repos[0])];
    sb.state.change_block(BLOCK, moved).unwrap();
    assert_eq!(checks(&repos[0]), 1);
    upgrade(&sb.state).unwrap();
    assert_eq!(checks(&repos[0]), 0);
    assert_eq!(all(&sb, &repos[..2]), before[..2]);
    let own = effective(&sb.state.get_settings(), &ws, &name(&repos[2]));
    assert_eq!(own.check.value.unwrap().command, "own");
}

#[test]
fn a_repository_that_trusted_nothing_keeps_its_no() {
    let sb = Sandbox::new();
    let repos = repos(&sb, 5);
    repos[..3].iter().for_each(|r| customize(&sb, r));
    commit_check(&sb, &repos[4], "not accepted", false);
    let ws = open(&sb);
    let before = all(&sb, &repos);
    upgrade(&sb.state).unwrap();
    assert_eq!(all(&sb, &repos), before);

    std::fs::remove_dir_all(repos[4].join(".detached")).unwrap();
    for repo in &repos[3..] {
        let now = in_force(&sb, repo);
        assert_eq!((now.check, now.trust), (None, None));
        let own = effective(&sb.state.get_settings(), &ws, &name(repo));
        assert!(own.check.is_own() && own.trust.is_own());
    }
}

#[test]
fn a_tie_is_not_trust_and_a_folder_out_of_reach_shares_no_permission() {
    let sb = Sandbox::new();
    let repos = repos(&sb, 4);
    for repo in &repos[..2] {
        marks::mark_repo(&sb.state, &name(repo)).unwrap();
    }
    let ws = open(&sb);
    upgrade(&sb.state).unwrap();
    assert!(!defaults_of(&sb.state.get_settings(), &ws).trust.trusted);
    let trusted = repos.iter().map(|r| marks::covers(&sb.state, &name(r)));
    assert_eq!(trusted.collect::<Vec<_>>(), [true, true, false, false]);

    let sb = Sandbox::new();
    let repos = self::repos(&sb, 2);
    repos.iter().for_each(|r| customize(&sb, r));
    let ws = open(&sb);
    let away = name(&sb.path("away"));
    sb.state.add_folder(Some(ws.clone()), away).unwrap();
    let before = all(&sb, &repos);
    upgrade(&sb.state).unwrap();
    assert_eq!(all(&sb, &repos), before);
    let shared = defaults_of(&sb.state.get_settings(), &ws);
    assert!(!shared.trust.trusted && shared.check.is_none());
    assert_eq!(shared.work_goes, Goes::MergeRequest);
}

#[test]
fn a_repository_of_two_workspaces_and_a_worktree_keep_what_they_had() {
    let sb = Sandbox::new();
    let mut repos = repos(&sb, 3);
    repos[..2].iter().for_each(|r| customize(&sb, r));
    sb.commit(&repos[0], "a.txt", "a", "a");
    let tree = sb.path("trees/r00");
    let at = name(&tree);
    sb.git(&repos[0], &["worktree", "add", "-qb", "side", &at]);
    repos.push(tree);
    open(&sb);
    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    let only = name(&repos[0]);
    sb.state.add_folder(Some(other.clone()), only).unwrap();
    let before = all(&sb, &repos);
    upgrade(&sb.state).unwrap();
    assert_eq!(all(&sb, &repos), before);
    let first = sb.state.get_settings().workspaces[0].id.clone();
    sb.state.remove_workspace(first).unwrap();
    assert_eq!(in_force(&sb, &repos[0]), before[0]);
}

#[test]
fn choices_made_after_the_upgrade_survive_the_next_start() {
    let sb = Sandbox::new();
    upgrade(&sb.state).unwrap();
    let repos = repos(&sb, 2);
    let ws = open(&sb);
    edit_default(
        &sb.state,
        &ws,
        DefaultEdit::Check(Some(CheckSpec::from_def(&check("make")))),
    )
    .unwrap();
    let trust = TrustSetting {
        trusted: true,
        ..TrustSetting::default()
    };
    let own = ExceptionEdit::Trust(Some(trust));
    edit_exception(&sb.state, &ws, &name(&repos[1]), own).unwrap();
    let (before, saved) = (all(&sb, &repos), file(&sb));
    upgrade(&sb.state).unwrap();
    assert_eq!((all(&sb, &repos), file(&sb)), (before, saved));
}

#[test]
fn an_exception_keeps_its_value_and_goes_back_in_one_step() {
    let sb = Sandbox::new();
    let repos = repos(&sb, 2);
    let ws = open(&sb);
    let (a, b) = (name(&repos[0]), name(&repos[1]));
    let own = |edit| edit_exception(&sb.state, &ws, &b, edit).unwrap();
    let now = |repo: &str| effective(&sb.state.get_settings(), &ws, repo);

    edit_default(&sb.state, &ws, DefaultEdit::WorkGoes(Goes::Main)).unwrap();
    assert!(
        [&a, &b]
            .iter()
            .all(|r| now(r).work_goes.value == Goes::Main)
    );
    own(ExceptionEdit::Fetch(Some(false)));
    processes::save(&sb.state, &repos[1], &check("make test")).unwrap();
    assert_eq!(now(&b).summary().unwrap(), "Check: make test, fetch off");
    edit_default(&sb.state, &ws, DefaultEdit::Fetch(false)).unwrap();
    edit_default(&sb.state, &ws, DefaultEdit::Fetch(true)).unwrap();
    assert!(now(&a).fetch.value && !now(&b).fetch.value);

    // One environment of its own stands beside the shared ones.
    let shared = vars(&[("PORT", "1")]);
    let save = |place, profile| secrets::save_in(&sb.state, &place, profile, &shared, true);
    let mine = || Place::Repository(ws.clone(), b.clone());
    save(Place::Workspace(ws.clone()), "dev").unwrap();
    save(mine(), "prod").unwrap();
    let values = |profile| secrets::values_for(&sb.state, profile, &repos[1]).ok();
    let has = |of: [bool; 2]| {
        assert_eq!(["dev", "prod"].map(|p| values(p).is_some()), of);
    };
    has([true, true]);
    own(ExceptionEdit::EnvironmentsOff);
    has([false, false]);
    save(mine(), "prod").unwrap();
    has([false, true]);
    own(ExceptionEdit::ResetAll);
    assert!(!now(&b).has_own());
    has([true, false]);

    // Deleted in Processes, a shared check is off for this repository alone.
    let edit = DefaultEdit::Check(Some(CheckSpec::from_def(&check("make all"))));
    edit_default(&sb.state, &ws, edit).unwrap();
    processes::remove(&sb.state, &repos[1], gate::NAME).unwrap();
    assert!(in_force(&sb, &repos[1]).check.is_none());
    assert!(in_force(&sb, &repos[0]).check.is_some());
}

#[test]
fn trust_summary_names_remote_and_normalizes_origin() {
    let sb = Sandbox::new();
    let repos = repos(&sb, 1);
    let ws = open(&sb);
    let a = name(&repos[0]);

    let trust = TrustSetting {
        trusted: true,
        forks: false,
        remote: Some("  origin ".into()),
    };
    assert_eq!(trust.normalized().remote, None);

    edit_exception(
        &sb.state,
        &ws,
        &a,
        ExceptionEdit::Trust(Some(TrustSetting {
            trusted: true,
            forks: false,
            remote: Some("upstream".into()),
        })),
    )
    .unwrap();
    assert_eq!(
        effective(&sb.state.get_settings(), &ws, &a)
            .summary()
            .as_deref(),
        Some("Agents may work here (upstream)")
    );

    edit_exception(
        &sb.state,
        &ws,
        &a,
        ExceptionEdit::Trust(Some(TrustSetting {
            trusted: true,
            forks: true,
            remote: Some("upstream".into()),
        })),
    )
    .unwrap();
    assert_eq!(
        effective(&sb.state.get_settings(), &ws, &a)
            .summary()
            .as_deref(),
        Some("Agents may work here (upstream, with forks)")
    );
}

#[test]
fn one_thing_of_the_trust_leaves_the_rest() {
    use TrustPart::{Forks, Remote, Trusted};
    let sb = Sandbox::new();
    let repos = repos(&sb, 1);
    let (ws, repo) = (open(&sb), name(&repos[0]));
    let trust = || {
        let trust = effective(&sb.state.get_settings(), &ws, &repo).trust;
        (trust.value.trusted, trust.value.forks, trust.value.remote)
    };
    let upstream = || Some("upstream".to_owned());
    for part in [Trusted(true), Forks(true), Remote(upstream())] {
        edit_default(&sb.state, &ws, DefaultEdit::TrustPart(part)).unwrap();
    }
    assert_eq!(trust(), (true, true, upstream()));
    let own = |part| {
        edit_exception(&sb.state, &ws, &repo, ExceptionEdit::TrustPart(part)).unwrap();
        trust()
    };
    assert_eq!(own(Forks(false)), (true, false, upstream()));
    assert_eq!(own(Trusted(false)), (false, false, upstream()));
    assert_eq!(own(Trusted(true)), (true, false, upstream()));
    assert_eq!(own(Forks(true)), (true, true, upstream()));
    assert!(!effective(&sb.state.get_settings(), &ws, &repo).has_own());
}

#[test]
fn a_computer_on_0_11_3_reads_a_closed_check_and_an_open_one_it_wrote() {
    let check = |agents| CheckSpec {
        command: "make".into(),
        agents,
        ..Default::default()
    };
    let closed = json!(check(Agents::Closed));
    assert_eq!(closed["agents"], "off");
    assert_eq!(
        serde_json::from_value::<CheckSpec>(closed).unwrap(),
        check(Agents::Closed)
    );
    let old = json!({"command": "make", "agents": "off"});
    assert_eq!(
        serde_json::from_value::<CheckSpec>(old).unwrap(),
        check(Agents::Start)
    );
}

#[test]
fn what_is_chosen_for_a_repository_holds_in_its_worktrees() {
    let sb = Sandbox::new();
    let repo = repos(&sb, 1).remove(0);
    sb.commit(&repo, "a.txt", "a", "a");
    let trees = ["one", "two"].map(|branch| {
        let tree = sb.path(&format!("trees/{branch}"));
        sb.git(&repo, &["worktree", "add", "-qb", branch, &name(&tree)]);
        tree
    });
    let host = "git.example.com";
    let id = |id: &str| Some(id.to_owned());
    let set = |repo: &Path, account: Option<&str>| {
        let (repo, account) = (name(repo), account.map(str::to_owned));
        (sb.state.set_repo_account(repo.clone(), account.clone())).unwrap();
        (sb.state.set_mr_remote(repo.clone(), account.clone())).unwrap();
        (sb.state.set_forge_account(repo, host.into(), account)).unwrap();
    };
    let of = |repo: &Path| {
        let s = sb.state.get_settings();
        let hosts = kept(&s.forge_accounts, repo).find_map(|hosts| hosts.get(host).cloned());
        let all = [&s.repo_accounts, &s.mr_remotes].map(|all| kept(all, repo).next().cloned());
        assert!(all.iter().all(|one| *one == hosts), "{all:?} and {hosts:?}");
        hosts
    };
    assert_eq!(of(&trees[0]), None);
    set(&repo, Some("a"));
    assert_eq!(
        [&repo, &trees[0], &trees[1]].map(|r| of(r)),
        [id("a"), id("a"), id("a")]
    );

    assert_eq!(of(&repo.join("nested")), None);

    // A worktree may have a choice of its own, which the one for the repository leaves alone.
    sb.state
        .update(|s| {
            let tree = name(&trees[0]);
            s.repo_accounts.insert(tree.clone(), "own".into());
            s.mr_remotes.insert(tree.clone(), "own".into());
            let hosts = [(host, "own"), ("other.example.com", "else")];
            let hosts = hosts.map(|(host, id)| (host.to_owned(), id.to_owned()));
            s.forge_accounts.insert(tree, hosts.into());
            Ok(())
        })
        .unwrap();
    assert_eq!(
        [&repo, &trees[0], &trees[1]].map(|r| of(r)),
        [id("a"), id("own"), id("a")]
    );
    set(&repo, Some("b"));
    set(&trees[1], Some("c"));
    assert_eq!(
        [&repo, &trees[0], &trees[1]].map(|r| of(r)),
        [id("b"), id("own"), id("c")]
    );
    set(&trees[0], None);
    assert_eq!(
        [&repo, &trees[0], &trees[1]].map(|r| of(r)),
        [id("b"), id("b"), id("c")]
    );
    let s = sb.state.get_settings();
    let other = &s.forge_accounts[&name(&trees[0])];
    assert_eq!(
        other.iter().collect::<Vec<_>>(),
        [(&"other.example.com".into(), &"else".into())]
    );

    // Another spelling of the same checkout is not another one.
    let odd = repo.join("..").join(repo.file_name().unwrap());
    set(&odd, Some("d"));
    assert_eq!([&repo, &trees[0]].map(|r| of(r)), [id("d"), id("d")]);
    assert_eq!(sb.state.get_settings().repo_accounts.len(), 2);
}
