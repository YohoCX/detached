//! Cached tracker sources, projects, search results, boards, and issue details as kernel Resources.

use std::collections::BTreeMap;
use std::time::Duration;

use detached_core::backend::{self, Answer, Reply, Tool};
use detached_core::error::Result as CoreResult;
use detached_core::host::{Act, TrackerAct};
use detached_core::jira;
use detached_core::plugins;
use detached_core::state::AppState;
use detached_core::tracker::{
    self, Assignee, Board, BoardData, SearchPage, TrackerInfo, TrackerSource,
};
use futures::channel::oneshot;
use gpui::{App, Entity, Task};
use serde_json::{Value, json};

use crate::blocking;
use crate::calls::{JiraBoards, JiraIssueDetail, JiraRead, JiraView, Scope, ScopeId};
use crate::invalidate;
use crate::resource::{self, On, Policy, Resource};
use crate::session::Session;
use crate::settings::Settings;

pub const ACT_KIND: &str = "jira";
const CANCELLED: &str = "The turn ended or was stopped before the tracker action ran.";

const FRESH_SOURCES: Duration = Duration::from_secs(30);
const FRESH_PROJECTS: Duration = Duration::from_secs(300);
const FRESH_ISSUES: Duration = Duration::from_secs(60);

const SOURCES_POLICY: Policy<Vec<TrackerInfo>> = Policy {
    fresh_for: Some(FRESH_SOURCES),
    poll: None,
};

const PROJECTS_POLICY: Policy<BTreeMap<String, TrackerSource>> = Policy {
    fresh_for: Some(FRESH_PROJECTS),
    poll: None,
};

const SEARCH_POLICY: Policy<SearchPage> = Policy {
    fresh_for: Some(FRESH_ISSUES),
    poll: None,
};

const ISSUE_POLICY: Policy<JiraIssueDetail> = Policy {
    fresh_for: Some(FRESH_ISSUES),
    poll: None,
};

const BOARDS_POLICY: Policy<JiraBoards> = Policy {
    fresh_for: Some(FRESH_PROJECTS),
    poll: None,
};

const BOARD_DATA_POLICY: Policy<BoardData> = Policy {
    fresh_for: Some(FRESH_ISSUES),
    poll: None,
};

/// True when the scope has a Jira account or a plugin, enabled or linked, that may provide a tracker.
pub fn has_sources(cx: &App, scope: &ScopeId) -> bool {
    let linked = scope.is_local() && !crate::plugins::dev_dirs(cx).is_empty();
    let ws = (!scope.workspace.is_empty()).then_some(scope.workspace.as_str());
    let has = |s| !jira::config_from(s).accounts.is_empty() || plugins::has_enabled(s, ws);
    linked || Settings::in_scope(cx, scope).is_some_and(has)
}

fn source_key(source: Option<&TrackerSource>) -> String {
    source.map(TrackerSource::storage_key).unwrap_or_default()
}

pub fn sources(cx: &mut App, scope: Scope) -> Entity<Resource<Vec<TrackerInfo>>> {
    let key = "jira.sources".to_string();
    let on = vec![On::Jira, On::Plugins];
    resource::named(cx, scope, key, SOURCES_POLICY, on, move |scope, cx| {
        scope.jira_read(cx, JiraRead::Sources, |view| match view {
            JiraView::Sources(list) => Some(list),
            _ => None,
        })
    })
}

pub fn projects(cx: &mut App, scope: Scope) -> Entity<Resource<BTreeMap<String, TrackerSource>>> {
    let key = "jira.projects".to_string();
    let on = vec![On::Jira, On::Plugins];
    resource::named(cx, scope, key, PROJECTS_POLICY, on, move |scope, cx| {
        scope.jira_read(cx, JiraRead::Projects, |view| match view {
            JiraView::Projects(map) => Some(map),
            _ => None,
        })
    })
}

pub fn search(
    cx: &mut App,
    scope: Scope,
    source: Option<TrackerSource>,
    query: String,
    cursor: Option<String>,
) -> Entity<Resource<SearchPage>> {
    let src = source_key(source.as_ref());
    let cur = cursor.as_deref().unwrap_or("");
    let key = format!("jira.search\0{src}\0{query}\0{cur}");
    let on = vec![On::Jira, On::Plugins];
    resource::named_for_view(cx, scope, key, SEARCH_POLICY, on, move |scope, cx| {
        scope.jira_read(
            cx,
            JiraRead::Search {
                source: source.clone(),
                query: query.clone(),
                cursor: cursor.clone(),
                limit: 50,
            },
            |view| match view {
                JiraView::Search(page) => Some(page),
                _ => None,
            },
        )
    })
}

pub fn issue(
    cx: &mut App,
    scope: Scope,
    source: Option<TrackerSource>,
    key: String,
) -> Entity<Resource<JiraIssueDetail>> {
    let src = source_key(source.as_ref());
    let res_key = format!("jira.issue\0{src}\0{key}");
    let on = vec![On::Jira, On::Plugins, On::JiraIssue(key.clone())];
    resource::named_for_view(cx, scope, res_key, ISSUE_POLICY, on, move |scope, cx| {
        scope.jira_read(
            cx,
            JiraRead::IssueDetail {
                source: source.clone(),
                key: key.clone(),
            },
            |view| match view {
                JiraView::IssueDetail(detail) => Some(*detail),
                _ => None,
            },
        )
    })
}

pub fn boards(
    cx: &mut App,
    scope: Scope,
    source: Option<TrackerSource>,
) -> Entity<Resource<JiraBoards>> {
    let src = source_key(source.as_ref());
    let key = format!("jira.boards\0{src}");
    let on = vec![On::Jira, On::Plugins];
    resource::named(cx, scope, key, BOARDS_POLICY, on, move |scope, cx| {
        scope.jira_read(
            cx,
            JiraRead::Boards {
                source: source.clone(),
                project: None,
            },
            |view| match view {
                JiraView::Boards(boards) => Some(boards),
                _ => None,
            },
        )
    })
}

pub fn board_data(
    cx: &mut App,
    scope: Scope,
    source: Option<TrackerSource>,
    board: Option<Board>,
    fallback_query: String,
) -> Entity<Resource<BoardData>> {
    let src = source_key(source.as_ref());
    let key = match &board {
        Some(b) => format!("jira.board\0{src}\0{}", b.id),
        None => format!("jira.board\0{src}\0fallback\0{fallback_query}"),
    };
    let on = vec![On::Jira, On::Plugins];
    resource::named_for_view(cx, scope, key, BOARD_DATA_POLICY, on, move |scope, cx| {
        scope.jira_read(
            cx,
            JiraRead::BoardData {
                source: source.clone(),
                board: board.clone(),
                fallback_query: fallback_query.clone(),
            },
            |view| match view {
                JiraView::BoardData(data) => Some(*data),
                _ => None,
            },
        )
    })
}

pub fn avatar(
    cx: &App,
    scope: &Scope,
    source: Option<TrackerSource>,
    url: String,
) -> Task<CoreResult<jira::JiraAvatar>> {
    scope.jira_read(cx, JiraRead::Avatar { source, url }, |view| match view {
        JiraView::Avatar(avatar) => Some(avatar),
        _ => None,
    })
}

pub(crate) struct Prepared {
    pub(crate) info: TrackerInfo,
    pub(crate) op: PreparedOp,
}

pub(crate) enum PreparedOp {
    Transition {
        key: String,
        summary: String,
        from: String,
        to: String,
        to_status: String,
    },
    Comment {
        key: String,
        summary: String,
        status: String,
        body: String,
    },
    Assign {
        key: String,
        summary: String,
        status: String,
        assignee: Assignee,
    },
    Create {
        project: String,
        issue_type: String,
        summary: String,
        description: String,
    },
}

pub(crate) fn prepare_act(
    core: &AppState,
    ws: Option<&str>,
    act: &TrackerAct,
) -> Result<Prepared, String> {
    if tracker::sources(core, ws).is_empty() {
        return Err(
            "No Jira account or tracker plugin configured. Connect one in Settings › Accounts or add a plugin in Settings › Catalog."
                .into(),
        );
    }
    let err = |e: detached_core::error::Error| e.to_string();
    let sel = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let issue = |key: &str, tracker: &Option<String>| -> Result<_, String> {
        let key = key.trim();
        if key.is_empty() {
            return Err("Issue key cannot be empty.".into());
        }
        let mut src = None;
        if let Some(sel) = sel(tracker) {
            src = Some(
                tracker::resolve_source(core, ws, Some(sel))
                    .map_err(err)?
                    .source,
            );
        }
        tracker::get_issue(core, ws, src.as_ref(), key).map_err(err)
    };
    match act {
        TrackerAct::Transition { key, to, tracker } => {
            let (info, detail) = issue(key, tracker)?;
            let tr = tracker::resolve_transition(&detail.transitions, to).map_err(err)?;
            let target = info.source.target_of(tr);
            Ok(Prepared {
                info,
                op: PreparedOp::Transition {
                    key: detail.issue.key,
                    summary: detail.issue.summary,
                    from: detail.issue.status,
                    to: target,
                    to_status: tr.leads_to().to_owned(),
                },
            })
        }
        TrackerAct::Comment { key, body, tracker } => {
            if body.trim().is_empty() {
                return Err("Comment body cannot be empty.".into());
            }
            let (info, detail) = issue(key, tracker)?;
            Ok(Prepared {
                info,
                op: PreparedOp::Comment {
                    key: detail.issue.key,
                    summary: detail.issue.summary,
                    status: detail.issue.status,
                    body: body.clone(),
                },
            })
        }
        TrackerAct::Assign {
            key,
            assignee,
            tracker,
        } => {
            let (info, detail) = issue(key, tracker)?;
            Ok(Prepared {
                info,
                op: PreparedOp::Assign {
                    key: detail.issue.key,
                    summary: detail.issue.summary,
                    status: detail.issue.status,
                    assignee: *assignee,
                },
            })
        }
        TrackerAct::Create {
            project,
            issue_type,
            summary,
            description,
            tracker,
        } => {
            let (project, issue_type, summary) =
                (project.trim(), issue_type.trim(), summary.trim());
            if project.is_empty() || issue_type.is_empty() || summary.is_empty() {
                return Err("Project, type, and summary are required.".into());
            }
            let info = tracker::source_for_project(core, ws, sel(tracker), project)
                .map_err(|e| e.to_string())?;
            Ok(Prepared {
                info,
                op: PreparedOp::Create {
                    project: project.to_string(),
                    issue_type: issue_type.to_string(),
                    summary: summary.to_string(),
                    description: description.clone(),
                },
            })
        }
    }
}

fn act_card(prepared: &Prepared) -> Tool {
    let tracker_name = if prepared.info.source.is_jira() {
        "Jira"
    } else {
        prepared.info.label.as_str()
    };
    let (title, input) = match &prepared.op {
        PreparedOp::Transition {
            key,
            summary,
            from,
            to_status,
            ..
        } => (
            format!("Transition {key} to {to_status}"),
            json!({
                "tracker": tracker_name,
                "op": "transition",
                "key": key,
                "summary": summary,
                "from": from,
                "to": to_status,
            }),
        ),
        PreparedOp::Comment {
            key, summary, body, ..
        } => (
            format!("Comment on {key}"),
            json!({
                "tracker": tracker_name,
                "op": "comment",
                "key": key,
                "summary": summary,
                "body": body,
            }),
        ),
        PreparedOp::Assign {
            key,
            summary,
            assignee,
            ..
        } => (
            match assignee {
                Assignee::Me => format!("Assign {key} to me"),
                Assignee::None => format!("Unassign {key}"),
            },
            json!({
                "tracker": tracker_name,
                "op": "assign",
                "key": key,
                "summary": summary,
                "assignee": assignee,
            }),
        ),
        PreparedOp::Create {
            project,
            issue_type,
            summary,
            description,
        } => (
            format!("Create {issue_type} in {project}"),
            json!({
                "tracker": tracker_name,
                "op": "create",
                "project": project,
                "type": issue_type,
                "summary": summary,
                "description": description,
            }),
        ),
    };
    Tool {
        id: backend::random(),
        kind: Some(ACT_KIND.into()),
        title: Some(title),
        input: Some(input),
        ..Default::default()
    }
}

fn apply_act(
    core: &AppState,
    ws: Option<&str>,
    prepared: Prepared,
) -> Result<(String, String), String> {
    let provider = tracker::open(core, ws, &prepared.info.source).map_err(|e| e.to_string())?;
    match prepared.op {
        PreparedOp::Transition {
            key, to, to_status, ..
        } => {
            let moved = provider.transition(&key, &to).map_err(|e| e.to_string())?;
            let status = if moved.status.is_empty() {
                to_status
            } else {
                moved.status
            };
            Ok((key, status))
        }
        PreparedOp::Comment {
            key, status, body, ..
        } => {
            provider.comment(&key, &body).map_err(|e| e.to_string())?;
            Ok((key, status))
        }
        PreparedOp::Assign {
            key,
            status,
            assignee,
            ..
        } => {
            provider.assign(&key, assignee).map_err(|e| e.to_string())?;
            Ok((key, status))
        }
        PreparedOp::Create {
            project,
            issue_type,
            summary,
            description,
        } => {
            let created = provider
                .create(&tracker::CreateIssue {
                    project,
                    issue_type,
                    summary,
                    description,
                })
                .map_err(|e| e.to_string())?;
            Ok((created.key, created.status))
        }
    }
}

pub(crate) fn act(
    cx: &mut App,
    me: Entity<Session>,
    act: TrackerAct,
    as_jira_alias: bool,
) -> Task<Result<Value, String>> {
    let (at, scope) = {
        let s = me.read(cx);
        let Some(at) = s.turn_at() else {
            return Task::ready(Err(CANCELLED.into()));
        };
        (at, s.workspace().clone())
    };
    let core = crate::core(cx).clone();
    let workspace = scope.workspace.clone();
    let preview_act = act.clone();
    let prepared = blocking::run(cx, move || {
        let ws = (!workspace.is_empty()).then_some(workspace.as_str());
        prepare_act(&core, ws, &preview_act)
    });
    crate::spawn_or(
        cx,
        || Err(CANCELLED.into()),
        async move |cx| {
            let prepared = prepared.await?;
            let (said, answer) = oneshot::channel();
            cx.update(|cx| {
                if !me.read(cx).same_turn(Some(at)) {
                    return Err(CANCELLED.to_string());
                }
                let tool = act_card(&prepared);
                let reply = Reply::new(move |a| _ = said.send(a));
                me.update(cx, |s, cx| s.ask_action(tool, None, reply, cx));
                Ok(())
            })?;
            match answer.await {
                Ok(Answer::Allow) => {}
                Ok(Answer::Reject) => return Err("Declined by the user.".into()),
                _ => return Err(CANCELLED.into()),
            }
            let id = prepared.info.source.account_id().map(str::to_owned);
            let moved = match &prepared.op {
                PreparedOp::Transition { to, .. } => Some(to.clone()),
                _ => None,
            };
            let run = cx.update(|cx| {
                if !me.read(cx).same_turn(Some(at)) {
                    return Err(CANCELLED.to_string());
                }
                let core = crate::core(cx).clone();
                let ws = scope.workspace.clone();
                Ok(blocking::run(cx, move || {
                    let ws = (!ws.is_empty()).then_some(ws.as_str());
                    apply_act(&core, ws, prepared)
                }))
            })?;
            let (key, status) = run.await?;
            cx.update(|cx| {
                if let Some(to) = &moved {
                    crate::hooks::issue_transitioned(&scope.workspace, &key, to, id.as_deref(), cx);
                }
                invalidate::publish(cx, &scope, [On::Jira, On::JiraIssue(key.clone())].into());
                let recorded = if as_jira_alias {
                    Act::Jira(act)
                } else {
                    Act::Tracker(act)
                };
                me.update(cx, |s, cx| s.acted(recorded, cx));
            });
            Ok(json!({ "key": key, "status": status }))
        },
    )
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use detached_core::jira::{JiraAccountInput, JiraFlavor};
    use detached_core::plugins;
    use detached_forge_fake::Forge;
    use gpui::TestAppContext;

    use super::*;
    use crate::calls::JiraEdit;
    use crate::resource::Interest;
    use crate::wait_until;
    use crate::workspace::Workspace;

    fn install_tracker_plugin(
        core: &AppState,
        dir_root: &std::path::Path,
        scope: &plugins::Scope,
        id: &str,
        prefix: &str,
        tag: &str,
    ) {
        let dir = dir_root.join(format!("plugin-{id}-{tag}"));
        fs::create_dir_all(&dir).unwrap();
        let bin = format!("fake_tracker{EXE_SUFFIX}");
        fs::copy(detached_core::testutil::fake_tracker(), dir.join(&bin)).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\", \"--prefix\", \"{prefix}\", \"--tag\", \"{tag}\"]\n"
            ),
        )
        .unwrap();
        let installed = plugins::install(core, &dir, scope).unwrap();
        plugins::set_on(core, &installed, true).unwrap();
        plugins::accept(core, &installed).unwrap();
    }

    #[gpui::test]
    fn caches_issue_resource_and_refreshes_on_transition(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let cloud = jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        let cloud_src = TrackerSource::Jira {
            account_id: cloud.id.clone(),
        };
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, crate::settings::loaded);

        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let projects = cx.update(|cx| Interest::new(super::projects(cx, scope.clone()), cx));
        wait_until(cx, |cx| projects.read(cx).value.is_some());
        let map = cx.read(|cx| projects.read(cx).value.clone().unwrap());
        assert_eq!(map.get("DET"), Some(&cloud_src));
        assert_eq!(map.get("OPS"), Some(&cloud_src));

        let issue = cx.update(|cx| {
            Interest::new(super::issue(cx, scope.clone(), None, "DET-101".into()), cx)
        });
        wait_until(cx, |cx| issue.read(cx).value.is_some());
        let detail = cx.read(|cx| issue.read(cx).value.clone().unwrap());
        assert_eq!(detail.issue.status, "In Progress");
        let to_review = detail
            .transitions
            .iter()
            .find(|t| t.name == "In Review")
            .unwrap()
            .id
            .clone();

        let done = cx.read(|cx| {
            scope.edit_jira(
                cx,
                JiraEdit::Transition {
                    source: None,
                    key: "DET-101".into(),
                    to: to_review,
                },
            )
        });
        cx.foreground_executor().block_test(done).unwrap();

        wait_until(cx, |cx| {
            issue
                .read(cx)
                .value
                .as_ref()
                .is_some_and(|d| d.issue.status == "In Review")
        });

        let boards_res = cx.update(|cx| {
            Interest::new(
                super::boards(cx, scope.clone(), Some(cloud_src.clone())),
                cx,
            )
        });
        wait_until(cx, |cx| boards_res.read(cx).value.is_some());
        let loaded_boards = cx.read(|cx| boards_res.read(cx).value.clone().unwrap());
        assert_eq!(loaded_boards.me.as_deref(), Some("Jane Dev"));
        assert_eq!(loaded_boards.boards.len(), 2);

        let board_res = cx.update(|cx| {
            Interest::new(
                super::board_data(
                    cx,
                    scope.clone(),
                    Some(cloud_src.clone()),
                    Some(loaded_boards.boards[0].clone()),
                    String::new(),
                ),
                cx,
            )
        });
        wait_until(cx, |cx| board_res.read(cx).value.is_some());
        let data = cx.read(|cx| board_res.read(cx).value.clone().unwrap());
        assert_eq!(data.columns.len(), 4);
        assert_eq!(data.issues[0].status, "In Review");
    }

    #[gpui::test]
    fn kernel_projects_apply_workspace_plugin_over_global_plugin_over_jira(
        cx: &mut TestAppContext,
    ) {
        let sb = Sandbox::new();
        let forge = Forge::start().unwrap();
        let cloud = jira::save_account(
            &sb.state,
            JiraAccountInput {
                id: None,
                flavor: JiraFlavor::Cloud,
                base_url: forge.jira_cloud(),
                email: "dev@example.com".into(),
                label: "Cloud".into(),
                token: Some("jira-cloud-token".into()),
            },
        )
        .unwrap();
        let ws_id = sb.state.save_workspace("Work".into(), None).unwrap();
        install_tracker_plugin(
            &sb.state,
            sb.dir.path(),
            &plugins::Scope::Global,
            "global-tracker",
            "DET",
            "global",
        );
        install_tracker_plugin(
            &sb.state,
            sb.dir.path(),
            &plugins::Scope::Workspace(ws_id.clone()),
            "ws-tracker",
            "DET",
            "ws",
        );
        install_tracker_plugin(
            &sb.state,
            sb.dir.path(),
            &plugins::Scope::Global,
            "linear",
            "ENG",
            "linear",
        );

        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, crate::settings::loaded);

        let scope = Scope::local(ws_id.clone());
        let projects = cx.update(|cx| Interest::new(super::projects(cx, scope.clone()), cx));
        wait_until(cx, |cx| projects.read(cx).value.is_some());
        let map = cx.read(|cx| projects.read(cx).value.clone().unwrap());
        assert_eq!(
            map.get("DET"),
            Some(&TrackerSource::Plugin {
                scope: plugins::Scope::Workspace(ws_id),
                id: "ws-tracker".into(),
            })
        );
        assert_eq!(
            map.get("ENG"),
            Some(&TrackerSource::Plugin {
                scope: plugins::Scope::Global,
                id: "linear".into(),
            })
        );
        assert_eq!(
            map.get("OPS"),
            Some(&TrackerSource::Jira {
                account_id: cloud.id,
            })
        );

        let issue = cx
            .update(|cx| Interest::new(super::issue(cx, scope.clone(), None, "DET-1".into()), cx));
        wait_until(cx, |cx| issue.read(cx).value.is_some());
        let detail = cx.read(|cx| issue.read(cx).value.clone().unwrap());
        assert!(
            detail.issue.summary.contains("[ws]"),
            "{}",
            detail.issue.summary
        );
    }

    #[test]
    fn jira_act_without_account_returns_clear_error_and_card_includes_fields() {
        let sb = Sandbox::new();
        let act = TrackerAct::Transition {
            key: "DET-101".into(),
            to: "Done".into(),
            tracker: None,
        };
        let err = prepare_act(&sb.state, None, &act).err().unwrap();
        assert!(err.contains("No Jira account"), "{err}");

        let jira_info = TrackerInfo {
            source: TrackerSource::Jira {
                account_id: "j1".into(),
            },
            label: "Cloud".into(),
        };
        let comment_card = act_card(&Prepared {
            info: jira_info.clone(),
            op: PreparedOp::Comment {
                key: "DET-101".into(),
                summary: "Fix login".into(),
                status: "In Progress".into(),
                body: "Opened MR !9".into(),
            },
        });
        let input = comment_card.input.unwrap();
        assert_eq!(input["op"], "comment");
        assert_eq!(input["key"], "DET-101");
        assert_eq!(input["summary"], "Fix login");
        assert_eq!(input["body"], "Opened MR !9");

        let create_card = act_card(&Prepared {
            info: jira_info,
            op: PreparedOp::Create {
                project: "DET".into(),
                issue_type: "Bug".into(),
                summary: "Crash".into(),
                description: "Repro steps".into(),
            },
        });
        let input = create_card.input.unwrap();
        assert_eq!(input["op"], "create");
        assert_eq!(input["project"], "DET");
        assert_eq!(input["summary"], "Crash");
        assert_eq!(input["description"], "Repro steps");
    }
}
