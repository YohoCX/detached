use crate::common::*;
use detached_app::{actions, dock, settings};
use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Kind, Mr, MrState, Project, Seed};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ElementId, Role, ScrollDelta, SharedString, TestAppContext, VisualTestContext, point, px,
};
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

    cx.update(|_, cx| settings::open(cx, "accounts"));
    wait_until(cx, |cx| cx.find("accounts.add").is_some());
    cx.click("accounts.add");
    choose(cx, "accounts.service", "Jira");
    type_into(cx, "accounts.address", &cloud_url);
    type_into(cx, "accounts.email", "dev@example.com");
    type_into(cx, "accounts.label", "Work Cloud");
    type_into(cx, "accounts.token", "jira-cloud-token");
    cx.click("accounts.save");
    wait_until(cx, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("state")
                .into_iter()
                .any(|e| e.label() == Some("Jira · Signed in as Jane Dev"))
        })
    });
    cx.update(|_, cx| settings::close(cx));
    settle(cx);

    // Open Jira screen, list my issues, and open DET-101.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| cx.find(("jira.row", 0usize)).is_some());
    assert!(
        row_texts(cx, ("jira.row", 0usize))
            .iter()
            .any(|t| t == "DET-101")
    );
    assert!(
        row_texts(cx, ("jira.row", 1usize))
            .iter()
            .any(|t| t == "DET-102")
    );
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

    // Words are looked for in the text, and an emptied field shows my issues again.
    cx.click("jira.jql");
    cx.input("shortcut");
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.find(("jira.row", 0usize)).is_some()
            && cx.find(("jira.row", 1usize)).is_none()
            && row_texts(cx, ("jira.row", 0usize))
                .iter()
                .any(|t| t == "DET-102")
    });
    cx.press("secondary-a");
    cx.press("backspace");
    wait_until(cx, |cx| cx.find(("jira.row", 1usize)).is_some());

    // The status is where the issue is moved from.
    cx.click(("jira.row", 0usize));
    wait_until(cx, |cx| cx.find("jira.detail.status").is_some());
    cx.click("jira.detail.status");
    move_issue(cx, "In Review");
    wait_until(cx, |cx| {
        label(cx, "jira.detail.status").as_deref() == Some("In Review")
    });

    // Create branch from DET-101 in the workspace repo.
    let app_repo = cx.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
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
    open_all(cx);

    // The tag in the mission's head loads lazily for DET-101.
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("DET-101 In Progress")
    });

    // Its issue opens over the mission, and Escape goes back to it.
    cx.click("branch.jira");
    cx.click("issue.open");
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("DET-101")
    });
    cx.press("escape");
    wait_until(cx, |cx| cx.find("jira.detail.key").is_none());

    // The row of the request shows the tag too.
    cx.update(|w, cx| dock::open("mrs", w, cx));
    wait_until(cx, |cx| {
        label(cx, ("mr.jira", 1u64)).as_deref() == Some("DET-101 In Progress")
    });
    // Apply a transition from the menu of the head's tag and verify both tags and fake Jira update.
    cx.click("branch.jira");
    move_issue(cx, "In Review");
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
    move_issue(cx, "Done");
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
    let app_repo = cx.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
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
    wait_until(cx, |cx| {
        cx.find("mr.jiraMove").is_some() && ready(cx, "mr.submit")
    });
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
    choose(cx, "mr.jiraTransition", "In Review");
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
    open_all(cx);

    // Missing issue (404) shows error text instead of "Loading…" forever.
    wait_until(cx, |cx| {
        let tag = cx.find("branch.jira");
        tag.is_some_and(|tag| {
            tag.label() == Some("DET-999 unavailable")
                && tag.description().is_some_and(|why| why.contains("404"))
        })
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
    let app_repo = cx.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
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
        items(cx).iter().any(|item| item.contains("Update Jira"))
    });
    let idx = items(cx)
        .iter()
        .position(|item| item.contains("Update Jira"))
        .unwrap();
    let card_input = label(cx, ("chat.ask.input", idx)).unwrap_or_default();
    assert!(card_input.contains("Move DET-101 from "), "{card_input}");
    assert!(card_input.contains("In Review"), "{card_input}");
    assert!(
        card_input.contains("Fix login timeout on slow networks"),
        "{card_input}"
    );
    assert_eq!(
        label(cx, ("chat.jira.approve", idx)).as_deref(),
        Some("Update")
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

/// Picks a card with the mouse, which opens it, and goes back to the board.
fn select(cx: &mut VisualTestContext, key: &str) {
    cx.click(SharedString::from(format!("jira.board.card.{key}")));
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some(key)
    });
    cx.press("escape");
    wait_until(cx, |cx| cx.find("jira.detail.key").is_none());
}

#[gpui_kit::test]
fn jira_board_columns_keyboard_drag_context_menu_unmatched_and_filters(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    // Add a 5th column whose status has no matching transition on any issue.
    seed.boards[0]
        .columns
        .push(detached_forge_fake::JiraBoardColumnSeed {
            name: "Blocked".into(),
            status_ids: vec!["99".into()],
            min: None,
            max: None,
        });
    forge.seed_jira(seed);

    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "app");
        sb.git(&r, &["switch", "-c", "DET-101-fix-login"]);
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

    // Open Jira and switch to Board via the segmented List | Board control.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        find_in(cx, "jira.mode", ("option", 1usize)).is_some()
    });
    cx.update(|w, cx| w.within("jira.mode").click(("option", 1usize), cx));
    wait_until(cx, |cx| {
        cx.find("jira.board.card.DET-101").is_some() && cx.find("jira.board.card.DET-102").is_some()
    });
    assert_eq!(
        cx.read(|cx| kernel::ui_state::get::<String>("jira.view", cx)),
        Some("board".into())
    );
    assert_eq!(
        label(cx, ("jira.board.col", 0usize)).as_deref(),
        Some("To Do")
    );
    assert_eq!(
        label(cx, ("jira.board.col", 1usize)).as_deref(),
        Some("In Progress")
    );
    assert_eq!(
        label(cx, ("jira.board.col", 2usize)).as_deref(),
        Some("In Review")
    );
    assert_eq!(
        label(cx, "jira.board.sprint").as_deref(),
        Some("Sprint 14 · Dec 7 – Dec 21")
    );
    // Linked branch chip appears for DET-101.
    assert!(cx.find("jira.board.branch.DET-101").is_some());

    // Select DET-101 (In Progress) and move it right to In Review via Shift+Right.
    select(cx, "DET-101");
    cx.press("shift-right");
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/DET-101/transitions"
                && w.body["transition"]["id"] == "31"
        })
    });
    wait_until(cx, |cx| {
        label(cx, "jira.board.card.DET-101").is_some_and(|l| l.contains("(In Review)"))
    });

    // Enter opens the issue over the board.
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("DET-101")
    });
    cx.press("escape");
    // A column is as wide as one drags it, and stays so.
    let place = |cx: &mut VisualTestContext, id: ElementId| cx.find(id).unwrap().bounds();
    let id = ElementId::from(("jira.board.col", 0usize));
    let was = place(cx, id.clone());
    let from = point(was.right(), was.center().y);
    cx.update(|w, cx| w.drag(from, from + point(px(60.), px(0.)), cx));
    settle(cx);
    let now = place(cx, id).size.width;
    assert!(now > was.size.width + px(40.), "{was:?}, {now:?}");
    let kept = cx.read(|cx| kernel::ui_state::get::<serde_json::Value>("size.jira.columns", cx));
    assert!(kept.is_some());

    // Move DET-102 (To Do) to In Progress via drag-and-drop.
    let from = cx
        .find("jira.board.card.DET-102")
        .unwrap()
        .bounds()
        .center();
    let to = cx
        .find(("jira.board.col", 1usize))
        .unwrap()
        .bounds()
        .center();
    cx.update(|w, cx| w.drag(from, to, cx));
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/DET-102/transitions"
                && w.body["transition"]["id"] == "21"
        })
    });
    wait_until(cx, |cx| {
        label(cx, "jira.board.card.DET-102").is_some_and(|l| l.contains("(In Progress)"))
    });

    // Move DET-101 to Done via card context menu.
    cx.update(|w, cx| w.right_click("jira.board.card.DET-101", cx));
    settle(cx);
    pick_menu_item(cx, "Move to › Done");
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/DET-101/transitions"
                && w.body["transition"]["id"] == "41"
        })
    });
    wait_until(cx, |cx| {
        label(cx, "jira.board.card.DET-101").is_some_and(|l| l.contains("(Done)"))
    });

    // Moving DET-101 to Blocked (no matching transition) leaves card and shows notice naming Blocked.
    cx.update(|w, cx| w.right_click("jira.board.card.DET-101", cx));
    settle(cx);
    pick_menu_item(cx, "Move to › Blocked");
    wait_until(cx, |cx| {
        cx.read(|cx| {
            kernel::activity::Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| n.title.contains("Blocked"))
        })
    });
    assert!(label(cx, "jira.board.card.DET-101").is_some_and(|l| l.contains("(Done)")));

    // Filter hides non-matching cards.
    type_into(cx, "jira.board.filter", "timeout det101");
    wait_until(cx, |cx| {
        cx.find("jira.board.card.DET-101").is_some() && cx.find("jira.board.card.DET-102").is_none()
    });
    cx.click("jira.board.clearFilters");
    wait_until(cx, |cx| cx.find("jira.board.card.DET-102").is_some());

    // Switch to OPS Kanban via board picker; moving OPS-7 to In Progress (2 statuses) opens transition menu.
    cx.click("jira.board.picker");
    wait_until(cx, |cx| {
        (0usize..10).any(|n| label(cx, ("menu.item", n)).as_deref() == Some("OPS Kanban"))
    });
    pick_menu_item(cx, "OPS Kanban");
    wait_until(cx, |cx| cx.find("jira.board.card.OPS-7").is_some());
    cx.update(|w, cx| w.right_click("jira.board.card.OPS-7", cx));
    settle(cx);
    pick_menu_item(cx, "Move to › In Progress");
    wait_until(cx, |cx| cx.find("jira.board.transitionMenu").is_some());
    cx.click(("jira.board.transitionChoice", 1usize));
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/OPS-7/transitions"
                && w.body["transition"]["id"] == "31"
        })
    });
    wait_until(cx, |cx| {
        label(cx, "jira.board.card.OPS-7").is_some_and(|l| l.contains("(In Review)"))
    });
}

#[gpui_kit::test]
fn jira_board_mr_chip_filters_board_switch_keys_and_rollback(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let gitlab_url = forge.gitlab();

    let mut seed = detached_forge_fake::JiraSeed::sample();
    let base_issue = seed.issues[0].clone();
    for (key, summary, ty, status, status_id, cat, assignee, proj) in [
        (
            "DET-103",
            "Audit session timeouts",
            "Task",
            "In Progress",
            "3",
            "indeterminate",
            "Sam Ops",
            "DET",
        ),
        (
            "DET-104",
            "Fix token refresh race",
            "Bug",
            "In Progress",
            "3",
            "indeterminate",
            "Sam Ops",
            "DET",
        ),
        (
            "OPS-8",
            "Verify backup restore",
            "Task",
            "To Do",
            "1",
            "new",
            "Jane Dev",
            "OPS",
        ),
    ] {
        let mut issue = base_issue.clone();
        issue.key = key.into();
        issue.project = proj.into();
        issue.summary = summary.into();
        issue.issue_type = ty.into();
        issue.status = status.into();
        issue.status_id = status_id.into();
        issue.status_category = cat.into();
        issue.assignee = Some(assignee.into());
        issue.comments.clear();
        seed.issues.push(issue);
    }
    seed.boards[0].sprints[0]
        .issue_keys
        .extend(["DET-103".into(), "DET-104".into()]);
    seed.boards[1].issue_keys.insert(0, "OPS-8".into());
    forge.seed_jira(seed.clone());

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
    let repo_path = cx.workspace(|w, cx| w.view(cx).repos()[0].path.clone());

    // Wait for the top bar's current_mr resource to load for the tracked branch.
    wait_until(cx, |cx| {
        cx.read(|cx| {
            let scope = kernel::workspace::Workspace::get(cx).scope().id().clone();
            !kernel::forge::loaded_mrs(cx, &scope, &repo_path).is_empty()
        })
    });

    // Open Jira overlay and switch to Board; linked MR chip and over-WIP badge appear.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        find_in(cx, "jira.mode", ("option", 1usize)).is_some()
    });
    cx.update(|w, cx| w.within("jira.mode").click(("option", 1usize), cx));
    wait_until(cx, |cx| {
        cx.find("jira.board.card.DET-101").is_some()
            && cx.find("jira.board.card.DET-103").is_some()
            && cx.find("jira.board.mr.DET-101").is_some()
    });
    assert_eq!(label(cx, "jira.board.mr.DET-101").as_deref(), Some("!1"));
    assert_eq!(
        label(cx, ("jira.board.col.count", 1usize)).as_deref(),
        Some("In Progress 3 / 2 (over WIP limit)")
    );

    // Only mine hides Sam Ops's cards and shows filtered count against the WIP limit.
    cx.click("jira.board.onlyMine");
    wait_until(cx, |cx| {
        cx.find("jira.board.card.DET-101").is_some() && cx.find("jira.board.card.DET-103").is_none()
    });
    assert_eq!(
        label(cx, ("jira.board.col.count", 1usize)).as_deref(),
        Some("In Progress 1/3 · max 2 (over WIP limit)")
    );
    cx.click("jira.board.onlyMine");
    wait_until(cx, |cx| cx.find("jira.board.card.DET-103").is_some());

    // Select DET-101, then filter it out via Assignee = Sam Ops; Enter opens visible DET-103.
    select(cx, "DET-101");
    cx.click("jira.board.assignee");
    wait_until(cx, |cx| {
        (0usize..10).any(|n| label(cx, ("menu.item", n)).as_deref() == Some("Sam Ops"))
    });
    pick_menu_item(cx, "Sam Ops");
    wait_until(cx, |cx| {
        cx.find("jira.board.card.DET-101").is_none() && cx.find("jira.board.card.DET-103").is_some()
    });
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("DET-103")
    });
    cx.press("escape");
    wait_until(cx, |cx| cx.find("jira.detail.key").is_none());
    cx.click("jira.board.clearFilters");
    wait_until(cx, |cx| cx.find("jira.board.card.DET-101").is_some());

    // Type filter shows only matching issue type.
    cx.click("jira.board.type");
    wait_until(cx, |cx| {
        (0usize..10).any(|n| label(cx, ("menu.item", n)).as_deref() == Some("Story"))
    });
    pick_menu_item(cx, "Story");
    wait_until(cx, |cx| {
        cx.find("jira.board.card.DET-102").is_some() && cx.find("jira.board.card.DET-101").is_none()
    });
    cx.click("jira.board.clearFilters");
    wait_until(cx, |cx| cx.find("jira.board.card.DET-101").is_some());

    // Transition error rolls back optimistic move and shows an error notice.
    let mut failing = seed.clone();
    failing.fail_transitions = true;
    forge.seed_jira(failing);
    select(cx, "DET-102");
    cx.press("shift-right");
    wait_until(cx, |cx| {
        cx.read(|cx| {
            kernel::activity::Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .any(|n| n.title.contains("Could not move DET-102"))
        })
    });
    assert!(label(cx, "jira.board.card.DET-102").is_some_and(|l| l.contains("(To Do)")));
    forge.seed_jira(seed);

    // Select DET-101, switch to OPS Kanban: min WIP range renders, Enter opens OPS-8, Shift+Right moves OPS-8.
    select(cx, "DET-101");
    cx.click("jira.board.picker");
    wait_until(cx, |cx| {
        (0usize..10).any(|n| label(cx, ("menu.item", n)).as_deref() == Some("OPS Kanban"))
    });
    pick_menu_item(cx, "OPS Kanban");
    wait_until(cx, |cx| {
        cx.find("jira.board.card.OPS-8").is_some() && cx.find("jira.board.card.OPS-7").is_some()
    });
    assert_eq!(
        label(cx, ("jira.board.col.count", 1usize)).as_deref(),
        Some("In Progress 0 · 1–3")
    );
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("OPS-8")
    });
    cx.press("escape");
    wait_until(cx, |cx| cx.find("jira.detail.key").is_none());

    // Shift+Right opens transition picker for OPS-8; Enter is blocked while the picker is open.
    cx.press("shift-right");
    wait_until(cx, |cx| cx.find("jira.board.transitionMenu").is_some());
    cx.press("enter");
    settle(cx);
    assert!(cx.find("jira.detail.key").is_none());
    assert!(cx.find("jira.board.transitionMenu").is_some());
    cx.click(("jira.board.transitionChoice", 0usize));
    wait_until(cx, |cx| {
        label(cx, "jira.board.card.OPS-8").is_some_and(|l| l.contains("(In Progress)"))
    });
    cx.press("shift-right");
    wait_until(cx, |_| {
        forge.writes().iter().any(|w| {
            w.method == "POST"
                && w.path == "/jira-cloud/rest/api/3/issue/OPS-8/transitions"
                && w.body["transition"]["id"] == "41"
        })
    });

    // Switch back to DET Scrum and click the linked MR chip: the MR opens over the board.
    cx.click("jira.board.picker");
    wait_until(cx, |cx| {
        (0usize..10).any(|n| label(cx, ("menu.item", n)).as_deref() == Some("DET Scrum"))
    });
    pick_menu_item(cx, "DET Scrum");
    wait_until(cx, |cx| cx.find("jira.board.mr.DET-101").is_some());
    cx.click("jira.board.mr.DET-101");
    wait_until(cx, |cx| {
        label(cx, "mr.title").as_deref() == Some("DET-101 Fix login timeout")
    });
}

#[gpui_kit::test]
fn jira_list_rows_are_two_lines_resizable_and_hide_empty_pager_and_description(
    cx: &mut TestAppContext,
) {
    use gpui_kit::base::test_support::texts;
    use gpui_kit::{point, px};
    use std::time::Duration;

    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    seed.issues[1].description_wiki.clear();
    seed.issues[1].description_adf = serde_json::json!({
        "version": 1,
        "type": "doc",
        "content": []
    });
    forge.seed_jira(seed.clone());

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "app");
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

    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        cx.find(("jira.row", 1usize)).is_some()
            && label(cx, "jira.detail.key").as_deref() == Some("DET-101")
    });

    // Issue rows are compact 2-line rows and carry moved metadata in the hover tooltip.
    let row0 = cx.find(("jira.row", 0usize)).unwrap().bounds();
    assert!(
        row0.size.height < px(56.),
        "Jira issue row should stay 2 lines: {row0:?}"
    );
    cx.update(|w, cx| w.hover(("jira.row", 0usize), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        let visible: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_string())
            .collect();
        assert!(
            visible.iter().any(|t| t.contains("Bug · High · Jane Dev")),
            "row tooltip must carry moved metadata; got {visible:?}"
        );
    });

    // Single-page results hide the pagination bar.
    assert!(cx.find("jira.pager").is_none());
    assert!(cx.find("jira.prevPage").is_none());
    assert!(cx.find("jira.nextPage").is_none());

    // Non-empty descriptions render; empty descriptions omit the description box.
    assert!(cx.find("jira.detail.description").is_some());
    cx.click(("jira.row", 1usize));
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("DET-102")
    });
    assert!(cx.find("jira.detail.description").is_none());

    // The list column resizes via its grip and saves the new width.
    let before = cx.find("jira.list").unwrap().bounds().size.width;
    let grip = cx.update(|w, cx| {
        w.render_frame(cx);
        w.within("jira.split").find("grip").bounds().center()
    });
    cx.update(|w, cx| w.drag(grip, point(grip.x + px(80.), grip.y), cx));
    settle(cx);
    let after = cx.find("jira.list").unwrap().bounds().size.width;
    assert!(
        after > before + px(40.),
        "dragging grip.jira.list should widen list: {before:?} -> {after:?}"
    );
    assert!(
        cx.read(|cx| kernel::ui_state::get::<f32>("size.jira.list", cx))
            .is_some_and(|w| w > f32::from(before) + 40.)
    );

    // Multi-page results show the pager with Next and then Prev.
    let template = seed.issues[0].clone();
    for n in 200..255 {
        let mut issue = template.clone();
        issue.key = format!("DET-{n}");
        issue.summary = format!("Paged issue {n}");
        issue.comments.clear();
        seed.issues.push(issue);
    }
    forge.seed_jira(seed);
    cx.click("jira.refresh");
    wait_until(cx, |cx| {
        cx.find("jira.pager").is_some() && cx.find("jira.nextPage").is_some()
    });
    cx.click("jira.nextPage");
    wait_until(cx, |cx| cx.find("jira.prevPage").is_some());
}

#[gpui_kit::test]
fn jira_board_wheel_scrolls_one_axis_at_a_time(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    for i in 1..=4 {
        seed.boards[0]
            .columns
            .push(detached_forge_fake::JiraBoardColumnSeed {
                name: format!("Extra {i}"),
                status_ids: vec![format!("{}", 90 + i)],
                min: None,
                max: None,
            });
    }
    let template = seed.issues[1].clone();
    for n in 200..220 {
        let mut issue = template.clone();
        issue.key = format!("DET-{n}");
        issue.summary = format!("Column card {n}");
        issue.status = "To Do".into();
        issue.status_id = "1".into();
        issue.status_category = "new".into();
        issue.comments.clear();
        seed.issues.push(issue);
        seed.boards[0].sprints[0]
            .issue_keys
            .push(format!("DET-{n}"));
        seed.boards[0].issue_keys.push(format!("DET-{n}"));
    }
    forge.seed_jira(seed);

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "app");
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

    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        find_in(cx, "jira.mode", ("option", 1usize)).is_some()
    });
    cx.update(|w, cx| w.within("jira.mode").click(("option", 1usize), cx));
    wait_until(cx, |cx| {
        cx.find("jira.board.card.DET-200").is_some()
            && cx.find(("jira.board.col", 7usize)).is_some()
    });

    let col_x0 = cx
        .find(("jira.board.col", 0usize))
        .unwrap()
        .bounds()
        .origin
        .x;
    let card_y0 = cx
        .find("jira.board.card.DET-102")
        .unwrap()
        .bounds()
        .origin
        .y;

    let down = ScrollDelta::Pixels(point(px(0.), px(-200.)));
    cx.update(|w, cx| w.scroll(("jira.board.col", 0usize), down, cx));
    settle(cx);
    let col_x1 = cx
        .find(("jira.board.col", 0usize))
        .unwrap()
        .bounds()
        .origin
        .x;
    let card_y1 = cx
        .find("jira.board.card.DET-102")
        .unwrap()
        .bounds()
        .origin
        .y;
    assert!(
        card_y1 < card_y0,
        "vertical wheel should scroll column down: {card_y0:?} -> {card_y1:?}"
    );
    assert_eq!(
        col_x1, col_x0,
        "vertical wheel must not scroll board sideways: {col_x0:?} -> {col_x1:?}"
    );

    // Columns out of sight are a click away.
    while cx.find("jira.board.more").is_some() {
        cx.click("jira.board.more");
        settle(cx);
    }
    let [last, board] = [
        ("jira.board.col", 7usize).into(),
        ElementId::from("jira.board.columns"),
    ]
    .map(|id| cx.find(id).unwrap().bounds());
    assert!(last.right() <= board.right(), "{last:?} in {board:?}");
    let left = ScrollDelta::Pixels(point(px(5000.), px(0.)));
    cx.update(|w, cx| w.scroll(("jira.board.col", 7usize), left, cx));
    settle(cx);

    let right = ScrollDelta::Pixels(point(px(-200.), px(0.)));
    cx.update(|w, cx| w.scroll(("jira.board.col", 0usize), right, cx));
    settle(cx);
    let col_x2 = cx
        .find(("jira.board.col", 0usize))
        .unwrap()
        .bounds()
        .origin
        .x;
    let card_y2 = cx
        .find("jira.board.card.DET-102")
        .unwrap()
        .bounds()
        .origin
        .y;
    assert!(
        col_x2 < col_x1,
        "horizontal wheel should scroll board sideways: {col_x1:?} -> {col_x2:?}"
    );
    assert_eq!(
        card_y2, card_y1,
        "horizontal wheel must not scroll column vertically: {card_y1:?} -> {card_y2:?}"
    );
}

#[gpui_kit::test]
fn wiki_table_renders_and_comment_dates_parse_offsets_without_1970(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::texts;

    let forge = Forge::start().unwrap();
    let dc_url = forge.jira_dc();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    seed.issues[0].description_wiki = "\
||Сценарий||Ожидание||
|Свой токен, без ребёнка|Свои больничные|
|{{mono}} и [док|https://example.com]|*жирный*|"
        .into();
    seed.issues[0].updated = String::new();
    seed.issues[0].comments = vec![
        detached_forge_fake::JiraCommentSeed {
            id: "c-1".into(),
            author: "Alex PM".into(),
            body_wiki: "Dated comment".into(),
            body_adf: serde_json::Value::Null,
            created: "2026-10-01T15:00:00.000+0500".into(),
        },
        detached_forge_fake::JiraCommentSeed {
            id: "c-2".into(),
            author: "Jane Dev".into(),
            body_wiki: "Undated comment".into(),
            body_adf: serde_json::Value::Null,
            created: String::new(),
        },
    ];
    forge.seed_jira(seed);

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "app");
        jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::DataCenter,
                base_url: dc_url.clone(),
                email: String::new(),
                label: "Corp DC".into(),
                token: Some("jira-dc-token".into()),
            },
        )
        .unwrap();
    });
    let cx = &mut app;

    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("DET-101")
    });
    settle(cx);

    cx.update(|w, cx| {
        w.render_frame(cx);
        let all: Vec<String> = texts(w).into_iter().map(|t| t.text().to_string()).collect();
        let joined = all.join("\n");
        let expected_date = detached_app::util::ago(1_790_848_800, detached_app::util::now());
        assert!(!expected_date.is_empty());
        assert!(joined.contains("Сценарий"), "{joined}");
        assert!(joined.contains("Свой токен, без ребёнка"), "{joined}");
        assert!(joined.contains("Свои больничные"), "{joined}");
        assert!(!joined.contains("||Сценарий||"), "{joined}");
        assert!(!joined.contains("| --- |"), "{joined}");
        assert!(joined.contains(&expected_date), "{joined}");
        assert!(!joined.contains("1970"), "{joined}");
    });
}

#[gpui_kit::test]
fn jira_detail_ordered_actions_people_block_and_authenticated_avatars(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut seed = detached_forge_fake::JiraSeed::sample();
    seed.issues[0]
        .user_fields
        .push(detached_forge_fake::JiraUserFieldSeed {
            id: "customfield_10201".into(),
            name: "Reviewer".into(),
            users: vec!["Bob Rev".into(), "Missing".into()],
        });
    forge.seed_jira(seed);

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "app");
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

    // Open DET-101 over the board.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        find_in(cx, "jira.mode", ("option", 1usize)).is_some()
    });
    cx.update(|w, cx| w.within("jira.mode").click(("option", 1usize), cx));
    wait_until(cx, |cx| cx.find("jira.board.card.DET-101").is_some());
    select(cx, "DET-101");
    cx.press("enter");
    wait_until(cx, |cx| {
        label(cx, "jira.detail.key").as_deref() == Some("DET-101")
    });

    // Open in browser sits in the header row; the three actions stay ordered on a single row.
    let key_b = cx.find("jira.detail.key").unwrap().bounds();
    let open_b = cx.find("jira.openBrowser").unwrap().bounds();
    assert!(
        open_b.origin.x > key_b.origin.x,
        "openBrowser should sit right of key: {key_b:?} vs {open_b:?}"
    );
    assert!(
        (f32::from(open_b.center().y) - f32::from(key_b.center().y)).abs() < 12.0,
        "openBrowser should sit in the header row: {key_b:?} vs {open_b:?}"
    );

    let ask = cx.find("jira.askAgent").unwrap().bounds();
    let branch = cx.find("jira.createBranch").unwrap().bounds();
    let mission = cx.find("jira.startMission").unwrap().bounds();
    let detail_b = cx.find("page.over").unwrap().bounds();
    assert!(
        mission.origin.x < ask.origin.x && ask.origin.x < branch.origin.x,
        "actions must stay ordered primary-first: {mission:?}, {ask:?}, {branch:?}"
    );
    for b in [branch, mission] {
        assert!(
            (f32::from(b.origin.y) - f32::from(ask.origin.y)).abs() < 2.0,
            "actions must not wrap into a second row at normal width: {ask:?} vs {b:?}"
        );
    }
    assert!(
        branch.right() <= detail_b.right(),
        "actions must fit inside the peek: {branch:?} vs {detail_b:?}"
    );

    // People block renders Reporter, Assignee, and custom user fields (excluding non-user fields).
    assert!(cx.find("jira.detail.people").is_some());
    assert_eq!(
        label(cx, ("jira.detail.person", 0usize)).as_deref(),
        Some("Reporter: Alex PM")
    );
    assert_eq!(
        label(cx, ("jira.detail.person", 1usize)).as_deref(),
        Some("Assignee: Jane Dev")
    );
    assert_eq!(
        label(cx, ("jira.detail.person", 2usize)).as_deref(),
        Some("Reviewer: Bob Rev, Missing")
    );
    assert_eq!(
        label(cx, ("jira.detail.person", 3usize)).as_deref(),
        Some("Tester: Kate QA")
    );
    assert!(cx.find(("jira.detail.person", 4usize)).is_none());

    // Avatars fetch through the fake with auth; 404 keeps initials fallback.
    let desc = |cx: &mut VisualTestContext, id: &'static str| -> Option<String> {
        cx.find(id)?.description().map(String::from)
    };
    wait_until(cx, |cx| {
        desc(cx, "jira.detail.avatar.0.0").as_deref() == Some("image")
            && desc(cx, "jira.detail.avatar.1.0").as_deref() == Some("image")
            && desc(cx, "jira.detail.avatar.2.0").as_deref() == Some("image")
            && desc(cx, "jira.detail.avatar.3.0").as_deref() == Some("image")
            && desc(cx, "jira.comment.avatar.0").as_deref() == Some("image")
    });
    assert_eq!(
        desc(cx, "jira.detail.avatar.2.1").as_deref(),
        Some("initials")
    );
    assert!(
        forge
            .requests()
            .iter()
            .any(|r| r.path == "/jira-cloud/avatar/kate-qa.png"),
        "expected authenticated avatar request in {:?}",
        forge.requests()
    );
}

/// `app` on `feat/spec-rewrite`, with an own commit of DET-101 on `feat/own-commit`, a branch named
/// after DET-102, and OPS-7 in the base alone.
fn branches_of_issues(sb: &Sandbox, cloud_url: &str) {
    let r = repo(sb, "app");
    // Base branch `dev` whose tip is a merge commit naming known key OPS-7.
    sb.git(&r, &["switch", "-qc", "dev"]);
    sb.git(&r, &["switch", "-qc", "feat/OPS-7"]);
    sb.commit(&r, "ops.txt", "1\n", "OPS-7 deploy change");
    sb.git(&r, &["switch", "-q", "dev"]);
    sb.git(
        &r,
        &[
            "merge",
            "--no-ff",
            "-q",
            "feat/OPS-7",
            "-m",
            "Merge branch 'feat/OPS-7' into 'dev'",
        ],
    );
    sb.git(&r, &["branch", "-D", "feat/OPS-7"]);

    // Branch with its own non-merge commit naming DET-101.
    sb.git(&r, &["switch", "-qc", "feat/own-commit", "dev"]);
    sb.commit(&r, "own.txt", "1\n", "DET-101 rewrite login");

    // Branch named with DET-102, cut from dev with no own commits.
    sb.git(&r, &["branch", "feat/DET-102-named", "dev"]);

    // New branch cut from dev with no own commits (tip is dev's merge commit naming OPS-7).
    sb.git(&r, &["switch", "-qc", "feat/spec-rewrite", "dev"]);
    issues_account(sb, cloud_url);
}

pub fn issues_account(sb: &Sandbox, cloud_url: &str) {
    jira::save_account(
        &sb.state,
        JiraAccountInput {
            id: None,
            flavor: JiraFlavor::Cloud,
            base_url: cloud_url.into(),
            email: "dev@example.com".into(),
            label: "Work Cloud".into(),
            token: Some("jira-cloud-token".into()),
        },
    )
    .unwrap();
}

#[gpui_kit::test]
fn branch_issue_chip_uses_branch_name_or_own_non_merge_commits_only(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut app = open_app_with(cx, |sb| branches_of_issues(sb, &cloud_url));
    let cx = &mut app;
    open_all(cx);
    let app_repo = cx.workspace(|w, cx| w.view(cx).repos()[0].path.clone());

    // Open Branches picker: own-commit and named branches show chips, base-tip merge branch does not.
    cx.update(|w, cx| actions::dispatch(w, cx, "vcs.checkout"));
    wait_until(cx, |cx| {
        let labels: Vec<String> = (0usize..10)
            .filter_map(|i| label(cx, ("branches.row.jira", i)))
            .collect();
        labels.iter().any(|l| l == "DET-101 In Progress")
            && labels.iter().any(|l| l == "DET-102 To Do")
    });
    let chip_labels: Vec<String> = (0usize..10)
        .filter_map(|i| label(cx, ("branches.row.jira", i)))
        .collect();
    assert!(
        !chip_labels.iter().any(|l| l.contains("OPS-7")),
        "base merge commit must not attach OPS-7 chip to branches: {chip_labels:?}"
    );
    cx.update(|w, cx| actions::dispatch(w, cx, "vcs.checkout"));
    settle(cx);

    // The mission's head on `feat/spec-rewrite` must not show OPS-7.
    assert!(
        cx.find("branch.jira").is_none(),
        "branch cut from merge-commit base must show no tag, got {:?}",
        label(cx, "branch.jira")
    );

    // Board default-project guess must not pick OPS from the base merge commit.
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        find_in(cx, "jira.mode", ("option", 1usize)).is_some()
    });
    cx.update(|w, cx| w.within("jira.mode").click(("option", 1usize), cx));
    wait_until(cx, |cx| cx.find("jira.board.card.DET-101").is_some());
    open_all(cx);

    // Switching to the branch with its own commit naming DET-101 shows the chip.
    cx.sb.git(
        std::path::Path::new(&app_repo),
        &["switch", "feat/own-commit"],
    );
    cx.update(|_, cx| kernel::invalidate::status(cx, &app_repo).detach());
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("DET-101 In Progress")
    });

    // Switching to the branch named with DET-102 shows the chip.
    cx.sb.git(
        std::path::Path::new(&app_repo),
        &["switch", "feat/DET-102-named"],
    );
    cx.update(|_, cx| kernel::invalidate::status(cx, &app_repo).detach());
    wait_until(cx, |cx| {
        label(cx, "branch.jira").as_deref() == Some("DET-102 To Do")
    });

    // Switching back to `feat/spec-rewrite` clears the chip.
    cx.sb.git(
        std::path::Path::new(&app_repo),
        &["switch", "feat/spec-rewrite"],
    );
    cx.update(|_, cx| kernel::invalidate::status(cx, &app_repo).detach());
    wait_until(cx, |cx| cx.find("branch.jira").is_none());
}

#[gpui_kit::test]
fn an_issue_is_found_by_the_own_commits_of_a_branch_on_another_machine(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut host = cx.new_app();
    let mut home = open_app_with(&mut host, |sb| branches_of_issues(sb, &cloud_url));
    let app_repo = home.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let workspace = home.workspace(|w, cx| w.view(cx).local_id().workspace.clone());
    let mut client = open_app_with(cx, |sb| drop(repo(sb, "office")));
    let line = Line::to(&mut host);
    line.older.set(true);
    let scope = line.pair(&mut client, &workspace);
    client.update(|_, cx| {
        let remote = kernel::remote::Remote::get(&scope, cx).unwrap();
        detached_app::remote::switch_to_host(remote, cx);
    });
    settle(&client);
    open_all(&mut client);

    let switch = |home: &mut TestApp, branch: &str| {
        (home.sb).git(std::path::Path::new(&app_repo), &["switch", "-q", branch]);
        home.update(|_, cx| kernel::invalidate::status(cx, &app_repo).detach());
    };
    switch(&mut home, "feat/own-commit");
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            let repo = Repo::get_in(cx, &scope, &app_repo);
            repo.and_then(Repo::status)
                .and_then(|s| s.branch.as_deref())
                == Some("feat/own-commit")
        })
    });
    settle(&client);
    assert!(client.find("branch.jira").is_none());

    line.older.set(false);
    line.cut();
    wait_until(&mut client, |cx| !linked(cx, &scope));
    line.mend(&mut client);
    wait_until(&mut client, |cx| {
        label(cx, "branch.jira").as_deref() == Some("DET-101 In Progress")
    });

    client.update(|w, cx| actions::dispatch(w, cx, "vcs.checkout"));
    wait_until(&mut client, |cx| {
        let chips: Vec<_> = (0usize..10)
            .filter_map(|i| label(cx, ("branches.row.jira", i)))
            .collect();
        chips.contains(&"DET-101 In Progress".into()) && chips.contains(&"DET-102 To Do".into())
    });
    client.update(|w, cx| actions::dispatch(w, cx, "vcs.checkout"));

    switch(&mut home, "feat/spec-rewrite");
    wait_until(&mut client, |cx| cx.find("branch.jira").is_none());
}

#[gpui_kit::test]
fn board_default_project_loads_own_commits_for_non_current_repo_and_repicks_ops(
    cx: &mut TestAppContext,
) {
    let forge = Forge::start().unwrap();
    let cloud_url = forge.jira_cloud();
    let mut app = open_app_with(cx, |sb| {
        let _primary = repo(sb, "app");
        let secondary = repo(sb, "infra");
        sb.git(&secondary, &["switch", "-qc", "feat/deploy-fix"]);
        sb.commit(&secondary, "ops.txt", "1\n", "OPS-7 roll out config");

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
    let (primary_repo, secondary_repo) = cx.workspace(|w, cx| {
        let primary = w
            .view(cx)
            .repos()
            .iter()
            .find(|r| r.name == "app")
            .unwrap()
            .path
            .clone();
        let secondary = w
            .view(cx)
            .repos()
            .iter()
            .find(|r| r.name == "infra")
            .unwrap()
            .path
            .clone();
        (primary, secondary)
    });
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).session_current().map(str::to_owned)),
        Some(primary_repo)
    );

    // Open Issues Board: `app` is on `main` (no key), `infra` has an own commit naming OPS-7.
    // JiraView must load `infra`'s own commits and re-pick the OPS board (board 1, not DET).
    cx.update(|w, cx| actions::dispatch(w, cx, "panel.jira"));
    wait_until(cx, |cx| {
        find_in(cx, "jira.mode", ("option", 1usize)).is_some()
    });
    cx.update(|w, cx| w.within("jira.mode").click(("option", 1usize), cx));
    wait_until(cx, |cx| {
        cx.find("jira.board.card.OPS-7").is_some() && cx.find("jira.board.card.DET-101").is_none()
    });

    // Moving `infra` back to `main` invalidates the own-commit cache and falls back to DET.
    cx.sb
        .git(std::path::Path::new(&secondary_repo), &["switch", "main"]);
    cx.update(|_, cx| kernel::invalidate::status(cx, &secondary_repo).detach());
    wait_until(cx, |cx| {
        cx.find("jira.board.card.DET-101").is_some() && cx.find("jira.board.card.OPS-7").is_none()
    });
}
