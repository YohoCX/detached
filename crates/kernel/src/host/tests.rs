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
                .all(|r| Repo::get(cx, &r.path).unwrap().status.is_some())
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
        said.starts_with("b's merge requests: Choose the remote"),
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
        json!({"workspace": {"repos": [{"name": "b", "mrs": null}], "current": null},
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
            .starts_with("# Work")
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
    let act = Act::Council(CouncilAct {
        mode: "triage".into(),
        over: CouncilOver::Mr(1),
        repo: None,
        budget: None,
    });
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
