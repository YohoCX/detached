use super::*;

#[test]
fn text_size_defaults_and_clamps() {
    let sb = crate::git::testutil::Sandbox::new();
    assert_eq!(sb.state.get_settings().text_size(), 100);
    sb.state
        .set_block(
            APPEARANCE,
            serde_json::json!({"font": "Inter", "textSize": 40}),
        )
        .unwrap();
    assert_eq!(sb.state.get_settings().text_size(), 80);
    for (requested, expected) in [(40, 80), (149, 150), (400, 200)] {
        sb.state.change_text_size(|_| requested).unwrap();
        let saved = Settings::load(&sb.state.config_dir);
        assert_eq!(saved.text_size(), expected);
        assert_eq!(saved.other[APPEARANCE]["textSize"], expected);
        assert_eq!(saved.other[APPEARANCE]["font"], "Inter");
    }
}

#[test]
fn round_trips() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(Settings::load(dir.path()), Settings::default());
    let s = Settings {
        workspaces: vec![Workspace {
            id: "1234abcd".into(),
            name: "Office".into(),
            folders: vec!["/a".into()],
            ..Default::default()
        }],
        ..Default::default()
    };
    s.save(dir.path()).unwrap();
    assert_eq!(Settings::load(dir.path()), s);
}

#[test]
fn adding_to_a_missing_workspace_leaves_settings_alone() {
    let sb = crate::git::testutil::Sandbox::new();
    assert!(
        sb.state
            .add_folder(Some("missing".into()), "/project".into())
            .is_err()
    );
    assert!(sb.state.get_settings().workspaces.is_empty());
    assert_eq!(sb.state.revision(), 0);
}

#[test]
fn lists_one_workspace_s_repos_or_all_once_and_a_delete_keeps_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let path = |s: &str| dir.path().join(s.split('/').collect::<PathBuf>());
    let str_path = |s: &str| path(s).to_string_lossy().into_owned();
    for r in ["work/a", "work/b", "home/c"] {
        std::fs::create_dir_all(path(r).join(".git")).unwrap();
    }
    let state = memory_state(dir.path().join("config"));
    let names = |l: Vec<RepoInfo>| l.into_iter().map(|r| r.name).collect::<Vec<_>>();
    let work = str_path("work");
    assert_eq!(
        names(state.add_folder(None, work.clone()).unwrap()),
        ["a", "b"]
    );
    let office = state.get_settings().workspaces[0].id.clone();
    assert_eq!(office.len(), 8);
    let home = state.save_workspace("Home".into(), None).unwrap();
    assert_ne!(home, office);
    state
        .add_folder(Some(home.clone()), str_path("home"))
        .unwrap();
    state.add_folder(Some(home.clone()), work).unwrap();
    state
        .exclude_repo(home.clone(), str_path("work/b"))
        .unwrap();
    assert_eq!(names(state.list_repos(&home)), ["c", "a"]);
    assert_eq!(names(state.list_repos(&office)), ["a", "b"]);
    assert_eq!(names(state.all_repos()), ["a", "b", "c"]);
    assert!(state.list_repos("gone").is_empty());
    assert!(
        state
            .save_workspace("Default".into(), Some(home.clone()))
            .is_err()
    );
    assert!(state.save_workspace(" ".into(), None).is_err());
    let renamed = state.save_workspace("Family".into(), Some(home.clone()));
    assert_eq!(renamed.unwrap(), home, "a rename keeps the id");
    assert!(state.add_folder(Some("gone".into()), "/x".into()).is_err());
    state.remove_workspace(home.clone()).unwrap();
    assert!(state.list_repos(&home).is_empty());
    assert!(path("home/c/.git").exists());
    assert_eq!(names(state.all_repos()), ["a", "b"]);
}

#[test]
fn ids_are_given_once_and_active_and_unknown_fields_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let file = serde_json::json!({ "workspaces": [
        { "name": "A", "active": false, "later": { "x": 1 } },
        { "id": "0000beef", "name": "B", "active": true, "readOnly": ["/kb"] },
    ] });
    std::fs::write(dir.path().join(FILE), file.to_string()).unwrap();
    let state = memory_state(dir.path().into());
    state.assign_ids().unwrap();
    let ws = state.get_settings().workspaces;
    let a = ws[0].id.clone();
    assert_eq!(a.len(), 8);
    assert_eq!(ws[1].id, "0000beef");
    assert_eq!((ws[0].active, ws[1].active), (false, true));
    assert_eq!(ws[1].other["readOnly"], serde_json::json!(["/kb"]));
    let rev = state.revision();
    state.assign_ids().unwrap();
    assert_eq!(
        state.revision(),
        rev,
        "no save when every workspace has one"
    );
    let saved: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join(FILE)).unwrap()).unwrap();
    assert_eq!(
        saved["workspaces"][0]["later"],
        serde_json::json!({ "x": 1 })
    );
    assert_eq!(saved["workspaces"][0]["id"], a.as_str());
    assert_eq!(Settings::load(dir.path()).workspaces, ws);
}

fn memory_state(dir: std::path::PathBuf) -> AppState {
    let env = Env {
        git: "git".into(),
        ..Default::default()
    };
    let tokens = std::sync::Arc::new(crate::accounts::store::MemoryStore::default());
    AppState::new(dir.clone(), Settings::load(&dir), env, tokens)
}

#[test]
fn invalid_file_is_kept_aside_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let bad = r#"{"folders":["/keep"],"gitPath":5"#;
    std::fs::write(dir.path().join(FILE), bad).unwrap();
    let first = Settings::load(dir.path());
    assert!(first.file_problem().unwrap().backup.is_some());
    std::fs::write(dir.path().join(FILE), "42").unwrap();
    let second = Settings::load(dir.path());
    assert_eq!(
        second.file_problem().unwrap().backup.as_deref(),
        Some(dir.path().join("settings.json.bad.1").as_path())
    );
    second.save(dir.path()).unwrap();
    let kept = std::fs::read_to_string(dir.path().join(format!("{FILE}.bad"))).unwrap();
    assert_eq!(kept, bad);
}

#[test]
fn saving_after_file_corruption_preserves_the_last_loaded_settings() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    let state = memory_state(dir.path().into());
    state.set_block("original", 1).unwrap();
    std::fs::write(&file, r#"{"external":2}"#).unwrap();
    state.set_block("second", 3).unwrap();
    std::fs::write(&file, "{broken").unwrap();

    let saved = state.set_block("third", 4).unwrap();
    let backup = saved.file_problem().unwrap().backup.as_ref().unwrap();
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "{broken");
    let disk = Settings::load(dir.path());
    assert_eq!(disk.other, saved.other);
    assert_eq!(disk.block::<i32>("external"), Some(2));
    assert_eq!(disk.block::<i32>("second"), Some(3));
    assert_eq!(disk.block::<i32>("third"), Some(4));
    assert!(!disk.other.contains_key("original"));
}

#[test]
fn malformed_blocks_are_reported_and_kept_until_edited() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    let original = serde_json::json!({
        "council": {"stall": "6", "future": true},
        "fileNesting": false,
        "workspaces": [{"name": "Keep", "later": 42}],
    });
    std::fs::write(&file, original.to_string()).unwrap();
    let state = memory_state(dir.path().into());
    assert_eq!(
        state.get_settings().invalid_blocks(),
        ["fileNesting", "council"]
    );
    state.assign_ids().unwrap();
    state
        .set_mr_remote("/r".into(), Some("origin".into()))
        .unwrap();
    let read = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(read()["council"], original["council"]);
    assert_eq!(read()["fileNesting"], original["fileNesting"]);
    assert_eq!(read()["workspaces"][0]["later"], 42);
    crate::council::marks::change(&state, |p| p.stall = 6).unwrap();
    state
        .update_field("fileNesting", |s| {
            put(
                &mut s.file_nesting,
                ".js".into(),
                Some(vec![".js.map".into()]),
            )
        })
        .unwrap();
    assert_eq!(read()["council"]["stall"], 6);
    assert_eq!(read()["fileNesting"][".js"], serde_json::json!([".js.map"]));
    assert!(state.get_settings().invalid_blocks().is_empty());
}

#[test]
fn failed_save_leaves_memory_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let not_a_dir = dir.path().join("file");
    std::fs::write(&not_a_dir, "").unwrap();
    let state = memory_state(not_a_dir);
    let saved = state.set_mr_remote("/r".into(), Some("origin".into()));
    assert!(saved.is_err());
    assert!(state.get_settings().mr_remotes.is_empty());
    assert_eq!(state.revision(), 0);
}

const V050: &str = include_str!("../../tests/fixtures/settings-0.5.0.json");

#[test]
fn the_0_5_0_file_loads_and_saves_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(FILE), V050).unwrap();
    let s = Settings::load(dir.path());
    assert!(s.other.is_empty());
    s.save(dir.path()).unwrap();
    let saved = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
    assert_eq!(saved, V050.replace("\r\n", "\n"));
}

#[test]
fn each_writer_changes_only_its_keys_and_keeps_a_block_it_does_not_know() {
    type Write = fn(&AppState) -> Result<()>;
    fn ws(r: Result<Vec<RepoInfo>>) -> Result<()> {
        r.map(drop)
    }
    let writers: [(&[&str], Write); 13] = [
        (&["workspaces"], |s| {
            ws(s.add_folder(Some("office01".into()), "/x".into()))
        }),
        (&["workspaces"], |s| {
            ws(s.remove_folder("office01".into(), "/home/me/tools".into()))
        }),
        (&["workspaces"], |s| {
            ws(s.exclude_repo("office01".into(), "/home/me/work/new".into()))
        }),
        (&["workspaces"], |s| {
            ws(s.include_repo("office01".into(), "/home/me/work/old".into()))
        }),
        (&["workspaces"], |s| {
            s.save_workspace("New".into(), None).map(drop)
        }),
        (&["workspaces"], |s| {
            s.save_workspace("Home".into(), Some("person01".into()))
                .map(drop)
        }),
        (&["workspaces"], |s| s.remove_workspace("person01".into())),
        (&["repoAccounts"], |s| {
            s.set_repo_account("/home/me/work/web".into(), Some("a2".into()))
                .map(drop)
        }),
        (&["forgeAccounts"], |s| {
            s.set_forge_account("/home/me/work/api".into(), "github.com".into(), None)
                .map(drop)
        }),
        (&["mrRemotes"], |s| {
            s.set_mr_remote("/home/me/work/api".into(), None).map(drop)
        }),
        (&["gitPath"], |s| s.set_git_path(None).map(drop)),
        (&["mine"], |s| s.set_block("mine", [1]).map(drop)),
        (&["repoAccounts", "forgeAccounts"], |s| {
            crate::accounts::remove(s, "a1")
        }),
    ];
    let mut v050: Value = serde_json::from_str(V050).unwrap();
    v050["workspaces"][0]["id"] = "office01".into();
    v050["workspaces"][1]["id"] = "person01".into();
    let mut with_block = v050.clone();
    with_block["agent"] = serde_json::json!({ "model": "opus" });
    for file in [v050, with_block] {
        for (keys, write) in writers {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(FILE), file.to_string()).unwrap();
            write(&memory_state(dir.path().into())).unwrap();
            let saved = std::fs::read(dir.path().join(FILE)).unwrap();
            let saved: Value = serde_json::from_slice(&saved).unwrap();
            let (Value::Object(was), Value::Object(now)) = (&file, &saved) else {
                unreachable!()
            };
            for k in was.keys().chain(now.keys()) {
                let changed = was.get(k) != now.get(k);
                assert_eq!(changed, keys.contains(&k.as_str()), "{keys:?}: {k}");
            }
        }
    }
}

#[test]
fn a_block_is_kept_under_its_name_and_a_known_key_is_not_one() {
    let dir = tempfile::tempdir().unwrap();
    let state = memory_state(dir.path().into());
    let block = serde_json::json!({ "model": "opus" });
    state.set_block("agent", &block).unwrap();
    let s = Settings::load(dir.path());
    assert_eq!(s.block::<Value>("agent"), Some(block));
    assert_eq!(s.block::<u32>("agent"), None);
    assert!(state.set_block("gitPath", 1).is_err());
    assert_eq!(state.revision(), 1);
}

#[test]
fn settings_writes_do_not_block_on_sessions_lock() {
    let sb = crate::git::testutil::Sandbox::new();
    let sessions = crate::sessions::lock(&sb.state).unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let state = &sb.state;
    std::thread::scope(|s| {
        let writer = s.spawn(move || {
            state.change_text_size(|_| 120).unwrap();
            state
                .write_keymap_overrides(&Keymap::default(), &[("file.goto", Some("Ctrl+P"))])
                .unwrap();
            done_tx.send(()).unwrap();
        });
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("settings write blocked on .sessions.lock");
        drop(sessions);
        writer.join().unwrap();
    });
    assert_eq!(Settings::load(&sb.state.config_dir).text_size(), 120);
    assert_eq!(
        sb.state
            .keymap_overrides()
            .get("file.goto")
            .map(String::as_str),
        Some("Ctrl+P")
    );
}

#[test]
fn settings_lock_serializes_concurrent_writes() {
    let sb = crate::git::testutil::Sandbox::new();
    let other = AppState::new(
        sb.state.config_dir.clone(),
        sb.state.get_settings(),
        sb.state.env(),
        sb.state.tokens.clone(),
    );
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (second_started_tx, second_started_rx) = std::sync::mpsc::channel();
    let (second_done_tx, second_done_rx) = std::sync::mpsc::channel();
    let state = &sb.state;
    let other_ref = &other;
    std::thread::scope(|s| {
        let first = s.spawn(move || {
            state
                .update(|settings| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    settings.other.insert("first".into(), serde_json::json!(1));
                    Ok(())
                })
                .unwrap();
        });
        entered_rx.recv().unwrap();
        let probe = std::fs::File::options()
            .read(true)
            .write(true)
            .open(sb.state.config_dir.join(".settings.lock"))
            .unwrap();
        assert!(probe.try_lock().is_err());

        let second = s.spawn(move || {
            second_started_tx.send(()).unwrap();
            other_ref.set_block("second", 2).unwrap();
            second_done_tx.send(()).unwrap();
        });
        second_started_rx.recv().unwrap();
        assert!(second_done_rx.try_recv().is_err());
        assert!(probe.try_lock().is_err());
        drop(probe);

        release_tx.send(()).unwrap();
        second_done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("second settings write completed after release");
        first.join().unwrap();
        second.join().unwrap();
    });
    let saved = Settings::load(&sb.state.config_dir);
    assert_eq!(saved.block::<u32>("first"), Some(1));
    assert_eq!(saved.block::<u32>("second"), Some(2));
}

#[test]
fn malformed_forge_and_appearance_blocks_are_reported() {
    for (raw, block) in [
        (serde_json::json!({"forge": "bad"}), "forge"),
        (
            serde_json::json!({"forge": {"deleteSourceBranch": "yes"}}),
            "forge",
        ),
        (serde_json::json!({"appearance": 7}), "appearance"),
        (
            serde_json::json!({"appearance": {"textSize": "big"}}),
            "appearance",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), raw.to_string()).unwrap();
        assert!(
            Settings::load(dir.path()).invalid_blocks().contains(&block),
            "{raw}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let valid = serde_json::json!({
        "forge": {"deleteSourceBranch": true},
        "appearance": {"font": "Inter", "textSize": 120},
    });
    std::fs::write(dir.path().join(FILE), valid.to_string()).unwrap();
    assert!(Settings::load(dir.path()).invalid_blocks().is_empty());
}

#[test]
fn a_repository_taken_off_the_list_comes_back_as_it_was() {
    let sb = crate::git::testutil::Sandbox::new();
    let core = &sb.state;
    let work = sb.path("work");
    for name in ["a", "b"] {
        std::fs::create_dir_all(work.join(name)).unwrap();
        sb.git(&work.join(name), &["init", "-q"]);
        sb.commit(&work.join(name), "a.txt", "a", "a");
    }
    let at = |name: &str| work.join(name).display().to_string();
    let folder = work.display().to_string();
    let (ws, _) = core.add_folder_in(None, folder.clone(), true).unwrap();
    let listed = |repos: Vec<RepoInfo>| -> Vec<_> {
        (repos.into_iter().map(|r| (r.name, r.read_only))).collect()
    };
    core.exclude_repo(ws.clone(), at("b")).unwrap();
    crate::knowledge::set_read_only(core, &ws, at("a"), false).unwrap();
    let both = [("a".to_owned(), false), ("b".to_owned(), true)];
    let back = core.include_repo(ws.clone(), at("b")).unwrap();
    assert_eq!(listed(back), both);

    core.exclude_repo(ws.clone(), at("b")).unwrap();
    let back = core.add_folder(Some(ws.clone()), folder.clone()).unwrap();
    assert_eq!(listed(back), both);

    let origin = sb.path("c");
    std::fs::rename(work.join("b"), &origin).unwrap();
    core.exclude_repo(ws.clone(), at("c")).unwrap();
    let url = format!("file://{}", origin.display());
    let (_, repos) = crate::api::clone_repo(core, Some(ws), &url, &folder, 1, &|_| {}).unwrap();
    assert!(repos.iter().any(|r| r.name == "c"));
}

#[test]
fn a_repository_found_elsewhere_keeps_what_is_set_for_it() {
    use crate::secrets::{self, Place};
    let sb = crate::git::testutil::Sandbox::new();
    let core = &sb.state;
    let [old, new] = ["work/b", "moved"].map(|p| sb.path(p));
    for repo in [&old, &new] {
        std::fs::create_dir_all(repo).unwrap();
        sb.git(repo, &["init", "-q"]);
        sb.commit(repo, "a.txt", "a", "a");
    }
    let [old, new] = [old, new].map(|p| p.display().to_string());
    let work = sb.path("work").display().to_string();
    let (ws, _) = core.add_folder_in(None, work, false).unwrap();
    crate::knowledge::set_read_only(core, &ws, old.clone(), true).unwrap();
    core.set_repo_account(old.clone(), Some("acc".into()))
        .unwrap();
    core.set_forge_account(old.clone(), "forge.test".into(), Some("bot".into()))
        .unwrap();
    core.set_mr_remote(old.clone(), Some("upstream".into()))
        .unwrap();
    let fetch = repo_defaults::ExceptionEdit::Fetch(Some(false));
    repo_defaults::edit_exception(core, &ws, &old, fetch).unwrap();
    let skill = |path: &str| format!("project:{}:deploy", norm(Path::new(path)).display());
    let (key, on) = (skill(&old), false);
    let off = repo_defaults::ExceptionEdit::SkillsToggle { key, on };
    repo_defaults::edit_exception(core, &ws, &old, off).unwrap();
    let place = |path: &str| Place::Repository(ws.clone(), path.into());
    let vars = [("KEY".to_owned(), "value".to_owned())];
    secrets::save_in(core, &place(&old), "dev", &vars, true).unwrap();

    let repos = core
        .relocate_repo(ws.clone(), old.clone(), new.clone())
        .unwrap();
    let listed: Vec<_> = repos.iter().map(|r| (&r.path, r.read_only)).collect();
    assert_eq!(listed, [(&new, true)]);
    let now = core.get_settings();
    assert_eq!(now.repo_accounts[&new], "acc");
    assert_eq!(now.forge_accounts[&new]["forge.test"], "bot");
    assert_eq!(now.mr_remotes[&new], "upstream");
    let set = repo_defaults::effective(&now, &ws, &new);
    assert!(!set.fetch.value && set.skills.value.disabled.contains(&skill(&new)));
    let kept = secrets::values_for(core, "dev", (&*ws, Path::new(&new))).unwrap();
    assert_eq!(kept, vars);
}

#[test]
fn folder_paths_trim_trailing_separators_and_relocate_hides_nested_repo() {
    let sb = crate::git::testutil::Sandbox::new();
    let core = &sb.state;
    let [api, moved] = ["work/api", "moved"].map(|p| sb.path(p));
    for repo in [&api, &moved] {
        std::fs::create_dir_all(repo).unwrap();
        sb.git(repo, &["init", "-q"]);
        sb.commit(repo, "a.txt", "a", "a");
    }
    let work = sb.path("work").display().to_string();
    let api_s = api.display().to_string();
    let moved_s = moved.display().to_string();
    let sep = std::path::MAIN_SEPARATOR;

    let (ws, _) = core
        .add_folder_in(None, format!("{api_s}{sep}"), false)
        .unwrap();
    assert_eq!(core.get_settings().workspaces[0].folders, [api_s.as_str()]);

    core.update(|s| {
        s.workspaces[0].folders = vec![format!("{api_s}{sep}")];
        Ok(())
    })
    .unwrap();
    let repos = core.remove_folder(ws.clone(), api_s.clone()).unwrap();
    assert!(repos.is_empty());
    assert!(core.get_settings().workspaces[0].folders.is_empty());

    core.add_folder(Some(ws.clone()), work).unwrap();
    core.update(|s| {
        s.workspaces[0].folders.push(format!("{api_s}{sep}"));
        Ok(())
    })
    .unwrap();
    let repos = core
        .relocate_repo(ws, api_s.clone(), moved_s.clone())
        .unwrap();
    let listed: Vec<_> = repos.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(listed, [moved_s.as_str()]);
    let saved = &core.get_settings().workspaces[0];
    assert!(
        !saved
            .folders
            .iter()
            .any(|f| crate::any_path::trimmed(f) == api_s)
    );
}

#[test]
fn settings_are_read_while_a_change_goes_to_the_disk() {
    let sb = crate::git::testutil::Sandbox::new();
    sb.state
        .update(|_| {
            assert!(sb.state.settings.try_lock().is_ok());
            Ok(())
        })
        .unwrap();
}

#[test]
fn removing_a_folder_prunes_exclusions_no_remaining_folder_covers() {
    let sb = crate::git::testutil::Sandbox::new();
    let [a, b, sub] = ["one/a", "two/b", "one/sub/c"].map(|p| sb.path(p));
    for repo in [&a, &b, &sub] {
        std::fs::create_dir_all(repo.join(".git")).unwrap();
    }
    let s = |p: &Path| p.display().to_string();
    let one = s(&sb.path("one"));
    let two = s(&sb.path("two"));
    let one_sub = s(&sb.path("one/sub"));
    let (ws, _) = sb.state.add_folder_in(None, one.clone(), false).unwrap();
    sb.state.add_folder(Some(ws.clone()), two.clone()).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), one_sub.clone())
        .unwrap();
    sb.state.exclude_repo(ws.clone(), s(&a)).unwrap();
    sb.state.exclude_repo(ws.clone(), s(&b)).unwrap();
    sb.state.exclude_repo(ws.clone(), s(&sub)).unwrap();

    sb.state.remove_folder(ws.clone(), one).unwrap();
    let excluded = &sb.state.get_settings().workspaces[0].excluded_repos;
    assert!(!excluded.contains(&s(&a)), "uncovered exclusion remained");
    assert!(excluded.contains(&s(&b)), "other folder exclusion dropped");
    assert!(
        excluded.contains(&s(&sub)),
        "exclusion still covered by sub-folder dropped"
    );
}
