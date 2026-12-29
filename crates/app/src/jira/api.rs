//! What other verticals and tests call on `jira`.

use detached_core::tracker::{Issue, TrackerSource, branch_name, issue_brief};
use gpui_kit::{App, AppContext, Focusable, SharedString, Window};
use kernel::activity::{Level, Notice};
use kernel::calls::{JiraEdit, Scope};
use kernel::workspace::Workspace;

use crate::pages::{self, Work};

pub(crate) use super::chip::{JiraKeyCache, issue_chip};
use super::view::IssueView;
pub use super::view::JiraView;
pub(crate) use detached_core::tracker::transition_target;

/// New work on an issue: its text and a branch named after it.
pub(crate) fn new_work(issue: &Issue) -> Work {
    Work {
        text: issue_brief(issue),
        repos: vec![],
        branch: Some(branch_name(&issue.key, &issue.summary)),
    }
}

/// Opens the issue `key` over what is in sight.
pub fn open_issue(key: String, source: Option<TrackerSource>, window: &mut Window, cx: &mut App) {
    let title: SharedString = key.clone().into();
    let scope = Workspace::get(cx).scope().clone();
    let view = cx.new(|cx| IssueView::new(scope, source, key, cx));
    let focus = view.focus_handle(cx);
    crate::window::sink(window, cx);
    pages::push_over(title, view.into(), Some(focus), window, cx);
}

pub(crate) fn apply_transition(
    scope: Scope,
    source: Option<TrackerSource>,
    key: String,
    to: String,
    transition_name: String,
    cx: &mut App,
) {
    let done = scope.edit_jira(
        cx,
        JiraEdit::Transition {
            source,
            key: key.clone(),
            to,
        },
    );
    kernel::spawn(cx, async move |cx| {
        let result = done.await;
        cx.update(|cx| match result {
            Ok(()) => kernel::activity::say(format!("Moved {key} to {transition_name}"), false, cx),
            Err(e) => {
                kernel::activity::notify(
                    Notice {
                        level: Level::Error,
                        title: format!("Could not move {key}"),
                        body: Some(e.to_string()),
                        ..Notice::default()
                    },
                    cx,
                );
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
    use detached_core::plugins;
    use detached_forge_fake::{Forge, JiraSeed};
    use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{MouseButton, Role, TestAppContext};

    use super::*;

    const STRICT_TRACKER: &str = r#"import json, sys
status, avatar = "In Progress", sys.argv[1]
trs = [
    {"id": "st_review", "name": "Review", "toStatus": "In Review", "toCategory": "inProgress"},
    {"id": "st_ship", "name": "Ship", "toStatus": "", "toCategory": "done"},
]
for line in sys.stdin:
    req = json.loads(line)
    rid, m, p = req.get("id"), req.get("method"), req.get("params", {})
    if m == "tracker/projects":
        out = {"result": {"projects": [{"key": "ENG", "name": "Eng", "issueTypes": ["Task"]}]}}
    elif m == "tracker/issue":
        out = {"result": {"issue": {"key": "ENG-1", "summary": "Fix leak", "status": status, "statusCategory": "inProgress", "issueType": "Task", "project": "ENG", "assignee": "Alice", "assigneeAvatarUrl": avatar, "description": "", "comments": [], "webUrl": "", "updated": 0}, "transitions": trs}}
    elif m == "tracker/transition":
        to = p.get("to", "")
        if to in ("In Review", "Ship"):
            status = to
            out = {"result": {"key": "ENG-1", "status": status, "statusCategory": "done" if to == "Ship" else "inProgress"}}
        else:
            out = {"error": {"code": -32000, "message": f"bad target {to!r}"}}
    else:
        out = {"result": {"ok": True, "user": "Alice"}}
    print(json.dumps({"jsonrpc": "2.0", "id": rid, **out}), flush=True)
"#;

    fn wait(
        cx: &mut TestAppContext,
        deadline: Instant,
        msg: &str,
        mut ready: impl FnMut(&mut TestAppContext) -> bool,
    ) {
        while !ready(cx) {
            assert!(Instant::now() < deadline, "{msg}");
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn unsourced_plugin_issue_uses_plugin_transitions_and_skips_jira_avatars(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        forge.seed_jira(JiraSeed::sample());
        jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Jira Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        let dir = sb.path("strict-tracker");
        let avatar = format!("{}/avatar/alice.png", forge.jira_cloud());
        let toml = format!(
            "detached = 2\nid = \"strict\"\nname = \"Strict\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"python3\", \"{{plugin_dir}}/tracker.py\", {avatar:?}]\n"
        );
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("tracker.py"), STRICT_TRACKER).unwrap();
        fs::write(dir.join("plugin.toml"), toml).unwrap();
        let p = plugins::install(&sb.state, &dir, &plugins::Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();

        let Sandbox { dir, state } = sb;
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            kernel::ui_state::init(dir.path(), cx);
            crate::keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
        });
        let win = cx.update(crate::shell::open).unwrap();
        let deadline = Instant::now() + detached_core::testutil::scaled(Duration::from_secs(15));
        wait(cx, deadline, "tracker sources never loaded", |cx| {
            cx.read(|cx| {
                !kernel::invalidate::rescanning(cx)
                    && kernel::jira::has_sources(cx, Workspace::get(cx).scope().id())
            })
        });
        cx.update_window(win, |_, w, cx| open_issue("ENG-1".into(), None, w, cx))
            .unwrap();
        let found = |cx: &mut TestAppContext, label: &str, menu: bool| {
            cx.update_window(win, |_, w, cx| {
                w.refresh();
                w.render_frame(cx);
                w.elements().into_iter().any(|e| {
                    e.visible()
                        && e.label() == Some(label)
                        && (menu || e.role() != Some(Role::MenuItem))
                })
            })
            .unwrap_or(false)
        };
        wait(cx, deadline, "ENG-1 never loaded", |cx| {
            found(cx, "Fix leak", false)
        });
        let click = |cx: &mut TestAppContext, label: &str| {
            let at = cx
                .update_window(win, |_, w, cx| {
                    w.refresh();
                    w.render_frame(cx);
                    w.elements()
                        .into_iter()
                        .find(|e| e.visible() && e.label() == Some(label))
                        .map(|e| e.bounds().center())
                })
                .unwrap()
                .unwrap_or_else(|| panic!("missing {label:?}"));
            cx.update_window(win, |_, w, cx| {
                w.pointer_move(at, None, cx);
                w.pointer_down(at, MouseButton::Left, cx);
                w.pointer_up(at, MouseButton::Left, cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        for (from, pick, want) in [
            ("In Progress", "Review", "In Review"),
            ("In Review", "Ship", "Ship"),
        ] {
            click(cx, from);
            wait(cx, deadline, &format!("{pick} never showed"), |cx| {
                found(cx, pick, true)
            });
            click(cx, pick);
            wait(
                cx,
                deadline,
                &format!("ENG-1 never moved to {want}"),
                |cx| found(cx, want, false),
            );
        }
        assert!(
            !forge
                .requests()
                .iter()
                .any(|r| r.path.ends_with("/avatar/alice.png")),
            "unsourced plugin issue fetched avatar via Jira"
        );
    }
}
