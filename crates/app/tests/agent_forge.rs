use crate::common::*;
use detached_core::api;
use detached_core::types::{AccountInput, MrAction, Provider};
use detached_forge_fake::{Forge, Kind, Mr, MrState, Project, Seed};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt;
use serde_json::json;

#[gpui_kit::test]
fn a_forge_reply_shows_its_confirmation_card_and_posts_when_allowed(cx: &mut TestAppContext) {
    let forge = Forge::start().unwrap();
    let thread_id = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let captured = thread_id.clone();

    let mut app = open_app_with(cx, |sb| {
        layout(sb);
        claude(sb, &detached_core::testutil::claude::fake());
        detached_core::chat_settings::Preset::save(&sb.state, |p| {
            p.choices("claude").mode = Some(detached_core::backend::Mode::Ask.as_str().into());
        })
        .unwrap();
        let solo = sb.solo();
        let head = sb.git(&solo, &["rev-parse", "HEAD"]);
        sb.git(
            &solo,
            &[
                "remote",
                "set-url",
                "origin",
                &format!("{}/group/app.git", forge.gitlab()),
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
                    title: "Improve parser".into(),
                    description: "Parser updates".into(),
                    author: "tester".into(),
                    state: MrState::Open,
                    draft: false,
                    source_branch: "feature".into(),
                    target_branch: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head.clone(),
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
                base_url: forge.gitlab(),
                username: "tester".into(),
                label: "GitLab".into(),
                token: Some("gitlab-token".into()),
            },
        )
        .unwrap();
        let path = solo.display().to_string();
        api::mr_action(
            &sb.state,
            &path,
            1,
            &MrAction::LineComment {
                body: "Handle empty input".into(),
                path: "lib.rs".into(),
                old_path: "lib.rs".into(),
                old_line: None,
                new_line: Some(1),
                base_sha: head.clone(),
                start_sha: head.clone(),
                head_sha: head,
            },
        )
        .unwrap();
        let id = api::mr_threads(&sb.state, &path, 1).unwrap()[0].id.clone();
        *captured.lock().unwrap() = id;
    });

    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| {
        w.set_current(Some(solo.clone()), cx);
        w.show(
            kernel::doc::Doc::Chat {
                repo: solo.clone(),
                n: 0,
            },
            cx,
        );
    });
    wait_until(&mut app, |app| app.find("chat.composer").is_some());
    let tid = thread_id.lock().unwrap().clone();
    let request = json!({
        "action": "forge",
        "args": {
            "op": "reply",
            "repo": solo,
            "mr": 1,
            "thread": tid,
            "body": "Handled empty input in the latest commit."
        }
    });
    app.update(|_, cx| {
        let chat = detached_app::chat::find(&solo, 0, cx).unwrap();
        chat.update(cx, |c, cx| {
            assert!(c.send(format!("act {request}"), cx));
        });
    });

    let card_index = |app: &mut gpui_kit::VisualTestContext| -> Option<usize> {
        app.update(|w, cx| {
            w.render_frame(cx);
            (0usize..128).find(|&i| {
                w.try_find(("chat.item", i))
                    .and_then(|e| e.label().map(str::to_owned))
                    .is_some_and(|l| l.contains("asks to reply on MR #1"))
            })
        })
    };
    wait_until(&mut app, |app| card_index(app).is_some());
    let i = card_index(&mut app).unwrap();
    assert!(
        app.find(("chat.ask.detail", i)).is_none(),
        "forge card must not repeat title in header detail"
    );
    let input_text = app
        .find(("chat.ask.input", i))
        .and_then(|e| e.label().map(String::from))
        .unwrap();
    assert!(input_text.contains("op: reply"), "{input_text}");
    assert!(input_text.contains("mr: #1"), "{input_text}");
    assert!(
        input_text.contains("Handled empty input in the latest commit."),
        "{input_text}"
    );
    assert!(
        !forge
            .writes()
            .iter()
            .any(|w| w.path.ends_with(&format!("/discussions/{tid}/notes"))),
        "must not post reply before user confirms"
    );

    app.click(("chat.allow", i));
    wait_until(&mut app, |_| {
        forge.writes().iter().any(|w| {
            w.path.ends_with(&format!("/discussions/{tid}/notes"))
                && w.body["body"] == "Handled empty input in the latest commit."
        })
    });
}
