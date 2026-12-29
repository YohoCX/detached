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
fn re_adding_or_cloning_lists_an_excluded_repo() {
    let sb = crate::git::testutil::Sandbox::new();
    let work = sb.path("work");
    let init_repo = |path: &Path| {
        std::fs::create_dir_all(path).unwrap();
        sb.git(path, &["init", "-q", "-b", "main"]);
        sb.commit(path, "README.md", "hi\n", "init");
    };
    for name in ["a", "b"] {
        init_repo(&work.join(name));
    }
    let work_str = work.display().to_string();
    let a_str = work.join("a").display().to_string();
    let b_str = work.join("b").display().to_string();
    let names = |l: Vec<RepoInfo>| l.into_iter().map(|r| r.name).collect::<Vec<_>>();
    let (ws, repos) = sb
        .state
        .add_folder_in(None, work_str.clone(), false)
        .unwrap();
    assert_eq!(names(repos), ["a", "b"]);

    crate::knowledge::set_read_only(&sb.state, &ws, b_str.clone(), true).unwrap();
    sb.state.exclude_repo(ws.clone(), b_str.clone()).unwrap();
    let repos = sb.state.include_repo(ws.clone(), b_str.clone()).unwrap();
    assert!(repos.iter().find(|r| r.name == "b").unwrap().read_only);

    sb.state.exclude_repo(ws.clone(), b_str.clone()).unwrap();
    let repos = sb
        .state
        .add_folder(Some(ws.clone()), work_str.clone())
        .unwrap();
    assert_eq!(names(repos.clone()), ["a", "b"]);
    assert!(repos.iter().find(|r| r.name == "b").unwrap().read_only);

    sb.state.exclude_repo(ws.clone(), b_str.clone()).unwrap();
    let repos = sb
        .state
        .add_folder(Some(ws.clone()), b_str.clone())
        .unwrap();
    assert!(repos.iter().find(|r| r.name == "b").unwrap().read_only);

    sb.state.remove_folder(ws.clone(), b_str.clone()).unwrap();
    sb.state.exclude_repo(ws.clone(), b_str.clone()).unwrap();
    sb.state
        .remove_folder(ws.clone(), work_str.clone())
        .unwrap();
    let saved = sb.state.get_settings();
    assert!(saved.workspaces[0].excluded_repos.is_empty());
    let repos = sb
        .state
        .add_folder(Some(ws.clone()), work_str.clone())
        .unwrap();
    assert!(!repos.iter().find(|r| r.name == "b").unwrap().read_only);

    // Splitting a read-only folder keeps excluded siblings read-only when put back.
    sb.state
        .add_folder_in(Some(ws.clone()), work_str.clone(), true)
        .unwrap();
    sb.state.exclude_repo(ws.clone(), b_str.clone()).unwrap();
    crate::knowledge::set_read_only(&sb.state, &ws, a_str, false).unwrap();
    let repos = sb.state.include_repo(ws.clone(), b_str).unwrap();
    assert!(!repos.iter().find(|r| r.name == "a").unwrap().read_only);
    assert!(repos.iter().find(|r| r.name == "b").unwrap().read_only);

    let origin = sb.path("origin.git");
    init_repo(&origin);
    let cloned = work.join("origin").display().to_string();
    sb.state.exclude_repo(ws.clone(), cloned).unwrap();
    let url = format!("file://{}", origin.display());
    let (_, repos) =
        crate::api::clone_repo(&sb.state, Some(ws), &url, &work_str, 1, &|_| {}).unwrap();
    assert!(repos.iter().any(|r| r.name == "origin"));
}

#[test]
fn relocating_a_repo_moves_its_settings_in_one_write() {
    let sb = crate::git::testutil::Sandbox::new();
    let init_repo = |path: &Path| {
        std::fs::create_dir_all(path).unwrap();
        sb.git(path, &["init", "-q", "-b", "main"]);
        sb.commit(path, "README.md", "hi\n", "init");
    };
    let old = sb.path("work/b");
    let moved = sb.path("moved");
    init_repo(&old);
    init_repo(&moved);
    let work_str = sb.path("work").display().to_string();
    let old_str = old.display().to_string();
    let moved_str = moved.display().to_string();
    let (ws, _) = sb.state.add_folder_in(None, work_str, false).unwrap();
    crate::knowledge::set_read_only(&sb.state, &ws, old_str.clone(), true).unwrap();
    sb.state
        .set_repo_account(old_str.clone(), Some("acc-1".into()))
        .unwrap();
    sb.state
        .set_forge_account(
            old_str.clone(),
            "gitlab.example".into(),
            Some("fg-1".into()),
        )
        .unwrap();
    sb.state
        .set_mr_remote(old_str.clone(), Some("upstream".into()))
        .unwrap();
    repo_defaults::edit_exception(
        &sb.state,
        &ws,
        &old_str,
        repo_defaults::ExceptionEdit::Fetch(Some(false)),
    )
    .unwrap();

    let repos = sb
        .state
        .relocate_repo(ws.clone(), old_str.clone(), moved_str.clone())
        .unwrap();
    assert!(
        repos
            .iter()
            .find(|r| r.path == moved_str)
            .unwrap()
            .read_only
    );
    assert!(!repos.iter().any(|r| r.path == old_str));
    let saved = sb.state.get_settings();
    assert_eq!(
        saved.repo_accounts.get(&moved_str).map(String::as_str),
        Some("acc-1")
    );
    assert!(!saved.repo_accounts.contains_key(&old_str));
    assert_eq!(
        saved
            .forge_accounts
            .get(&moved_str)
            .and_then(|h| h.get("gitlab.example"))
            .map(String::as_str),
        Some("fg-1")
    );
    assert!(!saved.forge_accounts.contains_key(&old_str));
    assert_eq!(
        saved.mr_remotes.get(&moved_str).map(String::as_str),
        Some("upstream")
    );
    assert!(!saved.mr_remotes.contains_key(&old_str));
    let eff = repo_defaults::effective(&saved, &ws, &moved_str);
    assert!(eff.fetch.is_own() && !eff.fetch.value);
}
