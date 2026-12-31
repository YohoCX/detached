use super::*;
use crate::council::record::{Event, Record};
use crate::git::testutil::Sandbox;
use crate::testutil::mission;

fn setup() -> (Sandbox, String, PathBuf, String) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let path = sb.path("linked checkout").display().to_string();
    sb.git(&repo, &["worktree", "add", "-b", "renewal", &path]);
    (sb, ws, repo, path)
}

#[test]
fn a_mission_starts_live_with_a_chat_and_no_repositories() {
    let sb = Sandbox::new();
    assert!(new_mission(&sb.state, Some("unknown")).is_err());
    let (ws, first) = new_mission(&sb.state, None).unwrap();
    let (same_ws, second) = new_mission(&sb.state, None).unwrap();
    assert_eq!(ws, same_ws);
    assert_ne!(first.id, second.id);
    let saved = list(&sb.state, &ws).unwrap().sets;
    assert!(saved.contains(&first) && saved.contains(&second));
    assert!(saved.iter().all(|s| s.visible() && !s.listed()));
    for set in &saved {
        assert!(chat_repos(&sb.state, &ws, &set.id).unwrap().is_empty());
        let cwd = chat_root(&sb.state, &ws, &set.id).unwrap().join("chat");
        prepare_chat(&sb.state, cwd.to_str().unwrap()).unwrap();
        assert!(cwd.is_dir());
    }
}

#[test]
fn concurrent_first_missions_share_one_default_workspace() {
    let sb = Sandbox::new();
    let other = AppState::new(
        sb.state.config_dir.clone(),
        sb.state.get_settings(),
        sb.state.env(),
        sb.state.tokens.clone(),
    );
    let start = std::sync::Barrier::new(2);
    let create = |core| {
        start.wait();
        new_mission(core, None).unwrap()
    };
    let ((ws, first), (other_ws, second)) = std::thread::scope(|scope| {
        let first = scope.spawn(|| create(&sb.state));
        let second = create(&other);
        (first.join().unwrap(), second)
    });
    assert_eq!(ws, other_ws);
    assert_ne!(first.id, second.id);
    let workspaces = sb.state.saved_workspaces().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].name, "Default");
    assert_eq!(workspaces[0].id, ws);
    let saved = list(&sb.state, &ws).unwrap().sets;
    assert!(saved.contains(&first) && saved.contains(&second));
}

#[test]
fn a_chat_folder_stays_with_its_session_and_is_kept_on_reopen() {
    let (sb, ws, _, path) = setup();
    let set = adopt(&sb.state, &ws, "Renewal", &[path]).unwrap();
    let root = chat_root(&sb.state, &ws, &set.id).unwrap();
    let first = root.join("first");
    let second = root.join("second");
    let cwd = first.to_str().unwrap();
    assert_eq!(
        chat_owner(&sb.state, cwd),
        Some((ws.as_str(), set.id.as_str()))
    );
    assert!(chat_owner(&sb.state, root.to_str().unwrap()).is_none());
    assert!(chat_root(&sb.state, &ws, "..").is_none());
    assert!(prepare_chat(&sb.state, root.join("..").to_str().unwrap()).is_err());
    prepare_chat(&sb.state, cwd).unwrap();
    fs::write(first.join("brief.md"), "Remember this").unwrap();
    prepare_chat(&sb.state, second.to_str().unwrap()).unwrap();
    prepare_chat(&sb.state, cwd).unwrap();
    assert_eq!(
        fs::read_to_string(first.join("brief.md")).unwrap(),
        "Remember this"
    );
    assert!(fs::read_dir(&second).unwrap().next().is_none());
    let repos = chat_repos(&sb.state, &ws, &set.id).unwrap();
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0].path, set.members[0].path);
    remove_chat_dir(&sb.state, cwd).unwrap();
    assert!(!first.exists());
    assert!(second.exists());
}

#[test]
fn work_requires_an_active_member_with_a_trusted_branch() {
    use crate::council::marks;

    let (sb, ws, _, path) = setup();
    let set = adopt(&sb.state, &ws, "Renewal", &[path]).unwrap();
    let member = &set.members[0];
    let check = |repo| worker_checkout(&sb.state, &ws, &set.id, repo);
    assert!(
        check(&member.path)
            .unwrap_err()
            .to_string()
            .contains("Agents may not work here")
    );
    marks::mark_repo(&sb.state, &member.repo).unwrap();
    assert_eq!(check(&member.path).unwrap().path, member.path);
    assert!(
        check(&member.repo)
            .unwrap_err()
            .to_string()
            .contains("worktree of this session")
    );
    archive(&sb.state, &ws, &set.id).unwrap();
    assert!(check(&member.path).is_err());
}

#[test]
fn adopts_without_touching_the_checkout_and_renames_by_id() {
    let (sb, ws, repo, path) = setup();
    let before = sb.git(&repo, &["worktree", "list", "--porcelain"]);
    assert!(list(&sb.state, &ws).unwrap().sets.is_empty());
    let set = adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    assert_eq!(set.name, "Renewal");
    let member = &set.members[0];
    assert_eq!(member.branch.as_deref(), Some("renewal"));
    assert_eq!(member.base_sha, sb.git(&repo, &["rev-parse", "HEAD"]));
    assert_eq!(sb.git(&repo, &["worktree", "list", "--porcelain"]), before);
    rename(&sb.state, &ws, &set.id, "New label").unwrap();
    let reloaded = list(&sb.state, &ws).unwrap().sets.remove(0);
    assert_eq!(reloaded.id, set.id);
    assert_eq!(reloaded.name, "New label");
    assert_eq!(reloaded.members, set.members);
    assert!(rename(&sb.state, &ws, MAIN, "Other").is_err());
}

#[test]
fn a_mission_is_named_once_and_never_over_the_owner() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let named = |label| name_mission(&sb.state, &ws, &set.id, label, None).map(|n| n.name);
    assert!(named(" ").is_err());
    assert_eq!(named(" Faster search ").unwrap(), "Faster search");
    assert_eq!(named("Again").unwrap(), "Again");
    let (_, other) = new_mission(&sb.state, Some(&ws)).unwrap();
    rename(&sb.state, &ws, &other.id, "Owner's").unwrap();
    let refused = name_mission(&sb.state, &ws, &other.id, "Agent's", None).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "The owner named this session; keep its name."
    );
    // A manifest from before `by_agent` existed counts as named by the owner.
    let (_, legacy) = new_mission(&sb.state, Some(&ws)).unwrap();
    let manifest = provision::path(&sb.state, &ws, &legacy.id).unwrap();
    let mut saved: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    saved["name"] = "Legacy".into();
    saved.as_object_mut().unwrap().remove("by_agent");
    saved.as_object_mut().unwrap().remove("prompted");
    fs::write(&manifest, serde_json::to_vec_pretty(&saved).unwrap()).unwrap();
    let refused = name_mission(&sb.state, &ws, &legacy.id, "Agent's", None).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "The owner named this session; keep its name."
    );
    let mut names: Vec<_> = list(&sb.state, &ws)
        .unwrap()
        .sets
        .into_iter()
        .map(|s| s.name)
        .collect();
    names.sort();
    assert_eq!(names, ["Again", "Legacy", "Owner's"]);
}

#[test]
fn a_first_prompt_names_a_mission_until_the_agent_or_the_owner_does() {
    let sb = Sandbox::new();
    let (ws, set) = new_mission(&sb.state, None).unwrap();
    let by_prompt = |id: &str, text: &str| name_by_prompt(&sb.state, &ws, id, text);
    assert!(by_prompt(&set.id, "\n ").is_err());
    let long = format!("\n Fix\tthe search {}\nand more", "x".repeat(80));
    let named = by_prompt(&set.id, &long).unwrap();
    assert!(named.starts_with("Fix the search x") && named.ends_with('…'));
    assert_eq!(named.chars().count(), 61);
    assert!(by_prompt(&set.id, "Second prompt").is_err());
    let agent = |label| name_mission(&sb.state, &ws, &set.id, label, None).map(|n| n.name);
    assert_eq!(agent("Faster search").unwrap(), "Faster search");
    assert_eq!(agent("Again").unwrap(), "Again");
    rename(&sb.state, &ws, &set.id, "Mine now").unwrap();
    assert_eq!(
        agent("Third").unwrap_err().to_string(),
        "The owner named this session; keep its name."
    );
    let (_, other) = new_mission(&sb.state, Some(&ws)).unwrap();
    by_prompt(&other.id, "Try it").unwrap();
    rename(&sb.state, &ws, &other.id, "Owner's").unwrap();
    assert!(name_mission(&sb.state, &ws, &other.id, "Agent's", None).is_err());
}

#[test]
fn assembly_previews_without_writes_and_keeps_ready_worktrees_on_cancel() {
    use crate::host::{AssembleAct, AssembleRepo};
    use crate::state::Cancel;
    use std::sync::atomic::Ordering;

    let (sb, ws, repo, _) = setup();
    let web = sb.clone_pair("web");
    sb.state
        .add_folder(Some(ws.clone()), web.display().to_string())
        .unwrap();
    let repos = assembly_repositories(&sb.state, &ws).unwrap();
    assert_eq!(repos.len(), 2);
    let row = |path: &Path, branch: Option<&str>| AssembleRepo {
        repo: repos
            .iter()
            .find(|r| real(Path::new(&r.path)) == real(path))
            .unwrap()
            .path
            .clone(),
        branch: branch.map(str::to_string),
        base: Some("HEAD".into()),
    };
    let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
    let file = root(&sb.state)
        .join(&ws)
        .join("sessions")
        .join(&set.id)
        .join(MANIFEST);
    let mut act = AssembleAct {
        branch: Some("mission/topic".into()),
        repos: vec![row(&repo, None), row(&web, Some("mission/web"))],
        scope: None,
    };
    let preview = |act: &AssembleAct| preview_assembly(&sb.state, &ws, &set.id, act);
    let plan = preview(&act).unwrap();
    assert_eq!(manifest(&file).unwrap(), Some(set.clone()));
    assert!(plan.worktrees.iter().all(|w| !Path::new(&w.path).exists()));
    let mut invalid = act.clone();
    invalid.repos[1].repo = sb.path("seed").display().to_string();
    assert!(
        preview(&invalid)
            .unwrap_err()
            .to_string()
            .contains("outside")
    );
    invalid.repos[1] = invalid.repos[0].clone();
    assert!(preview(&invalid).unwrap_err().to_string().contains("once"));

    let cancel = Cancel::default();
    let apply = |act: &AssembleAct, plan: &Assembly, progress: &(dyn Fn(&str) + Sync)| {
        assemble(&sb.state, &ws, &set.id, act, plan, &cancel, progress)
    };
    sb.git(&repo, &["branch", "mission/topic"]);
    assert!(
        apply(&act, &plan, &|_| {})
            .unwrap_err()
            .to_string()
            .contains("plan changed")
    );
    assert_eq!(manifest(&file).unwrap(), Some(set.clone()));
    sb.git(&repo, &["branch", "-D", "mission/topic"]);

    rename(&sb.state, &ws, &set.id, "Named meanwhile").unwrap();
    let partial = apply(&act, &plan, &|line| {
        if line == "Ready" {
            cancel.store(true, Ordering::SeqCst);
        }
    })
    .unwrap();
    assert!(partial.listed());
    assert_eq!(partial.name, "Named meanwhile");
    assert_eq!(partial.members[0].stage, Stage::Ready);
    assert_eq!(partial.members[1].stage, Stage::Pending);
    assert!(Path::new(&partial.members[0].path).is_dir());
    assert!(!Path::new(&partial.members[1].path).exists());
    assert_eq!(
        partial.members[1].base_ref(),
        ComparisonBase::Selected {
            reference: "main".into(),
            sha: Ok(sb.git(&web, &["rev-parse", "HEAD"])),
        }
    );

    cancel.store(false, Ordering::SeqCst);
    sb.commit(&web, "upstream", "new base\n", "Advance main");
    act.branch = None;
    act.repos.remove(0);
    let plan = preview(&act).unwrap();
    let done = apply(&act, &plan, &|_| {}).unwrap();
    assert_eq!(done.default_branch(), Some("mission/topic"));
    assert_eq!(done.members[0], partial.members[0]);
    assert_eq!(done.members[1].stage, Stage::Ready);
    assert_eq!(done.members[1].branch.as_deref(), Some("mission/web"));
    assert_eq!(done.members[1].base_ref(), partial.members[1].base_ref());
}

#[test]
fn an_adopted_member_keeps_its_base_after_origin_moves() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    let original = sb.git(&repo, &["rev-parse", "HEAD"]);
    sb.commit(Path::new(&path), "work", "checkout\n", "checkout work");
    let release = sb.commit(&repo, "release", "release\n", "release work");
    sb.git(&repo, &["update-ref", "refs/remotes/origin/main", &release]);
    sb.git(
        &repo,
        &["update-ref", "refs/remotes/origin/release", &release],
    );
    sb.git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/release",
        ],
    );

    let reloaded = list(&sb.state, &ws).unwrap().sets.remove(0);
    assert_eq!(reloaded, set);
    let base = crate::api::compare_session_base(&sb.state, &reloaded.members[0]).unwrap();
    assert_eq!(base.reference, "origin/HEAD");
    let cmp = base.comparison.unwrap();
    assert_eq!(cmp.merge_base, original);
    assert_eq!(
        (cmp.ahead, cmp.behind),
        (1, 1),
        "by the target as it is now"
    );

    let empty = drop_member(&sb.state, &ws, &set.id, &set.members[0].repo).unwrap();
    assert!(empty.listed());
    let added = add_existing(&sb.state, &ws, &set.id, &path).unwrap();
    let base = crate::api::compare_session_base(&sb.state, &added.members[0]).unwrap();
    assert_eq!(base.reference, "origin/HEAD");
    let cmp = base.comparison.unwrap();
    assert_eq!((cmp.ahead, cmp.behind), (1, 1));
}

/// A mission on a new branch that goes from `base`, with one commit, before its acceptance.
fn worked(sb: &Sandbox, ws: &str, repo: &Path, branch: &str, base: Option<&str>) -> Workset {
    let set = begin(
        &sb.state,
        ws,
        branch,
        branch,
        &[request(repo, branch, base)],
    )
    .unwrap();
    let cancel = crate::state::Cancel::default();
    let of = &set.members[0].repo;
    let set = provision(&sb.state, job(ws, &set.id, of, &cancel), None).unwrap();
    sb.commit(Path::new(&set.members[0].path), branch, "one", "work");
    set
}

#[test]
fn work_begun_from_the_main_checkout_goes_to_the_branch_that_was_there() {
    let (sb, ws, repo, _) = setup();
    sb.git(&repo, &["switch", "-qc", "develop"]);
    let set = worked(&sb, &ws, &repo, "fix", Some("HEAD"));
    sb.git(&repo, &["switch", "-qc", "another"]);
    let row = &acceptance::review(&sb.state, &ws, &set)[0];
    assert_eq!(row.target.as_deref(), Ok("develop"));
    assert!(row.can_merge(), "{row:?}");
}

#[test]
fn work_begun_from_no_branch_goes_to_the_default_one() {
    let (sb, ws, repo, _) = setup();
    let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
    sb.git(&repo, &["tag", "v1"]);
    sb.git(&repo, &["switch", "-q", "--detach"]);
    for (branch, base) in [("tag", "v1"), ("commit", &sha[..9]), ("checkout", "HEAD")] {
        let set = worked(&sb, &ws, &repo, branch, Some(base));
        let row = &acceptance::review(&sb.state, &ws, &set)[0];
        assert_eq!(row.target.as_deref(), Ok("main"), "{base}");
        assert!(row.can_merge() && row.can_publish(), "{base}: {row:?}");
    }
}

#[test]
fn a_mission_knows_what_its_work_left_where_the_server_names_no_default_branch() {
    let (sb, ws, repo, _) = setup();
    sb.git(&repo, &["remote", "remove", "origin"]);
    sb.git(&repo, &["branch", "-qM", "trunk"]);
    let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
    let set = worked(&sb, &ws, &repo, "fix", None);
    let base = ComparisonBase::Selected {
        reference: "trunk".into(),
        sha: Ok(sha),
    };
    assert_eq!(set.members[0].base_ref(), base);
}

#[test]
fn a_pending_member_keeps_its_override_when_the_remote_ref_and_branch_change() {
    let (sb, ws, repo, path) = setup();
    let initial = sb.git(&repo, &["rev-parse", "HEAD"]);
    let head = sb.commit(Path::new(&path), "work", "checkout\n", "checkout work");
    sb.git(&repo, &["tag", "origin/release", &head]);
    sb.git(
        &repo,
        &["update-ref", "refs/remotes/origin/release", &initial],
    );
    let req = request(&repo, "planned", Some("origin/release"));
    let set = mission(&sb.state, &ws, "Planned", std::slice::from_ref(&req)).unwrap();
    assert_eq!(
        set.members[0].base_ref(),
        ComparisonBase::Selected {
            reference: "origin/release".into(),
            sha: Ok(initial),
        }
    );

    sb.git(&repo, &["update-ref", "refs/remotes/origin/release", &head]);
    let cancel = crate::state::Cancel::default();
    let renamed = provision(
        &sb.state,
        job(&ws, &set.id, &req.repo, &cancel),
        Some("different"),
    )
    .unwrap();
    let member = &renamed.members[0];
    assert_eq!(member.stage, Stage::Ready, "{:?}", member.error);
    assert_eq!(member.branch.as_deref(), Some("different"));
    assert_eq!(member.base_ref(), set.members[0].base_ref());
    let cmp = crate::api::compare_session_base(&sb.state, member)
        .unwrap()
        .comparison
        .unwrap();
    assert_eq!((cmp.ahead, cmp.behind), (0, 0), "the target has the work");
}

#[test]
fn without_the_server_s_default_branch_the_base_is_one_that_is_there() {
    let (sb, ws, repo, path) = setup();
    sb.git(
        &repo,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    sb.git(&repo, &["tag", "origin/HEAD"]);
    let set = adopt(&sb.state, &ws, "Renewal", &[path]).unwrap();
    sb.git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );

    let base = crate::api::compare_session_base(&sb.state, &set.members[0]).unwrap();
    assert_eq!(base.reference, "origin/main");
    assert_eq!(base.comparison.unwrap().ahead, 0);
}

#[test]
fn ownership_survives_reloading_and_applies_across_workspaces() {
    let (sb, ws, repo, path) = setup();
    adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    let second = sb.state.save_workspace("Other".into(), None).unwrap();
    sb.state
        .add_folder(Some(second.clone()), repo.display().to_string())
        .unwrap();
    let core = AppState::new(
        sb.state.config_dir.clone(),
        sb.state.get_settings(),
        sb.state.env(),
        sb.state.tokens.clone(),
    );
    assert_eq!(list(&core, &ws).unwrap().sets.len(), 1);
    for workspace in [&ws, &second] {
        let error = adopt(&core, workspace, "Also mine", std::slice::from_ref(&path)).unwrap_err();
        assert!(error.to_string().contains("Owned by Renewal"));
    }
    assert!(list(&core, &second).unwrap().sets.is_empty());
}

#[test]
fn running_instances_use_new_claims_and_release_removed_workspaces() {
    let (sb, first, repo, path) = setup();
    let instance = || {
        AppState::new(
            sb.state.config_dir.clone(),
            sb.state.get_settings(),
            sb.state.env(),
            sb.state.tokens.clone(),
        )
    };
    let before_creation = instance();
    let second = sb.state.save_workspace("Second".into(), None).unwrap();
    sb.state
        .add_folder(Some(second.clone()), repo.display().to_string())
        .unwrap();
    let before_removal = instance();
    let paths = &[path];
    adopt(&sb.state, &second, "Mine", paths).unwrap();
    let conflict = adopt(&before_creation, &first, "Other", paths).unwrap_err();
    assert!(conflict.to_string().contains("Owned by Mine"));
    before_creation.set_block("unrelated", true).unwrap();
    assert!(adopt(&before_creation, &first, "Other", paths).is_err());

    sb.state.remove_workspace(second.clone()).unwrap();
    before_removal.set_block("another", true).unwrap();
    assert!(adopt(&before_removal, &second, "Removed workspace", paths).is_err());
    adopt(&before_removal, &first, "Released", paths).unwrap();
    assert!(list(&sb.state, &second).unwrap().sets.is_empty());
}

#[test]
fn a_fix_is_refused_by_its_record_and_the_selection_is_atomic() {
    let (sb, ws, repo, path) = setup();
    let other = sb.path("free").display().to_string();
    sb.git(&repo, &["worktree", "add", "-b", "free", &other]);
    let common = crate::council::run::common(&sb.state, &repo).unwrap();
    let old = common.join("detached/panels");
    let record = Record::create(&old.join("task/round")).unwrap();
    record
        .append(
            0,
            &Event::Fix {
                finding: "f1".into(),
                branch: "renewal".into(),
                tree: path.clone(),
                base: sb.git(&repo, &["rev-parse", "HEAD"]),
            },
        )
        .unwrap();
    let error = adopt(&sb.state, &ws, "Fix", &[other, path]).unwrap_err();
    assert!(error.to_string().contains("A Fix's worktree"));
    assert!(list(&sb.state, &ws).unwrap().sets.is_empty());
    assert!(old.is_dir(), "reading old Fix records leaves them in place");
}

#[test]
fn council_worktrees_are_refused_without_records() {
    let (sb, ws, repo, free) = setup();
    let trees = sb.state.data_dir.join("trees");
    fs::create_dir_all(&trees).unwrap();
    let path = trees.join("finder").display().to_string();
    sb.git(&repo, &["worktree", "add", "-b", "ordinary-branch", &path]);
    let error = adopt(&sb.state, &ws, "Council", &[free.clone(), path]).unwrap_err();
    assert!(error.to_string().contains("worktree"), "{error}");
    assert!(list(&sb.state, &ws).unwrap().sets.is_empty());
    adopt(&sb.state, &ws, "Free", &[free]).unwrap();
}

#[test]
fn prefixes_alone_are_free_but_a_recorded_finder_branch_is_reserved() {
    let (sb, ws, repo, _) = setup();
    for (name, branch) in [
        ("fix", "detached-fix/docs"),
        ("run", "detached-run/docs"),
        ("kept", "kept"),
    ] {
        let path = sb.path(name).display().to_string();
        sb.git(&repo, &["worktree", "add", "-b", branch, &path]);
        if name == "kept" {
            let common = crate::council::run::common(&sb.state, &repo).unwrap();
            let record = Record::create(&common.join("detached/council/task/round")).unwrap();
            record
                .append(
                    0,
                    &Event::Kept {
                        participant: "finder".into(),
                        branch: branch.into(),
                        dirty: false,
                    },
                )
                .unwrap();
            let err = adopt(&sb.state, &ws, name, &[path]).unwrap_err();
            assert!(err.to_string().contains("Council run"));
        } else {
            adopt(&sb.state, &ws, name, &[path]).unwrap();
        }
    }
}

#[test]
fn a_replacement_checkout_does_not_satisfy_the_old_registration() {
    let (sb, ws, repo, path) = setup();
    adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    fs::rename(&path, sb.path("moved")).unwrap();
    let other = sb.clone_pair("other");
    sb.git(&other, &["worktree", "add", "-b", "other", &path]);
    assert!(
        worktree::linked(&sb.state.env(), &repo).unwrap()[0]
            .prunable
            .is_none()
    );
    let set = list(&sb.state, &ws).unwrap().sets.remove(0);
    assert_eq!(set.members[0].state, MemberState::Unavailable);

    sb.state.remove_workspace(ws).unwrap();
    let ws = sb.state.save_workspace("New".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let error = adopt(&sb.state, &ws, "Wrong repo", &[path]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("does not match Git's registration"),
        "{error}"
    );
}

#[test]
fn workspace_removal_releases_claims_and_detaching_only_makes_members_unavailable() {
    let (sb, ws, repo, path) = setup();
    let folder = repo.display().to_string();
    let set = adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    sb.state.remove_folder(ws.clone(), folder.clone()).unwrap();
    let detached = list(&sb.state, &ws).unwrap().sets.remove(0);
    assert_eq!(detached.id, set.id);
    assert_eq!(detached.members[0].state, MemberState::Unavailable);
    sb.state
        .add_folder(Some(ws.clone()), folder.clone())
        .unwrap();
    assert_eq!(list(&sb.state, &ws).unwrap().sets, [set]);

    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    sb.state.add_folder(Some(other.clone()), folder).unwrap();
    sb.state.remove_workspace(ws).unwrap();
    assert!(Path::new(&path).is_dir());
    adopt(&sb.state, &other, "Renewal", &[path]).unwrap();
}

#[test]
fn listing_skips_bad_manifests_but_adoption_requires_them_all() {
    let (sb, ws, _, path) = setup();
    let set = adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    let bad = root(&sb.state).join(&ws).join("sessions/bad");
    fs::create_dir(&bad).unwrap();
    let bad = bad.join(MANIFEST);
    fs::write(&bad, "{").unwrap();
    let listing = list(&sb.state, &ws).unwrap();
    assert_eq!(listing.sets, [set]);
    assert_eq!(listing.problems.len(), 1);
    assert_eq!(listing.problems[0].file, bad);
    assert!(owned(&sb.state, None).is_err());
    assert!(adopt(&sb.state, &ws, "Other", &[path]).is_err());
    assert_eq!(fs::read_to_string(bad).unwrap(), "{");
}

#[test]
fn the_later_manifest_conflicts_even_in_another_workspace() {
    let (sb, ws, _, path) = setup();
    let first = adopt(&sb.state, &ws, "Renewal", &[path]).unwrap();
    let other = sb.state.save_workspace("Other".into(), None).unwrap();
    let mut later = first.clone();
    later.created += 1;
    later.id = "later".into();
    let dir = root(&sb.state)
        .join(&other)
        .join("sessions")
        .join(&later.id);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(MANIFEST);
    let saved = serde_json::to_vec(&later).unwrap();
    fs::write(&path, &saved).unwrap();
    assert_eq!(list(&sb.state, &ws).unwrap().sets, [first]);
    let listed = list(&sb.state, &other).unwrap().sets;
    assert_eq!(listed[0].members[0].state, MemberState::Conflict);
    assert_eq!(fs::read(path).unwrap(), saved);
}

#[test]
fn a_missing_worktree_stays_in_the_manifest_after_git_prunes_it() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    let manifest = root(&sb.state)
        .join(&ws)
        .join("sessions")
        .join(set.id)
        .join(MANIFEST);
    let saved = fs::read(&manifest).unwrap();
    fs::remove_dir_all(&path).unwrap();
    let trees = worktree::linked(&sb.state.env(), &repo).unwrap();
    assert!(trees[0].prunable.is_some());
    for _ in 0..2 {
        let sets = list(&sb.state, &ws).unwrap().sets;
        assert_eq!(sets[0].members[0].state, MemberState::Missing);
        assert_eq!(fs::read(&manifest).unwrap(), saved);
        sb.git(&repo, &["worktree", "prune", "--expire=now"]);
    }
}

#[test]
fn linked_preserves_branch_and_lock_reason() {
    let (sb, ws, repo, path) = setup();
    sb.git(&repo, &["worktree", "lock", "--reason", "in use", &path]);
    let trees = worktree::linked(&sb.state.env(), &repo).unwrap();
    assert_eq!(trees[0].branch.as_deref(), Some("renewal"));
    assert_eq!(trees[0].locked.as_deref(), Some("in use"));
    assert_eq!(
        candidates(&sb.state, &ws).unwrap()[0].refusal.as_deref(),
        Some("Locked")
    );
}

fn request(repo: &Path, branch: &str, base: Option<&str>) -> Request {
    Request {
        repo: repo.display().to_string(),
        branch: branch.into(),
        base: base.map(String::from),
    }
}

fn job<'a>(ws: &'a str, id: &'a str, repo: &'a str, cancel: &'a crate::state::Cancel) -> Job<'a> {
    Job {
        ws,
        id,
        repo,
        cancel,
        progress: &|_| {},
    }
}

#[test]
fn preview_uses_local_refs_and_create_tracks_a_branch_found_during_fetch() {
    let (sb, ws, repo, _) = setup();
    let mut request = request(&repo, "feature/arriving", Some("HEAD"));
    let check = preview(&sb.state, &ws, &request).unwrap();
    assert!(check.new_branch);
    assert!(!check.path.exists());
    assert!(
        sb.git(&repo, &["branch", "--list", "feature/arriving"])
            .is_empty()
    );

    let origin = sb.git(&repo, &["remote", "get-url", "origin"]);
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    sb.git(Path::new(&origin), &["branch", "feature/arriving", &head]);
    let other = sb.commit(&repo, "other", "other\n", "other");
    sb.git(&repo, &["branch", "origin/feature/arriving", &other]);
    assert!(preview(&sb.state, &ws, &request).unwrap().new_branch);
    let set = mission(&sb.state, &ws, "Arriving", std::slice::from_ref(&request)).unwrap();
    let cancel = crate::state::Cancel::default();
    let progress = std::sync::Mutex::new(Vec::new());
    let record = |line: &str| progress.lock().unwrap().push(line.to_owned());
    let set = provision(
        &sb.state,
        Job {
            progress: &record,
            ..job(&ws, &set.id, &request.repo, &cancel)
        },
        None,
    )
    .unwrap();
    assert_eq!(
        progress.lock().unwrap().first().map(String::as_str),
        Some("Working on api · feature/arriving")
    );
    let member = &set.members[0];
    assert!(set.visible());
    assert_eq!(member.stage, Stage::Ready);
    assert_eq!(member.base_sha, head);
    assert_eq!(
        sb.git(
            Path::new(&member.path),
            &["rev-parse", "--symbolic-full-name", "@{upstream}"]
        ),
        "refs/remotes/origin/feature/arriving"
    );
    assert!(
        member
            .steps
            .iter()
            .any(|line| **line == *"Tracks origin/feature/arriving")
    );

    request.branch = "renewal".into();
    let error = preview(&sb.state, &ws, &request).unwrap_err().to_string();
    assert!(error.contains("already checked out"), "{error}");
}

#[test]
fn a_branch_of_a_worktree_that_is_gone_is_free_unless_a_mission_has_it() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    fs::remove_dir_all(&path).unwrap();
    let request = request(&repo, "renewal", None);
    preview(&sb.state, &ws, &request).unwrap();
    let made = mission(&sb.state, &ws, "Again", std::slice::from_ref(&request)).unwrap();
    let cancel = crate::state::Cancel::default();
    let make = || {
        let job = job(&ws, &made.id, &request.repo, &cancel);
        provision(&sb.state, job, None).map(|set| set.members[0].clone())
    };
    let held = make().map_or_else(|e| e.to_string(), |m| m.error.unwrap());
    assert!(held.contains("the mission Renewal"), "{held}");
    archive(&sb.state, &ws, &set.id).unwrap();
    assert_eq!(make().unwrap().stage, Stage::Ready);
}

#[test]
fn a_worktree_made_while_its_server_is_away_says_that_the_fetch_failed() {
    let (sb, ws, repo, _) = setup();
    sb.git(&repo, &["remote", "set-url", "origin", "gone"]);
    let request = request(&repo, "offline", Some("HEAD"));
    let set = mission(&sb.state, &ws, "Offline", std::slice::from_ref(&request)).unwrap();
    let cancel = crate::state::Cancel::default();
    let set = provision(&sb.state, job(&ws, &set.id, &request.repo, &cancel), None).unwrap();
    let member = &set.members[0];
    assert_eq!(member.stage, Stage::Ready);
    let failed = |step: &Step| matches!(step, Step::FetchFailed(_));
    assert!(member.steps.iter().any(failed), "{:?}", member.steps);
}

#[test]
fn session_base_provisions_from_the_remote_recipe_ref() {
    use crate::store::{Kind, RepoStore};

    let (sb, ws, repo, _) = setup();
    sb.git(&repo, &["tag", "origin/release"]);
    let release = sb.commit(&repo, "release", "release\n", "release work");
    sb.git(&repo, &["push", "-q", "origin", "HEAD:refs/heads/release"]);
    RepoStore::open(&sb.state, &repo)
        .unwrap()
        .write(
            &sb.state,
            Kind::Recipes,
            worktree::RECIPE,
            &[(PathBuf::new(), b"base = \"release\"\n".to_vec())].into(),
        )
        .unwrap();
    let request = request(&repo, "next", None);
    let preview = preview(&sb.state, &ws, &request).unwrap();
    assert_eq!(preview.decision, "New branch from origin/release");
    assert!(
        preview
            .bases
            .iter()
            .any(|r| r == "refs/remotes/origin/release")
    );
    let set = mission(&sb.state, &ws, "Next", std::slice::from_ref(&request)).unwrap();
    let cancel = crate::state::Cancel::default();
    let set = provision(&sb.state, job(&ws, &set.id, &request.repo, &cancel), None).unwrap();
    assert_eq!(set.members[0].base_sha, release);
    assert_eq!(
        set.members[0].base_ref(),
        ComparisonBase::Selected {
            reference: "origin/release".into(),
            sha: Ok(release),
        }
    );
}

#[test]
fn retry_install_keeps_earlier_work_and_archive_recreates_only_removed_trees() {
    use crate::store::{Files, Kind, RepoStore};

    let (sb, ws, repo, _) = setup();
    sb.commit(&repo, ".gitignore", ".env\n.installed\n", "ignore");
    fs::write(repo.join(".env"), "first").unwrap();
    let write_recipe = |script: &str| {
        let recipe = format!("copies = [\".env\"]\ninstall = \"{script}\"\n");
        let files: Files = [(PathBuf::new(), recipe.into_bytes())].into();
        let store = RepoStore::open(&sb.state, &repo).unwrap();
        for item in store.list(&sb.state, Kind::Recipes).unwrap() {
            fs::remove_file(item.unwrap().path).unwrap();
        }
        store
            .write(&sb.state, Kind::Recipes, worktree::RECIPE, &files)
            .unwrap();
    };
    write_recipe("exit 1");
    let request = request(&repo, "feature/retry", None);
    let set = mission(&sb.state, &ws, "Retry", std::slice::from_ref(&request)).unwrap();
    let id = set.id.clone();
    let cancel = crate::state::Cancel::default();
    let run = || provision(&sb.state, job(&ws, &id, &request.repo, &cancel), None).unwrap();
    let partial = run();
    let m = &partial.members[0];
    let path = PathBuf::from(&m.path);
    assert_eq!(m.stage, Stage::Install);
    assert_eq!(m.state, MemberState::InstallFailed);
    assert!(m.error.as_deref().unwrap().contains("exit 1"));
    assert_eq!(fs::read_to_string(path.join(".env")).unwrap(), "first");
    assert_eq!(list(&sb.state, &ws).unwrap().sets[0].members[0], *m);

    fs::write(repo.join(".env"), "second").unwrap();
    write_recipe("echo ok > .installed");
    let installed = run();
    assert_eq!(installed.members[0].stage, Stage::Ready);
    assert!(path.join(".installed").exists());
    assert_eq!(fs::read_to_string(path.join(".env")).unwrap(), "first");
    fs::write(path.join("draft"), "keep").unwrap();
    assert!(archive(&sb.state, &ws, &id).unwrap().archived.is_some());
    assert!(
        resume(&sb.state, &ws, &id, false)
            .unwrap()
            .archived
            .is_none()
    );
    assert_eq!(fs::read_to_string(path.join("draft")).unwrap(), "keep");

    archive(&sb.state, &ws, &id).unwrap();
    let rows = cleanup_preview(&sb.state, &ws, &id).unwrap();
    let preview = rows[0].1.as_ref().unwrap();
    assert_eq!(preview.untracked, 1);
    assert!(preview.ignored.iter().any(|p| p == ".env"));
    let kept = remove(
        &sb.state,
        job(&ws, &id, &request.repo, &cancel),
        false,
        false,
    )
    .unwrap();
    assert!(
        kept.members[0]
            .error
            .as_deref()
            .unwrap()
            .contains("has changes")
    );
    assert!(path.join("draft").exists());
    let removed = remove(
        &sb.state,
        job(&ws, &id, &request.repo, &cancel),
        true,
        false,
    )
    .unwrap();
    assert_eq!(removed.members[0].stage, Stage::Removed);
    assert!(!path.exists());
    assert!(resume(&sb.state, &ws, &id, false).is_err());
    assert!(
        resume(&sb.state, &ws, &id, true)
            .unwrap()
            .archived
            .is_some()
    );
    assert_eq!(run().members[0].stage, Stage::Ready);
    assert!(
        resume(&sb.state, &ws, &id, false)
            .unwrap()
            .archived
            .is_none()
    );
    assert!(path.is_dir());
    assert!(!path.join("draft").exists());
    assert_eq!(fs::read_to_string(path.join(".env")).unwrap(), "second");
}

#[test]
fn an_archived_claim_is_kept_and_a_removed_path_cannot_reclaim_another_set() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Original", std::slice::from_ref(&path)).unwrap();
    archive(&sb.state, &ws, &set.id).unwrap();
    assert!(adopt(&sb.state, &ws, "Other", std::slice::from_ref(&path)).is_err());
    let cancel = crate::state::Cancel::default();
    let repo_name = &set.members[0].repo;
    let removed = remove(
        &sb.state,
        job(&ws, &set.id, repo_name, &cancel),
        false,
        false,
    )
    .unwrap();
    assert_eq!(removed.members[0].stage, Stage::Removed);
    sb.git(&repo, &["worktree", "add", &path, "renewal"]);
    let other = adopt(&sb.state, &ws, "Other", std::slice::from_ref(&path)).unwrap();
    assert!(resume(&sb.state, &ws, &set.id, true).is_err());
    assert!(
        provision(&sb.state, job(&ws, &set.id, repo_name, &cancel), None)
            .unwrap()
            .members[0]
            .error
            .is_some()
    );
    assert!(Path::new(&other.members[0].path).exists());
}

#[test]
fn a_cancelled_member_leaves_created_worktrees_and_pending_requests_in_the_journal() {
    let (sb, ws, repo, _) = setup();
    let second = sb.clone_pair("web");
    sb.state
        .add_folder(Some(ws.clone()), second.display().to_string())
        .unwrap();
    let requests = [
        request(&repo, "feature/keep", None),
        request(&second, "feature/wait", None),
    ];
    let set = mission(&sb.state, &ws, "Partial", &requests).unwrap();
    let cancel = crate::state::Cancel::default();
    let first = provision(
        &sb.state,
        job(&ws, &set.id, &requests[0].repo, &cancel),
        None,
    )
    .unwrap();
    assert_eq!(first.members[0].stage, Stage::Ready);
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let cancelled = provision(
        &sb.state,
        job(&ws, &set.id, &requests[1].repo, &cancel),
        None,
    )
    .unwrap();
    let current = list(&sb.state, &ws).unwrap().sets.remove(0);
    assert_eq!(current, cancelled);
    assert!(current.visible());
    assert!(Path::new(&current.members[0].path).exists());
    assert_eq!(current.members[1].stage, Stage::Pending);
    assert!(!Path::new(&current.members[1].path).exists());
}

#[test]
fn resume_recreates_a_legacy_worktree_and_keeps_its_recorded_base() {
    let (sb, ws, repo, path) = setup();
    let mut set = adopt(&sb.state, &ws, "Missing", std::slice::from_ref(&path)).unwrap();
    set.members[0].comparison_base = None;
    let manifest = root(&sb.state)
        .join(&ws)
        .join("sessions")
        .join(&set.id)
        .join(MANIFEST);
    fs::write(manifest, serde_json::to_vec_pretty(&set).unwrap()).unwrap();
    let path = Path::new(&set.members[0].path);
    let head = sb.commit(path, "work", "work\n", "work");
    let reloaded = list(&sb.state, &ws).unwrap().sets.remove(0);
    let base = crate::api::compare_session_base(&sb.state, &reloaded.members[0]).unwrap();
    assert_eq!(base.reference, &set.members[0].base_sha[..7]);
    assert_eq!(base.comparison.unwrap().ahead, 1);
    archive(&sb.state, &ws, &set.id).unwrap();
    fs::remove_dir_all(path).unwrap();
    assert!(resume(&sb.state, &ws, &set.id, false).is_err());
    resume(&sb.state, &ws, &set.id, true).unwrap();
    let cancel = crate::state::Cancel::default();
    let result = provision(
        &sb.state,
        job(&ws, &set.id, &set.members[0].repo, &cancel),
        None,
    )
    .unwrap();
    assert_eq!(
        result.members[0].stage,
        Stage::Ready,
        "{:?}",
        result.members[0].error
    );
    assert_eq!(result.members[0].base_sha, head);
    assert_eq!(result.members[0].base_ref(), set.members[0].base_ref());
    assert!(
        resume(&sb.state, &ws, &set.id, false)
            .unwrap()
            .archived
            .is_none()
    );
    assert_eq!(sb.git(path, &["branch", "--show-current"]), "renewal");
    assert!(repo.is_dir());
}

#[test]
fn recreates_a_missing_worktree_under_a_symlinked_folder() {
    let sb = Sandbox::new();
    let real = sb.path("real");
    fs::create_dir(&real).unwrap();
    sb.clone_pair("real/api");
    let link = sb.path("link");
    crate::testutil::symlink_dir(&real, &link).unwrap();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), link.display().to_string())
        .unwrap();
    let repo = link.join("api");
    let req = request(&repo, "feature/sym", None);
    let set = mission(&sb.state, &ws, "Symlinked", &[req]).unwrap();
    let cancel = crate::state::Cancel::default();
    let ready = provision(
        &sb.state,
        job(&ws, &set.id, &set.members[0].repo, &cancel),
        None,
    )
    .unwrap();
    assert_eq!(ready.members[0].stage, Stage::Ready);
    let tree = Path::new(&ready.members[0].path);
    assert!(tree.is_dir());

    archive(&sb.state, &ws, &set.id).unwrap();
    fs::remove_dir_all(tree).unwrap();
    resume(&sb.state, &ws, &set.id, true).unwrap();
    let recreated = provision(
        &sb.state,
        job(&ws, &set.id, &ready.members[0].repo, &cancel),
        None,
    )
    .unwrap();
    assert_eq!(
        recreated.members[0].stage,
        Stage::Ready,
        "{:?}",
        recreated.members[0].error
    );
    assert!(tree.is_dir());
    assert!(
        resume(&sb.state, &ws, &set.id, false)
            .unwrap()
            .archived
            .is_none()
    );

    sb.state
        .add_folder(Some(ws.clone()), real.display().to_string())
        .unwrap();
    sb.state
        .remove_folder(ws.clone(), link.display().to_string())
        .unwrap();
    let extra = sb.path("extra-wt");
    let extra_s = extra.display().to_string();
    sb.git(
        &real.join("api"),
        &["worktree", "add", "-b", "extra", &extra_s],
    );
    let dup = add_existing(&sb.state, &ws, &set.id, &extra_s).unwrap_err();
    assert!(dup.to_string().contains("already in the session"), "{dup}");
}

#[test]
fn ignored_only_members_are_clean_and_removed_without_force() {
    let (sb, ws, repo, _) = setup();
    sb.commit(&repo, ".gitignore", ".env.local\nnode_modules/\n", "ignore");
    let req = request(&repo, "feature/ignored", None);
    let set = mission(&sb.state, &ws, "Ignored", std::slice::from_ref(&req)).unwrap();
    let cancel = crate::state::Cancel::default();
    let set = provision(&sb.state, job(&ws, &set.id, &req.repo, &cancel), None).unwrap();
    let path = PathBuf::from(&set.members[0].path);
    fs::write(path.join(".env.local"), "KEEP=1").unwrap();
    fs::create_dir_all(path.join("node_modules/pkg")).unwrap();
    fs::write(
        path.join("node_modules/pkg/index.js"),
        "module.exports = 1;\n",
    )
    .unwrap();
    archive(&sb.state, &ws, &set.id).unwrap();
    let rows = cleanup_preview(&sb.state, &ws, &set.id).unwrap();
    let preview = rows[0].1.as_ref().unwrap();
    assert_eq!((preview.changes, preview.untracked), (0, 0));
    assert_eq!(preview.ignored, [".env.local", "node_modules/"]);
    assert!(preview.clean());
    let removed = remove(
        &sb.state,
        job(&ws, &set.id, &req.repo, &cancel),
        false,
        false,
    )
    .unwrap();
    assert_eq!(removed.members[0].stage, Stage::Removed);
    assert!(removed.members[0].error.is_none());
    assert!(!path.exists());
    assert_eq!(
        sb.git(&repo, &["branch", "--list", &req.branch]),
        req.branch
    );
}

#[test]
fn an_ignored_nested_repository_keeps_the_worktree_unless_forced() {
    let (sb, ws, repo, _) = setup();
    sb.commit(&repo, ".gitignore", "third_party/lib/\n", "ignore");
    let req = request(&repo, "feature/nested", None);
    let set = mission(&sb.state, &ws, "Nested", std::slice::from_ref(&req)).unwrap();
    let cancel = crate::state::Cancel::default();
    let set = provision(&sb.state, job(&ws, &set.id, &req.repo, &cancel), None).unwrap();
    let path = PathBuf::from(&set.members[0].path);
    let lib = path.join("third_party").join("lib");
    fs::create_dir_all(&lib).unwrap();
    sb.git(&lib, &["init", "-q"]);
    archive(&sb.state, &ws, &set.id).unwrap();
    let rows = cleanup_preview(&sb.state, &ws, &set.id).unwrap();
    let preview = rows[0].1.as_ref().unwrap();
    assert_eq!(preview.ignored_repos, ["third_party/lib/"]);
    assert!(!preview.clean());
    let plan = delete_preview(&sb.state, &ws, std::slice::from_ref(&set.id))
        .unwrap()
        .remove(0);
    assert!(matches!(&plan.rows[0].tree, Tree::Kept(why) if why.contains("third_party/lib/")));
    let kept = remove(
        &sb.state,
        job(&ws, &set.id, &req.repo, &cancel),
        false,
        false,
    )
    .unwrap();
    assert!(
        kept.members[0]
            .error
            .as_deref()
            .unwrap()
            .contains("ignored repositories")
    );
    assert!(lib.join(".git").exists());
}

#[test]
fn two_instances_cannot_provision_the_same_path_under_different_sessions() {
    let (sb, ws, repo, _) = setup();
    let stale = AppState::new(
        sb.state.config_dir.clone(),
        sb.state.get_settings(),
        sb.state.env(),
        sb.state.tokens.clone(),
    );
    let second = sb.state.save_workspace("Other".into(), None).unwrap();
    sb.state
        .add_folder(Some(second.clone()), repo.display().to_string())
        .unwrap();
    let req = request(&repo, "feature/claim", None);
    let plan = std::slice::from_ref(&req);
    let a = begin(&sb.state, &ws, "First", &req.branch, plan).unwrap();
    let b = begin(&stale, &second, "Second", &req.branch, plan).unwrap();
    let cancel = crate::state::Cancel::default();
    let a = provision(&sb.state, job(&ws, &a.id, &req.repo, &cancel), None).unwrap();
    let b = provision(&stale, job(&second, &b.id, &req.repo, &cancel), None).unwrap();
    assert!(a.visible());
    assert!(!b.visible());
    assert!(
        b.members[0]
            .error
            .as_deref()
            .unwrap()
            .contains("reserved by First")
    );
    assert!(Path::new(&a.members[0].path).exists());
}

#[test]
fn a_different_worktree_from_the_same_repository_cannot_replace_a_session_member() {
    for legacy in [false, true] {
        let (sb, ws, repo, path) = setup();
        let mut set = adopt(&sb.state, &ws, "Original", std::slice::from_ref(&path)).unwrap();
        if legacy {
            set.members[0].registration = None;
            set.members[0].generation = None;
            let file = root(&sb.state)
                .join(&ws)
                .join("sessions")
                .join(&set.id)
                .join(MANIFEST);
            fs::write(file, serde_json::to_vec(&set).unwrap()).unwrap();
        }
        let moved = sb.path("other location");
        sb.git(
            &repo,
            &["worktree", "move", &path, &moved.to_string_lossy()],
        );
        let second = sb.path("second");
        sb.git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "different",
                &second.to_string_lossy(),
            ],
        );
        sb.git(
            &repo,
            &["worktree", "move", &second.to_string_lossy(), &path],
        );
        assert_eq!(
            list(&sb.state, &ws).unwrap().sets[0].members[0].state,
            MemberState::Unavailable
        );
        let cancel = crate::state::Cancel::default();
        let result = remove(
            &sb.state,
            job(&ws, &set.id, &set.members[0].repo, &cancel),
            true,
            true,
        );
        assert!(result.is_err(), "{result:?}");
        assert!(moved.exists());
        assert!(Path::new(&path).exists());
        assert_eq!(
            sb.git(Path::new(&path), &["branch", "--show-current"]),
            "different"
        );
        if !legacy {
            let candidate = candidates(&sb.state, &ws)
                .unwrap()
                .into_iter()
                .find(|c| real(Path::new(&c.path)) == real(&moved))
                .unwrap();
            assert_eq!(candidate.refusal.as_deref(), Some("Owned by Original"));
        }
    }
}

#[test]
fn a_legacy_registration_is_recorded_before_its_branch_changes() {
    let (sb, ws, _, path) = setup();
    let mut set = adopt(&sb.state, &ws, "Original", std::slice::from_ref(&path)).unwrap();
    set.members[0].registration = None;
    set.members[0].generation = None;
    let file = root(&sb.state)
        .join(&ws)
        .join("sessions")
        .join(&set.id)
        .join(MANIFEST);
    fs::write(&file, serde_json::to_vec(&set).unwrap()).unwrap();
    assert_eq!(
        list(&sb.state, &ws).unwrap().sets[0].members[0].state,
        MemberState::Ready
    );
    // A child that another test forks can hold the lock for a moment, and a list then writes nothing.
    assert!((0..100).any(|_| {
        list(&sb.state, &ws).unwrap();
        let kept = manifest(&file).unwrap().unwrap();
        kept.members[0].registration.is_some()
    }));
    sb.git(Path::new(&path), &["branch", "-m", "renamed"]);
    let archived = archive(&sb.state, &ws, &set.id).unwrap();
    assert_eq!(archived.members[0].branch.as_deref(), Some("renamed"));
    assert!(
        resume(&sb.state, &ws, &set.id, false)
            .unwrap()
            .archived
            .is_none()
    );
}

#[test]
fn a_detached_member_is_never_removed_even_if_its_worktree_is_clean() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(
        &sb.state,
        &ws,
        "Detached commits",
        std::slice::from_ref(&path),
    )
    .unwrap();
    let path = Path::new(&path);
    sb.git(path, &["checkout", "--detach"]);
    sb.commit(path, "local.txt", "unique", "detached change");
    let head = sb.git(path, &["rev-parse", "HEAD"]);
    let original = sb.git(&repo, &["rev-parse", "renewal"]);
    assert_ne!(head, original);
    archive(&sb.state, &ws, &set.id).unwrap();
    let rows = cleanup_preview(&sb.state, &ws, &set.id).unwrap();
    assert!(rows[0].1.as_ref().unwrap().detached);
    assert!(!rows[0].1.as_ref().unwrap().clean());
    let cancel = crate::state::Cancel::default();
    let refused = remove(
        &sb.state,
        job(&ws, &set.id, &set.members[0].repo, &cancel),
        true,
        false,
    )
    .unwrap();
    assert!(
        refused.members[0]
            .error
            .as_deref()
            .unwrap()
            .contains("detached HEAD")
    );
    assert_eq!(sb.git(path, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        fs::read_to_string(path.join("local.txt")).unwrap(),
        "unique"
    );
}

#[test]
fn cancelled_before_any_checkout_never_appears_as_a_session() {
    let (sb, ws, repo, _) = setup();
    let req = request(&repo, "feature/cancel-all", None);
    let set = begin(
        &sb.state,
        &ws,
        "Cancelled",
        &req.branch,
        std::slice::from_ref(&req),
    )
    .unwrap();
    let cancel = crate::state::Cancel::default();
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let result = provision(&sb.state, job(&ws, &set.id, &req.repo, &cancel), None).unwrap();
    assert!(result.members[0].error.is_some());
    assert!(list(&sb.state, &ws).unwrap().sets.is_empty());
    assert!(discard_draft(&sb.state, &ws, &set.id).unwrap());
    assert!(
        !root(&sb.state)
            .join(&ws)
            .join("sessions")
            .join(&set.id)
            .exists()
    );
}

#[test]
fn a_reused_git_admin_directory_does_not_reuse_session_ownership() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Original", std::slice::from_ref(&path)).unwrap();
    let member = &set.members[0];
    assert!(member.generation.is_some());
    sb.git(&repo, &["worktree", "remove", &path]);
    sb.git(&repo, &["worktree", "add", "-b", "unrelated", &path]);
    let tree = Path::new(&path);
    let git = sb.git(tree, &["rev-parse", "--absolute-git-dir"]);
    assert_eq!(
        member.registration.as_deref(),
        Some(real(Path::new(&git)).as_path())
    );
    assert_eq!(
        list(&sb.state, &ws).unwrap().sets[0].members[0].state,
        MemberState::Unavailable
    );
    let cancel = crate::state::Cancel::default();
    assert!(
        remove(
            &sb.state,
            job(&ws, &set.id, &member.repo, &cancel),
            true,
            false
        )
        .is_err()
    );
    assert_eq!(sb.git(tree, &["branch", "--show-current"]), "unrelated");

    // Even checking the original branch back out cannot revive the old ownership.
    sb.git(tree, &["checkout", "renewal"]);
    assert!(
        remove(
            &sb.state,
            job(&ws, &set.id, &member.repo, &cancel),
            true,
            false
        )
        .is_err()
    );
    assert!(tree.is_dir());
}

#[test]
fn mission_assembly_uses_the_approved_provider_and_keeps_it_for_removal() {
    use crate::host::{AssembleAct, AssembleRepo};
    use crate::plugins::{self, Scope};
    use crate::secrets;
    use crate::state::Cancel;
    use crate::store::{Files, Kind, RepoStore};

    let (sb, ws, repo, _) = setup();
    let from = sb.path("provider");
    fs::create_dir(&from).unwrap();
    let bin = sb.path("provider-bin");
    fs::create_dir(&bin).unwrap();
    let program = bin.join(format!("pg{}", std::env::consts::EXE_SUFFIX));
    fs::copy(crate::testutil::fake_pg(), &program).unwrap();
    let old = sb.state.env().path.clone();
    sb.state.env.write().unwrap().path =
        std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    let exe = program.file_name().unwrap().to_str().unwrap();
    fs::write(
        from.join("plugin.toml"),
        format!(
            "detached = 1\nid = \"db\"\nname = \"Test DB\"\n[worktree]\nprofile = \"dev\"\ninstall = [\"{exe}\", \"create-checkout\"]\nteardown = [\"{exe}\", \"drop-checkout\"]\n"
        ),
    ).unwrap();
    let plugin = plugins::install(&sb.state, &from, &Scope::Workspace(ws.clone())).unwrap();
    let req = request(&repo, "topic-db", None);
    assert!(
        preview(&sb.state, &ws, &req)
            .unwrap_err()
            .to_string()
            .contains("Test DB is off")
    );
    plugins::set_on(&sb.state, &plugin, true).unwrap();
    assert!(
        preview(&sb.state, &ws, &req)
            .unwrap_err()
            .to_string()
            .contains("review it first")
    );
    plugins::accept(&sb.state, &plugin).unwrap();

    let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
    let act = AssembleAct {
        branch: Some(req.branch.clone()),
        repos: vec![AssembleRepo {
            repo: assembly_repositories(&sb.state, &ws).unwrap()[0]
                .path
                .clone(),
            branch: None,
            base: None,
        }],
        scope: None,
    };
    let plan = preview_assembly(&sb.state, &ws, &set.id, &act).unwrap();
    assert!(
        plan.worktrees[0]
            .install
            .as_deref()
            .unwrap()
            .contains("create-checkout")
    );
    let cancel = Cancel::default();
    let apply = || assemble(&sb.state, &ws, &set.id, &act, &plan, &cancel, &|_| {});

    let store = RepoStore::open(&sb.state, &repo).unwrap();
    let files: Files = [(PathBuf::new(), b"".to_vec())].into();
    store
        .write(&sb.state, Kind::Recipes, worktree::RECIPE, &files)
        .unwrap();
    let recipe = store
        .list(&sb.state, Kind::Recipes)
        .unwrap()
        .remove(0)
        .unwrap()
        .path;
    assert!(
        preview(&sb.state, &ws, &req)
            .unwrap()
            .recipe
            .install
            .is_none()
    );
    assert!(apply().unwrap_err().to_string().contains("plan changed"));
    fs::remove_file(recipe).unwrap();

    let result = apply().unwrap();
    assert_eq!(
        result.members[0].stage,
        Stage::Ready,
        "{:?}",
        result.members[0].error
    );
    assert!(result.members[0].provider.is_some());
    let path = Path::new(&result.members[0].path);
    assert_eq!(
        secrets::values_for(&sb.state, "dev", path).unwrap(),
        [("DATABASE_NAME".into(), "topic-db".into())]
    );
    let dbs = bin.join("dbs.json");
    assert!(fs::read_to_string(&dbs).unwrap().contains("topic-db"));

    store
        .write(&sb.state, Kind::Recipes, worktree::RECIPE, &files)
        .unwrap();
    let rows = cleanup_preview(&sb.state, &ws, &set.id).unwrap();
    assert!(
        rows[0]
            .1
            .as_ref()
            .unwrap()
            .teardown
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .contains("drop-checkout")
    );
    let removed = remove(
        &sb.state,
        job(&ws, &set.id, &req.repo, &cancel),
        false,
        false,
    )
    .unwrap();
    assert_eq!(
        removed.members[0].stage,
        Stage::Removed,
        "{:?}",
        removed.members[0].error
    );
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(dbs).unwrap(), "[]");
    assert_eq!(sb.git(&repo, &["branch", "--list", "topic-db"]), "topic-db");
    fs::create_dir_all(path).unwrap();
    assert!(secrets::values_for(&sb.state, "dev", path).is_err());
}

#[test]
fn cleanup_refuses_a_member_replaced_after_inspection() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Renewal", &[path]).unwrap();
    let (expected, preview) = cleanup_preview(&sb.state, &ws, &set.id).unwrap().remove(0);
    assert!(preview.unwrap().clean());
    drop_member(&sb.state, &ws, &set.id, &expected.repo).unwrap();
    let replacement = sb.path("replacement").display().to_string();
    sb.git(
        &repo,
        &["worktree", "add", "-qb", "replacement", &replacement],
    );
    add_existing(&sb.state, &ws, &set.id, &replacement).unwrap();
    let cancel = crate::state::Cancel::default();
    let error = remove_checked(
        &sb.state,
        job(&ws, &set.id, &expected.repo, &cancel),
        true,
        true,
        Some(&expected),
    )
    .unwrap_err();
    assert!(error.to_string().contains("Inspect it again"));
    assert!(Path::new(&replacement).is_dir());
    assert!(Path::new(&expected.path).is_dir());
}

fn branches(sb: &Sandbox, repo: &Path) -> String {
    sb.git(repo, &["branch", "--format=%(refname:short)"])
}

#[test]
fn deleting_a_session_removes_clean_trees_merged_branches_and_the_record() {
    let said = crate::testutil::logged();
    let (sb, ws, api, merged_tree) = setup();
    let web = sb.clone_pair("web");
    sb.state
        .add_folder(Some(ws.clone()), web.display().to_string())
        .unwrap();
    let ahead_tree = sb.path("ahead checkout").display().to_string();
    sb.git(&web, &["worktree", "add", "-b", "ahead", &ahead_tree]);
    sb.commit(Path::new(&ahead_tree), "work.txt", "x", "work");
    let set = adopt(
        &sb.state,
        &ws,
        "Renewal",
        &[merged_tree.clone(), ahead_tree.clone()],
    )
    .unwrap();
    let history = root(&sb.state).join(&ws).join("work-history.json");
    fs::write(&history, "{}").unwrap();
    assert!(delete_record(&sb.state, &ws, &set.id).is_err());

    let plan = delete_preview(&sb.state, &ws, std::slice::from_ref(&set.id))
        .unwrap()
        .remove(0);
    assert!(plan.rows.iter().all(|r| r.tree == Tree::Clean));
    assert_eq!(
        plan.rows.iter().map(|r| r.merged).collect::<Vec<_>>(),
        [true, false]
    );
    assert!(
        Path::new(&merged_tree).exists(),
        "a preview removes nothing"
    );

    let left = delete_checkouts(&sb.state, &ws, &set.id, &Default::default()).unwrap();
    assert!(left.rows.iter().all(|r| r.tree == Tree::Gone));
    assert!(!Path::new(&merged_tree).exists() && !Path::new(&ahead_tree).exists());
    assert!(!branches(&sb, &api).contains("renewal"));
    assert!(branches(&sb, &web).contains("ahead"));

    delete_record(&sb.state, &ws, &set.id).unwrap();
    let said = said();
    let told = said.lines().filter(|l| l.contains(&set.id));
    let told: Vec<_> = told.filter_map(|l| l.split_once(" mission ")).collect();
    let of = format!("Mission {} [api, web]", set.id);
    // Its name may be the words of a prompt.
    assert!(
        told.iter()
            .all(|(_, l)| l.starts_with(&of) && !l.contains("Renewal"))
    );
    let ends = |end: &str| told.iter().any(|(_, l)| l.ends_with(end));
    assert!(ends(" is deleted") && ends(" goes to History"), "{told:?}");
    assert!(get(&sb.state, &ws, &set.id).is_err());
    assert!(!chat_root(&sb.state, &ws, &set.id).unwrap().exists());
    assert!(history.exists());
}

#[test]
fn deleting_a_session_keeps_a_dirty_worktree_its_branch_and_the_record() {
    let (sb, ws, api, path) = setup();
    let set = adopt(&sb.state, &ws, "Renewal", std::slice::from_ref(&path)).unwrap();
    archive(&sb.state, &ws, &set.id).unwrap();
    fs::write(Path::new(&path).join("draft"), "keep").unwrap();

    let plan = delete_preview(&sb.state, &ws, std::slice::from_ref(&set.id))
        .unwrap()
        .remove(0);
    assert!(matches!(plan.rows[0].tree, Tree::Kept(_)) && plan.keeps_record());
    let left = delete_checkouts(&sb.state, &ws, &set.id, &Default::default()).unwrap();
    assert!(left.keeps_record());
    assert!(Path::new(&path).join("draft").exists());
    assert!(branches(&sb, &api).contains("renewal"));
    assert!(delete_record(&sb.state, &ws, &set.id).is_err());
    assert!(get(&sb.state, &ws, &set.id).is_ok());
}

#[test]
fn deleting_a_session_removes_a_worktree_with_only_ignored_files() {
    let (sb, ws, api, _) = setup();
    sb.commit(&api, ".gitignore", "node_modules/\ndist/\n", "ignore");
    let tree = sb.path("ignored-tree").display().to_string();
    sb.git(&api, &["worktree", "add", "-qb", "build-only", &tree]);
    let set = adopt(&sb.state, &ws, "Build", std::slice::from_ref(&tree)).unwrap();
    archive(&sb.state, &ws, &set.id).unwrap();
    fs::create_dir_all(Path::new(&tree).join("node_modules/a")).unwrap();
    fs::write(Path::new(&tree).join("node_modules/a/index.js"), "").unwrap();
    fs::create_dir_all(Path::new(&tree).join("dist")).unwrap();
    fs::write(Path::new(&tree).join("dist/app.js"), "").unwrap();

    let plan = delete_preview(&sb.state, &ws, std::slice::from_ref(&set.id))
        .unwrap()
        .remove(0);
    assert_eq!(plan.rows[0].tree, Tree::Clean);
    assert_eq!(plan.rows[0].ignored, 2);
    assert!(!plan.keeps_record());

    let left = delete_checkouts(&sb.state, &ws, &set.id, &Default::default()).unwrap();
    assert_eq!(left.rows[0].tree, Tree::Gone);
    assert!(!left.keeps_record());
    assert!(!Path::new(&tree).exists());

    delete_record(&sb.state, &ws, &set.id).unwrap();
    assert!(get(&sb.state, &ws, &set.id).is_err());
}

#[test]
fn deleting_checkouts_honours_cancel_and_leaves_the_worktree() {
    let (sb, ws, _, path) = setup();
    let set = adopt(&sb.state, &ws, "Cancelled", std::slice::from_ref(&path)).unwrap();
    archive(&sb.state, &ws, &set.id).unwrap();
    let cancel = crate::state::Cancel::new(true.into());
    let err = delete_checkouts(&sb.state, &ws, &set.id, &cancel).unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(Path::new(&path).exists());
}

#[test]
fn finish_session_removes_clean_worktree_refuses_dirty_until_forced_and_archives() {
    let (sb, ws, _, path) = setup();
    let set = adopt(&sb.state, &ws, "Review", std::slice::from_ref(&path)).unwrap();
    let cancel = crate::state::Cancel::default();

    fs::write(Path::new(&path).join("dirty.txt"), "wip").unwrap();
    let err = finish_session(&sb.state, &ws, &set.id, &[], &cancel, &|_| {}).unwrap_err();
    assert!(matches!(err, Error::DirtyWorktree(_)), "{err}");
    assert!(Path::new(&path).exists());
    assert!(get(&sb.state, &ws, &set.id).unwrap().archived.is_none());

    let lose = [path.clone()];
    let forced = finish_session(&sb.state, &ws, &set.id, &lose, &cancel, &|_| {}).unwrap();
    assert_eq!(forced.removed, vec![path.clone()]);
    assert!(!Path::new(&path).exists());
    assert!(forced.set.archived.is_some());
    assert_eq!(forced.set.members[0].stage, Stage::Removed);

    let clean_path = sb.path("clean-wt").display().to_string();
    let repo = Path::new(&set.members[0].repo);
    sb.git(repo, &["worktree", "add", "-qb", "clean", &clean_path]);
    let clean = adopt(&sb.state, &ws, "Clean", std::slice::from_ref(&clean_path)).unwrap();
    let preview = finish_preview(&sb.state, &ws, &clean.id, false).unwrap();
    assert_eq!(preview.set.id, clean.id);
    assert_eq!(preview.set.members.len(), 1);
    assert_eq!(preview.worktrees, vec![(clean_path.clone(), true)]);
    let outcome = finish_session(&sb.state, &ws, &clean.id, &[], &cancel, &|_| {}).unwrap();
    assert_eq!(outcome.removed, vec![clean_path.clone()]);
    assert!(!Path::new(&clean_path).exists());
    assert!(outcome.set.archived.is_some());
}

#[test]
fn a_finish_that_stops_halfway_says_what_is_done_and_goes_on_from_there() {
    use crate::store::{Kind, RepoStore};
    let (sb, ws, _, api) = setup();
    let repo = sb.clone_pair("web");
    let folder = repo.display().to_string();
    sb.state.add_folder(Some(ws.clone()), folder).unwrap();
    let web = sb.path("web tree").display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "renewal", &web]);
    // It fails until the branch is there.
    let recipe = b"teardown = \"git rev-parse --verify ready\"\n".to_vec();
    let store = RepoStore::open(&sb.state, &repo).unwrap();
    let files = [(PathBuf::new(), recipe)].into();
    store
        .write(&sb.state, Kind::Recipes, worktree::RECIPE, &files)
        .unwrap();
    let set = adopt(&sb.state, &ws, "Two", &[api.clone(), web.clone()]).unwrap();
    let cancel = crate::state::Cancel::default();
    let finish = || finish_session(&sb.state, &ws, &set.id, &[], &cancel, &|_| {});

    let why = finish().unwrap_err().to_string();
    let told = format!("Already removed: {api}. Still there: {web}.");
    assert!(
        why.contains("--verify ready") && why.contains(&told),
        "{why}"
    );
    assert!(!Path::new(&api).exists() && Path::new(&web).exists());
    assert!(get(&sb.state, &ws, &set.id).unwrap().archived.is_none());

    sb.git(&repo, &["branch", "ready"]);
    let done = finish().unwrap();
    assert_eq!(done.removed, [web.as_str()]);
    assert!(!Path::new(&web).exists() && done.set.archived.is_some());
}

#[test]
fn archiving_a_session_whose_worktree_is_already_gone_releases_the_claim() {
    let (sb, ws, _, path) = setup();
    let set = adopt(&sb.state, &ws, "Gone", std::slice::from_ref(&path)).unwrap();
    fs::remove_dir_all(&path).unwrap();

    let listed = list(&sb.state, &ws).unwrap().sets;
    assert_eq!(listed[0].members[0].state, MemberState::Missing);
    assert!(listed[0].worktrees_gone());

    let archived = archive(&sb.state, &ws, &set.id).unwrap();
    assert!(archived.archived.is_some());
    assert_eq!(archived.members[0].stage, Stage::Removed);
    assert_eq!(archived.members[0].state, MemberState::Removed);
    delete_record(&sb.state, &ws, &set.id).unwrap();
}

#[test]
fn a_worktree_that_is_being_made_is_told_from_one_that_failed() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Slow", std::slice::from_ref(&path)).unwrap();
    let dir = root(&sb.state).join(&ws).join("sessions").join(&set.id);
    let file = dir.join(MANIFEST);
    let mut saved: Workset = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    saved.members[0].stage = Stage::Install;
    fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    let member = || {
        list(&sb.state, &ws)
            .unwrap()
            .sets
            .remove(0)
            .members
            .remove(0)
    };
    assert_eq!(member().state, MemberState::InstallFailed);
    assert!(!member().busy);
    let op = sb.state.session_op_lock(&file, &repo);
    let _held = op.lock().unwrap();
    assert!(member().busy);
}

#[test]
fn a_worktree_that_was_out_of_reach_comes_back_with_its_mission() {
    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Away", std::slice::from_ref(&path)).unwrap();
    let away = sb.path("away");
    fs::write(Path::new(&path).join("draft"), "mine").unwrap();
    fs::rename(&path, &away).unwrap();
    archive(&sb.state, &ws, &set.id).unwrap();
    fs::rename(&away, &path).unwrap();
    let back = resume(&sb.state, &ws, &set.id, false).unwrap();
    assert!(back.archived.is_none());
    assert_eq!(back.members[0].stage, Stage::Ready);
    assert!(Path::new(&path).join("draft").exists());

    // Its branch went after a merge, and the repository is no longer on the list.
    let cancel = Default::default();
    fs::remove_file(Path::new(&path).join("draft")).unwrap();
    archive(&sb.state, &ws, &set.id).unwrap();
    let path_of_repo = repo.display().to_string();
    sb.state
        .remove_folder(ws.clone(), path_of_repo.clone())
        .unwrap();
    let left = delete_checkouts(&sb.state, &ws, &set.id, &cancel).unwrap();
    assert_eq!(left.rows[0].tree, Tree::Gone);
    let error = resume(&sb.state, &ws, &set.id, true).err();
    assert!(error.is_none(), "{error:?}");
    drop_member(&sb.state, &ws, &set.id, &path_of_repo).unwrap();
    let back = resume(&sb.state, &ws, &set.id, false).unwrap();
    assert!(back.members.is_empty() && back.archived.is_none());
}

#[test]
fn a_mission_in_history_goes_though_its_worktree_went_by_hand() {
    let (sb, ws, _, path) = setup();
    let set = adopt(&sb.state, &ws, "By hand", std::slice::from_ref(&path)).unwrap();
    archive(&sb.state, &ws, &set.id).unwrap();
    fs::remove_dir_all(&path).unwrap();
    let left = delete_checkouts(&sb.state, &ws, &set.id, &Default::default()).unwrap();
    assert!(!left.keeps_record());
    delete_record(&sb.state, &ws, &set.id).unwrap();
}

#[test]
fn a_deletion_names_what_its_agents_wrote_and_a_branch_only_the_server_has() {
    let (sb, ws, repo, path) = setup();
    sb.commit(Path::new(&path), "work.txt", "x", "work");
    sb.git(&repo, &["push", "-qu", "origin", "renewal"]);
    let set = adopt(&sb.state, &ws, "Report", std::slice::from_ref(&path)).unwrap();
    let chat = chat_root(&sb.state, &ws, &set.id).unwrap().join("chat");
    fs::create_dir_all(chat.join("out")).unwrap();
    fs::create_dir_all(chat.join(".claude")).unwrap();
    for file in ["notes.md", "out/report.md", ".claude/settings.json"] {
        fs::write(chat.join(file), "x").unwrap();
    }
    let ids = std::slice::from_ref(&set.id);
    let plan = delete_preview(&sb.state, &ws, ids).unwrap().remove(0);
    let report = Path::new("out").join("report.md").display().to_string();
    assert_eq!(plan.files, ["notes.md".to_owned(), report]);
    assert!(plan.rows[0].merged && plan.rows[0].pushed);
}

#[test]
fn closing_session_removing_worktree_and_deleting_workspace_archive_chats() {
    use crate::chat_index::{self, Home};

    let (sb, ws, repo, path) = setup();
    let set = adopt(&sb.state, &ws, "Refactor", std::slice::from_ref(&path)).unwrap();
    let scratch = chat_root(&sb.state, &ws, &set.id).unwrap().join("c1");
    fs::create_dir_all(&scratch).unwrap();
    let scratch_str = scratch.display().to_string();
    let home = |w: &str, s: &str, p: &str| Home {
        workspace: w.into(),
        session: s.into(),
        provider: Some(p.into()),
        ..Home::default()
    };
    for (id, provider, cwd) in [
        ("ag-wt", "antigravity", path.as_str()),
        ("cl-wt", "claude", path.as_str()),
        ("cx-scratch", "codex", scratch_str.as_str()),
    ] {
        chat_index::created_in(&sb.state, id, provider, Some(cwd)).unwrap();
        chat_index::place(&sb.state, id, cwd, home(&ws, &set.id, provider)).unwrap();
    }

    archive(&sb.state, &ws, &set.id).unwrap();
    let idx = chat_index::index(&sb.state);
    assert!(idx["ag-wt"].archived && idx["cl-wt"].archived && idx["cx-scratch"].archived);

    resume(&sb.state, &ws, &set.id, false).unwrap();
    let idx = chat_index::index(&sb.state);
    assert!(!idx["ag-wt"].archived && !idx["cl-wt"].archived && !idx["cx-scratch"].archived);

    let cancel = crate::state::Cancel::default();
    let job = Job {
        ws: &ws,
        id: &set.id,
        repo: &repo.display().to_string(),
        cancel: &cancel,
        progress: &|_| {},
    };
    remove(&sb.state, job, false, false).unwrap();
    let idx = chat_index::index(&sb.state);
    assert!(idx["ag-wt"].archived && idx["cl-wt"].archived);
    assert!(!idx["cx-scratch"].archived);

    // Standalone managed worktree removal also archives chats inside it.
    let standalone = crate::api::create_worktree(
        &sb.state,
        &repo.display().to_string(),
        &repo.display().to_string(),
        &sb.dir.path().display().to_string(),
        "standalone",
        0,
        &|_| {},
    )
    .unwrap();
    chat_index::created_in(&sb.state, "ag-wt2", "antigravity", Some(&standalone)).unwrap();
    crate::api::remove_worktree(
        &sb.state,
        &repo.display().to_string(),
        &standalone,
        false,
        0,
        &|_| {},
    )
    .unwrap();
    assert!(chat_index::index(&sb.state)["ag-wt2"].archived);

    // Deleting a workspace archives its chats but leaves another workspace's chat on a shared repo.
    let other_ws = sb.state.save_workspace("Other".into(), None).unwrap();
    let repo_str = repo.display().to_string();
    chat_index::created_in(&sb.state, "ws1-main", "antigravity", Some(&repo_str)).unwrap();
    chat_index::place(
        &sb.state,
        "ws1-main",
        &repo_str,
        home(&ws, MAIN, "antigravity"),
    )
    .unwrap();
    chat_index::created_in(&sb.state, "ws2-main", "claude", Some(&repo_str)).unwrap();
    chat_index::place(
        &sb.state,
        "ws2-main",
        &repo_str,
        home(&other_ws, MAIN, "claude"),
    )
    .unwrap();
    sb.state.remove_workspace(ws).unwrap();
    let idx = chat_index::index(&sb.state);
    assert!(idx["cx-scratch"].archived && idx["ws1-main"].archived);
    assert!(!idx["ws2-main"].archived);
}

#[test]
fn released_worktree_path_reused_by_another_session_is_not_archived() {
    use crate::chat_index::{self, Home};

    let (sb, ws1, repo, path) = setup();
    let ws2 = sb.state.save_workspace("Other".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws2.clone()), repo.display().to_string())
        .unwrap();
    let s1 = adopt(&sb.state, &ws1, "Old", std::slice::from_ref(&path)).unwrap();
    let cancel = crate::state::Cancel::default();
    let job = Job {
        ws: &ws1,
        id: &s1.id,
        repo: &repo.display().to_string(),
        cancel: &cancel,
        progress: &|_| {},
    };
    remove(&sb.state, job, false, false).unwrap();

    sb.git(&repo, &["worktree", "add", "-qb", "reused", &path]);
    let s2 = adopt(&sb.state, &ws2, "New", std::slice::from_ref(&path)).unwrap();
    chat_index::created_in(&sb.state, "s2-live", "antigravity", Some(&path)).unwrap();
    chat_index::place(
        &sb.state,
        "s2-live",
        &path,
        Home {
            workspace: ws2.clone(),
            session: s2.id.clone(),
            provider: Some("antigravity".into()),
            ..Home::default()
        },
    )
    .unwrap();

    archive(&sb.state, &ws1, &s1.id).unwrap();
    assert!(!chat_index::index(&sb.state)["s2-live"].archived);
    assert!(!workspace_folders(&sb.state, &ws1).contains(&PathBuf::from(&path)));

    delete_record(&sb.state, &ws1, &s1.id).unwrap();
    assert!(!chat_index::index(&sb.state)["s2-live"].archived);

    let ws3 = sb.state.save_workspace("Third".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws3.clone()), repo.display().to_string())
        .unwrap();
    let job2 = Job {
        ws: &ws2,
        id: &s2.id,
        repo: &repo.display().to_string(),
        cancel: &cancel,
        progress: &|_| {},
    };
    remove(&sb.state, job2, false, false).unwrap();
    sb.git(&repo, &["worktree", "add", "-qb", "reused-2", &path]);
    let s3 = adopt(&sb.state, &ws3, "Newest", std::slice::from_ref(&path)).unwrap();
    chat_index::created_in(&sb.state, "s3-live", "antigravity", Some(&path)).unwrap();
    chat_index::place(
        &sb.state,
        "s3-live",
        &path,
        Home {
            workspace: ws3.clone(),
            session: s3.id.clone(),
            provider: Some("antigravity".into()),
            ..Home::default()
        },
    )
    .unwrap();
    sb.state.remove_workspace(ws2).unwrap();
    assert!(!chat_index::index(&sb.state)["s3-live"].archived);
}

#[test]
fn provision_releases_sessions_lock_during_long_operations() {
    use crate::store::{Files, Kind, RepoStore};

    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let repo_str = repo.display().to_string();
    sb.state
        .add_folder(Some(ws.clone()), repo_str.clone())
        .unwrap();
    let files: Files = [(
        PathBuf::new(),
        b"install = \"echo install-marker\"\n".to_vec(),
    )]
    .into();
    RepoStore::open(&sb.state, &repo)
        .unwrap()
        .write(&sb.state, Kind::Recipes, worktree::RECIPE, &files)
        .unwrap();
    let (_, other) = new_mission(&sb.state, Some(&ws)).unwrap();
    let req = Request {
        repo: repo_str.clone(),
        branch: "feat-lock".into(),
        base: None,
    };
    let set = mission(&sb.state, &ws, "Feature", &[req]).unwrap();
    let (stage_tx, stage_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
    let (stage_tx, resume_rx) = (
        std::sync::Mutex::new(stage_tx),
        std::sync::Mutex::new(resume_rx),
    );
    let cancel = crate::state::Cancel::default();
    let provisioned = std::thread::scope(|s| {
        let worker = s.spawn(|| {
            let progress = |line: &str| {
                if matches!(line, "Fetched" | "Worktree added" | "install-marker") {
                    stage_tx.lock().unwrap().send(line.to_owned()).unwrap();
                    resume_rx.lock().unwrap().recv().unwrap();
                }
            };
            let job = Job {
                ws: &ws,
                id: &set.id,
                repo: &repo_str,
                cancel: &cancel,
                progress: &progress,
            };
            provision(&sb.state, job, None).unwrap()
        });
        assert_eq!(stage_rx.recv().unwrap(), "Fetched");
        rename(&sb.state, &ws, &other.id, "Renamed at fetch").unwrap();
        sb.state.change_text_size(|_| 110).unwrap();
        resume_tx.send(()).unwrap();

        assert_eq!(stage_rx.recv().unwrap(), "Worktree added");
        rename(&sb.state, &ws, &other.id, "Renamed at worktree").unwrap();
        resume_tx.send(()).unwrap();

        assert_eq!(stage_rx.recv().unwrap(), "install-marker");
        rename(&sb.state, &ws, &other.id, "Renamed at install").unwrap();
        resume_tx.send(()).unwrap();
        worker.join().unwrap()
    });
    assert_eq!(provisioned.members[0].stage, Stage::Ready);
    assert_eq!(
        get(&sb.state, &ws, &other.id).unwrap().name,
        "Renamed at install"
    );
}

#[test]
fn session_op_lock_serializes_ops_and_blocks_mutations() {
    use crate::store::{Files, Kind, RepoStore};

    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let repo_str = repo.display().to_string();
    sb.state
        .add_folder(Some(ws.clone()), repo_str.clone())
        .unwrap();
    let files: Files = [(
        PathBuf::new(),
        b"teardown = \"echo teardown-marker\"\n".to_vec(),
    )]
    .into();
    RepoStore::open(&sb.state, &repo)
        .unwrap()
        .write(&sb.state, Kind::Recipes, worktree::RECIPE, &files)
        .unwrap();
    let (_, other) = new_mission(&sb.state, Some(&ws)).unwrap();
    let req = Request {
        repo: repo_str.clone(),
        branch: "feat-op-lock".into(),
        base: None,
    };
    let set = mission(&sb.state, &ws, "OpLock", &[req]).unwrap();
    let journal = provision::path(&sb.state, &ws, &set.id).unwrap();
    let cancel = crate::state::Cancel::default();

    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (second_started_tx, second_started_rx) = std::sync::mpsc::channel();
    let (second_done_tx, second_done_rx) = std::sync::mpsc::channel();
    let (entered_tx, release_rx) = (
        std::sync::Mutex::new(entered_tx),
        std::sync::Mutex::new(release_rx),
    );
    let (first_res, second_res) = std::thread::scope(|s| {
        let first = s.spawn(|| {
            let progress = |line: &str| {
                if line == "Worktree added" {
                    entered_tx.lock().unwrap().send(()).unwrap();
                    release_rx.lock().unwrap().recv().unwrap();
                }
            };
            let job = Job {
                ws: &ws,
                id: &set.id,
                repo: &repo_str,
                cancel: &cancel,
                progress: &progress,
            };
            provision(&sb.state, job, None).unwrap()
        });
        entered_rx.recv().unwrap();
        assert!(sb.state.session_op_busy(&journal, &repo));
        assert!(drop_member(&sb.state, &ws, &set.id, &repo_str).is_err());
        assert!(archive(&sb.state, &ws, &set.id).is_err());

        let (state, ws_ref, id_ref, repo_ref, cancel_ref) = (
            &sb.state,
            ws.as_str(),
            set.id.as_str(),
            repo_str.as_str(),
            &cancel,
        );
        let second = s.spawn(move || {
            second_started_tx.send(()).unwrap();
            let res = remove(
                state,
                job(ws_ref, id_ref, repo_ref, cancel_ref),
                true,
                false,
            )
            .unwrap();
            second_done_tx.send(()).unwrap();
            res
        });
        second_started_rx.recv().unwrap();
        assert!(second_done_rx.try_recv().is_err());
        assert!(
            sb.state
                .session_op_lock(&journal, &repo)
                .try_lock()
                .is_err()
        );

        release_tx.send(()).unwrap();
        second_done_rx
            .recv_timeout(crate::testutil::scaled(std::time::Duration::from_secs(5)))
            .expect("queued remove ran after provision released session_op_lock");
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_eq!(first_res.members[0].stage, Stage::Ready);
    assert_eq!(second_res.members[0].stage, Stage::Removed);
    assert!(!Path::new(&first_res.members[0].path).exists());

    let recreated = provision(&sb.state, job(&ws, &set.id, &repo_str, &cancel), None).unwrap();
    assert_eq!(recreated.members[0].stage, Stage::Ready);
    archive(&sb.state, &ws, &set.id).unwrap();

    let (td_entered_tx, td_entered_rx) = std::sync::mpsc::channel();
    let (td_release_tx, td_release_rx) = std::sync::mpsc::channel::<()>();
    let (td_entered_tx, td_release_rx) = (
        std::sync::Mutex::new(td_entered_tx),
        std::sync::Mutex::new(td_release_rx),
    );
    let removed = std::thread::scope(|s| {
        let removing = s.spawn(|| {
            let progress = |line: &str| {
                if line == "teardown-marker" {
                    td_entered_tx.lock().unwrap().send(()).unwrap();
                    td_release_rx.lock().unwrap().recv().unwrap();
                }
            };
            let job = Job {
                ws: &ws,
                id: &set.id,
                repo: &repo_str,
                cancel: &cancel,
                progress: &progress,
            };
            remove(&sb.state, job, false, false).unwrap()
        });
        td_entered_rx.recv().unwrap();
        assert!(resume(&sb.state, &ws, &set.id, false).is_err());
        rename(&sb.state, &ws, &other.id, "Renamed at teardown").unwrap();
        td_release_tx.send(()).unwrap();
        removing.join().unwrap()
    });
    assert_eq!(removed.members[0].stage, Stage::Removed);
    assert!(!Path::new(&recreated.members[0].path).exists());
}

#[test]
fn pre_add_failure_does_not_hijack_existing_worktree_or_use_diverged_base() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let repo_str = repo.display().to_string();
    sb.state
        .add_folder(Some(ws.clone()), repo_str.clone())
        .unwrap();
    let cancel = crate::state::Cancel::default();

    let req1 = Request {
        repo: repo_str.clone(),
        branch: "feat-race".into(),
        base: None,
    };
    let set1 = begin(&sb.state, &ws, "Racer", "feat-race", &[req1]).unwrap();
    let target = set1.members[0].path.clone();
    let (paused_tx, paused_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
    let (paused_tx, resume_rx) = (
        std::sync::Mutex::new(paused_tx),
        std::sync::Mutex::new(resume_rx),
    );
    let after1 = std::thread::scope(|s| {
        let worker = s.spawn(|| {
            let progress = |line: &str| {
                if line.starts_with("New branch from ") {
                    paused_tx.lock().unwrap().send(()).unwrap();
                    resume_rx.lock().unwrap().recv().unwrap();
                }
            };
            let job = Job {
                ws: &ws,
                id: &set1.id,
                repo: &repo_str,
                cancel: &cancel,
                progress: &progress,
            };
            provision(&sb.state, job, None).unwrap()
        });
        paused_rx.recv().unwrap();
        assert!(!discard_draft(&sb.state, &ws, &set1.id).unwrap());
        sb.git(&repo, &["worktree", "add", "-qb", "feat-race", &target]);
        resume_tx.send(()).unwrap();
        worker.join().unwrap()
    });
    assert_eq!(after1.members[0].stage, Stage::Pending);
    assert_eq!(after1.members[0].state, MemberState::Provisioning);
    assert!(
        after1.members[0]
            .error
            .as_deref()
            .unwrap()
            .contains("already exists")
    );
    assert!(list(&sb.state, &ws).unwrap().sets.is_empty());

    let winner = adopt(&sb.state, &ws, "Winner", std::slice::from_ref(&target)).unwrap();
    let mut stale_adding = after1.members[0].clone();
    stale_adding.stage = Stage::Adding;
    stale_adding.base_sha = winner.members[0].base_sha.clone();
    stale_adding.registration = None;
    stale_adding.generation = None;
    assert!(provision::adding_checkout(&sb.state, &stale_adding).is_none());

    let req2 = Request {
        repo: repo_str.clone(),
        branch: "feat-moved".into(),
        base: Some("HEAD".into()),
    };
    let set2 = mission(&sb.state, &ws, "Moved", &[req2]).unwrap();
    let (paused_tx, paused_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
    let (paused_tx, resume_rx) = (
        std::sync::Mutex::new(paused_tx),
        std::sync::Mutex::new(resume_rx),
    );
    let after2 = std::thread::scope(|s| {
        let worker = s.spawn(|| {
            let progress = |line: &str| {
                if line.starts_with("New branch from ") {
                    paused_tx.lock().unwrap().send(()).unwrap();
                    resume_rx.lock().unwrap().recv().unwrap();
                }
            };
            let job = Job {
                ws: &ws,
                id: &set2.id,
                repo: &repo_str,
                cancel: &cancel,
                progress: &progress,
            };
            provision(&sb.state, job, None).unwrap()
        });
        paused_rx.recv().unwrap();
        sb.commit(&repo, "moved.txt", "new\n", "move head");
        resume_tx.send(()).unwrap();
        worker.join().unwrap()
    });
    assert_eq!(after2.members[0].stage, Stage::Pending);
    assert!(
        after2.members[0]
            .error
            .as_deref()
            .unwrap()
            .contains("changed while creating")
    );
    assert!(!Path::new(&after2.members[0].path).exists());
}

#[test]
fn listing_and_chat_repos_avoid_duplicate_worktree_lists_and_rev_parse() {
    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let api = sb.clone_pair("api");
    let web = sb.clone_pair("web");
    for repo in [&api, &web] {
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
    }
    let make = |repo: &Path, name: &str| {
        let tree = sb.path(name);
        let at = tree.display().to_string();
        sb.git(repo, &["worktree", "add", "-qb", name, &at]);
        adopt(&sb.state, &ws, name, &[at]).unwrap()
    };
    let m1 = make(&api, "m1");
    let _m2 = make(&api, "m2");
    let m3 = make(&api, "m3");
    archive(&sb.state, &ws, &m3.id).unwrap();
    let _m4 = make(&web, "m4");

    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let read = || -> Vec<String> {
        fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
            .collect()
    };

    let listing = list(&sb.state, &ws).unwrap();
    assert_eq!(
        listing.sets.iter().filter(|s| s.archived.is_none()).count(),
        3
    );
    assert_eq!(
        listing.sets.iter().filter(|s| s.archived.is_some()).count(),
        1
    );
    let ran = read();
    let wt = ran.iter().filter(|c| c.starts_with("git worktree")).count();
    let rp = ran
        .iter()
        .filter(|c| c.starts_with("git rev-parse"))
        .count();
    assert!(wt <= 2, "{wt} worktree calls in list:\n{}", ran.join("\n"));
    assert_eq!(rp, 0, "rev-parse calls in list:\n{}", ran.join("\n"));

    let before = ran.len();
    let repos = chat_repos(&sb.state, &ws, &m1.id).unwrap();
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0].path, m1.members[0].path);
    let ran = read().split_off(before);
    let wt = ran.iter().filter(|c| c.starts_with("git worktree")).count();
    let rp = ran
        .iter()
        .filter(|c| c.starts_with("git rev-parse"))
        .count();
    assert_eq!(
        wt,
        0,
        "{wt} worktree calls in chat_repos:\n{}",
        ran.join("\n")
    );
    assert_eq!(rp, 0, "rev-parse calls in chat_repos:\n{}", ran.join("\n"));
}

#[test]
fn candidates_skips_status_for_refused_worktrees() {
    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let api = sb.clone_pair("api");
    sb.state
        .add_folder(Some(ws.clone()), api.display().to_string())
        .unwrap();
    let add = |name: &str| {
        let tree = sb.path(name);
        sb.git(
            &api,
            &["worktree", "add", "-qb", name, tree.to_str().unwrap()],
        );
        tree
    };
    let taken = add("taken");
    adopt(&sb.state, &ws, "Taken", &[taken.display().to_string()]).unwrap();
    let locked = add("locked");
    sb.git(&api, &["worktree", "lock", locked.to_str().unwrap()]);
    let free = add("free");
    fs::write(free.join("draft.txt"), "draft\n").unwrap();

    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let rows = candidates(&sb.state, &ws).unwrap();
    assert_eq!(rows.len(), 3);
    let by_branch = |b: &str| {
        rows.iter()
            .find(|r| r.branch.as_deref() == Some(b))
            .unwrap()
    };
    assert!(by_branch("taken").refusal.is_some() && by_branch("taken").changes.is_none());
    assert!(by_branch("locked").refusal.is_some() && by_branch("locked").changes.is_none());
    assert!(by_branch("free").refusal.is_none() && by_branch("free").changes == Some(1));
    let ran = fs::read_to_string(&trace).unwrap_or_default();
    let statuses = ran
        .lines()
        .filter(|l| l.contains("built-in: git status"))
        .count();
    assert_eq!(statuses, 1, "{statuses} git status runs:\n{ran}");
}

#[test]
fn begin_worktrees_retries_failed_members_skips_dropped_and_returns_cancelled() {
    use std::collections::BTreeMap;
    use std::sync::atomic::Ordering;

    use crate::host::{AssembleAct, AssembleRepo};
    use crate::state::Cancel;
    use crate::store::{Files, Kind, RepoStore};

    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let [api, ..] = ["api", "web", "ops"].map(|name| {
        let repo = sb.clone_pair(name);
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        repo
    });
    let repos = assembly_repositories(&sb.state, &ws).unwrap();
    let path_of = |name: &str| repos.iter().find(|r| r.name == name).unwrap().path.clone();
    let (api_p, web_p, ops_p) = (path_of("api"), path_of("web"), path_of("ops"));

    // Stopping between two repositories returns Cancelled rather than succeeding short a repo.
    let (_, cancelled_set) = new_mission(&sb.state, Some(&ws)).unwrap();
    let cancel = Cancel::default();
    let two = Beginning {
        repos: vec![web_p.clone(), ops_p.clone()],
        branch: Some("feature/stop".into()),
        name: "Stop".into(),
        bases: BTreeMap::new(),
    };
    let stopped = begin_worktrees(&sb.state, &ws, &cancelled_set.id, &two, &cancel, &|line| {
        if line == "Ready" {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(matches!(stopped, Err(Error::Cancelled)), "{stopped:?}");

    // One failed member, one dropped member and one missing member: retry drops none and fixes all.
    let write_recipe = |script: &str| {
        let files: Files = [(
            PathBuf::new(),
            format!("install = \"{script}\"\n").into_bytes(),
        )]
        .into();
        let store = RepoStore::open(&sb.state, &api).unwrap();
        for item in store.list(&sb.state, Kind::Recipes).unwrap() {
            fs::remove_file(item.unwrap().path).unwrap();
        }
        store
            .write(&sb.state, Kind::Recipes, worktree::RECIPE, &files)
            .unwrap();
    };
    write_recipe("exit 1");
    let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
    let first = Beginning {
        repos: vec![api_p.clone(), web_p.clone()],
        branch: Some("feature/prep".into()),
        name: "Prep".into(),
        bases: BTreeMap::new(),
    };
    assert!(begin_worktrees(&sb.state, &ws, &set.id, &first, &Cancel::default(), &|_| {}).is_err());
    drop_member(&sb.state, &ws, &set.id, &web_p).unwrap();

    write_recipe("echo ok > .installed");
    let retry = Beginning {
        repos: vec![api_p.clone(), web_p.clone(), ops_p.clone()],
        ..first
    };
    let done =
        begin_worktrees(&sb.state, &ws, &set.id, &retry, &Cancel::default(), &|_| {}).unwrap();
    let member_repos: Vec<&str> = done.members.iter().map(|m| m.repo.as_str()).collect();
    assert_eq!(member_repos, [api_p.as_str(), ops_p.as_str()]);
    assert!(
        done.members
            .iter()
            .all(|m| m.stage == Stage::Ready && m.error.is_none())
    );
    assert!(Path::new(&done.members[0].path).join(".installed").exists());

    // Explicitly assembling the dropped repository clears its dropped mark.
    let add_web = AssembleAct {
        branch: Some("feature/prep".into()),
        repos: vec![AssembleRepo {
            repo: web_p.clone(),
            branch: None,
            base: None,
        }],
        scope: None,
    };
    let plan = preview_assembly(&sb.state, &ws, &set.id, &add_web).unwrap();
    let added = assemble(
        &sb.state,
        &ws,
        &set.id,
        &add_web,
        &plan,
        &Cancel::default(),
        &|_| {},
    )
    .unwrap();
    assert!(
        added
            .members
            .iter()
            .any(|m| m.repo == web_p && m.stage == Stage::Ready)
    );
    assert!(added.dropped.is_empty());
}

#[test]
fn rebase_assemble_persists_each_switched_repo_before_later_failure() {
    use std::collections::BTreeMap;

    use crate::host::{AssembleAct, AssembleRepo};
    use crate::state::Cancel;
    use crate::store::{Files, Kind, RepoStore};

    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    let [api, web] = ["api", "web"].map(|name| {
        let repo = sb.clone_pair(name);
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        repo
    });
    let files: Files = [(
        PathBuf::new(),
        b"install = \"echo reb > .rebased\"\n".to_vec(),
    )]
    .into();
    RepoStore::open(&sb.state, &api)
        .unwrap()
        .write(&sb.state, Kind::Recipes, worktree::RECIPE, &files)
        .unwrap();

    let repos = assembly_repositories(&sb.state, &ws).unwrap();
    let path_of = |name: &str| repos.iter().find(|r| r.name == name).unwrap().path.clone();
    let (api_p, web_p) = (path_of("api"), path_of("web"));
    let web_initial = sb.git(&web, &["rev-parse", "HEAD"]);
    let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
    let start = Beginning {
        repos: vec![api_p.clone(), web_p.clone()],
        branch: Some("feature/rebase".into()),
        name: "Rebase".into(),
        bases: BTreeMap::new(),
    };
    let ready =
        begin_worktrees(&sb.state, &ws, &set.id, &start, &Cancel::default(), &|_| {}).unwrap();
    let api_tree = PathBuf::from(&ready.members[0].path);
    let web_tree = PathBuf::from(&ready.members[1].path);
    fs::remove_file(api_tree.join(".rebased")).unwrap();

    let make_release = |repo: &Path| {
        sb.git(repo, &["checkout", "-qb", "release"]);
        let sha = sb.commit(repo, "conflict.txt", "release\n", "Release commit");
        sb.git(repo, &["checkout", "-q", "main"]);
        sha
    };
    let api_release = make_release(&api);
    let _web_release = make_release(&web);
    // An untracked file in web collides with release so switch fails after api has switched.
    fs::write(web_tree.join("conflict.txt"), "untracked\n").unwrap();

    let act = AssembleAct {
        branch: Some("feature/rebase".into()),
        repos: vec![
            AssembleRepo {
                repo: api_p.clone(),
                branch: None,
                base: Some("release".into()),
            },
            AssembleRepo {
                repo: web_p.clone(),
                branch: None,
                base: Some("release".into()),
            },
        ],
        scope: None,
    };
    let plan = preview_assembly(&sb.state, &ws, &set.id, &act).unwrap();
    assert!(
        assemble(
            &sb.state,
            &ws,
            &set.id,
            &act,
            &plan,
            &Cancel::default(),
            &|_| {},
        )
        .is_err()
    );

    let after = get(&sb.state, &ws, &set.id).unwrap();
    let api_m = after.members.iter().find(|m| m.repo == api_p).unwrap();
    let web_m = after.members.iter().find(|m| m.repo == web_p).unwrap();
    assert_eq!(api_m.base.as_deref(), Some("release"));
    assert_eq!(api_m.base_sha, api_release);
    assert_eq!(api_m.stage, Stage::Adding);
    assert_eq!(api_m.state, MemberState::CopyFailed);
    assert_eq!(web_m.base_sha, web_initial);
    assert_eq!(web_m.stage, Stage::Ready);
    assert_eq!(web_m.state, MemberState::Ready);

    let cancel = Cancel::default();
    let provisioned = provision(&sb.state, job(&ws, &set.id, &api_p, &cancel), None).unwrap();
    let api_m = provisioned
        .members
        .iter()
        .find(|m| m.repo == api_p)
        .unwrap();
    assert_eq!(api_m.stage, Stage::Ready);
    assert!(api_tree.join(".rebased").exists());
}
