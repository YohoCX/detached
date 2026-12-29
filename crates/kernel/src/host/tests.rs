use std::path::Path;
use std::sync::Arc;

use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Kind as ForgeKind, Mr, MrState, Project, Seed};
use gpui::TestAppContext;
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::{inbox, wait_until};

/// Repos `a`, on the forge fake with MRs 1 and 2, and `b`, with no remote, every status loaded.
pub(crate) fn boot(cx: &mut TestAppContext) -> (TempDir, Forge, String, String) {
    let mut sb = Sandbox::new();
    let claude = sb.path("claude").display().to_string();
    let env = sb.state.env.get_mut().unwrap();
    env.vars.push(("CLAUDE_CONFIG_DIR".into(), claude));
    let forge = Forge::start().unwrap();
    for name in ["a", "b"] {
        let repo = sb.path(&format!("repos/{name}"));
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "f", "x\n", "initial");
    }
    let a = sb.path("repos/a");
    sb.git(
        &a,
        &[
            "remote",
            "add",
            "origin",
            &format!("{}/group/app.git", forge.gitlab()),
        ],
    );
    let sha = sb.git(&a, &["rev-parse", "HEAD"]);
    let mr = |number, title: &str| Mr {
        number,
        title: title.into(),
        description: String::new(),
        author: "tester".into(),
        state: MrState::Open,
        draft: false,
        source_branch: format!("feature-{number}"),
        target_branch: "main".into(),
        base_sha: sha.clone(),
        head_sha: sha.clone(),
        source: None,
    };
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: ForgeKind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![mr(1, "One"), mr(2, "Two")],
            pipelines: vec![],
            issues: vec![],
            git: None,
        }],
    });
    let account = AccountInput {
        id: None,
        provider: Provider::GitlabSelfHosted,
        base_url: forge.gitlab(),
        username: "tester".into(),
        label: "GitLab".into(),
        token: Some("gitlab-token".into()),
    };
    api::save_account(&sb.state, account).unwrap();
    let Sandbox { dir, state } = sb;
    let folder = dir.path().join("repos").display().to_string();
    state.add_folder(None, folder).unwrap();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        let repos = Workspace::get(cx).repos();
        repos.len() == 2
            && repos
                .iter()
                .all(|r| Repo::get(cx, &r.path).is_some_and(|r| r.status.is_some()))
    });
    let path = |name: &str| {
        cx.read(|cx| {
            let repos = Workspace::get(cx).repos();
            repos.iter().find(|r| r.name == name).unwrap().path.clone()
        })
    };
    let (a, b) = (path("a"), path("b"));
    (dir, forge, a, b)
}

fn ask(cx: &mut TestAppContext, who: &Identity, q: &str) -> Value {
    let task = cx.update(|cx| query(cx, who, q));
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(task).unwrap()
}

fn report(cx: &mut TestAppContext, to: &str, from: &str, text: &str) {
    let saved = cx.update(|cx| inbox::report(cx, from, to, text.into()));
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(saved).unwrap();
}

#[gpui::test]
fn read_sources_match_git_and_the_checkout_without_attaching_it(cx: &mut TestAppContext) {
    use detached_core::sessions;
    let sb = Sandbox::new();
    let repo = sb.path("repo");
    let other = sb.path("neighbor");
    for path in [&repo, &other] {
        std::fs::create_dir(path).unwrap();
        sb.git(path, &["init", "-q"]);
        sb.commit(path, "tracked", "HEAD-marker\n", "initial");
    }
    std::fs::write(repo.join("tracked"), "modified-marker\n").unwrap();
    std::fs::write(repo.join("new"), "untracked-marker\n").unwrap();
    let (ws, _) = api::add_folder_in(&sb.state, None, repo.display().to_string()).unwrap();
    let second = api::save_workspace(&sb.state, "Neighbor".into(), None).unwrap();
    api::add_folder_in(&sb.state, Some(second), other.display().to_string()).unwrap();
    let set = sessions::new_mission(&sb.state, Some(&ws)).unwrap().1;
    let who = Identity {
        workset: Some((ws.clone(), set.id.clone())),
        repos: Some(vec![]),
        can: &["assemble", "track"],
        ..Identity::owner()
    };
    let tree_list = sb.git(&repo, &["worktree", "list", "--porcelain"]);
    let status = sb.git(&repo, &["status", "--porcelain"]);
    let sha = sb.git(&repo, &["rev-parse", "HEAD"]);
    let fresh = detached_core::state::AppState::new(
        sb.state.config_dir.clone(),
        sb.state.get_settings(),
        sb.state.env(),
        sb.state.tokens.clone(),
    );
    cx.update(|cx| crate::init(Arc::new(fresh), cx));
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_scope(&ScopeId::local(ws.clone()), cx))
    });
    let path = repo.to_str().unwrap();
    wait_until(cx, |cx| {
        Repo::get_in(cx, &ScopeId::local(ws.clone()), path)
            .and_then(|r| r.status())
            .is_some_and(|s| s.changes.len() == 2)
    });
    let repo_query = |fields: &str| format!("{{repo(path:{}){{{fields}}}}}", json!(path));
    let selected = ask(
        cx,
        &Identity::owner(),
        &repo_query(
            r#"
        legacy: search(pattern:"HEAD-marker",rev:"HEAD") {text}
        head: file(path:"tracked", source:REVISION, rev:"HEAD"){text source revision repo}
        working: file(path:"tracked", source:WORKTREE){text source repo}
        new: file(path:"new", source:WORKTREE){text source}
        missing: file(path:"absent", source:WORKTREE){text}
        legacyDiff: diff(base:"HEAD",head:"HEAD")
        changed: diffRead(base:"HEAD",source:WORKTREE,path:"tracked"){text source}
        status{files{path kind source revision}}
    "#,
        ),
    );
    assert!(selected.get("errors").is_none(), "{selected}");
    let data = &selected["data"]["repo"];
    assert_eq!(data["legacy"][0]["text"], "HEAD-marker");
    assert_eq!(
        data["head"],
        json!({"text":"HEAD-marker\n","source":"REVISION","revision":sha,"repo":path})
    );
    assert_eq!(
        data["working"],
        json!({"text":"modified-marker\n","source":"WORKTREE","repo":path})
    );
    assert_eq!(
        data["new"],
        json!({"text":"untracked-marker\n","source":"WORKTREE"})
    );
    assert!(data["missing"]["text"].is_null());
    assert_eq!(data["legacyDiff"], "");
    assert!(
        data["changed"]["text"]
            .as_str()
            .unwrap()
            .contains("+modified-marker")
    );
    assert_eq!(data["changed"]["source"], "WORKTREE");
    let files = data["status"]["files"].as_array().unwrap();
    for (file, kind) in [("tracked", "MODIFIED"), ("new", "UNTRACKED")] {
        assert!(
            files.contains(&json!({"path":file,"kind":kind,"source":"WORKTREE","revision":sha}))
        );
    }
    let search = |path: &Path, pattern: &str| {
        format!(
            "{{availableSearch(path:{},pattern:{},source:WORKTREE){{path text source repo}}}}",
            json!(path),
            json!(pattern)
        )
    };
    let result = ask(cx, &who, &search(&repo, "untracked-marker"));
    assert_eq!(
        result["data"]["availableSearch"],
        json!([{"path":"new","text":"untracked-marker","source":"WORKTREE","repo":path}])
    );
    assert_eq!(
        ask(cx, &who, &search(&repo, "absent-marker"))["data"]["availableSearch"],
        json!([])
    );
    let denied = ask(cx, &who, &search(&other, "HEAD-marker"));
    assert!(
        denied["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("workspace.available")
    );
    assert!(who.repos.as_ref().unwrap().is_empty());
    assert!(
        sessions::chat_repos(&sb.state, &ws, &set.id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        sb.git(&repo, &["worktree", "list", "--porcelain"]),
        tree_list
    );
    assert_eq!(sb.git(&repo, &["status", "--porcelain"]), status);
    std::fs::rename(&repo, sb.path("moved-repo")).unwrap();
    let missing = ask(cx, &who, &search(&repo, "HEAD-marker"));
    assert!(missing["data"]["availableSearch"].is_null());
    assert!(!missing["errors"].as_array().unwrap().is_empty());
}

#[gpui::test]
fn first_read_distinguishes_available_attached_and_missing_checkouts(cx: &mut TestAppContext) {
    use detached_core::sessions;
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    std::fs::create_dir(&folder).unwrap();
    let (ws, _) = api::add_folder_in(&sb.state, None, folder.display().to_string()).unwrap();
    let neighbor = api::save_workspace(&sb.state, "Empty neighbor".into(), None).unwrap();
    let blank = sessions::new_mission(&sb.state, Some(&neighbor)).unwrap().1;
    let empty = sessions::new_mission(&sb.state, Some(&ws)).unwrap().1;
    let mut mains = vec![];
    let mut paths = vec![];
    for name in ["api", "web"] {
        let main = folder.join(name);
        std::fs::create_dir(&main).unwrap();
        sb.git(&main, &["init", "-q"]);
        sb.commit(&main, "file", name, "initial");
        let worktree = sb.path(&format!("{name}-topic"));
        sb.git(
            &main,
            &[
                "worktree",
                "add",
                "-qb",
                "topic",
                worktree.to_str().unwrap(),
            ],
        );
        mains.push(main);
        paths.push(worktree.display().to_string());
    }
    let mixed = sessions::adopt(&sb.state, &ws, "Mixed", &paths).unwrap();
    std::fs::rename(&paths[1], sb.path("temporarily-moved")).unwrap();
    let git_inventory = || {
        mains
            .iter()
            .map(|main| {
                (
                    sb.git(main, &["branch", "--list"]),
                    sb.git(main, &["worktree", "list", "--porcelain"]),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = git_inventory();
    let identity = |workspace: &str, session: &str| Identity {
        workset: Some((workspace.into(), session.into())),
        repos: Some(sessions::chat_repos(&sb.state, workspace, session).unwrap()),
        can: &["assemble", "track"],
        ..Identity::owner()
    };
    let fresh = detached_core::state::AppState::new(
        sb.state.config_dir.clone(),
        sb.state.get_settings(),
        sb.state.env(),
        sb.state.tokens.clone(),
    );
    cx.update(|cx| crate::init(Arc::new(fresh), cx));
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_scope(&ScopeId::local(ws.clone()), cx))
    });
    wait_until(cx, |cx| {
        Workspace::get(cx)
            .sessions_in(&ScopeId::local(ws.clone()))
            .iter()
            .any(|set| set.id == mixed.id && set.members.iter().any(|m| !m.state.usable()))
    });

    let q = "{ workspace { repos { path } available { name path } awaitingRepos { path state } nextStep } }";
    let no_catalog = ask(cx, &identity(&neighbor, &blank.id), q);
    let blank_counts = &no_catalog["extensions"]["workspace"];
    assert_eq!(blank_counts["availableCount"], 0);
    assert_eq!(blank_counts["attachedCount"], 0);
    assert!(
        blank_counts["nextStep"]
            .as_str()
            .unwrap()
            .contains("add a repository")
    );
    let unbound = identity(&ws, &empty.id);
    let catalogue = ask(cx, &unbound, q);
    let choices = &catalogue["data"]["workspace"]["available"];
    assert_eq!(choices.as_array().unwrap().len(), 2);
    for main in &mains {
        assert!(
            choices
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["path"] == main.to_str().unwrap())
        );
    }
    assert_eq!(catalogue["extensions"]["workspace"]["attachedCount"], 0);
    assert!(
        catalogue["extensions"]["workspace"]["nextStep"]
            .as_str()
            .unwrap()
            .contains("assemble")
    );
    let bound = identity(&ws, &mixed.id);
    let first = ask(cx, &bound, "{ schema }");
    let counts = &first["extensions"]["workspace"];
    assert_eq!(counts["availableCount"], 2);
    assert_eq!(counts["attachedCount"], 1);
    assert_eq!(counts["awaitingCount"], 1);
    assert!(counts["nextStep"].as_str().unwrap().contains("resolve"));
    let full = ask(cx, &bound, q);
    let old_shape = ask(cx, &bound, "{ workspace { repos { path } } }");
    assert_eq!(
        old_shape["data"]["workspace"]["repos"],
        json!([{"path":paths[0]}])
    );
    assert_eq!(
        full["data"]["workspace"]["awaitingRepos"][0]["path"],
        paths[1]
    );
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.switch_scope(&ScopeId::local(neighbor.clone()), cx)
        })
    });
    assert_eq!(ask(cx, &unbound, q), catalogue);
    assert_eq!(git_inventory(), before);
    assert!(
        sessions::get(&sb.state, &ws, &empty.id)
            .unwrap()
            .members
            .is_empty()
    );
    assert_eq!(
        sessions::get(&sb.state, &ws, &mixed.id)
            .unwrap()
            .members
            .len(),
        2
    );
}

#[gpui::test]
fn inbox_pages_mark_only_returned_text_and_keep_the_cursor_across_arrivals(
    cx: &mut TestAppContext,
) {
    let _dir = crate::boot(cx);
    let who = Identity {
        session: Some("me".into()),
        ..Identity::of(Kind::Chat, "")
    };
    for (from, body) in [("one", "a"), ("two", "b"), ("three", "")] {
        report(cx, "me", from, body);
    }
    report(cx, "other", "secret", "another inbox");
    let page = |cx: &mut TestAppContext, args: &str, fields: &str| {
        ask(cx, &who, &format!("{{ inboxPage({args}) {{ {fields} }} }}"))
    };
    let unread = |cx: &TestAppContext| {
        cx.read(|cx| {
            inbox::Messages::get(cx)
                .inbox("me")
                .iter()
                .map(|m| !m.read)
                .collect::<Vec<_>>()
        })
    };
    let hidden = ask(cx, &who, "{ x: inbox { id } x: group { id } }");
    assert_eq!(hidden["data"]["x"], json!([]));
    let preview = page(cx, "limit: 2", "body: text body: from cursor");
    assert_eq!(preview["data"]["inboxPage"][0]["body"], "one");
    assert_eq!(unread(cx), [true, true, true]);
    let first = page(cx, "limit: 2", "id body: text cursor");
    let rows = first["data"]["inboxPage"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (&rows[0]["body"], &rows[1]["body"]),
        (&json!("a"), &json!("b"))
    );
    assert_eq!(unread(cx), [false, false, true]);
    let retry = page(cx, "limit: 2, all: true", "id body: text cursor");
    assert_eq!(retry, first);

    report(cx, "me", "four", "arrived later");
    let after = format!("after: {}", rows[1]["cursor"]);
    let rest = page(cx, &after, "text complete");
    assert_eq!(
        rest["data"]["inboxPage"],
        json!([
            {"text": "", "complete": true}, {"text": "arrived later", "complete": true}
        ])
    );
    assert_eq!(unread(cx), [false; 4]);
    assert_eq!(page(cx, "limit: 1", "text")["data"]["inboxPage"], json!([]));
    for args in [
        "limit: 0",
        "limit: 101",
        "after: \"invalid\"",
        "after: \"0:report:secret\"",
    ] {
        assert!(page(cx, args, "text")["errors"].is_array());
    }
    let restricted = Identity {
        session: who.session.clone(),
        ..Identity::owner()
    };
    assert_eq!(
        ask(cx, &restricted, "{ inboxPage(all: true) { text } }")["data"]["inboxPage"],
        json!([])
    );
    assert!(cx.read(|cx| !inbox::Messages::get(cx).inbox("other")[0].read));
    report(cx, "me", "legacy", "short");
    assert_eq!(
        ask(cx, &who, "{ inbox { id } }")["data"]["inbox"],
        json!([{"id":"report:legacy"}])
    );
    assert_eq!(unread(cx), [false; 5]);
}

#[gpui::test]
fn oversized_inbox_report_reassembles_across_retries_and_reload(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let who = Identity {
        session: Some("me".into()),
        ..Identity::of(Kind::Chat, "")
    };
    let body = "🦀\0".repeat(60_000);
    report(cx, "me", "worker", &body);
    let state = |cx: &TestAppContext| {
        cx.read(|cx| {
            let m = &inbox::Messages::get(cx).inbox("me")[0];
            (m.read_bytes, m.read)
        })
    };
    let refused = cx.update(|cx| query(cx, &who, "{ inbox { text } }"));
    assert!(
        cx.foreground_executor()
            .block_test(refused)
            .unwrap_err()
            .to_string()
            .contains("256 KB")
    );
    let refused = cx.update(|cx| {
        query(
            cx,
            &who,
            "{ inboxPage { a:text b:text c:text d:text e:text } }",
        )
    });
    assert!(cx.foreground_executor().block_test(refused).is_err());
    assert_eq!(state(cx), (0, false));
    let page = |cx: &mut TestAppContext, cursor: &Value, fields: &str| {
        ask(
            cx,
            &who,
            &format!("{{ inboxPage(limit: 1, after: {cursor}) {{ {fields} }} }}"),
        )
    };
    let fields = "id text complete cursor";
    let mut cursor = Value::Null;
    let mut assembled = String::new();
    let preview = page(cx, &cursor, "cursor complete");
    let skipped = &preview["data"]["inboxPage"][0]["cursor"];
    assert!(page(cx, skipped, fields)["errors"].is_array());
    assert!(page(cx, &json!("1:report:worker"), fields)["errors"].is_array());
    assert_eq!(state(cx), (0, false));
    loop {
        let answer = page(cx, &cursor, fields);
        assert!(answer.to_string().len() < 256 * 1024);
        let row = &answer["data"]["inboxPage"][0];
        assert_eq!(row["id"], "report:worker");
        let part = row["text"].as_str().unwrap();
        assert!(!part.is_empty());
        assembled.push_str(part);
        let complete = assembled.len() == body.len();
        assert_eq!(row["complete"], complete);
        assert_eq!(state(cx), (assembled.len(), complete));
        assert_eq!(page(cx, &cursor, fields), answer);
        if cursor.is_null() {
            report(cx, "me", "late", "after the report");
            cx.update(inbox::init);
        } else if !complete {
            page(cx, &Value::Null, fields);
            assert_eq!(state(cx), (assembled.len(), false));
        }
        cursor = row["cursor"].clone();
        if complete {
            break;
        }
    }
    assert_eq!(assembled, body);
    assert!(cx.read(|cx| !inbox::Messages::get(cx).inbox("me")[1].read));
    assert_eq!(
        page(cx, &cursor, "text")["data"]["inboxPage"],
        json!([{"text":"after the report"}])
    );
}

#[gpui::test]
fn mrs_load_within_the_wait_or_are_null_with_their_error_never_empty(cx: &mut TestAppContext) {
    let (_dir, _forge, _, _) = boot(cx);
    let out = ask(
        cx,
        &Identity::owner(),
        "{ workspace { repos { name mrs { id title state } } } }",
    );
    let repos = &out["data"]["workspace"]["repos"];
    assert_eq!(repos[0]["name"], "a");
    assert_eq!(
        repos[0]["mrs"],
        json!([{"id": "2", "title": "Two", "state": "OPENED"},
            {"id": "1", "title": "One", "state": "OPENED"}])
    );
    assert_eq!(repos[1]["mrs"], Value::Null);
    let errors = out["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["path"], json!(["workspace", "repos", 1, "mrs"]));
    let said = errors[0]["message"].as_str().unwrap();
    assert!(
        said.starts_with("b's merge requests: This repository has no remote"),
        "{said}"
    );
}

#[gpui::test]
fn a_subject_reads_its_repo_alone_and_its_mr_alone(cx: &mut TestAppContext) {
    let (_dir, _forge, a, b) = boot(cx);
    let q = format!(
        r#"{{ workspace {{ repos {{ name mrs {{ id }} }} current {{ name }} }}
            other: repo(path: {b:?}) {{ name }} mine: repo(path: {a:?}) {{ name }} }}"#
    );
    let out = ask(cx, &Identity::subject(&a, Some(2)), &q);
    assert_eq!(
        out["data"],
        json!({"workspace": {"repos": [{"name": "a", "mrs": [{"id": "2"}]}],
            "current": {"name": "a"}}, "other": null, "mine": {"name": "a"}})
    );
    let out = ask(cx, &Identity::subject(&b, None), &q);
    assert_eq!(
        out["data"],
        json!({"workspace": {"repos": [{"name": "b", "mrs": null}], "current": {"name": "b"}},
            "other": {"name": "b"}, "mine": null})
    );
    let out = ask(
        cx,
        &Identity::subject(&a, None),
        &format!(r#"{{ repo(path: {a:?}) {{ mrs {{ id }} }} }}"#),
    );
    assert_eq!(out["data"]["repo"]["mrs"], json!([]));
    let out = ask(cx, &Identity::owner(), &q);
    assert_eq!(
        out["data"]["workspace"]["repos"].as_array().unwrap().len(),
        2
    );
}

#[gpui::test]
fn a_repo_s_skills_load_within_the_wait_for_the_owner_and_its_subject(cx: &mut TestAppContext) {
    let (dir, _forge, a, _) = boot(cx);
    let lint = dir
        .path()
        .join("home")
        .join(".agents")
        .join("skills")
        .join("lint");
    std::fs::create_dir_all(&lint).unwrap();
    std::fs::write(lint.join("SKILL.md"), "---\ndescription: Lints\n---\nLint.").unwrap();
    let q = format!(r#"{{ repo(path: {a:?}) {{ skills {{ name source description path }} }} }}"#);
    for who in [Identity::owner(), Identity::subject(&a, None)] {
        let out = ask(cx, &who, &q);
        assert_eq!(
            out["data"]["repo"]["skills"],
            json!([{"name": "lint", "source": "AGENTS", "description": "Lints", "path": lint}])
        );
    }
}

#[gpui::test]
fn playbooks_use_the_requested_repo_only_when_it_is_in_scope(cx: &mut TestAppContext) {
    use detached_core::store::{Kind, RepoStore};

    let (_dir, _forge, a, b) = boot(cx);
    let core = cx.read(|cx| crate::core(cx).clone());
    let store = RepoStore::open(&core, Path::new(&a)).unwrap();
    let files = [(Default::default(), b"Check this repository's API.".to_vec())].into();
    store
        .write(&core, Kind::Playbooks, "work.md", &files)
        .unwrap();
    let q = format!(
        r#"{{ builtin: playbook(name: "work") own: playbook(name: "work", repo: {a:?})
            outside: playbook(name: "work", repo: {b:?}) }}"#
    );
    let out = ask(cx, &Identity::subject(&a, None), &q);
    assert!(
        out["data"]["builtin"]
            .as_str()
            .unwrap()
            .starts_with("# One worker")
    );
    let own = out["data"]["own"].as_str().unwrap();
    assert!(own.starts_with("Check this repository's API."));
    assert!(own.contains("Never estimate time"));
    assert_eq!(out["data"]["outside"], Value::Null);
    assert_eq!(out["errors"][0]["path"], json!(["outside"]));
}

fn git(repo: &str, args: &[&str]) {
    let id = [
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@t",
        "-c",
        "commit.gpgsign=false",
    ];
    let o = std::process::Command::new("git")
        .current_dir(repo)
        .args(id.iter().chain(args))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[gpui::test]
fn docs_route_by_read_when_to_one_section_flag_a_stale_doc_and_write_nothing(
    cx: &mut TestAppContext,
) {
    let (_dir, _forge, a, b) = boot(cx);
    let at = |p: &str| Path::new(&a).join(p);
    std::fs::create_dir_all(at("docs")).unwrap();
    std::fs::write(
        at("docs/INDEX.md"),
        "- docs/f.md — f — read when the watcher misses file events.\n",
    )
    .unwrap();
    let doc = format!(
        "---\ncovers:\n  - f\n---\n# f\n\n## Purpose\nWatches.\n\n## Flow\nEach event of \
         the watcher reloads.\n{}",
        "more\n".repeat(100)
    );
    std::fs::write(at("docs/f.md"), &doc).unwrap();
    git(&a, &["add", "."]);
    git(&a, &["commit", "-qm", "docs"]);
    std::fs::write(at("f"), "moved\n").unwrap();
    git(&a, &["commit", "-qam", "f moved"]);
    let q = |repo: &str| {
        format!(
            r#"{{ repo(path: {repo:?}) {{ docs(query: "how does the watcher handle events") {{
                path heading line text stale }} }} }}"#
        )
    };
    let out = ask(cx, &Identity::subject(&a, None), &q(&a));
    let hits = &out["data"]["repo"]["docs"];
    assert_eq!(hits.as_array().unwrap().len(), 1, "{out}");
    let hit = &hits[0];
    assert_eq!(
        (&hit["path"], &hit["heading"], &hit["line"]),
        (&json!("docs/f.md"), &json!("Flow"), &json!(10))
    );
    assert!(hit["text"].as_str().unwrap().starts_with("Each event"));
    let stale = hit["stale"].as_array().unwrap();
    assert!(
        stale.len() == 1 && stale[0].as_str().unwrap().ends_with(" f moved"),
        "{stale:?}"
    );
    let out = ask(cx, &Identity::owner(), &q(&b));
    assert_eq!(out["data"]["repo"]["docs"], Value::Null);
    assert_eq!(out["errors"][0]["message"], "b has no docs/INDEX.md");
    assert_eq!(std::fs::read_to_string(at("docs/f.md")).unwrap(), doc);
    let status = std::process::Command::new("git")
        .current_dir(&a)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&status.stdout),
        "",
        "the host wrote nothing"
    );
}

#[gpui::test]
fn docs_search_plans_and_decisions_in_a_repo_without_an_index(cx: &mut TestAppContext) {
    let (_dir, _forge, _, b) = boot(cx);
    let at = |p: &str| Path::new(&b).join(p);
    std::fs::create_dir_all(at("docs/decisions")).unwrap();
    std::fs::create_dir_all(at("docs/plans")).unwrap();
    let plan = format!(
        "# Rollout\n\n## Steps\nRotate the checkpoint.\n\n## Detail\n{}",
        "filler\n".repeat(100)
    );
    std::fs::write(at("docs/plans/ROLL.md"), plan).unwrap();
    let decision = "docs/decisions/2026-01-02-b.md";
    std::fs::write(at(decision), "# B\nKeep the last checkpoint.\n").unwrap();

    let q = format!(
        r#"{{ repo(path: {b:?}) {{
            docs(query: "checkpoint rotation") {{ path heading line text }}
            missing: docs(query: "quiescence") {{ path }}
        }} }}"#
    );
    let out = ask(cx, &Identity::subject(&b, None), &q);
    assert_eq!(
        out,
        json!({"data": {"repo": {
            "docs": [
                {"path": "docs/plans/ROLL.md", "heading": "Steps", "line": 3,
                    "text": "Rotate the checkpoint."},
                {"path": decision, "heading": null, "line": 1,
                    "text": "# B\nKeep the last checkpoint."}
            ],
            "missing": []
        }}})
    );
}

#[test]
fn only_a_chat_may_start_a_council() {
    use detached_core::backend::Kind as Session;
    use detached_core::host::{CouncilAct, CouncilOver};
    let act = Act::Council(Box::new(CouncilAct {
        mode: "triage".into(),
        over: CouncilOver::Mr(1),
        repo: None,
        intent: None,
        focus: None,
        criteria: None,
        paths: vec![],
        depth: None,
        lenses: vec![],
        who: Default::default(),
    }));
    assert_eq!(Identity::of(Session::Chat, "/r").may(&act), Ok(()));
    let scope = Scope {
        run: "r".into(),
        participant: "f1".into(),
        finding: None,
    };
    let participants = [
        Identity::of(Session::Untrusted, "/r"),
        Identity::of(Session::Verifier, "/r"),
        Identity::subject("/r", None),
        Identity::participant("/r", scope, &["council"]),
    ];
    for who in participants {
        assert_eq!(
            who.may(&act),
            Err("A Council participant cannot start a Council.".into())
        );
    }
    assert!(Identity::owner().may(&act).is_err());
    assert!(Identity::fix().may(&act).is_err());
    let send = Act::Send(detached_core::host::SendAct {
        to: "a".into(),
        text: "hi".into(),
        reply_to: None,
    });
    assert_eq!(Identity::fix().may(&send), Ok(()));
}

#[gpui::test]
fn identity_repos_in_respects_session_scope(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let api = sb.path("api");
    let web = sb.path("web");
    for path in [&api, &web] {
        std::fs::create_dir_all(path).unwrap();
        sb.git(path, &["init", "-q"]);
        sb.commit(path, "f", "x\n", "initial");
    }
    let (ws1, _) = api::add_folder_in(&sb.state, None, api.display().to_string()).unwrap();
    let ws2 = api::save_workspace(&sb.state, "Web".into(), None).unwrap();
    api::add_folder_in(&sb.state, Some(ws2.clone()), web.display().to_string()).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    let s1 = ScopeId::local(ws1.clone());
    let s2 = ScopeId::local(ws2.clone());
    wait_until(cx, |cx| !Workspace::get(cx).repos_in(&s1).is_empty());
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(ws2.clone(), cx)));
    wait_until(cx, |cx| !Workspace::get(cx).repos_in(&s2).is_empty());

    let who = Identity::owner();
    cx.read(|cx| {
        assert_eq!(
            who.repos_in(&s1, cx)
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["api"]
        );
        assert_eq!(
            who.repos_in(&s2, cx)
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["web"]
        );
    });
}

#[gpui::test]
fn unloaded_repo_status_loads_on_demand_for_detached_read(cx: &mut TestAppContext) {
    let (_dir, _forge, a, b) = boot(cx);
    std::fs::write(Path::new(&b).join("dirty.txt"), "changed\n").unwrap();
    cx.update(|cx| {
        Repo::update(cx, &b, |r, _| r.status = None);
        assert!(Repo::get(cx, &b).unwrap().status.is_none());
    });
    let q = format!(
        r#"{{ repo(path: {b:?}) {{ name branch ahead behind status {{ changed files {{ path kind }} }} }} }}"#
    );
    let out = ask(cx, &Identity::of(Kind::Chat, &a), &q);
    assert!(out.get("errors").is_none(), "{out}");
    assert_eq!(out["data"]["repo"]["name"], "b");
    assert_eq!(out["data"]["repo"]["branch"], "main");
    assert_eq!(out["data"]["repo"]["status"]["changed"], 1);
    assert_eq!(
        out["data"]["repo"]["status"]["files"],
        json!([{"path": "dirty.txt", "kind": "UNTRACKED"}])
    );
}

#[gpui::test]
fn workspace_current_ignores_ui_clicks_for_agents_and_is_null_in_multi_repo_sessions(
    cx: &mut TestAppContext,
) {
    let (_dir, _forge, a, b) = boot(cx);
    let q = "{ workspace { current { path name } } }";
    let single = Identity::of(Kind::Chat, &a);
    let multi = Identity {
        workset: Some((
            cx.read(|cx| Workspace::get(cx).local_id().workspace.clone()),
            "s1".into(),
        )),
        repos: Some(cx.read(|cx| Workspace::get(cx).repos().to_vec())),
        ..Identity::of(Kind::Chat, "")
    };

    assert_eq!(
        ask(cx, &single, q)["data"]["workspace"]["current"]["path"],
        a
    );
    assert_eq!(
        ask(cx, &multi, q)["data"]["workspace"]["current"],
        Value::Null
    );
    assert_eq!(
        ask(cx, &Identity::owner(), q)["data"]["workspace"]["current"]["path"],
        a
    );

    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.set_current(Some(b.clone()), cx)));
    assert_eq!(
        cx.read(|cx| Workspace::get(cx).current().map(String::from)),
        Some(b.clone())
    );

    assert_eq!(
        ask(cx, &single, q)["data"]["workspace"]["current"]["path"],
        a,
        "agent current stays on its own repo"
    );
    assert_eq!(
        ask(cx, &multi, q)["data"]["workspace"]["current"],
        Value::Null
    );
    assert_eq!(
        ask(cx, &Identity::owner(), q)["data"]["workspace"]["current"]["path"],
        b
    );
}

#[gpui::test]
fn councils_exposes_repo_and_filters_by_repo(cx: &mut TestAppContext) {
    use detached_core::adapters::{BLOCK, CLAUDE, Config, CouncilStart};
    use detached_core::backend::Spec;
    use detached_core::council::run::{Over, Start};

    let sb = Sandbox::new();
    let cli = detached_core::testutil::claude::fake();
    let claude_dir = sb.path("claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    {
        let mut env = sb.state.env.write().unwrap();
        env.vars
            .push(("CLAUDE_CONFIG_DIR".into(), claude_dir.display().to_string()));
        for &k in CLAUDE.env {
            if !env.vars.iter().any(|(n, _)| n == k) {
                env.vars.push((k.into(), String::new()));
            }
        }
    }
    sb.state
        .set_block(
            BLOCK,
            Config {
                cli: [(CLAUDE.id.into(), cli.display().to_string())].into(),
                council: CouncilStart::Free,
                ..Config::default()
            },
        )
        .unwrap();
    let folder = sb.path("repos");
    for name in ["api", "web"] {
        let repo = folder.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "f", "x\n", "initial");
    }
    sb.state
        .add_folder(None, folder.display().to_string())
        .unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        let repos = Workspace::get(cx).repos();
        repos.iter().any(|r| r.name == "api") && repos.iter().any(|r| r.name == "web")
    });
    let path = |name: &str| {
        cx.read(|cx| {
            Workspace::get(cx)
                .repos()
                .iter()
                .find(|r| r.name == name && r.worktree_of.is_none())
                .unwrap()
                .path
                .clone()
        })
    };
    let (api, web) = (path("api"), path("web"));
    let start = |repo: &str, cx: &mut TestAppContext| {
        let s = Start {
            repo: repo.into(),
            mode: "dialectic".into(),
            over: Over::Question(format!("Question for {repo}?")),
            branch: "main".into(),
            remote: false,
            base: "main".into(),
            untrusted: false,
            head: None,
            budget: None,
            ask: None,
            depth: Default::default(),
            lenses: vec![],
            roles: vec![],
            codex: false,
            session: None,
            who: Default::default(),
        };
        cx.update(|cx| crate::council::live::start(s, cx))
    };
    let c_api = start(&api, cx);
    let c_web = start(&web, cx);
    let run_api = c_api.read_with(cx, |p, _| p.run.clone());
    let run_web = c_web.read_with(cx, |p, _| p.run.clone());
    let chat =
        cx.update(|cx| session::Session::open(Spec::new(&CLAUDE, &api, Kind::Chat), None, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let sid = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    c_api.update(cx, |p, _| p.askers.push(sid.clone()));
    c_web.update(cx, |p, _| p.askers.push(sid.clone()));

    let who = Identity {
        session: Some(sid),
        ..Identity::of(Kind::Chat, &api)
    };
    let all = ask(cx, &who, "{ councils { run repo } }");
    assert_eq!(
        all["data"]["councils"].as_array().unwrap().len(),
        2,
        "{all}"
    );
    let only_web = ask(
        cx,
        &who,
        &format!("{{ councils(repo: {web:?}) {{ run repo }} }}"),
    );
    assert_eq!(
        only_web["data"]["councils"],
        json!([{"run": run_web, "repo": web}])
    );
    let only_api = ask(
        cx,
        &who,
        &format!("{{ councils(repo: {api:?}) {{ run repo }} }}"),
    );
    assert_eq!(
        only_api["data"]["councils"],
        json!([{"run": run_api, "repo": api}])
    );
    c_api.update(cx, |p, cx| p.cancel(cx));
    c_web.update(cx, |p, cx| p.cancel(cx));
    drop(chat);
    cx.update(|_| {});
}

#[gpui::test]
fn detached_act_defaults_in_single_repo_accepts_other_and_rejects_ambiguous(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::{BLOCK, CLAUDE, Config, CouncilStart};
    use detached_core::backend::Spec;
    use detached_core::council::marks;
    use detached_core::host::{CouncilAct, CouncilOver};
    use detached_core::processes::{self, Agents, Definition, gate};
    use detached_core::sessions;

    let sb = Sandbox::new();
    let cli = detached_core::testutil::claude::fake();
    let claude_dir = sb.path("claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    {
        let mut env = sb.state.env.write().unwrap();
        env.vars
            .push(("CLAUDE_CONFIG_DIR".into(), claude_dir.display().to_string()));
        for &k in CLAUDE.env {
            if !env.vars.iter().any(|(n, _)| n == k) {
                env.vars.push((k.into(), String::new()));
            }
        }
    }
    sb.state
        .set_block(
            BLOCK,
            Config {
                cli: [(CLAUDE.id.into(), cli.display().to_string())].into(),
                council: CouncilStart::Free,
                ..Config::default()
            },
        )
        .unwrap();
    let folder = sb.path("repos");
    for name in ["api", "web"] {
        let repo = folder.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "f", "x\n", "initial");
        let cmd = format!("echo ok-{name}");
        processes::save(
            &sb.state,
            &repo,
            &Definition {
                name: gate::NAME.into(),
                command: cmd,
                agents: Agents::Start,
                ..Default::default()
            },
        )
        .unwrap();
        marks::mark_repo(&sb.state, &repo.display().to_string()).unwrap();
    }
    let (ws, _) = api::add_folder_in(&sb.state, None, folder.display().to_string()).unwrap();
    let mut wts = vec![];
    for name in ["api", "web"] {
        let main = folder.join(name);
        let wt = sb.path(&format!("{name}-wt"));
        sb.git(
            &main,
            &["worktree", "add", "-qb", "topic", wt.to_str().unwrap()],
        );
        marks::mark_repo(&sb.state, &wt.display().to_string()).unwrap();
        wts.push(wt.display().to_string());
    }
    let set = sessions::adopt(&sb.state, &ws, "Both", &wts).unwrap();
    let scratch = sessions::chat_root(&sb.state, &ws, &set.id)
        .unwrap()
        .join("chat-0");
    std::fs::create_dir_all(&scratch).unwrap();

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        let repos = Workspace::get(cx).repos();
        repos.iter().any(|r| r.name == "api") && repos.iter().any(|r| r.name == "web")
    });
    let path = |name: &str| {
        cx.read(|cx| {
            Workspace::get(cx)
                .repos()
                .iter()
                .find(|r| r.name == name && r.worktree_of.is_none())
                .unwrap()
                .path
                .clone()
        })
    };
    let (api, web) = (path("api"), path("web"));

    let turn = |chat: &gpui::Entity<session::Session>, prompt: &str, cx: &mut TestAppContext| {
        let from = chat.read_with(cx, |s, _| s.items.len());
        chat.update(cx, |s, cx| s.prompt(prompt.into(), cx));
        wait_until(cx, |cx| {
            let s = chat.read(cx);
            s.state == State::Idle && s.items.len() > from + 1
        });
        chat.read_with(cx, |s, _| {
            s.items[from..]
                .iter()
                .filter_map(|i| match i {
                    Item::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<String>()
        })
    };

    // Single-repo chat on `api` in a two-repo workspace: omitted `repo` defaults to `api`, explicit `web` works.
    let single =
        cx.update(|cx| session::Session::open(Spec::new(&CLAUDE, &api, Kind::Chat), None, cx));
    wait_until(cx, |cx| single.read(cx).state == State::Idle);

    let default_gate: Value = serde_json::from_str(&turn(
        &single,
        &format!("act {}", json!({"action": "gate", "args": {}})),
        cx,
    ))
    .unwrap();
    assert_eq!(default_gate["passed"], true);
    assert!(
        default_gate["logQuery"]
            .as_str()
            .unwrap()
            .contains(&json!(api).to_string())
    );

    let web_gate: Value = serde_json::from_str(&turn(
        &single,
        &format!("act {}", json!({"action": "gate", "args": {"repo": web}})),
        cx,
    ))
    .unwrap();
    assert_eq!(web_gate["passed"], true);
    assert!(
        web_gate["logQuery"]
            .as_str()
            .unwrap()
            .contains(&json!(web).to_string())
    );

    // Omitting `repo` on `proc` and `watch` defaults to `api` (fails on missing proc, not repo validation).
    let proc_out = turn(
        &single,
        &format!(
            "act {}",
            json!({"action": "proc", "args": {"op": "stop", "name": "dev"}})
        ),
        cx,
    );
    assert!(
        !proc_out.contains("Specify repo") && !proc_out.contains("not a repo"),
        "{proc_out}"
    );
    let watch_out = turn(
        &single,
        &format!(
            "act {}",
            json!({"action": "watch", "args": {"process": "dev"}})
        ),
        cx,
    );
    assert!(watch_out.contains("does not run in api"), "{watch_out}");

    // Multi-repo named session chat: omitted `repo` is rejected listing both repos.
    let multi_spec = Spec::new(&CLAUDE, scratch.to_str().unwrap(), Kind::Chat);
    let multi = cx.update(|cx| {
        session::Session::open_in_workset(
            multi_spec,
            None,
            vec![],
            (ws.clone(), set.id.clone()),
            cx,
        )
    });
    wait_until(cx, |cx| multi.read(cx).state == State::Idle);
    // Sync session repos by running one host query first.
    let multi_cur: Value = serde_json::from_str(&turn(
        &multi,
        "query { workspace { current { path } repos { path } } }",
        cx,
    ))
    .unwrap();
    assert_eq!(multi_cur["data"]["workspace"]["current"], Value::Null);
    assert_eq!(
        multi_cur["data"]["workspace"]["repos"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    for (name, args) in [
        ("gate", json!({})),
        ("proc", json!({"op": "stop", "name": "dev"})),
        ("define", json!({"name": "dev", "command": "echo hi"})),
        ("watch", json!({"process": "dev"})),
        ("work", json!({"brief": "do it"})),
    ] {
        let out = turn(
            &multi,
            &format!("act {}", json!({"action": name, "args": args})),
            cx,
        );
        assert!(
            out.contains("Specify repo") && out.contains(&wts[0]) && out.contains(&wts[1]),
            "{name}: {out}"
        );
    }

    let council_err = {
        let task = cx.update(|cx| {
            crate::council::launch::start(
                cx,
                multi.clone(),
                CouncilAct {
                    mode: "dialectic".into(),
                    over: CouncilOver::Question("Which?".into()),
                    repo: None,
                    intent: Some("pick".into()),
                    focus: Some("cost".into()),
                    criteria: None,
                    paths: vec![],
                    depth: None,
                    lenses: vec![],
                    who: Default::default(),
                },
            )
        });
        cx.foreground_executor().block_test(task).unwrap_err()
    };
    assert!(
        council_err.contains("Specify repo")
            && council_err.contains(&wts[0])
            && council_err.contains(&wts[1]),
        "{council_err}"
    );
    // `resolve_repo` with `defaults: None` honors `Identity.repo`, and empty `all` reports no repos.
    cx.read(|cx| {
        let scope = Workspace::get(cx).local_id().clone();
        let chat_who = Identity::of(Kind::Chat, &api);
        assert_eq!(
            chat_who.resolve_repo(&scope, None, None, cx).unwrap().path,
            api
        );
        let empty = Identity {
            repos: Some(vec![]),
            ..Identity::owner()
        };
        let bogus = [api.clone(), web.clone()];
        assert_eq!(
            empty
                .resolve_repo(&scope, Some(&bogus), None, cx)
                .unwrap_err(),
            "This session has no repos."
        );
    });

    // Non-session_chat in a named session syncs workset repos on host tool calls.
    let member_chat = cx.update(|cx| {
        session::Session::open_in_workset(
            Spec::new(&CLAUDE, &wts[0], Kind::Chat),
            None,
            vec![],
            (ws.clone(), set.id.clone()),
            cx,
        )
    });
    wait_until(cx, |cx| member_chat.read(cx).state == State::Idle);
    assert!(!member_chat.read_with(cx, |s, _| s.spec.session_chat));
    let other_watch = turn(
        &member_chat,
        &format!(
            "act {}",
            json!({"action": "watch", "args": {"repo": wts[1], "process": "dev"}})
        ),
        cx,
    );
    assert!(other_watch.contains("does not run in web"), "{other_watch}");
    let own_watch = turn(
        &member_chat,
        &format!(
            "act {}",
            json!({"action": "watch", "args": {"process": "dev"}})
        ),
        cx,
    );
    assert!(own_watch.contains("does not run in api"), "{own_watch}");

    drop(member_chat);
    drop(single);
    drop(multi);
    cx.update(|_| {});
}

#[gpui::test]
fn knowledge_repos_appear_in_graphql_block_acts_and_pass_read_only_to_chats(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::CLAUDE;
    use detached_core::backend::Spec;

    let sb = Sandbox::new();
    let api_dir = sb.path("ws/api");
    let kb_dir = sb.path("ws/docs");
    for (dir, file, body) in [
        (&api_dir, "main.rs", "fn main() {}\n"),
        (&kb_dir, "spec.md", "architecture-token\n"),
    ] {
        std::fs::create_dir_all(dir).unwrap();
        sb.git(dir, &["init", "-q", "-b", "main"]);
        sb.commit(dir, file, body, "init");
    }
    let folder = sb.path("ws").display().to_string();
    let api = api_dir.display().to_string();
    let kb = kb_dir.display().to_string();
    let (ws, _) = detached_core::knowledge::add_folder(&sb.state, None, folder, false).unwrap();
    detached_core::knowledge::set_read_only(&sb.state, &ws, kb.clone(), true).unwrap();
    let fake = detached_core::testutil::claude::fake();
    let cfg = detached_core::adapters::Config {
        cli: [(CLAUDE.id.into(), fake.display().to_string())].into(),
        ..Default::default()
    };
    sb.state
        .set_block(detached_core::adapters::BLOCK, cfg)
        .unwrap();

    let Sandbox { dir: _dir, state } = sb;
    let core = Arc::new(state);
    cx.update(|cx| crate::init(core.clone(), cx));
    wait_until(cx, |cx| {
        let w = Workspace::get(cx);
        w.repos().len() == 2 && !crate::invalidate::rescanning(cx)
    });

    // GraphQL lists knowledge repos, excludes them from available, flags Repo.readOnly, and searches them.
    let kb_lit = serde_json::to_string(&kb).unwrap();
    let q = format!(
        r#"{{
            workspace {{
                knowledge {{ name path }}
                available {{ name path }}
                repos {{ name path readOnly }}
            }}
            availableSearch(path: {kb_lit}, pattern: "architecture-token", source: WORKTREE) {{ path text }}
        }}"#
    );
    let task = cx.update(|cx| query(cx, &Identity::owner(), &q));
    let out = cx.foreground_executor().block_test(task).unwrap();
    assert!(out.get("errors").is_none(), "{out}");
    assert_eq!(
        out["data"]["workspace"]["knowledge"],
        json!([{"name": "docs", "path": kb}])
    );
    assert_eq!(
        out["data"]["workspace"]["available"],
        json!([{"name": "api", "path": api}])
    );
    let repos = out["data"]["workspace"]["repos"].as_array().unwrap();
    assert_eq!(
        repos.iter().find(|r| r["path"] == kb).unwrap()["readOnly"],
        true
    );
    assert_eq!(
        repos.iter().find(|r| r["path"] == api).unwrap()["readOnly"],
        false
    );
    let hits = out["data"]["availableSearch"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["path"], "spec.md");

    // A chat on the writable repo gets the knowledge root read-only in Claude's args and prompt,
    // and detached_act refuses write/execution actions on the knowledge repo.
    let turn = |chat: &gpui::Entity<session::Session>, prompt: &str, cx: &mut TestAppContext| {
        let from = chat.read_with(cx, |s, _| s.items.len());
        chat.update(cx, |s, cx| s.prompt(prompt.into(), cx));
        wait_until(cx, |cx| {
            let s = chat.read(cx);
            s.state == State::Idle && s.items.len() > from + 1
        });
        chat.read_with(cx, |s, _| {
            s.items[from..]
                .iter()
                .filter_map(|i| match i {
                    Item::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<String>()
        })
    };
    let chat =
        cx.update(|cx| session::Session::open(Spec::new(&CLAUDE, &api, Kind::Chat), None, cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let argv = turn(&chat, "argv", cx);
    let args: Vec<String> = serde_json::from_str(&argv).expect("argv json");
    assert!(
        args.windows(2).any(|w| w[0] == "--add-dir" && w[1] == kb),
        "{args:?}"
    );
    assert!(
        args.windows(2).any(|w| {
            w[0] == "--append-system-prompt"
                && w[1].contains(&format!("Knowledge base, read only: docs — {kb}"))
        }),
        "{args:?}"
    );
    let disallowed = args
        .iter()
        .find(|a| a.starts_with("--disallowedTools="))
        .expect("disallowedTools");
    assert!(
        disallowed.contains("Edit(") && disallowed.contains("Write("),
        "{disallowed}"
    );

    for act in [
        json!({"action": "proc", "args": {"op": "start", "repo": kb, "name": "dev"}}),
        json!({"action": "define", "args": {"repo": kb, "name": "dev", "command": "echo hi"}}),
        json!({"action": "gate", "args": {"repo": kb}}),
        json!({"action": "council", "args": {"repo": kb, "mode": "review", "over": {"branch": {"branch": "main"}}}}),
    ] {
        let reply = turn(&chat, &format!("act {act}"), cx);
        assert!(
            reply.contains("read-only"),
            "expected read-only refusal for {act}: {reply}"
        );
    }

    drop(chat);
    cx.update(|_| {});
}

#[gpui::test]
fn jira_issue_and_search_resolve_through_detached_read(cx: &mut TestAppContext) {
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};

    let (_dir, forge, a, _) = boot(cx);
    let forge_dc = detached_forge_fake::Forge::start().unwrap();
    let mut cloud_seed = detached_forge_fake::JiraSeed::sample();
    cloud_seed.projects.retain(|p| p.key == "DET");
    cloud_seed.issues.retain(|i| i.project == "DET");
    forge.seed_jira(cloud_seed);
    let mut dc_seed = detached_forge_fake::JiraSeed::sample();
    dc_seed.projects.retain(|p| p.key == "OPS");
    dc_seed.issues.retain(|i| i.project == "OPS");
    forge_dc.seed_jira(dc_seed);
    cx.read(|cx| {
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::DataCenter,
                base_url: forge_dc.jira_dc(),
                email: String::new(),
                label: "Ops DC".into(),
                token: Some("jira-dc-token".into()),
            },
        )
        .unwrap();
    });
    let who = Identity::of(Kind::Chat, &a);
    let one = ask(
        cx,
        &who,
        r#"{ jiraIssue(key: "DET-101") { key summary status statusCategory issueType priority assignee project description url comments { author body } transitions { id name toStatus toCategory } } }"#,
    );
    assert!(one.get("errors").is_none(), "{one}");
    assert_eq!(one["data"]["jiraIssue"]["key"], "DET-101");
    assert_eq!(one["data"]["jiraIssue"]["statusCategory"], "inProgress");
    assert!(
        one["data"]["jiraIssue"]["description"]
            .as_str()
            .unwrap()
            .contains("## Problem")
    );
    assert_eq!(one["data"]["jiraIssue"]["comments"][0]["author"], "Alex PM");
    let trs = one["data"]["jiraIssue"]["transitions"].as_array().unwrap();
    assert!(
        trs.iter().any(|t| t["id"] == "31"
            && t["name"] == "In Review"
            && t["toStatus"] == "In Review"
            && t["toCategory"] == "inProgress"),
        "{trs:?}"
    );

    let ops = ask(
        cx,
        &who,
        r#"{ jiraIssue(key: "OPS-7") { key summary status } }"#,
    );
    assert!(ops.get("errors").is_none(), "{ops}");
    assert_eq!(ops["data"]["jiraIssue"]["key"], "OPS-7");
    assert_eq!(ops["data"]["jiraIssue"]["status"], "Done");

    let list = ask(
        cx,
        &who,
        r#"{ jiraSearch(jql: "project = DET") { key summary } }"#,
    );
    assert!(list.get("errors").is_none(), "{list}");
    let keys: Vec<&str> = list["data"]["jiraSearch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["DET-101", "DET-102"]);

    let projects = ask(cx, &who, r#"{ jiraProjects { key name issueTypes } }"#);
    assert!(projects.get("errors").is_none(), "{projects}");
    assert_eq!(
        projects["data"]["jiraProjects"],
        json!([
            { "key": "DET", "name": "Detached", "issueTypes": ["Bug", "Story", "Task"] },
            { "key": "OPS", "name": "Operations", "issueTypes": ["Task", "Incident"] }
        ])
    );

    let jira_act = Act::Jira(detached_core::host::JiraAct::Transition {
        key: "DET-101".into(),
        to: "In Review".into(),
        tracker: None,
    });
    assert_eq!(Identity::of(Kind::Chat, &a).may(&jira_act), Ok(()));
    let scope = Scope {
        run: "r1".into(),
        participant: "bugs".into(),
        finding: None,
    };
    for blocked in [
        Identity::of(Kind::Untrusted, &a),
        Identity::of(Kind::Verifier, &a),
        Identity::of(Kind::Draft, &a),
        Identity::subject(&a, None),
        Identity::participant(&a, scope.clone(), &["jira"]),
        Identity::fix(),
    ] {
        assert!(blocked.may(&jira_act).is_err(), "{blocked:?}");
    }

    let tracker_act = Act::Tracker(detached_core::host::TrackerAct::Transition {
        key: "ENG-1".into(),
        to: "In Review".into(),
        tracker: None,
    });
    assert_eq!(Identity::of(Kind::Chat, &a).may(&tracker_act), Ok(()));
    assert!(
        Identity::participant(&a, scope, &["tracker"])
            .may(&tracker_act)
            .is_err()
    );
}

#[gpui::test]
fn jira_search_targets_a_chosen_jira_account(cx: &mut TestAppContext) {
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};

    let (_dir, forge, a, _) = boot(cx);
    let forge_dc = detached_forge_fake::Forge::start().unwrap();
    let mut cloud_seed = detached_forge_fake::JiraSeed::sample();
    cloud_seed.projects.retain(|p| p.key == "DET");
    cloud_seed.issues.retain(|i| i.project == "DET");
    forge.seed_jira(cloud_seed);
    let mut dc_seed = detached_forge_fake::JiraSeed::sample();
    dc_seed.projects.retain(|p| p.key == "OPS");
    dc_seed.issues.retain(|i| i.project == "OPS");
    forge_dc.seed_jira(dc_seed);
    cx.read(|cx| {
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        jira::save_account(
            crate::core(cx),
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::DataCenter,
                base_url: forge_dc.jira_dc(),
                email: String::new(),
                label: "Ops DC".into(),
                token: Some("jira-dc-token".into()),
            },
        )
        .unwrap();
    });
    let who = Identity::of(Kind::Chat, &a);
    let second = ask(
        cx,
        &who,
        r#"{ jiraSearch(jql: "project = OPS", tracker: "Ops DC") { key summary } }"#,
    );
    assert!(second.get("errors").is_none(), "{second}");
    let keys: Vec<&str> = second["data"]["jiraSearch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["OPS-7"]);

    let default = ask(cx, &who, r#"{ jiraSearch(jql: "project = DET") { key } }"#);
    assert!(default.get("errors").is_none(), "{default}");
    let keys: Vec<&str> = default["data"]["jiraSearch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["DET-101", "DET-102"]);
}

#[test]
fn tracker_acts_target_the_chosen_tracker_when_projects_collide() {
    use detached_core::git::testutil::Sandbox;
    use detached_core::host::TrackerAct;
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
    use detached_core::tracker::TrackerSource;
    use detached_forge_fake::{Forge, JiraSeed};

    use crate::jira::{PreparedOp, prepare_act};

    let sb = Sandbox::new();
    let first_forge = Forge::start().unwrap();
    let second_forge = Forge::start().unwrap();
    for (forge, summary) in [
        (&first_forge, "First DET-101"),
        (&second_forge, "Second DET-101"),
    ] {
        let mut seed = JiraSeed::sample();
        seed.projects.retain(|p| p.key == "DET");
        seed.issues.retain(|i| i.key == "DET-101");
        seed.issues[0].summary = summary.into();
        forge.seed_jira(seed);
    }
    let first = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: first_forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "First".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();
    let second = jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: second_forge.jira_cloud(),
            email: "dev@example.com".into(),
            label: "Second".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();

    let default_act: TrackerAct = serde_json::from_value(json!({
        "op": "comment",
        "key": "DET-101",
        "body": "default",
    }))
    .unwrap();
    let default_prepared = prepare_act(&sb.state, None, &default_act).unwrap();
    assert_eq!(
        default_prepared.info.source,
        TrackerSource::Jira {
            account_id: first.id,
        }
    );

    let want = TrackerSource::Jira {
        account_id: second.id,
    };
    for raw in [
        json!({"op": "transition", "key": "DET-101", "to": "In Review", "tracker": "Second"}),
        json!({"op": "comment", "key": "DET-101", "body": "Hi", "tracker": "Second"}),
        json!({"op": "assign", "key": "DET-101", "assignee": "me", "tracker": "Second"}),
        json!({"op": "create", "project": "DET", "type": "Bug", "summary": "New", "tracker": "Second"}),
    ] {
        let act: TrackerAct = serde_json::from_value(raw.clone())
            .unwrap_or_else(|e| panic!("failed to parse {raw}: {e}"));
        let prepared = prepare_act(&sb.state, None, &act)
            .unwrap_or_else(|e| panic!("prepare_act failed for {raw}: {e}"));
        assert_eq!(prepared.info.source, want, "{raw}");
        match &prepared.op {
            PreparedOp::Transition { summary, .. }
            | PreparedOp::Comment { summary, .. }
            | PreparedOp::Assign { summary, .. } => {
                assert_eq!(summary, "Second DET-101", "{raw}");
            }
            PreparedOp::Create { summary, .. } => {
                assert_eq!(summary, "New", "{raw}");
            }
        }
    }
}

#[gpui::test]
fn tracker_queries_resolve_plugin_and_jira_sources(cx: &mut TestAppContext) {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;

    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
    use detached_core::plugins;

    let (dir, forge, a, _) = boot(cx);
    cx.read(|cx| {
        let core = crate::core(cx);
        jira::save_account(
            core,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        let src = dir.path().join("linear-src");
        fs::create_dir_all(&src).unwrap();
        let bin = format!("fake_tracker{EXE_SUFFIX}");
        fs::copy(detached_core::testutil::fake_tracker(), src.join(&bin)).unwrap();
        fs::write(
            src.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"linear\"\nname = \"Linear\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\", \"--prefix\", \"ENG\"]\n"
            ),
        )
        .unwrap();
        let p = plugins::install(core, &src, &plugins::Scope::Global).unwrap();
        plugins::set_on(core, &p, true).unwrap();
        plugins::accept(core, &p).unwrap();
    });
    let who = Identity::of(Kind::Chat, &a);
    let projects = ask(
        cx,
        &who,
        r#"{ trackerProjects { key name tracker issueTypes } }"#,
    );
    assert!(projects.get("errors").is_none(), "{projects}");
    let list = projects["data"]["trackerProjects"].as_array().unwrap();
    assert!(
        list.iter()
            .any(|p| p["key"] == "ENG" && p["tracker"] == "Linear")
    );
    assert!(
        list.iter()
            .any(|p| p["key"] == "DET" && p["tracker"] == "Work")
    );

    let issue = ask(
        cx,
        &who,
        r#"{ trackerIssue(key: "ENG-1") { key summary status transitions { name } } }"#,
    );
    assert!(issue.get("errors").is_none(), "{issue}");
    assert_eq!(issue["data"]["trackerIssue"]["key"], "ENG-1");
    assert_eq!(issue["data"]["trackerIssue"]["summary"], "Fix PTY leak");

    let search = ask(
        cx,
        &who,
        r#"{ trackerSearch(query: "PTY", tracker: "linear", limit: 10) { key summary } }"#,
    );
    assert!(search.get("errors").is_none(), "{search}");
    let keys: Vec<&str> = search["data"]["trackerSearch"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["ENG-1"]);
}

#[gpui::test]
fn restricted_identities_cannot_read_trackers_usage_or_unscoped_forge(cx: &mut TestAppContext) {
    use std::env::consts::EXE_SUFFIX;

    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
    use detached_core::plugins;
    use detached_forge_fake::{
        Comment as FakeComment, Issue as FakeIssue, Pipeline as FakePipeline, Status as FakeStatus,
    };

    let (dir, forge, a, _) = boot(cx);
    let pipeline = FakePipeline {
        id: 50,
        r#ref: "main".into(),
        sha: "0".repeat(40),
        status: FakeStatus::Failed,
        jobs: vec![],
        source: Some("push".into()),
    };
    let issue = FakeIssue {
        number: 9,
        title: "Fix panic".into(),
        description: "Repro".into(),
        author: "carol".into(),
        comments: vec![FakeComment {
            author: "dave".into(),
            body: "Confirmed".into(),
        }],
    };
    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: ForgeKind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines: vec![pipeline],
            issues: vec![issue],
            git: None,
        }],
    });
    cx.read(|cx| {
        let core = crate::core(cx);
        jira::save_account(
            core,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Work".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        let src = dir.path().join("linear-src");
        let bin = format!("fake_tracker{EXE_SUFFIX}");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::copy(detached_core::testutil::fake_tracker(), src.join(&bin)).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            format!("detached = 2\nid = \"linear\"\nname = \"Linear\"\nversion = \"0.1.0\"\n[tracker]\nrun = [\"./{bin}\", \"--prefix\", \"ENG\"]\n"),
        )
        .unwrap();
        let p = plugins::install(core, &src, &plugins::Scope::Global).unwrap();
        plugins::set_on(core, &p, true).unwrap();
        plugins::accept(core, &p).unwrap();
    });

    let tracker_q = r#"{
        trackerIssue(key: "ENG-1") { key summary }
        trackerSearch(query: "PTY", tracker: "linear", limit: 5) { key summary }
        trackerProjects { key }
        jiraIssue(key: "DET-101") { key summary }
        jiraSearch(jql: "project = DET", limit: 5) { key summary }
        jiraProjects { key }
        usage { totals { turns } }
    }"#;
    let forge_q = format!(
        r#"{{ repo(path: {a:?}) {{ issue(number: 9) {{ number title }} pipelines(all: true) {{ id }} }} }}"#
    );
    let chat = Identity::of(Kind::Chat, &a);
    let ok = ask(
        cx,
        &chat,
        r#"{ trackerIssue(key: "ENG-1") { summary } jiraProjects { key } usage { totals { turns } } }"#,
    );
    assert!(
        ok.get("errors").is_none() && ok["data"]["trackerIssue"]["summary"] == "Fix PTY leak",
        "{ok}"
    );
    let ok = ask(cx, &chat, &forge_q);
    assert!(
        ok.get("errors").is_none() && ok["data"]["repo"]["issue"]["title"] == "Fix panic",
        "{ok}"
    );
    assert_eq!(ok["data"]["repo"]["pipelines"][0]["id"], "50");

    let council = Identity::participant(
        &a,
        Scope {
            run: "r1".into(),
            participant: "p1".into(),
            finding: None,
        },
        &["report_finding", "done"],
    );
    let fields = [
        "trackerIssue",
        "trackerSearch",
        "trackerProjects",
        "jiraIssue",
        "jiraSearch",
        "jiraProjects",
        "usage",
    ];
    for (label, who, has_repo) in [
        ("subject", Identity::subject(&a, Some(2)), true),
        ("untrusted", Identity::of(Kind::Untrusted, &a), true),
        ("verifier", Identity::of(Kind::Verifier, &a), true),
        ("draft", Identity::of(Kind::Draft, &a), false),
        ("council", council, true),
    ] {
        let out = ask(cx, &who, tracker_q);
        assert!(!out.to_string().contains("Fix PTY leak"), "{label}: {out}");
        let errs = out["errors"].as_array().cloned().unwrap_or_default();
        for field in fields {
            assert!(out["data"][field].is_null(), "{label}.{field}: {out}");
            assert!(
                errs.iter().any(|e| e["path"] == json!([field])),
                "{label}.{field}: {out}"
            );
        }
        if has_repo {
            let out = ask(cx, &who, &forge_q);
            assert!(
                out.get("errors").is_none() && out["data"]["repo"]["issue"].is_null(),
                "{label}: {out}"
            );
            assert_eq!(
                out["data"]["repo"]["pipelines"],
                json!([]),
                "{label}: {out}"
            );
        }
    }
}

#[gpui::test]
fn plugin_skills_are_searchable_through_detached_read_and_mcp_prompts(cx: &mut TestAppContext) {
    use detached_core::plugins;
    let (dir, _forge, _a, _) = boot(cx);
    let src = dir.path().join("outline");
    std::fs::create_dir_all(src.join("skills/find-docs/refs")).unwrap();
    std::fs::write(
        src.join("plugin.toml"),
        "detached = 1\nid = \"outline\"\nname = \"Outline\"\n",
    )
    .unwrap();
    std::fs::write(
        src.join("skills/find-docs/SKILL.md"),
        "---\ndescription: Search Outline first\n---\nAlways search Outline before asking.",
    )
    .unwrap();
    std::fs::write(src.join("skills/find-docs/refs/cli.md"), "outline search").unwrap();
    let core = cx.read(|cx| crate::core(cx).clone());
    let p = plugins::install(&core, &src, &plugins::Scope::Global).unwrap();
    plugins::set_on(&core, &p, true).unwrap();
    // Unconsented plugin does not show up.
    let before = ask(
        cx,
        &Identity::owner(),
        r#"{ skills(query: "outline") { name } }"#,
    );
    assert!(before.get("errors").is_none(), "{before}");
    assert_eq!(before["data"]["skills"], json!([]));
    plugins::accept(&core, &p).unwrap();

    let out = ask(
        cx,
        &Identity::owner(),
        r#"{ skills(query: "outline") { name source plugin description body files cli: file(path: "refs/cli.md") } }"#,
    );
    assert!(out.get("errors").is_none(), "{out}");
    assert_eq!(
        out["data"]["skills"],
        json!([{
            "name": "find-docs",
            "source": "PLUGIN",
            "plugin": "Outline",
            "description": "Search Outline first",
            "body": "---\ndescription: Search Outline first\n---\nAlways search Outline before asking.",
            "files": ["SKILL.md", "refs/cli.md"],
            "cli": "outline search",
        }])
    );

    // Wire detached_core::host::server to this query result for prompts/list and prompts/get.
    let list_data = ask(cx, &Identity::owner(), "{ skills { name description } }");
    let get_data = ask(
        cx,
        &Identity::owner(),
        r#"{ skills(name: "find-docs") { name description body } }"#,
    );
    let mcp = detached_core::host::server(move |call| match call {
        detached_core::host::Call::Read(q) if q.contains("name:") => Ok(get_data.clone()),
        detached_core::host::Call::Read(_) => Ok(list_data.clone()),
        _ => Err("unexpected".into()),
    });
    let prompts = mcp(json!({"jsonrpc": "2.0", "id": 1, "method": "prompts/list"}));
    assert_eq!(
        prompts["result"]["prompts"],
        json!([{"name": "find-docs", "description": "Search Outline first"}])
    );
    let prompt = mcp(json!({"jsonrpc": "2.0", "id": 2, "method": "prompts/get",
        "params": {"name": "find-docs"}}));
    assert_eq!(
        prompt["result"]["messages"][0]["content"]["text"],
        "---\ndescription: Search Outline first\n---\nAlways search Outline before asking."
    );
}

#[gpui::test]
fn session_skills_scope_to_single_repo_chat_and_preserve_source_precedence_across_repos(
    cx: &mut TestAppContext,
) {
    use detached_core::store::{Kind as StoreKind, RepoStore};
    use detached_core::trust;

    let (_dir, _forge, a, b) = boot(cx);
    let core = cx.read(|cx| crate::core(cx).clone());

    let store_a = RepoStore::open(&core, a.as_ref()).unwrap();
    store_a
        .write(
            &core,
            StoreKind::Skills,
            "a-only",
            &[("SKILL.md".into(), b"only in a".to_vec())].into(),
        )
        .unwrap();
    let a_project = Path::new(&a).join(".claude/skills/deploy");
    std::fs::create_dir_all(&a_project).unwrap();
    std::fs::write(a_project.join("SKILL.md"), "a project deploy").unwrap();
    let project_a = trust::project(&core.env(), a.as_ref()).unwrap();
    trust::trust(&core.config_dir, &a, &project_a).unwrap();

    let store_b = RepoStore::open(&core, b.as_ref()).unwrap();
    store_b
        .write(
            &core,
            StoreKind::Skills,
            "b-only",
            &[("SKILL.md".into(), b"only in b".to_vec())].into(),
        )
        .unwrap();
    store_b
        .write(
            &core,
            StoreKind::Skills,
            "deploy",
            &[("SKILL.md".into(), b"b local deploy".to_vec())].into(),
        )
        .unwrap();

    // Single-repo chat on `b` sees only `b`'s skills, not `a`'s.
    let chat_b = Identity::of(Kind::Chat, &b);
    let out_b = ask(cx, &chat_b, "{ skills { name source body } }");
    assert!(out_b.get("errors").is_none(), "{out_b}");
    let names_b: Vec<&str> = out_b["data"]["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names_b, ["b-only", "deploy"]);

    // Multi-repo merge preserves full Source precedence: `b`'s Local beats `a`'s Project.
    let merged = ask(
        cx,
        &Identity::owner(),
        r#"{ skills(name: "deploy") { name source body } }"#,
    );
    assert!(merged.get("errors").is_none(), "{merged}");
    assert_eq!(
        merged["data"]["skills"],
        json!([{"name": "deploy", "source": "LOCAL", "body": "b local deploy"}])
    );
}

#[gpui::test]
fn forge_reads_return_mr_threads_diff_issue_and_pipeline_job_logs(cx: &mut TestAppContext) {
    use detached_core::types::MrAction;
    use detached_forge_fake::{
        Comment as FakeComment, Issue as FakeIssue, Job as FakeJob, Pipeline as FakePipeline,
        Status as FakeStatus,
    };

    let sb = Sandbox::new();
    let forge = Forge::start().unwrap();
    let repo = sb.path("repos/app");
    std::fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    let base = sb.commit(&repo, "lib.rs", "fn a() {}\n", "initial");
    sb.git(&repo, &["checkout", "-q", "-b", "feature"]);
    let head = sb.commit(&repo, "lib.rs", "fn a() {}\nfn b() {}\n", "add b");
    sb.git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            &format!("{}/group/app.git", forge.gitlab()),
        ],
    );
    sb.git(&repo, &["update-ref", "refs/remotes/origin/feature", &head]);
    sb.git(
        &repo,
        &["branch", "--set-upstream-to=origin/feature", "feature"],
    );

    forge.reset(Seed {
        user: "tester".into(),
        projects: vec![Project {
            forge: ForgeKind::Gitlab,
            path: "group/app".into(),
            default_branch: "main".into(),
            mrs: vec![Mr {
                number: 1,
                title: "Add b".into(),
                description: "Adds helper b".into(),
                author: "alice".into(),
                state: MrState::Open,
                draft: false,
                source_branch: "feature".into(),
                target_branch: "main".into(),
                base_sha: base.clone(),
                head_sha: head.clone(),
                source: None,
            }],
            pipelines: vec![FakePipeline {
                id: 50,
                r#ref: "feature".into(),
                sha: head.clone(),
                status: FakeStatus::Failed,
                jobs: vec![
                    FakeJob {
                        id: 51,
                        name: "lint".into(),
                        stage: "check".into(),
                        status: FakeStatus::Success,
                        log: "lint ok\n".into(),
                        downstream: false,
                    },
                    FakeJob {
                        id: 52,
                        name: "test".into(),
                        stage: "test".into(),
                        status: FakeStatus::Failed,
                        log: "\x1b[32mline1\x1b[0m\nline2\n\x1b[31mFAIL: assertion\x1b[0m\n".into(),
                        downstream: false,
                    },
                ],
                source: Some("push".into()),
            }],
            issues: vec![FakeIssue {
                number: 9,
                title: "Fix panic".into(),
                description: "Repro steps".into(),
                author: "carol".into(),
                comments: vec![FakeComment {
                    author: "dave".into(),
                    body: "Confirmed".into(),
                }],
            }],
            git: None,
        }],
    });
    forge.set_mr_meta(
        ForgeKind::Gitlab,
        "group/app",
        1,
        vec!["urgent".into()],
        false,
        Some(2),
    );
    forge.set_issue_meta(
        ForgeKind::Gitlab,
        "group/app",
        9,
        Some("opened".into()),
        vec!["bug".into()],
    );
    api::save_account(
        &sb.state,
        AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: forge.gitlab(),
            username: "tester".into(),
            label: "GitLab".into(),
            token: Some("gitlab-token".into()),
        },
    )
    .unwrap();
    let path = repo.display().to_string();
    api::mr_action(
        &sb.state,
        &path,
        1,
        &MrAction::LineComment {
            body: "Rename b".into(),
            path: "lib.rs".into(),
            old_path: "lib.rs".into(),
            old_line: None,
            new_line: Some(2),
            base_sha: base.clone(),
            start_sha: base.clone(),
            head_sha: head.clone(),
        },
    )
    .unwrap();
    api::mr_action(
        &sb.state,
        &path,
        1,
        &MrAction::Approve {
            head_sha: head.clone(),
        },
    )
    .unwrap();

    let Sandbox { dir: _dir, state } = sb;
    state
        .add_folder(None, repo.parent().unwrap().display().to_string())
        .unwrap();
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| Workspace::get(cx).current().is_some());
    let path = cx.read(|cx| Workspace::get(cx).current().unwrap().to_string());
    let who = Identity::of(Kind::Chat, &path);

    let q = format!(
        r#"{{ repo(path: {path:?}) {{
            mr(number: 1) {{
                id title description state draft sourceBranch targetBranch mergeable conflicts
                approvals {{ by required }} labels
                threads {{ id resolved path line notes {{ author body created }} }}
                pipelines {{ id status ref sha url created
                    jobs {{ id name stage status duration log }} }}
                diff(limit: 40) {{ text nextOffset complete base head }}
            }}
            issue(number: 9) {{ number title body state labels comments {{ author body created }} }}
            pipelines(all: true) {{ id status jobs {{ id name log(tail: 2) p: log(page: 1) }} }}
        }} }}"#
    );
    let out = ask(cx, &who, &q);
    assert!(out.get("errors").is_none(), "{out}");
    let r = &out["data"]["repo"];
    let mr = &r["mr"];
    assert_eq!(mr["description"], "Adds helper b");
    assert_eq!(mr["sourceBranch"], "feature");
    assert_eq!(mr["targetBranch"], "main");
    assert_eq!(mr["draft"], false);
    assert_eq!(mr["mergeable"], true);
    assert_eq!(mr["conflicts"], false);
    assert_eq!(mr["approvals"], json!({"by": ["tester"], "required": 2}));
    assert_eq!(mr["labels"], json!(["urgent"]));
    let thread = &mr["threads"][0];
    assert_eq!(thread["resolved"], false);
    assert_eq!(thread["path"], "lib.rs");
    assert_eq!(thread["line"], 2);
    assert_eq!(thread["notes"][0]["body"], "Rename b");

    let jobs = mr["pipelines"][0]["jobs"].as_array().unwrap();
    let lint = jobs.iter().find(|j| j["name"] == "lint").unwrap();
    let test = jobs.iter().find(|j| j["name"] == "test").unwrap();
    assert_eq!(
        lint["log"],
        Value::Null,
        "non-failed job log is null by default"
    );
    assert_eq!(
        test["log"], "line1\nline2\nFAIL: assertion",
        "failed job log strips ANSI"
    );

    let diff1 = &mr["diff"];
    assert_eq!(diff1["complete"], false);
    let next = diff1["nextOffset"].as_u64().unwrap();
    let q2 = format!(
        r#"{{ repo(path: {path:?}) {{ mr(number: 1) {{ diff(offset: {next}) {{ text nextOffset complete }} }} }} }}"#
    );
    let out2 = ask(cx, &who, &q2);
    let diff2 = &out2["data"]["repo"]["mr"]["diff"];
    assert_eq!(diff2["complete"], true);
    let full = format!(
        "{}{}",
        diff1["text"].as_str().unwrap(),
        diff2["text"].as_str().unwrap()
    );
    assert!(full.contains("+fn b() {}"), "{full}");

    let issue = &r["issue"];
    assert_eq!(issue["title"], "Fix panic");
    assert_eq!(issue["body"], "Repro steps");
    assert_eq!(issue["state"], "open");
    assert_eq!(issue["labels"], json!(["bug"]));
    assert_eq!(issue["comments"][0]["body"], "Confirmed");

    let p_jobs = r["pipelines"][0]["jobs"].as_array().unwrap();
    let test_p = p_jobs.iter().find(|j| j["name"] == "test").unwrap();
    assert_eq!(test_p["log"], "line2\nFAIL: assertion");
    assert_eq!(test_p["p"], "line1\nline2\nFAIL: assertion");

    // Subject scoping: a participant for MR 2 cannot read MR 1.
    let other = ask(
        cx,
        &Identity::subject(&path, Some(2)),
        &format!(r#"{{ repo(path: {path:?}) {{ mr(number: 1) {{ id }} }} }}"#),
    );
    assert_eq!(other["data"]["repo"]["mr"], Value::Null);
}

#[test]
fn only_trusted_chats_may_use_forge() {
    use detached_core::host::{ForgeAct, ForgeOp};

    let act = Act::Forge(Box::new(ForgeAct {
        op: ForgeOp::Reply,
        repo: Some("/r".into()),
        mr: Some(1),
        issue: None,
        thread: Some("t1".into()),
        pipeline: None,
        job: None,
        title: None,
        description: None,
        target: None,
        draft: None,
        body: Some("Fixed".into()),
        ref_: None,
        workflow: None,
        variables: None,
    }));
    assert_eq!(Identity::of(Kind::Chat, "/r").may(&act), Ok(()));
    let scope = Scope {
        run: "r1".into(),
        participant: "bugs".into(),
        finding: None,
    };
    for who in [
        Identity::of(Kind::Untrusted, "/r"),
        Identity::of(Kind::Verifier, "/r"),
        Identity::of(Kind::Draft, "/r"),
        Identity::subject("/r", Some(1)),
        Identity::participant("/r", scope, &["forge"]),
        Identity::owner(),
        Identity::fix(),
    ] {
        assert!(who.may(&act).is_err(), "{who:?}");
    }
}

#[gpui::test]
fn plugin_skills_reach_chat_mission_and_worker_only_not_restricted_roles_or_council(
    cx: &mut TestAppContext,
) {
    use detached_core::plugins;
    let (dir, _forge, a, _) = boot(cx);
    let claude = dir.path().join("claude");
    std::fs::create_dir_all(claude.join("skills/shared")).unwrap();
    std::fs::write(claude.join("skills/shared/SKILL.md"), "user shared").unwrap();
    let core = cx.read(|cx| crate::core(cx).clone());

    let src = dir.path().join("outline");
    std::fs::create_dir_all(src.join("skills/plugin-only")).unwrap();
    std::fs::create_dir_all(src.join("skills/shared")).unwrap();
    std::fs::write(
        src.join("plugin.toml"),
        "detached = 1\nid = \"outline\"\nname = \"Outline\"\n",
    )
    .unwrap();
    std::fs::write(src.join("skills/plugin-only/SKILL.md"), "plugin only").unwrap();
    std::fs::write(src.join("skills/shared/SKILL.md"), "plugin shared").unwrap();
    let p = plugins::install(&core, &src, &plugins::Scope::Global).unwrap();
    plugins::set_on(&core, &p, true).unwrap();
    plugins::accept(&core, &p).unwrap();

    let run_prompts = |cx: &mut TestAppContext, who: &Identity| {
        let list_data = ask(cx, who, "{ skills { name description } }");
        let get_plugin = ask(
            cx,
            who,
            r#"{ skills(name: "plugin-only") { name description body } }"#,
        );
        let mcp = detached_core::host::server(move |call| match call {
            detached_core::host::Call::Read(q) if q.contains("name:") => Ok(get_plugin.clone()),
            detached_core::host::Call::Read(_) => Ok(list_data.clone()),
            _ => Err("unexpected".into()),
        });
        let list = mcp(json!({"jsonrpc": "2.0", "id": 1, "method": "prompts/list"}));
        let get = mcp(json!({"jsonrpc": "2.0", "id": 2, "method": "prompts/get",
            "params": {"name": "plugin-only"}}));
        (list, get)
    };

    let mission = Identity {
        can: &["track", "assemble"],
        repos: Some(vec![]),
        ..Identity::owner()
    };
    for (label, who) in [
        ("chat", Identity::of(Kind::Chat, &a)),
        ("mission", mission),
        ("worker", Identity::fix()),
    ] {
        let out = ask(cx, &who, "{ skills { name source plugin } }");
        assert!(out.get("errors").is_none(), "{label}: {out}");
        assert_eq!(
            out["data"]["skills"],
            json!([
                {"name": "plugin-only", "source": "PLUGIN", "plugin": "Outline"},
                {"name": "shared", "source": "PLUGIN", "plugin": "Outline"},
            ]),
            "{label}"
        );
        let (list, get) = run_prompts(cx, &who);
        assert_eq!(
            list["result"]["prompts"],
            json!([{"name": "plugin-only"}, {"name": "shared"}]),
            "{label}"
        );
        assert_eq!(
            get["result"]["messages"][0]["content"]["text"], "plugin only",
            "{label}"
        );
    }

    let council = Identity::participant(
        &a,
        Scope {
            run: "r1".into(),
            participant: "p1".into(),
            finding: None,
        },
        &["report_finding", "done"],
    );
    let repo_q = format!(
        r#"{{ repo(path: {}) {{ skills {{ name source }} }} }}"#,
        json!(a)
    );
    for (label, who, has_repo) in [
        ("verifier", Identity::of(Kind::Verifier, &a), true),
        ("untrusted", Identity::of(Kind::Untrusted, &a), true),
        ("draft", Identity::of(Kind::Draft, &a), false),
        ("council", council, true),
    ] {
        let out = ask(cx, &who, "{ skills { name source plugin } }");
        assert!(out.get("errors").is_none(), "{label}: {out}");
        assert_eq!(
            out["data"]["skills"],
            json!([{"name": "shared", "source": "USER", "plugin": null}]),
            "{label}"
        );
        if has_repo {
            let repo_out = ask(cx, &who, &repo_q);
            assert!(repo_out.get("errors").is_none(), "{label}: {repo_out}");
            assert_eq!(
                repo_out["data"]["repo"]["skills"],
                json!([{"name": "shared", "source": "USER"}]),
                "{label}"
            );
        }
        let (list, get) = run_prompts(cx, &who);
        assert_eq!(
            list["result"]["prompts"],
            json!([{"name": "shared"}]),
            "{label}"
        );
        assert_eq!(get["error"]["code"], -32602, "{label}");
    }
}

#[gpui::test]
fn external_docs_resolve_for_chats_and_are_hidden_from_council_and_untrusted(
    cx: &mut TestAppContext,
) {
    use detached_core::plugins;
    use std::env::consts::EXE_SUFFIX;

    let (dir, _forge, a, _) = boot(cx);
    cx.update(|cx| {
        let core = crate::core(cx);
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(
            detached_core::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{EXE_SUFFIX}")),
        )
        .unwrap();
        let old = core.env().path.clone();
        core.env.write().unwrap().path =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
                .unwrap()
                .into_string()
                .unwrap();
        let src = dir.path().join("wiki-plugin");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            "detached = 2\nid = \"wiki\"\nname = \"Team Wiki\"\n[docs]\nrun = [\"fake-mcp\"]\n",
        )
        .unwrap();
        let p = plugins::install(core, &src, &plugins::Scope::Global).unwrap();
        plugins::set_on(core, &p, true).unwrap();
        plugins::accept(core, &p).unwrap();
    });

    let chat = Identity::of(Kind::Chat, &a);
    let hits = ask(
        cx,
        &chat,
        r#"{ externalDocs(query: "rate limit", limit: 5) { provider providerName id title collection url snippet updated } }"#,
    );
    assert!(hits.get("errors").is_none(), "{hits}");
    let items = hits["data"]["externalDocs"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["provider"], "wiki");
    assert_eq!(items[0]["providerName"], "Team Wiki");
    assert_eq!(items[0]["id"], "doc_rate_limit");
    assert_eq!(items[0]["title"], "API Rate Limits");

    let doc = ask(
        cx,
        &chat,
        r#"{ externalDoc(provider: "wiki", id: "doc_rate_limit") { provider title markdown collection } }"#,
    );
    assert!(doc.get("errors").is_none(), "{doc}");
    assert_eq!(doc["data"]["externalDoc"]["title"], "API Rate Limits");
    assert!(
        doc["data"]["externalDoc"]["markdown"]
            .as_str()
            .unwrap()
            .contains("Max 100 requests per minute.")
    );

    // Council participants, untrusted, verifier, draft, and step workers get nothing from plugins.
    let denied = [
        Identity::of(Kind::Untrusted, &a),
        Identity::of(Kind::Verifier, &a),
        Identity::of(Kind::Draft, &a),
        Identity::participant(
            &a,
            Scope {
                run: "r1".into(),
                participant: "p1".into(),
                finding: None,
            },
            &[],
        ),
        Identity {
            can: &["report_step"],
            ..Identity::owner()
        },
    ];
    for who in denied {
        let r = ask(
            cx,
            &who,
            r#"{ externalDocs(query: "rate") { id } externalDoc(provider: "wiki", id: "doc_rate_limit") { title } }"#,
        );
        assert!(r.get("errors").is_none(), "{r}");
        assert_eq!(r["data"]["externalDocs"], json!([]));
        assert!(r["data"]["externalDoc"].is_null());
    }
}

#[gpui::test]
fn plugin_playbooks_list_and_resolve_for_trusted_sessions_only_and_lose_to_repo(
    cx: &mut TestAppContext,
) {
    use detached_core::plugins;
    use detached_core::store::{Kind as StoreKind, RepoStore};

    let (dir, _forge, a, _) = boot(cx);
    let core = cx.read(|cx| crate::core(cx).clone());

    let src = dir.path().join("team-conventions");
    std::fs::create_dir_all(src.join("playbooks")).unwrap();
    std::fs::write(
        src.join("plugin.toml"),
        "detached = 2\nid = \"team-conventions\"\nname = \"Team Conventions\"\n",
    )
    .unwrap();
    std::fs::write(
        src.join("playbooks/incident.md"),
        "# Incident\nPlugin incident steps.",
    )
    .unwrap();
    let p = plugins::install(&core, &src, &plugins::Scope::Global).unwrap();
    plugins::set_on(&core, &p, true).unwrap();
    plugins::accept(&core, &p).unwrap();

    let mission = Identity {
        can: &["track", "assemble"],
        repos: Some(vec![]),
        ..Identity::owner()
    };
    for (label, who) in [
        ("chat", Identity::of(Kind::Chat, &a)),
        ("mission", mission),
        ("worker", Identity::fix()),
    ] {
        let listed = ask(cx, &who, "{ playbooks { name source plugin title } }");
        assert!(listed.get("errors").is_none(), "{label}: {listed}");
        let rows = listed["data"]["playbooks"].as_array().unwrap();
        assert!(
            rows.contains(&json!({
                "name": "team-conventions:incident",
                "source": "PLUGIN",
                "plugin": "Team Conventions",
                "title": "Incident",
            })),
            "{label}: {listed}"
        );
        let read = ask(
            cx,
            &who,
            r#"{ playbook(name: "team-conventions:incident") }"#,
        );
        assert!(read.get("errors").is_none(), "{label}: {read}");
        assert!(
            read["data"]["playbook"]
                .as_str()
                .unwrap()
                .contains("Plugin incident steps."),
            "{label}: {read}"
        );
    }

    let council = Identity::participant(
        &a,
        Scope {
            run: "r1".into(),
            participant: "p1".into(),
            finding: None,
        },
        &["report_finding", "done"],
    );
    for (label, who) in [
        ("verifier", Identity::of(Kind::Verifier, &a)),
        ("untrusted", Identity::of(Kind::Untrusted, &a)),
        ("draft", Identity::of(Kind::Draft, &a)),
        ("council", council),
    ] {
        let listed = ask(cx, &who, "{ playbooks { name source plugin } }");
        assert!(listed.get("errors").is_none(), "{label}: {listed}");
        assert!(
            !listed["data"]["playbooks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "team-conventions:incident"),
            "{label}: {listed}"
        );
        let read = ask(
            cx,
            &who,
            r#"{ playbook(name: "team-conventions:incident") }"#,
        );
        assert!(read.get("errors").is_some(), "{label}: {read}");
    }

    let store = RepoStore::open(&core, std::path::Path::new(&a)).unwrap();
    let files = [(
        std::path::PathBuf::from("incident.md"),
        b"# Repo Incident\nRepo override steps.".to_vec(),
    )]
    .into();
    store
        .write(&core, StoreKind::Playbooks, "team-conventions", &files)
        .unwrap();
    let chat = Identity::of(Kind::Chat, &a);
    let q = format!(
        r#"{{ playbooks(repo: {a:?}) {{ name source plugin title }} playbook(name: "team-conventions:incident", repo: {a:?}) }}"#
    );
    let out = ask(cx, &chat, &q);
    assert!(out.get("errors").is_none(), "{out}");
    assert!(
        out["data"]["playbook"]
            .as_str()
            .unwrap()
            .contains("Repo override steps."),
        "{out}"
    );
    let rows = out["data"]["playbooks"].as_array().unwrap();
    assert!(
        rows.contains(&json!({
            "name": "team-conventions:incident",
            "source": "LOCAL",
            "plugin": null,
            "title": "Repo Incident",
        })),
        "{out}"
    );
}

#[gpui::test]
fn agents_query_loads_installed_agents_models_and_limits(cx: &mut TestAppContext) {
    use detached_core::adapters::{BLOCK, CLAUDE, CODEX, Config, LoginStatus, PROVIDERS, Version};
    use detached_core::backend::{Limit, Model};
    use detached_core::chat_settings::Preset;
    use detached_core::limits;

    let (_dir, _forge, _, _) = boot(cx);
    let missing_cli = "/nonexistent/detached-test-claude";
    let config = Config {
        cli: [(CLAUDE.id.into(), missing_cli.into())].into(),
        claude: true,
        codex: false,
        antigravity: false,
        ..Config::default()
    };
    let saved = config.clone();
    let setup = cx.update(|cx| {
        let core = crate::core(cx).clone();
        crate::blocking::run(cx, move || {
            core.set_block(BLOCK, &saved).unwrap();
            Preset::remember(
                &core,
                CLAUDE.id,
                vec![Model {
                    value: "sonnet".into(),
                    label: "Sonnet".into(),
                    efforts: vec!["medium".into(), "high".into()],
                    ..Model::default()
                }],
                None,
                None,
            )
            .unwrap();
            let now = detached_core::os::now_ms();
            limits::record(
                &core,
                CLAUDE.id,
                None,
                &[
                    Limit {
                        name: "5h".into(),
                        used: 25.0,
                        resets: Some(now + 3_600_000),
                        read_at: now,
                        of: vec![],
                        disabled: false,
                    },
                    Limit {
                        name: "Old".into(),
                        used: 90.0,
                        resets: Some(now.saturating_sub(60_000)),
                        read_at: now.saturating_sub(120_000),
                        of: vec![],
                        disabled: false,
                    },
                ],
            )
            .unwrap();
        })
    });
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(setup);
    let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
    wait_until(cx, |cx| {
        crate::settings::Settings::in_scope(cx, &scope).is_some_and(|s| {
            s.block::<Config>(BLOCK) == Some(config.clone())
                && !Preset::read(s).models(CLAUDE.id).is_empty()
        })
    });

    let q = "{ agents { provider name ready why models { id label efforts } limits { name left resets of } } }";
    let find = |out: &Value, id: &str| {
        out["data"]["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["provider"] == id)
            .unwrap()
            .clone()
    };
    let out = ask(cx, &Identity::owner(), q);
    assert!(out.get("errors").is_none(), "{out}");
    assert_eq!(
        out["data"]["agents"].as_array().unwrap().len(),
        PROVIDERS.len()
    );
    let claude = find(&out, CLAUDE.id);
    assert_eq!(
        (claude["name"].as_str(), claude["ready"].as_bool()),
        (Some(CLAUDE.name), Some(false))
    );
    assert_eq!(claude["why"], format!("Nothing at {missing_cli}"));
    assert_eq!(
        claude["models"],
        json!([{"id": "sonnet", "label": "Sonnet", "efforts": ["medium", "high"]}])
    );
    let claude_limits = claude["limits"].as_array().unwrap();
    assert_eq!(claude_limits.len(), 1, "{claude_limits:?}");
    assert_eq!(
        (
            claude_limits[0]["name"].as_str(),
            claude_limits[0]["left"].as_f64()
        ),
        (Some("5h"), Some(75.0))
    );
    assert!(
        claude_limits[0]["resets"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    let codex = find(&out, CODEX.id);
    assert_eq!(
        (codex["ready"].as_bool(), codex["why"].as_str()),
        (Some(false), Some("Off in Settings"))
    );
    assert_eq!(codex["limits"], json!([]));

    let agents = cx.read(crate::agents::Agents::global);
    agents.update(cx, |a, _| {
        let row = a
            .rows
            .iter_mut()
            .find(|r| r.provider.id == CLAUDE.id)
            .unwrap();
        row.cli = Some(crate::agents::CliInfo {
            path: missing_cli.into(),
            version: Some(Version::parse("9.0.0").unwrap()),
            login: LoginStatus::LoggedIn,
        });
    });
    let claude = find(&ask(cx, &Identity::owner(), q), CLAUDE.id);
    assert_eq!(
        (claude["ready"].as_bool(), claude["why"].is_null()),
        (Some(true), true)
    );

    agents.update(cx, |a, _| {
        let row = a
            .rows
            .iter_mut()
            .find(|r| r.provider.id == CLAUDE.id)
            .unwrap();
        row.cli.as_mut().unwrap().login = LoginStatus::LoggedOut;
    });
    let claude = find(&ask(cx, &Identity::owner(), q), CLAUDE.id);
    assert_eq!(
        (claude["ready"].as_bool(), claude["why"].as_str()),
        (Some(false), Some("Not logged in"))
    );
}

#[gpui::test]
fn watches_can_be_listed_for_the_asking_session_and_stopped(cx: &mut TestAppContext) {
    use detached_core::host::WatchAct;
    use detached_core::inbox::Store;

    let (_dir, _forge, a, _) = boot(cx);
    let who = |id: &str| Identity {
        session: Some(id.into()),
        ..Identity::of(Kind::Chat, &a)
    };
    let (who_a, who_b) = (who("chat-a"), who("chat-b"));
    let start = WatchAct {
        repo: Some(a.clone()),
        ..WatchAct::default()
    };
    cx.update(|cx| {
        inbox::watch(cx, "chat-a", &who_a, &start).unwrap();
        inbox::watch(cx, "chat-b", &who_b, &start).unwrap();
    });
    let core = cx.read(|cx| crate::core(cx).clone());
    let store = Store::open(&core).unwrap();
    wait_until(cx, |_| store.load().unwrap().watches.len() == 2);

    let listed = ask(cx, &who_a, "{ watches { id repo target } }");
    assert!(listed.get("errors").is_none(), "{listed}");
    let rows = listed["data"]["watches"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["repo"], a);
    assert_eq!(rows[0]["target"], "pipeline");
    let id = rows[0]["id"].as_str().unwrap().to_owned();

    let stop: WatchAct = serde_json::from_value(json!({"stop": id})).unwrap();
    assert!(
        cx.update(|cx| inbox::watch(cx, "chat-b", &who_b, &stop))
            .is_err()
    );
    cx.update(|cx| inbox::watch(cx, "chat-a", &who_a, &stop))
        .unwrap();

    assert_eq!(
        ask(cx, &who_a, "{ watches { id } }")["data"]["watches"],
        json!([])
    );
    assert_eq!(
        ask(cx, &who_b, "{ watches { id } }")["data"]["watches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    wait_until(cx, |_| store.load().unwrap().watches.len() == 1);
}

#[gpui::test]
fn query_in_does_not_leak_sessions_from_another_workspace(cx: &mut TestAppContext) {
    use detached_core::adapters::{BLOCK, CLAUDE, Config};
    use detached_core::backend::Spec;
    use detached_core::sessions::MAIN;

    let sb = Sandbox::new();
    let api = sb.clone_pair("api");
    let web = sb.clone_pair("web");
    let cli = detached_core::testutil::claude::fake();
    let claude_dir = sb.path("claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    {
        let mut env = sb.state.env.write().unwrap();
        env.vars
            .push(("CLAUDE_CONFIG_DIR".into(), claude_dir.display().to_string()));
        for &k in CLAUDE.env {
            if !env.vars.iter().any(|(n, _)| n == k) {
                env.vars.push((k.into(), String::new()));
            }
        }
    }
    sb.state
        .set_block(
            BLOCK,
            Config {
                cli: [(CLAUDE.id.into(), cli.display().to_string())].into(),
                ..Config::default()
            },
        )
        .unwrap();
    let (ws1, _) = api::add_folder_in(&sb.state, None, api.display().to_string()).unwrap();
    let ws2 = api::save_workspace(&sb.state, "Web".into(), None).unwrap();
    api::add_folder_in(&sb.state, Some(ws2.clone()), web.display().to_string()).unwrap();
    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    let s1 = ScopeId::local(ws1.clone());
    let s2 = ScopeId::local(ws2.clone());
    wait_until(cx, |cx| !Workspace::get(cx).repos_in(&s1).is_empty());
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(ws2.clone(), cx)));
    wait_until(cx, |cx| !Workspace::get(cx).repos_in(&s2).is_empty());
    let web_path = cx.read(|cx| Workspace::get(cx).repos_in(&s2)[0].path.clone());

    let chat = cx.update(|cx| {
        session::Session::open_in_workset(
            Spec::new(&CLAUDE, &web_path, Kind::Chat),
            None,
            vec![],
            (ws2.clone(), MAIN.into()),
            cx,
        )
    });
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);

    let task = cx.update(|cx| {
        query_in(
            cx,
            s1.clone(),
            &Identity::owner(),
            "{ sessions { id repo } }",
        )
    });
    let out = cx.foreground_executor().block_test(task).unwrap();
    assert!(out.get("errors").is_none(), "{out}");
    assert_eq!(
        out["data"]["sessions"],
        json!([]),
        "querying ws1 must not expose ws2's live session: {out}"
    );
    drop(chat);
    cx.update(|_| {});
}
