use serde_json::{Value, json};

use super::context::{tracker_issue_row, tracker_transition_row, usage_report_row};
use super::{Ctx, Need, Out, Resolve, int, text, val, word};

impl<'a> Ctx<'a> {
    fn tracker(&self) -> Result<(&'a detached_core::state::AppState, Option<&'a str>), String> {
        let ws = self
            .snap
            .plugins_ws
            .as_ref()
            .ok_or("Tracker is unavailable")?
            .as_deref();
        let core = self.snap.core.as_deref().ok_or("Tracker is unavailable")?;
        if !self.snap.asks {
            self.needs.borrow_mut().push(Need::Server);
            return Err("The tracker is not asked yet.".into());
        }
        Ok((core, ws))
    }
}

/// Row-backed GraphQL resolvers split out of `exec::RESOLVERS`.
pub(super) const RESOLVERS: &[(&str, &str, Resolve)] = &[
    ("Query", "agents", |c, _, _| c.agents()),
    ("Agent", "provider", |_, n, _| {
        Ok(Out::Value(n.row()["provider"].clone()))
    }),
    ("Agent", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("Agent", "ready", |_, n, _| {
        Ok(Out::Value(n.row()["ready"].clone()))
    }),
    ("Agent", "why", |_, n, _| {
        Ok(Out::Value(n.row()["why"].clone()))
    }),
    ("Agent", "models", |_, n, _| {
        Ok(Out::Rows(
            n.row()["models"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("Agent", "limits", |_, n, _| {
        Ok(Out::Rows(
            n.row()["limits"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("AgentModel", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("AgentModel", "label", |_, n, _| {
        Ok(Out::Value(n.row()["label"].clone()))
    }),
    ("AgentModel", "efforts", |_, n, _| {
        Ok(Out::Value(n.row()["efforts"].clone()))
    }),
    ("AgentLimit", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("AgentLimit", "left", |_, n, _| {
        Ok(Out::Value(n.row()["left"].clone()))
    }),
    ("AgentLimit", "resets", |_, n, _| {
        Ok(Out::Value(n.row()["resets"].clone()))
    }),
    ("AgentLimit", "of", |_, n, _| {
        Ok(Out::Value(n.row()["of"].clone()))
    }),
    ("PlaybookInfo", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("PlaybookInfo", "source", |_, n, _| {
        Ok(Out::Value(n.row()["source"].clone()))
    }),
    ("PlaybookInfo", "plugin", |_, n, _| {
        Ok(Out::Value(n.row()["plugin"].clone()))
    }),
    ("PlaybookInfo", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("Query", "trackerIssue", |c, _, a| {
        let (core, ws) = c.tracker()?;
        let key = text(a, "key").unwrap_or_default();
        let source = match text(a, "tracker").filter(|t| !t.trim().is_empty()) {
            Some(sel) => Some(
                detached_core::tracker::resolve_source(core, ws, Some(sel))
                    .map_err(|e| e.to_string())?
                    .source,
            ),
            None => None,
        };
        let (info, detail) = detached_core::tracker::get_issue(core, ws, source.as_ref(), key)
            .map_err(|e| e.to_string())?;
        let transitions = match &detail.transitions_error {
            Some(err) => Err(err.as_str()),
            None => Ok(detail.transitions.as_slice()),
        };
        Ok(Out::Row(tracker_issue_row(
            &detail.issue,
            Some(transitions),
            Some(&info.source),
        )))
    }),
    ("Query", "trackerSearch", |c, _, a| {
        let (core, ws) = c.tracker()?;
        let query = text(a, "query").unwrap_or_default();
        let sel = text(a, "tracker");
        let limit = int(a, "limit").map_or(20, |l| l.clamp(1, 50) as u32);
        let info =
            detached_core::tracker::resolve_source(core, ws, sel).map_err(|e| e.to_string())?;
        let provider =
            detached_core::tracker::open(core, ws, &info.source).map_err(|e| e.to_string())?;
        let page = provider
            .search(query, None, limit)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            page.issues
                .iter()
                .map(|i| tracker_issue_row(i, None, Some(&info.source)))
                .collect(),
        ))
    }),
    ("Query", "trackerProjects", |c, _, _| {
        let (core, ws) = c.tracker()?;
        let projects = detached_core::tracker::all_projects(core, ws).map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            projects
                .into_iter()
                .map(|(info, p)| {
                    json!({
                        "key": p.key,
                        "name": p.name,
                        "tracker": info.label,
                        "_issueTypes": p.issue_types,
                        "_source": info.source,
                    })
                })
                .collect(),
        ))
    }),
    ("Query", "jiraIssue", |c, _, a| {
        let (core, ws) = c.tracker()?;
        let key = text(a, "key").unwrap_or_default();
        let source = match text(a, "tracker").map(str::trim).filter(|s| !s.is_empty()) {
            Some(sel) => Some(
                detached_core::tracker::resolve_source(core, ws, Some(sel))
                    .map_err(|e| e.to_string())?
                    .source,
            ),
            None => None,
        };
        let (info, detail) = detached_core::tracker::get_issue(core, ws, source.as_ref(), key)
            .map_err(|e| e.to_string())?;
        let transitions = match &detail.transitions_error {
            Some(err) => Err(err.as_str()),
            None => Ok(detail.transitions.as_slice()),
        };
        Ok(Out::Row(tracker_issue_row(
            &detail.issue,
            Some(transitions),
            Some(&info.source),
        )))
    }),
    ("Query", "jiraSearch", |c, _, a| {
        let (core, ws) = c.tracker()?;
        let jql = text(a, "jql").unwrap_or_default();
        let selector = text(a, "tracker");
        let limit = int(a, "limit").map_or(20, |l| l.clamp(1, 50) as u32);
        let info = match selector {
            Some(sel) => detached_core::tracker::resolve_source(core, ws, Some(sel)),
            None => detached_core::tracker::resolve_source(core, ws, Some("jira"))
                .or_else(|_| detached_core::tracker::resolve_source(core, ws, None)),
        }
        .map_err(|e| e.to_string())?;
        let provider =
            detached_core::tracker::open(core, ws, &info.source).map_err(|e| e.to_string())?;
        let page = provider
            .search(jql, None, limit)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            page.issues
                .iter()
                .map(|i| tracker_issue_row(i, None, Some(&info.source)))
                .collect(),
        ))
    }),
    ("Query", "jiraProjects", |c, _, _| {
        let (core, ws) = c.tracker()?;
        let projects = detached_core::tracker::all_projects(core, ws).map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            projects
                .into_iter()
                .map(|(info, p)| {
                    json!({
                        "key": p.key,
                        "name": p.name,
                        "tracker": info.label,
                        "_issueTypes": p.issue_types,
                        "_source": info.source,
                    })
                })
                .collect(),
        ))
    }),
    ("Query", "externalDocs", |c, _, a| {
        let Some(ws) = &c.snap.plugins_ws else {
            return Ok(Out::Rows(vec![]));
        };
        let core = c
            .snap
            .core
            .as_deref()
            .ok_or("External docs are unavailable")?;
        let query = text(a, "query").unwrap_or_default();
        let provider = text(a, "provider");
        let limit = int(a, "limit").map_or(10, |l| l.clamp(1, 50) as usize);
        let cancel = detached_core::state::Cancel::default();
        let groups =
            detached_core::ext_docs::search(core, ws.as_deref(), query, provider, limit, &cancel)
                .map_err(|e| e.to_string())?;
        let rows = groups
            .into_iter()
            .flat_map(|g| g.hits)
            .map(|h| {
                json!({
                    "provider": h.provider,
                    "providerName": h.provider_name,
                    "id": h.id,
                    "title": h.title,
                    "collection": h.collection,
                    "url": h.url,
                    "snippet": h.snippet,
                    "updated": h.updated,
                })
            })
            .collect();
        Ok(Out::Rows(rows))
    }),
    ("Query", "externalDoc", |c, _, a| {
        let Some(ws) = &c.snap.plugins_ws else {
            return Ok(Out::Value(Value::Null));
        };
        let core = c
            .snap
            .core
            .as_deref()
            .ok_or("External docs are unavailable")?;
        let provider = text(a, "provider").unwrap_or_default();
        let id = text(a, "id").unwrap_or_default();
        let cancel = detached_core::state::Cancel::default();
        let doc = detached_core::ext_docs::get(core, ws.as_deref(), provider, id, &cancel)
            .map_err(|e| e.to_string())?;
        Ok(Out::Row(json!({
            "provider": doc.provider,
            "providerName": doc.provider_name,
            "id": doc.id,
            "title": doc.title,
            "collection": doc.collection,
            "url": doc.url,
            "markdown": doc.markdown,
            "updated": doc.updated,
        })))
    }),
    ("ExternalDocHit", "provider", |_, n, _| {
        Ok(Out::Value(n.row()["provider"].clone()))
    }),
    ("ExternalDocHit", "providerName", |_, n, _| {
        Ok(Out::Value(n.row()["providerName"].clone()))
    }),
    ("ExternalDocHit", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("ExternalDocHit", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("ExternalDocHit", "collection", |_, n, _| {
        Ok(Out::Value(n.row()["collection"].clone()))
    }),
    ("ExternalDocHit", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("ExternalDocHit", "snippet", |_, n, _| {
        Ok(Out::Value(n.row()["snippet"].clone()))
    }),
    ("ExternalDocHit", "updated", |_, n, _| {
        Ok(Out::Value(n.row()["updated"].clone()))
    }),
    ("ExternalDoc", "provider", |_, n, _| {
        Ok(Out::Value(n.row()["provider"].clone()))
    }),
    ("ExternalDoc", "providerName", |_, n, _| {
        Ok(Out::Value(n.row()["providerName"].clone()))
    }),
    ("ExternalDoc", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("ExternalDoc", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("ExternalDoc", "collection", |_, n, _| {
        Ok(Out::Value(n.row()["collection"].clone()))
    }),
    ("ExternalDoc", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("ExternalDoc", "markdown", |_, n, _| {
        Ok(Out::Value(n.row()["markdown"].clone()))
    }),
    ("ExternalDoc", "updated", |_, n, _| {
        Ok(Out::Value(n.row()["updated"].clone()))
    }),
    ("TrackerIssue", "key", |_, n, _| {
        Ok(Out::Value(n.row()["key"].clone()))
    }),
    ("TrackerIssue", "summary", |_, n, _| {
        Ok(Out::Value(n.row()["summary"].clone()))
    }),
    ("TrackerIssue", "status", |_, n, _| {
        Ok(Out::Value(n.row()["status"].clone()))
    }),
    ("TrackerIssue", "statusCategory", |_, n, _| {
        Ok(Out::Value(n.row()["statusCategory"].clone()))
    }),
    ("TrackerIssue", "issueType", |_, n, _| {
        Ok(Out::Value(n.row()["issueType"].clone()))
    }),
    ("TrackerIssue", "priority", |_, n, _| {
        Ok(Out::Value(n.row()["priority"].clone()))
    }),
    ("TrackerIssue", "assignee", |_, n, _| {
        Ok(Out::Value(n.row()["assignee"].clone()))
    }),
    ("TrackerIssue", "reporter", |_, n, _| {
        Ok(Out::Value(n.row()["reporter"].clone()))
    }),
    ("TrackerIssue", "project", |_, n, _| {
        Ok(Out::Value(n.row()["project"].clone()))
    }),
    ("TrackerIssue", "description", |_, n, _| {
        Ok(Out::Value(n.row()["description"].clone()))
    }),
    ("TrackerIssue", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("TrackerIssue", "comments", |_, n, _| {
        let rows = n.row()["comments"].as_array().cloned().unwrap_or_default();
        Ok(Out::Rows(rows))
    }),
    ("TrackerIssue", "transitions", |c, n, _| {
        if let Some(err) = n.row().get("_transitionsError").and_then(Value::as_str) {
            return Err(err.to_owned());
        }
        if let Some(cached) = n.row().get("_transitions").and_then(Value::as_array) {
            return Ok(Out::Rows(cached.clone()));
        }
        let (core, ws) = c.tracker()?;
        let key = n.row()["key"].as_str().unwrap_or_default();
        let source = n.row().get("_source").and_then(|v| {
            serde_json::from_value::<detached_core::tracker::TrackerSource>(v.clone()).ok()
        });
        let transitions = detached_core::tracker::transitions(core, ws, source.as_ref(), key)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            transitions.iter().map(tracker_transition_row).collect(),
        ))
    }),
    ("TrackerComment", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("TrackerComment", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("TrackerComment", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("TrackerComment", "created", |_, n, _| {
        Ok(Out::Value(n.row()["created"].clone()))
    }),
    ("TrackerTransition", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("TrackerTransition", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("TrackerTransition", "toStatus", |_, n, _| {
        Ok(Out::Value(n.row()["toStatus"].clone()))
    }),
    ("TrackerTransition", "toCategory", |_, n, _| {
        Ok(Out::Value(n.row()["toCategory"].clone()))
    }),
    ("TrackerProject", "key", |_, n, _| {
        Ok(Out::Value(n.row()["key"].clone()))
    }),
    ("TrackerProject", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("TrackerProject", "tracker", |_, n, _| {
        Ok(Out::Value(n.row()["tracker"].clone()))
    }),
    ("TrackerProject", "issueTypes", |c, n, _| {
        if let Some(types) = n.row().get("_issueTypes").and_then(Value::as_array)
            && !types.is_empty()
        {
            return Ok(Out::Value(Value::Array(types.clone())));
        }
        let (core, ws) = c.tracker()?;
        let key = n.row()["key"].as_str().unwrap_or_default();
        let source = n.row().get("_source").and_then(|v| {
            serde_json::from_value::<detached_core::tracker::TrackerSource>(v.clone()).ok()
        });
        let types = match source {
            Some(src) => detached_core::tracker::open(core, ws, &src)
                .and_then(|p| p.issue_types(key))
                .map_err(|e| e.to_string())?,
            None => detached_core::jira::issue_types(core, None, key).map_err(|e| e.to_string())?,
        };
        val(types)
    }),
    ("Query", "usage", |c, _, a| {
        if c.snap.plugins_ws.is_none() {
            return Err("Usage is unavailable".into());
        }
        let core = c.snap.core.as_deref().ok_or("Usage is unavailable")?;
        let period_word = word(a, "period").unwrap_or("ALL");
        let group_word = word(a, "groupBy").unwrap_or("PROVIDER");
        let period = match period_word {
            "TODAY" => detached_core::usage::Period::Today,
            "DAYS_7" => detached_core::usage::Period::Days7,
            "DAYS_30" => detached_core::usage::Period::Days30,
            _ => detached_core::usage::Period::All,
        };
        let group = match group_word {
            "MODEL" => detached_core::usage::GroupBy::Model,
            "REPO" => detached_core::usage::GroupBy::Repo,
            "KIND" => detached_core::usage::GroupBy::Kind,
            "SESSION" => detached_core::usage::GroupBy::Session,
            "MISSION" => detached_core::usage::GroupBy::Mission,
            "DAY" => detached_core::usage::GroupBy::Day,
            _ => detached_core::usage::GroupBy::Provider,
        };
        let report = detached_core::usage::report(core, period).map_err(|e| e.to_string())?;
        let row = usage_report_row(period_word, group_word, group, &report);
        Ok(Out::Row(row))
    }),
    ("UsageReport", "period", |_, n, _| {
        Ok(Out::Value(n.row()["period"].clone()))
    }),
    ("UsageReport", "groupBy", |_, n, _| {
        Ok(Out::Value(n.row()["groupBy"].clone()))
    }),
    ("UsageReport", "totals", |_, n, _| {
        Ok(Out::Row(n.row()["totals"].clone()))
    }),
    ("UsageReport", "rows", |_, n, _| {
        Ok(Out::Rows(
            n.row()["rows"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("UsageTotals", "turns", |_, n, _| {
        Ok(Out::Value(n.row()["turns"].clone()))
    }),
    ("UsageTotals", "inputTokens", |_, n, _| {
        Ok(Out::Value(n.row()["inputTokens"].clone()))
    }),
    ("UsageTotals", "outputTokens", |_, n, _| {
        Ok(Out::Value(n.row()["outputTokens"].clone()))
    }),
    ("UsageTotals", "cacheReadTokens", |_, n, _| {
        Ok(Out::Value(n.row()["cacheReadTokens"].clone()))
    }),
    ("UsageTotals", "cacheWriteTokens", |_, n, _| {
        Ok(Out::Value(n.row()["cacheWriteTokens"].clone()))
    }),
    ("UsageTotals", "totalTokens", |_, n, _| {
        Ok(Out::Value(n.row()["totalTokens"].clone()))
    }),
    ("UsageTotals", "durationMs", |_, n, _| {
        Ok(Out::Value(n.row()["durationMs"].clone()))
    }),
    ("UsageTotals", "reportedCostUsd", |_, n, _| {
        Ok(Out::Value(n.row()["reportedCostUsd"].clone()))
    }),
    ("UsageTotals", "estimatedCostUsd", |_, n, _| {
        Ok(Out::Value(n.row()["estimatedCostUsd"].clone()))
    }),
    ("UsageTotals", "turnsWithoutCost", |_, n, _| {
        Ok(Out::Value(n.row()["turnsWithoutCost"].clone()))
    }),
    ("UsageTotals", "limitShare", |_, n, _| {
        Ok(Out::Rows(
            n.row()["limitShare"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        ))
    }),
    ("UsageRow", "key", |_, n, _| {
        Ok(Out::Value(n.row()["key"].clone()))
    }),
    ("UsageRow", "label", |_, n, _| {
        Ok(Out::Value(n.row()["label"].clone()))
    }),
    ("UsageRow", "provider", |_, n, _| {
        Ok(Out::Value(n.row()["provider"].clone()))
    }),
    ("UsageRow", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("UsageRow", "totals", |_, n, _| {
        Ok(Out::Row(n.row()["totals"].clone()))
    }),
    ("UsageLimitShare", "window", |_, n, _| {
        Ok(Out::Value(n.row()["window"].clone()))
    }),
    ("UsageLimitShare", "percent", |_, n, _| {
        Ok(Out::Value(n.row()["percent"].clone()))
    }),
    ("Commit", "sha", |_, n, _| {
        Ok(Out::Value(n.row()["sha"].clone()))
    }),
    ("Commit", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("Commit", "subject", |_, n, _| {
        Ok(Out::Value(n.row()["subject"].clone()))
    }),
    ("Environment", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("Environment", "variables", |_, n, _| {
        Ok(Out::Rows(
            n.row()["variables"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("Variable", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("Variable", "from", |_, n, _| {
        Ok(Out::Value(n.row()["from"].clone()))
    }),
    ("FileRead", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("FileRead", "text", |_, n, _| {
        Ok(Out::Value(n.row()["text"].clone()))
    }),
    ("FileRead", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("FileRead", "source", |_, n, _| {
        Ok(Out::Value(n.row()["source"].clone()))
    }),
    ("FileRead", "revision", |_, n, _| {
        Ok(Out::Value(n.row()["revision"].clone()))
    }),
    ("Match", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("Match", "source", |_, n, _| {
        Ok(Out::Value(n.row()["source"].clone()))
    }),
    ("Match", "revision", |_, n, _| {
        Ok(Out::Value(n.row()["revision"].clone()))
    }),
    ("Match", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("Match", "line", |_, n, _| {
        Ok(Out::Value(n.row()["line"].clone()))
    }),
    ("Match", "text", |_, n, _| {
        Ok(Out::Value(n.row()["text"].clone()))
    }),
    ("WorkspaceRepo", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("WorkspaceRepo", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("AwaitingRepo", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("AwaitingRepo", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("AwaitingRepo", "state", |_, n, _| {
        Ok(Out::Value(n.row()["state"].clone()))
    }),
    ("AwaitingRepo", "error", |_, n, _| {
        Ok(Out::Value(n.row()["error"].clone()))
    }),
    ("GateLog", "text", |_, n, _| {
        Ok(Out::Value(n.row()["text"].clone()))
    }),
    ("GateLog", "nextOffset", |_, n, _| {
        Ok(Out::Value(n.row()["nextOffset"].clone()))
    }),
    ("MergeRequest", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("MergeRequest", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("MergeRequest", "description", |c, n, _| {
        c.mr_field(n.row(), "description")
    }),
    ("MergeRequest", "state", |_, n, _| {
        Ok(Out::Value(n.row()["state"].clone()))
    }),
    ("MergeRequest", "draft", |_, n, _| {
        Ok(Out::Value(n.row()["draft"].clone()))
    }),
    ("MergeRequest", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("MergeRequest", "sourceBranch", |_, n, _| {
        Ok(Out::Value(n.row()["sourceBranch"].clone()))
    }),
    ("MergeRequest", "targetBranch", |_, n, _| {
        Ok(Out::Value(n.row()["targetBranch"].clone()))
    }),
    ("MergeRequest", "mergeable", |c, n, _| {
        c.mr_field(n.row(), "mergeable")
    }),
    ("MergeRequest", "conflicts", |c, n, _| {
        c.mr_field(n.row(), "conflicts")
    }),
    ("MergeRequest", "blocking", |c, n, _| {
        c.mr_field(n.row(), "blocking")
    }),
    ("MergeRequest", "approvals", |c, n, _| {
        Ok(Out::Row(c.mr_row_full(n.row())?["approvals"].clone()))
    }),
    ("MergeRequest", "labels", |c, n, _| {
        c.mr_field(n.row(), "labels")
    }),
    ("MergeRequest", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("MergeRequest", "threads", |c, n, _| c.mr_threads(n.row())),
    ("MergeRequest", "pipelines", |c, n, _| {
        c.mr_pipelines(n.row())
    }),
    ("MergeRequest", "diff", |c, n, a| c.mr_diff(n.row(), a)),
    ("Approvals", "by", |_, n, _| {
        Ok(Out::Value(n.row()["by"].clone()))
    }),
    ("Approvals", "required", |_, n, _| {
        Ok(Out::Value(n.row()["required"].clone()))
    }),
    ("MrThread", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("MrThread", "resolved", |_, n, _| {
        Ok(Out::Value(n.row()["resolved"].clone()))
    }),
    ("MrThread", "resolvable", |_, n, _| {
        Ok(Out::Value(n.row()["resolvable"].clone()))
    }),
    ("MrThread", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("MrThread", "line", |_, n, _| {
        Ok(Out::Value(n.row()["line"].clone()))
    }),
    ("MrThread", "outdated", |_, n, _| {
        Ok(Out::Value(n.row()["outdated"].clone()))
    }),
    ("MrThread", "notes", |_, n, _| {
        Ok(Out::Rows(
            n.row()["notes"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("MrNote", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("MrNote", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("MrNote", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("MrNote", "created", |_, n, _| {
        Ok(Out::Value(n.row()["created"].clone()))
    }),
    ("MrDiff", "path", |_, n, _| {
        Ok(Out::Value(n.row()["path"].clone()))
    }),
    ("MrDiff", "text", |_, n, _| {
        Ok(Out::Value(n.row()["text"].clone()))
    }),
    ("MrDiff", "nextOffset", |_, n, _| {
        Ok(Out::Value(n.row()["nextOffset"].clone()))
    }),
    ("MrDiff", "complete", |_, n, _| {
        Ok(Out::Value(n.row()["complete"].clone()))
    }),
    ("MrDiff", "repo", |_, n, _| {
        Ok(Out::Value(n.row()["repo"].clone()))
    }),
    ("MrDiff", "base", |_, n, _| {
        Ok(Out::Value(n.row()["base"].clone()))
    }),
    ("MrDiff", "head", |_, n, _| {
        Ok(Out::Value(n.row()["head"].clone()))
    }),
    ("Issue", "number", |_, n, _| {
        Ok(Out::Value(n.row()["number"].clone()))
    }),
    ("Issue", "title", |_, n, _| {
        Ok(Out::Value(n.row()["title"].clone()))
    }),
    ("Issue", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("Issue", "state", |_, n, _| {
        Ok(Out::Value(n.row()["state"].clone()))
    }),
    ("Issue", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("Issue", "labels", |_, n, _| {
        Ok(Out::Value(n.row()["labels"].clone()))
    }),
    ("Issue", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("Issue", "comments", |_, n, _| {
        Ok(Out::Rows(
            n.row()["comments"].as_array().cloned().unwrap_or_default(),
        ))
    }),
    ("IssueComment", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("IssueComment", "author", |_, n, _| {
        Ok(Out::Value(n.row()["author"].clone()))
    }),
    ("IssueComment", "body", |_, n, _| {
        Ok(Out::Value(n.row()["body"].clone()))
    }),
    ("IssueComment", "created", |_, n, _| {
        Ok(Out::Value(n.row()["created"].clone()))
    }),
    ("Pipeline", "id", |_, n, _| {
        Ok(Out::Value(n.row()["id"].clone()))
    }),
    ("Pipeline", "status", |_, n, _| {
        Ok(Out::Value(n.row()["status"].clone()))
    }),
    ("Pipeline", "ref", |_, n, _| {
        Ok(Out::Value(n.row()["ref"].clone()))
    }),
    ("Pipeline", "sha", |_, n, _| {
        Ok(Out::Value(n.row()["sha"].clone()))
    }),
    ("Pipeline", "url", |_, n, _| {
        Ok(Out::Value(n.row()["url"].clone()))
    }),
    ("Pipeline", "created", |_, n, _| {
        Ok(Out::Value(n.row()["created"].clone()))
    }),
    ("Pipeline", "jobs", |c, n, _| c.pipeline_jobs(n.row())),
    ("Job", "id", |_, n, _| Ok(Out::Value(n.row()["id"].clone()))),
    ("Job", "name", |_, n, _| {
        Ok(Out::Value(n.row()["name"].clone()))
    }),
    ("Job", "stage", |_, n, _| {
        Ok(Out::Value(n.row()["stage"].clone()))
    }),
    ("Job", "status", |_, n, _| {
        Ok(Out::Value(n.row()["status"].clone()))
    }),
    ("Job", "duration", |_, n, _| {
        Ok(Out::Value(n.row()["duration"].clone()))
    }),
    ("Job", "log", |c, n, a| c.job_log(n.row(), a)),
];
