use std::sync::Arc;

use super::*;
use crate::accounts::store::TokenStore;
use crate::git::testutil::Sandbox;

fn vars(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}

#[test]
fn values_stay_out_of_settings_and_the_file_and_an_empty_one_keeps_the_old() {
    let sb = Sandbox::new();
    let secret = "not-a-real-secret-4711";
    save(
        &sb.state,
        "dev",
        &vars(&[("API_TOKEN", secret), ("PORT", "3000")]),
    )
    .unwrap();
    assert_eq!(
        values(&sb.state, "dev").unwrap(),
        vars(&[("API_TOKEN", secret), ("PORT", "3000")])
    );
    let settings = std::fs::read_to_string(sb.state.config_dir.join("settings.json")).unwrap();
    assert!(
        settings.contains("API_TOKEN") && !settings.contains(secret),
        "{settings}"
    );
    let file = std::fs::read(sb.state.data_dir.join(FILE)).unwrap();
    assert!(!String::from_utf8_lossy(&file).contains(secret));
    save(&sb.state, "dev", &vars(&[("API_TOKEN", ""), ("HOST", "h")])).unwrap();
    assert_eq!(
        values(&sb.state, "dev").unwrap(),
        vars(&[("API_TOKEN", secret), ("HOST", "h")])
    );
    assert!(save(&sb.state, "dev", &vars(&[("NEW", "")])).is_err());
    assert!(save(&sb.state, "dev", &vars(&[("1X", "v")])).is_err());
    assert!(save(&sb.state, "a b", &vars(&[])).is_err());
    remove(&sb.state, &Place::Everywhere, "dev").unwrap();
    assert!(values(&sb.state, "dev").is_err());
    assert!(profiles(&sb.state).is_empty());
}

/// A repository in the workspaces "One" and "Two", as each lists it.
fn in_two(sb: &Sandbox) -> (std::path::PathBuf, [Place; 2]) {
    let repo = sb.clone_pair("api");
    let place = |name: &str| {
        let ws = sb.state.save_workspace(name.into(), None).unwrap();
        let folder = repo.display().to_string();
        sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        Place::repository(&sb.state.get_settings(), &ws, &repo).unwrap()
    };
    let places = ["One", "Two"].map(place);
    (repo, places)
}

fn workspace(place: &Place) -> &str {
    match place {
        Place::Repository(ws, _) => ws,
        _ => unreachable!(),
    }
}

#[test]
fn the_nearest_of_the_levels_wins_and_each_variable_says_its_own() {
    let sb = Sandbox::new();
    let (repo, [own, _]) = in_two(&sb);
    let ws = workspace(&own);
    let tree = sb.path("tree");
    let path = tree.to_str().unwrap();
    sb.git(&repo, &["worktree", "add", "-b", "topic", path]);
    let all = |value: &str, names: &[&str]| {
        let var = |name: &&str| (name.to_string(), value.to_string());
        names.iter().map(var).collect::<Vec<_>>()
    };
    save(&sb.state, "dev", &all("1", &["A", "B", "C", "D"])).unwrap();
    let shared = Place::Workspace(ws.into());
    save_in(&sb.state, &shared, "dev", &all("2", &["B", "C", "D"]), true).unwrap();
    save_in(&sb.state, &own, "dev", &all("3", &["C", "D"]), true).unwrap();
    save_checkout(&sb.state, &tree, "dev", [("D".into(), "4".into())].into()).unwrap();
    let values = |path| values_for(&sb.state, "dev", (ws, path)).unwrap();
    let want = [("A", "1"), ("B", "2"), ("C", "3"), ("D", "3")];
    assert_eq!(values(&repo), vars(&want));
    assert_eq!(values(&tree)[..3], vars(&want)[..3]);
    assert_eq!(values(&tree)[3], ("D".into(), "4".into()));
    let from = listed(&sb.state, (ws, &tree))
        .unwrap()
        .remove("dev")
        .unwrap();
    let levels = [Level::Everywhere, Level::Workspace, Level::Repository];
    assert_eq!(from.values().take(3).copied().collect::<Vec<_>>(), levels);
    assert_eq!(from["D"], Level::Checkout);

    // Up to 0.11.3 a person could give one checkout values, the main one too.
    save_checkout(&sb.state, &repo, "dev", [("A".into(), "5".into())].into()).unwrap();
    assert_eq!(values(&repo), vars(&want));

    change(&sb.state, &own, "dev", &[], &["C".into(), "D".into()]).unwrap();
    assert_eq!(values(&repo)[2], ("C".into(), "2".into()));
    assert!(own.names(&sb.state.get_settings()).is_empty());
}

#[test]
fn a_repository_of_two_workspaces_has_values_of_its_own_in_each() {
    use crate::settings::repo_defaults::{ExceptionEdit, edit_exception};

    let sb = Sandbox::new();
    let (repo, places) = in_two(&sb);
    for (place, value) in places.iter().zip(["1", "2"]) {
        save_in(&sb.state, place, "dev", &vars(&[("PORT", value)]), true).unwrap();
    }
    let port = |place| values_for(&sb.state, "dev", (workspace(place), &repo));
    assert_eq!(port(&places[0]).unwrap(), vars(&[("PORT", "1")]));
    assert_eq!(port(&places[1]).unwrap(), vars(&[("PORT", "2")]));
    let elsewhere = sb.state.save_workspace("Three".into(), None).unwrap();
    assert!(values_for(&sb.state, "dev", (&*elsewhere, &repo)).is_err());
    let Place::Repository(ws, at) = &places[0] else {
        unreachable!()
    };
    edit_exception(&sb.state, ws, at, ExceptionEdit::ResetAll).unwrap();
    assert!(port(&places[0]).is_err());
    assert_eq!(port(&places[1]).unwrap(), vars(&[("PORT", "2")]));
    sb.state
        .remove_workspace(workspace(&places[1]).into())
        .unwrap();
    assert!(read(&sb.state).unwrap().is_empty());
}

#[test]
fn a_new_environment_replaces_none_and_an_unclear_one_is_refused() {
    let sb = Sandbox::new();
    let (_, [own, _]) = in_two(&sb);
    let shared = Place::Workspace(workspace(&own).into());
    for place in [Place::Everywhere, shared, own] {
        let save = |of: &[(&str, &str)], new| save_in(&sb.state, &place, "dev", &vars(of), new);
        save(&[("A", "1")], true).unwrap();
        let why = save(&[("B", "2")], true).unwrap_err().to_string();
        assert_eq!(why, "dev is there already.");
        let why = save(&[("A", "2"), ("A", "3")], false).unwrap_err();
        assert_eq!(why.to_string(), "A is there twice.");
        let why = save(&[], false).unwrap_err().to_string();
        assert_eq!(why, "dev needs a variable.");
        let kept = place.values(&sb.state.get_settings(), &read(&sb.state).unwrap());
        assert_eq!(kept["dev"], Vars::from([("A".into(), "1".into())]));
    }
}

#[cfg(unix)]
#[test]
fn a_value_is_not_changed_when_its_name_cannot_be_saved() {
    use std::os::unix::fs::PermissionsExt;

    let sb = Sandbox::new();
    save(&sb.state, "dev", &vars(&[("A", "1")])).unwrap();
    let mode = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&sb.state.config_dir, mode).unwrap();
    };
    mode(0o500);
    let failed = save(&sb.state, "dev", &vars(&[("A", "2"), ("B", "2")]));
    mode(0o700);
    failed.unwrap_err();
    let kept = read(&sb.state).unwrap();
    assert_eq!(kept["dev"], Vars::from([("A".into(), "1".into())]));
}

#[test]
fn variables_set_at_once_are_all_kept() {
    let sb = Sandbox::new();
    std::thread::scope(|s| {
        for n in 0..8 {
            let state = &sb.state;
            s.spawn(move || {
                let set = [(format!("V{n}"), "1".into())];
                change(state, &Place::Everywhere, "dev", &set, &[]).unwrap();
            });
        }
    });
    assert_eq!(values(&sb.state, "dev").unwrap().len(), 8);
}

#[test]
fn what_one_repository_had_in_0_11_3_is_still_its_own() {
    let sb = Sandbox::new();
    let (repo, [own, other]) = in_two(&sb);
    save_in(&sb.state, &own, "dev", &vars(&[("PORT", "1")]), true).unwrap();
    let store = crate::store::RepoStore::open(&sb.state, &repo).unwrap();
    let store = store.local.display().to_string();
    let mut all = read(&sb.state).unwrap();
    let values = all.remove(&own.key("dev")).unwrap();
    for profile in ["dev", "nobody-named"] {
        let old = format!("repo:{}:{store}:{profile}", store.len());
        all.insert(old, values.clone());
    }
    write(&sb.state, &all).unwrap();
    adopt(&sb.state).unwrap();
    let of = |place| values_for(&sb.state, "dev", (workspace(place), &repo));
    assert_eq!(of(&own).unwrap(), vars(&[("PORT", "1")]));
    assert!(of(&other).is_err());
    assert_eq!(read(&sb.state).unwrap().len(), 2);
}

#[test]
fn without_its_key_the_store_says_so() {
    let sb = Sandbox::new();
    save(&sb.state, "dev", &vars(&[("A", "b")])).unwrap();
    sb.state.tokens.delete(KEY).unwrap();
    let e = values(&sb.state, "dev").unwrap_err().to_string();
    assert!(e.contains("key is gone"), "{e}");
}

#[test]
fn a_store_whose_key_is_gone_is_put_aside_at_the_next_change() {
    let sb = Sandbox::new();
    for name in ["dev", "old"] {
        save(&sb.state, name, &vars(&[("A", "b")])).unwrap();
    }
    let file = sb.state.data_dir.join(FILE);
    let was = std::fs::read(&file).unwrap();
    sb.state.tokens.delete(KEY).unwrap();
    assert!(values(&sb.state, "dev").is_err());
    assert!(file.exists() && sb.state.take_set_aside().is_empty());

    remove(&sb.state, &Place::Everywhere, "old").unwrap();
    let new = vars(&[("A", "c")]);
    save(&sb.state, "new", &new).unwrap();
    assert_eq!(values(&sb.state, "new").unwrap(), new);
    let bad = sb.state.data_dir.join("secrets.bad");
    let told = sb.state.take_set_aside();
    assert_eq!(told.len(), 1);
    assert_eq!(
        (&told[0].file, told[0].backup.as_ref()),
        (&file, Some(&bad))
    );
    let left = values_for(&sb.state, "dev", sb.dir.path()).unwrap_err();
    assert!(
        left.to_string().starts_with("A of dev has no value"),
        "{left}"
    );

    sb.state.tokens.delete(KEY).unwrap();
    save(&sb.state, "new", &new).unwrap();
    assert_eq!(std::fs::read(&bad).unwrap(), was);
    assert!(sb.state.data_dir.join("secrets.bad.1").exists());
}

/// Has no key to give: it `refuses`, or finds none and is not sure.
struct Shut {
    refuses: bool,
}

impl TokenStore for Shut {
    fn get(&self, _: &str) -> Result<Option<String>> {
        match self.refuses {
            true => Err(Error::Other("locked".into())),
            false => Ok(None),
        }
    }

    fn set(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }

    fn delete(&self, _: &str) -> Result<()> {
        Ok(())
    }

    fn is_gone(&self, id: &str) -> bool {
        self.refuses && matches!(self.get(id), Ok(None))
    }
}

#[test]
fn a_store_stays_while_its_key_may_come_back() {
    let mut sb = Sandbox::new();
    let kept = vars(&[("A", "b")]);
    save(&sb.state, "dev", &kept).unwrap();
    let keys = sb.state.tokens.clone();
    for refuses in [true, false] {
        sb.state.tokens = Arc::new(Shut { refuses });
        assert!(save(&sb.state, "new", &kept).is_err());
        assert!(remove(&sb.state, &Place::Everywhere, "dev").is_err());
    }
    assert!(sb.state.take_set_aside().is_empty());
    sb.state.tokens = keys;
    assert_eq!(values(&sb.state, "dev").unwrap(), kept);
}

#[test]
fn an_invalid_store_does_not_disclose_its_plaintext() {
    let sb = Sandbox::new();
    save(&sb.state, "dev", &vars(&[("TOKEN", "b")])).unwrap();
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).unwrap();
    let mut invalid = br#"{"dev":"sensitive-text"}"#.to_vec();
    cipher(&sb.state, false)
        .unwrap()
        .unwrap()
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut invalid,
        )
        .unwrap();
    std::fs::write(
        sb.state.data_dir.join(FILE),
        [&nonce[..], &invalid].concat(),
    )
    .unwrap();
    let error = values(&sb.state, "dev").unwrap_err().to_string();
    assert_eq!(error, failed().to_string());
}

#[cfg(target_os = "linux")]
#[test]
fn the_host_env_key_survives_restart_without_the_keyring() {
    use std::os::unix::fs::PermissionsExt;

    let Sandbox { state, dir: _dir } = Sandbox::new();
    let expected = vars(&[("A", "b")]);
    save(&state, "dev", &expected).unwrap();
    let encrypted = std::fs::read(state.data_dir.join(FILE)).unwrap();
    let mut host = AppState::new(
        state.config_dir.clone(),
        state.get_settings(),
        state.env(),
        state.tokens.clone(),
    );
    host.use_host_env_key();
    prepare_host_key(&host).unwrap();
    assert_eq!(std::fs::read(state.data_dir.join(FILE)).unwrap(), encrypted);
    let private = std::fs::metadata(state.data_dir.join(HOST_KEY)).unwrap();
    assert_eq!(private.permissions().mode() & 0o777, 0o600);
    drop(host);
    state.tokens.delete(KEY).unwrap();
    assert_eq!(values(&state, "dev").unwrap(), expected);
}

#[cfg(target_os = "linux")]
#[test]
fn a_host_can_save_a_new_profile_without_a_keyring_but_cannot_replace_a_lost_key() {
    let mut sb = Sandbox::new();
    let expected = vars(&[("A", "b")]);
    save(&sb.state, "old", &expected).unwrap();
    sb.state.tokens.delete(KEY).unwrap();
    sb.state.use_host_env_key();
    let key = sb.state.data_dir.join(HOST_KEY);
    assert!(prepare_host_key(&sb.state).is_err());
    assert!(!key.exists());
    sb.state.tokens.set(KEY, &base64::encode(&[0; 32])).unwrap();
    assert!(prepare_host_key(&sb.state).is_err());
    assert!(!key.exists());
    sb.state.tokens.delete(KEY).unwrap();
    std::fs::remove_file(sb.state.data_dir.join(FILE)).unwrap();
    save(&sb.state, "new", &expected).unwrap();
    assert!(key.is_file());
    assert!(sb.state.tokens.get(KEY).unwrap().is_none());
    assert_eq!(values(&sb.state, "new").unwrap(), expected);
}

#[test]
fn plugin_secrets_are_scoped_isolated_from_profiles_and_removable() {
    use crate::plugins::Scope as PluginScope;

    let sb = Sandbox::new();
    let global = PluginScope::Global;
    let ws_a = PluginScope::Workspace("ws-a".into());
    let ws_b = PluginScope::Workspace("ws-b".into());
    assert!(save_plugin(&sb.state, &global, "", &[]).is_err());
    assert!(save_plugin(&sb.state, &global, "bad:id", &[]).is_err());
    assert!(plugin_names(&sb.state, &global, "bad:id").is_err());
    assert!(
        save_plugin(
            &sb.state,
            &PluginScope::Workspace("bad:ws".into()),
            "demo",
            &[]
        )
        .is_err()
    );

    // No-op save does not write data/secrets or create a keyring key.
    save_plugin(
        &sb.state,
        &global,
        "demo",
        &[("API_URL".into(), Some(String::new()))],
    )
    .unwrap();
    assert!(!sb.state.data_dir.join(FILE).exists());
    assert!(sb.state.tokens.get(KEY).unwrap().is_none());

    // Same plugin id across global and two workspaces stays isolated and never enters profiles.
    save_plugin(
        &sb.state,
        &global,
        "demo",
        &[
            ("API_KEY".into(), Some("global-secret".into())),
            ("API_URL".into(), Some("https://custom.example".into())),
        ],
    )
    .unwrap();
    save_plugin(
        &sb.state,
        &ws_a,
        "demo",
        &[("API_KEY".into(), Some("ws-a-secret".into()))],
    )
    .unwrap();
    save_plugin(
        &sb.state,
        &ws_b,
        "demo",
        &[("API_KEY".into(), Some("ws-b-secret".into()))],
    )
    .unwrap();
    assert!(profiles(&sb.state).is_empty());
    assert!(values(&sb.state, "demo").is_err());

    // A user env profile with the same name ("demo") does not collide with plugin secrets.
    save(&sb.state, "demo", &vars(&[("API_KEY", "profile-secret")])).unwrap();
    assert_eq!(
        values(&sb.state, "demo").unwrap(),
        vars(&[("API_KEY", "profile-secret")])
    );
    assert_eq!(
        plugin_values(&sb.state, &global, "demo")
            .unwrap()
            .get("API_KEY")
            .map(String::as_str),
        Some("global-secret")
    );
    assert_eq!(
        plugin_values(&sb.state, &ws_a, "demo")
            .unwrap()
            .get("API_KEY")
            .map(String::as_str),
        Some("ws-a-secret")
    );
    assert_eq!(
        plugin_values(&sb.state, &ws_b, "demo")
            .unwrap()
            .get("API_KEY")
            .map(String::as_str),
        Some("ws-b-secret")
    );
    assert_eq!(
        plugin_names(&sb.state, &global, "demo").unwrap(),
        ["API_KEY", "API_URL"]
    );

    // Clearing an optional secret removes only that key.
    save_plugin(
        &sb.state,
        &global,
        "demo",
        &[
            ("API_KEY".into(), Some(String::new())),
            ("API_URL".into(), None),
        ],
    )
    .unwrap();
    assert_eq!(
        plugin_names(&sb.state, &global, "demo").unwrap(),
        ["API_KEY"]
    );

    // Removing a plugin's secrets deletes only that scope.
    remove_plugin(&sb.state, &ws_a, "demo").unwrap();
    assert!(plugin_names(&sb.state, &ws_a, "demo").unwrap().is_empty());
    assert_eq!(plugin_names(&sb.state, &ws_b, "demo").unwrap(), ["API_KEY"]);
    assert_eq!(
        plugin_names(&sb.state, &global, "demo").unwrap(),
        ["API_KEY"]
    );
    assert_eq!(
        values(&sb.state, "demo").unwrap(),
        vars(&[("API_KEY", "profile-secret")])
    );
}

#[test]
fn removing_a_workspace_fails_and_keeps_it_when_its_secrets_cannot_be_deleted() {
    use crate::plugins::Scope as PluginScope;

    let mut sb = Sandbox::new();
    let (repo, [own1, own2]) = in_two(&sb);
    let ws1 = workspace(&own1).to_owned();
    let ws2 = workspace(&own2).to_owned();
    save_in(
        &sb.state,
        &Place::Workspace(ws1.clone()),
        "shared",
        &vars(&[("WS_TOKEN", "ws1-secret")]),
        true,
    )
    .unwrap();
    save_in(&sb.state, &own1, "dev", &vars(&[("PORT", "1")]), true).unwrap();
    save_in(&sb.state, &own2, "dev", &vars(&[("PORT", "2")]), true).unwrap();
    let plugin_scope = PluginScope::Workspace(ws1.clone());
    save_plugin(
        &sb.state,
        &plugin_scope,
        "demo",
        &[("API_KEY".into(), Some("plug-secret".into()))],
    )
    .unwrap();

    let keys = sb.state.tokens.clone();
    sb.state.tokens = Arc::new(Shut { refuses: true });
    let err = sb.state.remove_workspace(ws1.clone()).unwrap_err();
    assert!(err.to_string().contains("locked"), "{err}");
    assert!(
        sb.state
            .get_settings()
            .workspaces
            .iter()
            .any(|w| w.id == ws1)
    );

    sb.state.tokens = keys;
    assert_eq!(
        values_for(&sb.state, "shared", (&*ws1, &repo)).unwrap(),
        vars(&[("WS_TOKEN", "ws1-secret")])
    );
    assert_eq!(
        values_for(&sb.state, "dev", (&*ws1, &repo)).unwrap(),
        vars(&[("PORT", "1")])
    );
    assert_eq!(
        plugin_values(&sb.state, &plugin_scope, "demo")
            .unwrap()
            .get("API_KEY")
            .map(String::as_str),
        Some("plug-secret")
    );

    sb.state.remove_workspace(ws1.clone()).unwrap();
    assert!(
        sb.state
            .get_settings()
            .workspaces
            .iter()
            .all(|w| w.id != ws1)
    );
    assert!(
        plugin_names(&sb.state, &plugin_scope, "demo")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        values_for(&sb.state, "dev", (&*ws2, &repo)).unwrap(),
        vars(&[("PORT", "2")])
    );
    let left = read(&sb.state).unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left.contains_key(&own2.key("dev")));
}
