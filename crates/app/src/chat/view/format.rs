mod diff;
#[cfg(test)]
mod tests;

use std::path::Path;

use detached_core::backend::{AgentChoice, Model, Tool, TurnConfig, effort_label, tool_label};
use detached_core::run_record::{Estimate, MIN_ESTIMATE_RUNS, Scope};
use detached_core::sessions::mission::Brief;
use gpui_kit::App;
use kernel::chat::Chat;
use kernel::council::launch;
use kernel::doc::Location;
use kernel::session::{Answer, State};
use serde_json::Value;

#[cfg(test)]
use diff::ask_diff;
pub(super) use diff::fold_diff;
pub(crate) use diff::{DiffLine, ask_diff_in, diff_text, render_diff};

use super::At;
use crate::util::{folder_name, span};

pub(super) fn is_streaming_thought(chat: &Chat, at: At, cx: &App) -> bool {
    let s = chat.sessions[at.0].read(cx);
    at.0 + 1 == chat.sessions.len()
        && at.1 + 1 == s.items.len()
        && at.1 >= s.history
        && s.state == State::Running
}

pub(super) fn turn_labels(
    config: &TurnConfig,
    models: &[Model],
) -> (Option<String>, Option<String>) {
    let model = config.model.as_deref().map(|m| model_label(m, models));
    let effort = config.effort.as_deref().map(effort_label);
    (model, effort)
}

pub(super) fn model_label(id: &str, models: &[Model]) -> String {
    Model::find(models, id).map_or_else(|| friendly_model_id(id), |m| m.label.clone())
}

fn friendly_model_id(id: &str) -> String {
    if id.contains('-') && !id.starts_with("claude-") {
        return id.to_string();
    }
    let (id, wide) = match id.strip_suffix("[1m]") {
        Some(id) => (id, " (1M)"),
        None => (id, ""),
    };
    let mut parts = id.trim_start_matches("claude-").split('-');
    let mut name = parts.next().unwrap_or_default().chars();
    let Some(first) = name.next() else {
        return id.to_string();
    };
    let version: Vec<_> = parts.take_while(|p| p.len() <= 2).collect();
    let mut name = first.to_uppercase().to_string() + name.as_str();
    if !version.is_empty() {
        name = format!("{name} {}", version.join("."));
    }
    name + wide
}

pub(super) fn kind(t: &Tool) -> String {
    t.kind
        .as_deref()
        .map(tool_label)
        .unwrap_or_default()
        .to_string()
}

pub(super) fn is_command_tool(t: &Tool) -> bool {
    matches!(t.kind.as_deref(), Some("Bash" | "execute"))
}

pub(super) fn title(t: &Tool) -> String {
    t.title.clone().unwrap_or_default()
}

pub(crate) fn tool_title_in(
    t: &Tool,
    checkout: Option<&str>,
    max_chars: Option<usize>,
) -> Option<String> {
    let raw = t
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(if is_command_tool(t) {
        raw.to_owned()
    } else {
        crate::util::short_text_paths(raw, checkout, max_chars)
    })
}

/// A tool call in one line, its kind and target: `Write notes.txt`.
pub(crate) fn tool_summary_in(
    t: &Tool,
    checkout: Option<&str>,
    max_chars: Option<usize>,
) -> String {
    let k = kind(t);
    let first = title(t).lines().next().unwrap_or_default().to_owned();
    let target = if is_command_tool(t) {
        first
    } else {
        let budget = max_chars.map(|m| {
            let overhead = if k.is_empty() {
                0
            } else {
                k.chars().count() + 1
            };
            m.saturating_sub(overhead).max(12)
        });
        crate::util::short_text_paths(&first, checkout, budget)
    };
    let joined = format!("{k} {target}").trim().to_string();
    match max_chars {
        Some(max) => crate::util::clip(&joined, max),
        None => joined,
    }
}

const ASK_FOLD_LINES: usize = 6;
const ASK_FOLD_CHARS: usize = 480;

/// The ask's whole input for the card, and whether it is never folded (shell commands).
pub(crate) fn ask_input(tool: &Tool) -> Option<(String, bool)> {
    let input = tool.input.as_ref().filter(|v| !v.is_null())?;
    let work = tool.kind.as_deref() == Some(kernel::session::work::KIND);
    if tool.kind.as_deref() == Some(kernel::session::plan_loop::KIND) {
        if let Some(reason) = input["resume_reason"].as_str() {
            let plan = format_field("Plan", &input["plan"]);
            return Some((format!("{plan}\n{reason}"), true));
        }
        let mut lines = ["checkout", "stage_branch", "head"]
            .map(|key| format_field(key, &input[key]))
            .to_vec();
        if let Some(budget) = input["budget"].as_u64() {
            lines.push(format!("Token budget {budget}"));
        }
        for (i, step) in input["steps"].as_array().into_iter().flatten().enumerate() {
            lines.push(format!(
                "\n{}. {}",
                i + 1,
                step["item"].as_str().unwrap_or_default()
            ));
            lines.push(format_field("Check", &step["check"]));
            if let Some(paths) = step["paths"].as_array().filter(|paths| !paths.is_empty()) {
                let paths = paths
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("Paths {paths}"));
            }
        }
        return Some((lines.join("\n"), true));
    }
    if tool.kind.as_deref() == Some(kernel::workset::assembly::KIND) {
        return Some((assembly_lines(tool).join("\n"), true));
    }
    if tool.kind.as_deref() == Some(kernel::finish::KIND)
        && let Some(lines) = input.get("actions").and_then(Value::as_array)
    {
        let text: Vec<_> = lines.iter().filter_map(Value::as_str).collect();
        return (!text.is_empty()).then(|| (text.join("\n"), true));
    }
    if tool.kind.as_deref() == Some(kernel::jira::ACT_KIND) {
        return jira_ask_input(input).map(|text| (text, true));
    }
    if work && input.get("scope").is_some() {
        let mut lines = estimate_lines(input);
        lines.extend(
            ["checkout", "brief"]
                .into_iter()
                .map(|key| format_field(key, &input[key])),
        );
        return Some((lines.join("\n"), true));
    }
    let bash = matches!(tool.kind.as_deref(), Some("Bash" | "execute"));
    if bash
        && let Some(obj) = input.as_object()
        && let Some(cmd) = obj.get("command").and_then(Value::as_str)
    {
        let mut text = cmd.to_string();
        for (k, v) in obj {
            if k != "command" {
                text.push('\n');
                text.push_str(&format_field(k, v));
            }
        }
        return (!text.is_empty()).then_some((text, true));
    }
    let text = match input {
        Value::String(s) => s.clone(),
        Value::Object(obj) if !obj.is_empty() => obj
            .iter()
            .map(|(k, v)| format_field(k, v))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => serde_json::to_string_pretty(input).unwrap_or_else(|_| input.to_string()),
    };
    let define = tool.kind.as_deref() == Some(kernel::proc::DEFINE);
    let forge = tool.kind.as_deref() == Some(kernel::forge::ACT_KIND);
    (!text.is_empty()).then_some((text, bash || work || define || forge))
}

fn jira_ask_input(input: &Value) -> Option<String> {
    let op = input["op"].as_str()?;
    let mut lines = Vec::new();
    match op {
        "transition" => {
            let key = input["key"].as_str().unwrap_or_default();
            let from = input["from"].as_str().unwrap_or_default();
            let to = input["to"].as_str().unwrap_or_default();
            lines.push(format!("Transition {key}: {from} -> {to}"));
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Summary: {summary}"));
            }
        }
        "comment" => {
            let key = input["key"].as_str().unwrap_or_default();
            lines.push(format!("Comment on {key}"));
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Summary: {summary}"));
            }
            if let Some(body) = input["body"].as_str().filter(|s| !s.is_empty()) {
                lines.push(String::new());
                lines.push(body.to_string());
            }
        }
        "assign" => {
            let key = input["key"].as_str().unwrap_or_default();
            let who = input["assignee"].as_str().unwrap_or("none");
            lines.push(if who == "me" {
                format!("Assign {key} to me")
            } else {
                format!("Unassign {key}")
            });
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Summary: {summary}"));
            }
        }
        "create" => {
            let project = input["project"].as_str().unwrap_or_default();
            let kind = input["type"].as_str().unwrap_or_default();
            lines.push(format!("Create {kind} in {project}"));
            if let Some(summary) = input["summary"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Summary: {summary}"));
            }
            if let Some(desc) = input["description"].as_str().filter(|s| !s.is_empty()) {
                lines.push(String::new());
                lines.push(desc.to_string());
            }
        }
        _ => return None,
    }
    Some(lines.join("\n"))
}

pub(super) fn thought_tail(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

pub(super) fn resolve_file(
    repos: &[String],
    default_repo: &str,
    raw: &str,
    allow_relative: bool,
) -> Option<Location> {
    let p = Path::new(raw);
    let candidate = if p.is_absolute() {
        p.to_path_buf()
    } else if !allow_relative
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    } else {
        Path::new(default_repo).join(p)
    };
    let best = repos
        .iter()
        .filter_map(|repo| {
            let rel = candidate.strip_prefix(Path::new(repo)).ok()?;
            let path = rel.to_str()?.trim_start_matches(['/', '\\']);
            (!path.is_empty()).then(|| (repo.len(), repo.clone(), path.replace('\\', "/")))
        })
        .max_by_key(|(len, ..)| *len);
    let (_, repo, path) = best?;
    Some(Location {
        repo,
        rev: None,
        path,
        line: None,
        doc: None,
    })
}

pub(super) fn assembly_lines(tool: &Tool) -> Vec<String> {
    let Some(input) = &tool.input else {
        return vec![];
    };
    let mut lines = estimate_lines(input);
    lines.extend(
        input["worktrees"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|line| line.as_str().map(str::to_string)),
    );
    lines
}

fn estimate_lines(input: &Value) -> Vec<String> {
    let Ok(scope) = serde_json::from_value::<Scope>(input["scope"].clone()) else {
        return vec![];
    };
    let count = |n, unit| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let context = if scope.fits_context {
        "fits one context"
    } else {
        "needs multiple contexts"
    };
    let mut scope_parts = vec![
        "Scope".to_string(),
        count(scope.items, "item"),
        format!("~{}", count(scope.files, "file")),
        count(scope.repos, "repo"),
    ];
    if scope.owner_decisions > 0 {
        scope_parts.push(count(scope.owner_decisions, "owner decision"));
    }
    scope_parts.push(context.into());
    let mut lines = vec![scope_parts.join(" · ")];
    if let Some(Ok(estimate)) = input
        .get("estimate")
        .map(|e| serde_json::from_value::<Estimate>(e.clone()))
    {
        match estimate {
            Estimate {
                duration_ms: Some(ms),
                samples,
                limit_share,
            } => {
                let duration = span((ms / 1000) as i64);
                let mut parts = vec![format!(
                    "Estimated agent time · {duration} · {samples} comparable runs"
                )];
                parts.extend(
                    limit_share.into_iter().map(|(window, percent)| {
                        format!("About {percent:.2}% of the {window} limit")
                    }),
                );
                lines.push(parts.join(" · "));
            }
            Estimate { samples, .. } if samples > 0 => {
                lines.push(format!(
                    "{samples} of {MIN_ESTIMATE_RUNS} comparable runs for an estimate"
                ));
            }
            _ => {}
        }
    }
    lines
}

fn format_field(k: &str, v: &Value) -> String {
    match v {
        Value::String(s) if s.contains('\n') => format!("{k}:\n{s}"),
        Value::String(s) => format!("{k}: {s}"),
        Value::Object(_) | Value::Array(_) => format!(
            "{k}: {}",
            serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
        ),
        _ => format!("{k}: {v}"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct MissionItem {
    pub(super) label: String,
    pub(super) tip: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct MissionLayout {
    pub(super) primary: Vec<(String, String)>,
    pub(super) workers: Vec<MissionItem>,
    pub(super) loops: Vec<MissionItem>,
    pub(super) secondary: Vec<(String, String)>,
}

pub(super) fn mission_layout(b: &Brief) -> MissionLayout {
    let count = |n: usize, unit| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let agent = |a: &AgentChoice| {
        [&a.provider, &a.model, &a.effort]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let workers = b
        .workers
        .iter()
        .map(|w| {
            let first = w.brief.lines().next().unwrap_or_default();
            let label = match w.repo.as_deref() {
                Some(repo) => format!("{} — {first}", folder_name(repo)),
                None => first.to_string(),
            };
            let mut details = Vec::new();
            if !w.brief.is_empty() {
                details.push(w.brief.clone());
            }
            let a = agent(&w.agent);
            if !a.is_empty() {
                details.push(format!("Agent: {a}"));
            }
            if let Some(repo) = w.repo.as_deref().filter(|r| !r.is_empty()) {
                details.push(repo.to_string());
            }
            MissionItem {
                label,
                tip: (!details.is_empty()).then(|| details.join(" · ")),
            }
        })
        .collect();
    let loops = b
        .loops
        .iter()
        .map(|p| {
            let label = format!(
                "{} · {} — {}",
                folder_name(&p.repo),
                p.branch,
                count(p.steps.len(), "step")
            );
            let mut details = vec![label.clone()];
            if let Some(budget) = p.budget {
                details.push(format!("Budget: {budget} tokens"));
            }
            let a = agent(&p.agent);
            if !a.is_empty() {
                details.push(format!("Agent: {a}"));
            }
            if p.repo != folder_name(&p.repo) {
                details.push(p.repo.clone());
            }
            MissionItem {
                label,
                tip: Some(details.join(" · ")),
            }
        })
        .collect();
    let primary = if b.goal.trim().is_empty() {
        Vec::new()
    } else {
        vec![("Goal".into(), b.goal.clone())]
    };
    let decisions = b
        .decisions
        .iter()
        .map(|d| format!("• {d}"))
        .collect::<Vec<_>>()
        .join("\n");
    let secondary = [
        ("Limits".into(), b.limits.clone()),
        ("Done when".into(), b.acceptance.clone()),
        ("Checked by".into(), b.verification.clone()),
        ("Playbook".into(), b.playbook.clone().unwrap_or_default()),
        ("Decisions".into(), decisions),
    ]
    .into_iter()
    .filter(|(_, value)| !value.trim().is_empty())
    .collect();
    MissionLayout {
        primary,
        workers,
        loops,
        secondary,
    }
}

pub(super) fn resolved_ask_summary(
    answer: Answer,
    tool: &Tool,
    tool_title: &str,
    questions: usize,
    is_mission: bool,
    resume_plan: bool,
) -> String {
    let first = tool_title
        .split_once('\n')
        .map_or(tool_title, |(line, _)| line.trim_end());
    let with_detail = |base: &str| {
        if first.is_empty() {
            base.to_string()
        } else {
            format!("{base}: {first}")
        }
    };
    let pick = |ok: &'static str, rejected: &'static str, gone: &'static str| match answer {
        Answer::Once | Answer::Always | Answer::Auto => ok,
        Answer::Rejected => rejected,
        _ => gone,
    };
    if questions > 0 {
        let unit = if questions == 1 {
            "question"
        } else {
            "questions"
        };
        return format!(
            "{} {questions} {unit}",
            pick("Answered", "Skipped", "No answer ·")
        );
    }
    if is_mission {
        return pick(
            "Approved mission scope",
            "Declined mission scope",
            "No answer · mission scope",
        )
        .into();
    }
    match tool.kind.as_deref() {
        Some(launch::KIND) => with_detail(pick(
            "Started Council",
            "Declined Council",
            "No answer · Council",
        )),
        Some(kernel::workset::assembly::KIND) => pick(
            "Assembled session",
            "Declined session assembly",
            "No answer · assemble session",
        )
        .into(),
        Some(kernel::session::work::KIND) => {
            pick("Started worker", "Declined worker", "No answer · worker").into()
        }
        Some(kernel::proc::DEFINE) => with_detail(match answer {
            Answer::Auto => "Auto-defined process",
            _ => pick(
                "Defined process",
                "Declined process",
                "No answer · define process",
            ),
        }),
        Some(kernel::finish::KIND) => pick(
            "Finished session",
            "Declined finishing session",
            "No answer · finish session",
        )
        .into(),
        Some(kernel::jira::ACT_KIND) => {
            let tracker = tool
                .input
                .as_ref()
                .and_then(|i| i["tracker"].as_str())
                .unwrap_or("Jira");
            let base = match answer {
                Answer::Once | Answer::Always | Answer::Auto => format!("Updated {tracker}"),
                Answer::Rejected => format!("Declined {tracker}"),
                _ => format!("No answer · {tracker}"),
            };
            with_detail(&base)
        }
        Some(kernel::session::plan_loop::KIND) => pick(
            if resume_plan {
                "Continued plan loop"
            } else {
                "Started plan loop"
            },
            "Declined plan loop",
            "No answer · plan loop",
        )
        .into(),
        _ => {
            let verb = match answer {
                Answer::Once => "Allowed",
                Answer::Always => "Always allowed",
                Answer::Auto => "Auto-allowed",
                Answer::Rejected => "Denied",
                _ => "No answer",
            };
            with_detail(&format!("{verb} {}", kind(tool)))
        }
    }
}

pub(super) fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map_or(String::new(), |f| f.to_uppercase().chain(chars).collect())
}

/// Folds long non-command ask inputs into a preview and expand label.
pub(super) fn fold_input(text: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > ASK_FOLD_LINES {
        let preview = lines[..ASK_FOLD_LINES].join("\n");
        let preview = match preview.char_indices().nth(ASK_FOLD_CHARS) {
            Some((cut, _)) => format!("{}…", &preview[..cut]),
            None => preview,
        };
        return Some((preview, format!("Show all {} lines", lines.len())));
    }
    if let Some((cut, _)) = text.char_indices().nth(ASK_FOLD_CHARS) {
        return Some((format!("{}…", &text[..cut]), "Show full input".into()));
    }
    None
}

/// The end of what a call printed, or why it was denied.
pub(super) fn output(t: &Tool) -> String {
    t.output_text()
}

pub(super) fn council_lines(t: &Tool, shown_repo: Option<&str>) -> Vec<String> {
    let get = |k: &str| t.input.as_ref().and_then(|i| i.get(k));
    let text = |k: &str| get(k).and_then(|v| v.as_str()).unwrap_or_default();
    let mut lines = Vec::new();
    let repo = text("repo");
    if !repo.is_empty() && shown_repo != Some(repo) {
        lines.push(format!("Repo: {repo}"));
    }
    let subject = text("subject");
    if !subject.is_empty() {
        lines.push(subject.into());
    }
    lines.extend(
        get("budget")
            .and_then(|b| b.as_u64())
            .map(|b| format!("Budget: {} tokens, then it pauses and asks", tokens(b))),
    );
    lines.extend(
        get("estimate")
            .and_then(|e| e.as_u64())
            .map(|e| format!("About {} tokens, from earlier runs", tokens(e))),
    );
    let why = text("why");
    lines.push(match get("trusted").and_then(|w| w.as_bool()) {
        Some(true) => format!("Trusted: {why}"),
        _ => format!("Untrusted: {why}. It runs sandboxed and read-only."),
    });
    let on = |k: &str| get(k).and_then(|w| w.as_bool()) == Some(true);
    if on("blocked") {
        lines.push(
            "Its agent settings are not accepted: accept them in the Council form first.".into(),
        );
    } else if on("unaccepted") {
        lines.push(
            "Its agent settings are not accepted: Claude stands in where Codex would load them."
                .into(),
        );
    }
    lines
}

pub(super) fn tokens(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        _ => format!("{:.1}k", n as f64 / 1000.),
    }
}

pub(super) fn seconds(ms: u64) -> String {
    match ms {
        0..60_000 => format!("{:.1} s", ms as f64 / 1000.),
        _ => format!("{} min {} s", ms / 60_000, ms % 60_000 / 1000),
    }
}
