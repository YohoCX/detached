use crate::common::*;
use detached_app::{actions, dock, settings};
use detached_core::api;
use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Kind, Mr, MrState, Project, Seed};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, Role, TestAppContext, VisualTestContext};
use kernel::repo::Repo;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)?.label().map(String::from)
}

fn type_into(cx: &mut VisualTestContext, id: impl Into<ElementId>, text: &str) {
    cx.click(id);
    cx.input(text);
}

fn pick_menu_item(cx: &mut VisualTestContext, name: &str) {
    let item = (0usize..20)
        .map(|n| ("menu.item", n))
        .find(|&id| label(cx, id).as_deref() == Some(name))
        .unwrap_or_else(|| panic!("menu item {name:?}"));
    cx.click(item);
}

#[gpui_kit::test]
fn add_jira_account_list_issues_open_create_branch_and_start_chat_with_brief(
    cx: &mut TestAppContext,
) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "app");
    });
    let cx = &mut app;

    // Add Jira Cloud account through Settings › Accounts and verify connection check passes.
    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| cx.find("jira.accounts.add").is_some());
    cx.click("jira.accounts.add");
    wait_until(cx, |cx| cx.find("jira.accounts.form").is_some());
    type_into(cx, "jira.accounts.base", &cloud_url);
    type_into(cx, "jira.accounts.email", "dev@example.com");
    type_into(cx, "jira.accounts.label", "Work Cloud");
    type_into(cx, "jira.accounts.token", "jira-cloud-token");
    cx.click("jira.accounts.save");
    wait_until(cx, |cx| cx.find(("jira.accounts.row", 0usize)).is_some());
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("state")
                .into_iter()
                .any(|e| e.label().is_some_and(|l| l.contains("Token ok: Jane Dev")))
        })
    });
    cx.update(|_, cx| settings::close(cx));
    settle(cx);

    // Open Jira screen, list my issues, and open DET-101.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| cx.find(("jira.row", 0usize)).is_some());
    assert!(label(cx, ("jira.row", 0usize)).unwrap().contains("DET-101"));
    assert!(label(cx, ("jira.row", 1usize)).unwrap().contains("DET-102"));
    cx.click(("jira.row", 0usize));
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("DET-101")
    });
    assert_eq!(
        label(cx, "jira.detail.summary").as_deref(),
        Some("Fix login timeout on slow networks")
    );
    assert_eq!(
        label(cx, "jira.detail.status").as_deref(),
        Some("In Progress")
    );

    // Create branch from DET-101 in the workspace repo.
    let app_repo = cx.workspace(|w, _| w.repos()[0].path.clone());
    cx.click("jira.createBranch");
    wait_until(cx, |cx| {
        cx.read(|cx| {
            Repo::get(cx, &app_repo)
                .and_then(Repo::status)
                .and_then(|s| s.branch.as_deref())
                == Some("DET-101-fix-login-timeout-on-slow-networks")
        })
    });

    // Reopen Jira, open DET-101, and start a chat whose composer holds the brief.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("DET-101")
    });
    cx.click("jira.askAgent");
    wait_until(cx, |cx| cx.find("chat.composer").is_some());
    let prompt = cx.update(|w, cx| {
        w.render_frame(cx);
        w.within("chat.composer")
            .find_all_by_role(Role::MultilineTextInput)
            .pop()
            .and_then(|e| e.value().map(String::from))
            .unwrap_or_default()
    });
    assert!(prompt.contains("DET-101"), "{prompt}");
    assert!(
        prompt.contains("Fix login timeout on slow networks"),
        "{prompt}"
    );
    assert!(
        prompt.contains(&format!("{cloud_url}/browse/DET-101")),
        "{prompt}"
    );
    assert!(prompt.contains("Raise timeout"), "{prompt}");
    assert!(prompt.contains("staging"), "{prompt}");
}

#[gpui_kit::test]
fn jira_chip_on_branch_and_mr_row_and_apply_transition(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let gitlab_url = forge.gitlab();
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        let sha = sb.git(&r, &["rev-parse", "HEAD"]);
        sb.git(
            &r,
            &[
                "remote",
                "add",
                "origin",
                &format!("{gitlab_url}/group/app.git"),
            ],
        );
        sb.git(
            &r,
            &[
                "update-ref",
                "refs/remotes/origin/DET-101-fix-login",
                "HEAD",
            ],
        );
        sb.git(
            &r,
            &[
                "switch",
                "-c",
                "DET-101-fix-login",
                "--track",
                "origin/DET-101-fix-login",
            ],
        );
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![Mr {
                    number: 1,
                    title: "DET-101 Fix login timeout".into(),
                    description: String::new(),
                    author: "tester".into(),
                    state: MrState::Open,
                    draft: false,
                    source_branch: "DET-101-fix-login".into(),
                    target_branch: "main".into(),
                    base_sha: sha.clone(),
                    head_sha: sha,
                    source: None,
                }],
                pipelines: vec![],
                issues: vec![],
                git: None,
            }],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: gitlab_url.clone(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();
        jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: cloud_url.clone(),
                email: "dev@example.com".into(),
                label: "Work Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
    });
    let cx = &mut app;

    // Top-bar branch Jira chip loads lazily for DET-101.
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("DET-101 In Progress")
    });

    // Merge Requests popup (Leader M) lazily loads the Jira chip in both the row and detail pane.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.mergeRequests"));
    wait_until(cx, |cx| {
        label(cx, ("mrs.screen.jira", 0usize)).as_deref() == Some("DET-101 In Progress")
            && label(cx, "mrs.detail.jira").as_deref() == Some("DET-101 In Progress")
    });
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.mergeRequests"));
    settle(cx);

    // MR row in the MRs tab shows the Jira chip for DET-101 as well.
    cx.update(|w, cx| dock::open("mrs", w, cx));
    wait_until(cx, |cx| {
        label(cx, ("mr.jira", 1u64)).as_deref() == Some("DET-101 In Progress")
    });

    // Apply a transition from the top-bar chip's menu and verify both chips and fake Jira update.
    cx.click("branch.jira");
    wait_until(cx, |cx| {
        (0usize..20).any(|n| label(cx, ("menu.item", n)).as_deref() == Some("In Review"))
    });
    pick_menu_item(cx, "In Review");
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/DET-101/transitions"
                && w.body["transition"]["id"] == "31"
        })
    });
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("DET-101 In Review")
            && label(cx, ("mr.jira", 1u64)).as_deref() == Some("DET-101 In Review")
    });

    // Apply another transition directly from the MR-row chip's menu.
    cx.click(("mr.jira", 1u64));
    wait_until(cx, |cx| {
        (0usize..20).any(|n| label(cx, ("menu.item", n)).as_deref() == Some("Done"))
    });
    pick_menu_item(cx, "Done");
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/DET-101/transitions"
                && w.body["transition"]["id"] == "41"
        })
    });
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("DET-101 Done")
            && label(cx, ("mr.jira", 1u64)).as_deref() == Some("DET-101 Done")
    });
}

#[gpui_kit::test]
fn create_mr_offers_opt_in_jira_transition_and_remembers_per_project(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let gitlab_url = forge.gitlab();
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.git(
            &r,
            &[
                "remote",
                "add",
                "origin",
                &format!("{gitlab_url}/group/app.git"),
            ],
        );
        sb.git(
            &r,
            &[
                "update-ref",
                "refs/remotes/origin/DET-101-unchecked",
                "HEAD",
            ],
        );
        sb.git(
            &r,
            &[
                "branch",
                "--track",
                "DET-101-unchecked",
                "origin/DET-101-unchecked",
            ],
        );
        sb.git(
            &r,
            &["update-ref", "refs/remotes/origin/DET-102-shortcut", "HEAD"],
        );
        sb.git(
            &r,
            &[
                "switch",
                "-c",
                "DET-102-shortcut",
                "--track",
                "origin/DET-102-shortcut",
            ],
        );
        forge.reset(Seed {
            user: "tester".into(),
            projects: vec![Project {
                forge: Kind::Gitlab,
                path: "group/app".into(),
                default_branch: "main".into(),
                mrs: vec![],
                pipelines: vec![],
                issues: vec![],
                git: None,
            }],
        });
        api::save_account(
            &sb.state,
            AccountInput {
                id: None,
                provider: Provider::GitlabSelfHosted,
                base_url: gitlab_url.clone(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();
        jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: cloud_url.clone(),
                email: "dev@example.com".into(),
                label: "Work Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
    });
    let cx = &mut app;

    // Submitting with `mr.jiraMove` left unchecked creates the MR without moving the Jira issue.
    let app_repo = cx.workspace(|w, _| w.repos()[0].path.clone());
    cx.sb.git(
        std::path::Path::new(&app_repo),
        &["switch", "DET-101-unchecked"],
    );
    cx.update(|_, cx| kernel::invalidate::status(cx, &app_repo).detach());
    wait_until(cx, |cx| {
        cx.read(|cx| {
            Repo::get(cx, &app_repo)
                .and_then(Repo::status)
                .and_then(|s| s.branch.as_deref())
                == Some("DET-101-unchecked")
        })
    });
    cx.update(|w, cx| actions::dispatch(w, cx, "mr.create"));
    wait_until(cx, |cx| cx.find("mr.jiraMove").is_some());
    cx.click("mr.submit");
    wait_until(cx, |_| {
        forge
            .writes()
            .iter()
            .any(|w| w.method == "POST" && w.path.ends_with("/merge_requests"))
    });
    settle(cx);
    assert!(
        !forge
            .writes()
            .iter()
            .any(|w| w.path.contains("/transitions")),
        "unchecked submit must not transition Jira: {:?}",
        forge.writes()
    );

    // Checking `mr.jiraMove` and picking a transition ("In Review") applies it and persists per project.
    cx.sb.git(
        std::path::Path::new(&app_repo),
        &["switch", "DET-102-shortcut"],
    );
    cx.update(|_, cx| kernel::invalidate::status(cx, &app_repo).detach());
    wait_until(cx, |cx| {
        cx.read(|cx| {
            Repo::get(cx, &app_repo)
                .and_then(Repo::status)
                .and_then(|s| s.branch.as_deref())
                == Some("DET-102-shortcut")
        })
    });
    cx.update(|w, cx| actions::dispatch(w, cx, "mr.create"));
    wait_until(cx, |cx| cx.find("mr.jiraMove").is_some());
    cx.click("mr.jiraMove");
    cx.click("mr.jiraTransition");
    cx.press("down");
    cx.press("enter");
    cx.click("mr.submit");
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/DET-102/transitions"
                && w.body["transition"]["id"] == "31"
        })
    });
    wait_until(cx, |cx| {
        cx.read(|cx| {
            jira::remembered_mr_transition(&kernel::core(cx).get_settings(), "DET").as_deref()
                == Some("In Review")
        })
    });
}

#[gpui_kit::test]
fn jira_chip_shows_error_for_missing_issue_and_branches_picker_is_interactive(
    cx: &mut TestAppContext,
) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.git(&r, &["switch", "-c", "DET-999-missing"]);
        sb.git(&r, &["branch", "DET-101-local"]);
        jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: cloud_url.clone(),
                email: "dev@example.com".into(),
                label: "Work Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
    });
    let cx = &mut app;

    // Missing issue (404) shows error text instead of "Loading…" forever.
    wait_until(cx, |cx| {
        label(cx, "branch.jira").is_some_and(|l| l.contains("DET-999") && l.contains("404"))
    });

    // Branches picker shows interactive Jira chips for visible branches.
    cx.update(|w, cx| actions::dispatch(w, cx, "vcs.checkout"));
    wait_until(cx, |cx| {
        (0usize..5)
            .any(|i| label(cx, ("branches.row.jira", i)).as_deref() == Some("DET-101 In Progress"))
    });
}

#[gpui_kit::test]
fn agent_jira_transition_shows_confirmation_card_and_approve_applies_it(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "app");
        claude(sb, &detached_core::testutil::claude::fake());
        detached_core::chat_settings::Preset::save(&sb.state, |p| {
            p.choices(detached_core::adapters::CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: cloud_url.clone(),
                email: "dev@example.com".into(),
                label: "Work Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
    });
    let cx = &mut app;

    // Open a chat on the repo and send a scripted detached_act jira transition.
    let app_repo = cx.workspace(|w, _| w.repos()[0].path.clone());
    cx.workspace(|w, cx| w.set_current(Some(app_repo), cx));
    cx.update(|w, cx| actions::dispatch(w, cx, "agent.chat"));
    wait_until(cx, |cx| cx.find("chat.composer").is_some());

    let act = serde_json::json!({
        "action": "jira",
        "args": { "op": "transition", "key": "DET-101", "to": "In Review" }
    });
    cx.input(&format!("act {act}"));
    cx.press("enter");

    let items = |cx: &mut VisualTestContext| -> Vec<String> {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let mut all: Vec<_> = (0usize..64)
                .map(|i| {
                    w.try_find(("chat.item", i))
                        .map(|e| e.label().unwrap_or_default().to_string())
                })
                .collect();
            while all.last().is_some_and(Option::is_none) {
                all.pop();
            }
            all.into_iter().map(Option::unwrap_or_default).collect()
        })
    };

    wait_until(cx, |cx| {
        items(cx)
            .iter()
            .any(|item| item.contains("asks to update Jira"))
    });
    let idx = items(cx)
        .iter()
        .position(|item| item.contains("asks to update Jira"))
        .unwrap();
    let card_input = label(cx, ("chat.ask.input", idx)).unwrap_or_default();
    assert!(card_input.contains("Transition DET-101"), "{card_input}");
    assert!(card_input.contains("In Review"), "{card_input}");
    assert!(
        card_input.contains("Fix login timeout on slow networks"),
        "{card_input}"
    );
    assert_eq!(
        label(cx, ("chat.jira.approve", idx)).as_deref(),
        Some("Approve")
    );
    assert!(forge.writes().is_empty(), "must not apply before approval");

    cx.click(("chat.jira.approve", idx));
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/DET-101/transitions"
                && w.body["transition"]["id"] == "31"
        })
    });
    wait_until(cx, |cx| {
        items(cx).iter().any(|item| {
            item.contains(r#""key":"DET-101""#) && item.contains(r#""status":"In Review""#)
        })
    });
    wait_until(cx, |cx| cx.find("chat.stop").is_none());
}
