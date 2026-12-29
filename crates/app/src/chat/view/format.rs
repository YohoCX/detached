mod diff;
#[cfg(test)]
mod tests;

use detached_core::adapters::PROVIDERS;
use detached_core::any_path;
pub(super) use detached_core::backend::model_label;
use detached_core::backend::{Model, Tool, TurnConfig, effort_label};
use detached_core::council::seats::Choice;
use detached_core::run_record::{Estimate, Scope};
use kernel::doc::Location;
use kit::fmt::{capitalize, count, tokens};
use serde::Deserialize;
use serde_json::Value;

#[cfg(test)]
use diff::ask_diff;
pub(super) use diff::fold_diff;
pub(crate) use diff::{DiffLine, ask_diff_in, diff_text, render_diff};

use crate::util::span;

pub(super) fn turn_labels(
    config: &TurnConfig,
    models: &[Model],
) -> (Option<String>, Option<String>) {
    let model = config.model.as_deref().map(|m| model_label(m, models));
    let effort = config.effort.as_deref().map(effort_label);
    (model, effort)
}

pub(super) fn kind(t: &Tool) -> String {
    t.label().to_string()
}

pub(super) fn title(t: &Tool) -> String {
    if let Some(own) = t.own() {
        return own.what.into();
    }
    t.title.clone().unwrap_or_default()
}

pub(crate) fn tool_title_in(
    t: &Tool,
    checkout: Option<&str>,
    max_chars: Option<usize>,
) -> Option<String> {
    let raw = title(t);
    let raw = Some(raw.trim()).filter(|s| !s.is_empty())?;
    Some(if t.is_command() {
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
    let target = if t.is_command() {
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
pub(super) const COUNCIL_BLOCKED: &str =
    "Its agent settings are not accepted: accept them in the Council form first.";

/// The ask's whole input for the card, and whether it is never folded (shell commands).
pub(crate) fn ask_input(tool: &Tool) -> Option<(String, bool)> {
    let input = tool.input.as_ref().filter(|v| !v.is_null())?;
    let work = tool.kind.as_deref() == Some(kernel::session::work::KIND);
    if tool.kind.as_deref() == Some(kernel::council::launch::KIND) {
        let lines = council_lines(tool, None);
        return (!lines.is_empty()).then(|| (lines.join("\n"), true));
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
        lines.push(format_field("Folder", &input["checkout"]));
        lines.push(format!("\n{}", input["brief"].as_str().unwrap_or_default()));
        return Some((lines.join("\n"), true));
    }
    let is_cmd = tool.is_command();
    if let Some(cmd) = tool.command() {
        let mut text = cmd.command;
        // The question says it already.
        for (k, v) in cmd.extra.iter().filter(|(k, _)| *k != "description") {
            text.push('\n');
            text.push_str(&format_field(k, v));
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
    (!text.is_empty()).then_some((text, is_cmd || work || define || forge))
}

fn jira_ask_input(input: &Value) -> Option<String> {
    let op = input["op"].as_str()?;
    let mut lines = Vec::new();
    match op {
        "transition" => {
            let key = input["key"].as_str().unwrap_or_default();
            let from = input["from"].as_str().unwrap_or_default();
            let to = input["to"].as_str().unwrap_or_default();
            lines.push(format!("Move {key} from {from} to {to}"));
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

pub(super) fn resolve_file(
    repos: &[String],
    default_repo: &str,
    raw: &str,
    allow_relative: bool,
) -> Option<Location> {
    if raw.split(['/', '\\']).any(|part| part == "..") {
        return None;
    }
    let candidate = if any_path::is_absolute(raw) {
        raw.to_owned()
    } else if !allow_relative {
        return None;
    } else {
        let mut rel = raw;
        while let Some(rest) = rel.strip_prefix("./").or_else(|| rel.strip_prefix(r".\")) {
            rel = rest;
        }
        any_path::join(default_repo, rel)
    };
    let (_, repo, rel) = repos
        .iter()
        .filter_map(|repo| {
            let rel = any_path::inside_slashed(&candidate, repo)?;
            Some((repo.len(), repo, rel))
        })
        .max_by_key(|(len, ..)| *len)?;
    let parts: Vec<_> = rel.split('/').filter(|p| !matches!(*p, "" | ".")).collect();
    if parts.is_empty() {
        return None;
    }
    Some(Location {
        repo: repo.clone(),
        rev: None,
        path: parts.join("/"),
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
    let count = |n: u32, one, many| count(n as usize, one, many);
    let mut size = format!(
        "{}, about {} in {}",
        count(scope.items, "item", "items"),
        count(scope.files, "file", "files"),
        count(scope.repos, "repository", "repositories"),
    );
    if scope.owner_decisions > 0 {
        let yours = count(scope.owner_decisions, "decision", "decisions");
        size += &format!(", {yours} of yours");
    }
    if !scope.fits_context {
        size += ", too large for one go";
    }
    let mut lines = vec![size];
    let estimate = serde_json::from_value::<Estimate>(input["estimate"].clone()).ok();
    if let Some((ms, estimate)) = estimate.and_then(|e| Some((e.duration_ms?, e))) {
        let took = span((ms / 1000) as i64);
        let mut parts = vec![format!(
            "About {took}, as {} similar runs took",
            estimate.samples
        )];
        parts.extend(
            (estimate.limit_share.into_iter())
                .map(|(window, percent)| format!("about {percent:.2}% of the {window} limit")),
        );
        lines.push(parts.join(", "));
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

/// Folds long non-command ask inputs into a preview and expand label.
pub(super) fn fold_input(text: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > ASK_FOLD_LINES {
        let preview = lines[..ASK_FOLD_LINES].join("\n");
        let preview = match preview.char_indices().nth(ASK_FOLD_CHARS) {
            Some((cut, _)) => format!("{}…", &preview[..cut]),
            None => preview,
        };
        return Some((
            preview,
            format!("Show all {}", count(lines.len(), "line", "lines")),
        ));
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

/// Who takes part in a Council where the agent chose it.
fn chosen(who: &Choice) -> impl Iterator<Item = String> {
    let all = (!who.all.is_empty()).then_some(("Everyone", &who.all));
    let each = who.each.iter().map(|(name, one)| (name.as_str(), one));
    all.into_iter().chain(each).map(|(name, one)| {
        let agent = one.provider.as_ref().map(|id| {
            let known = PROVIDERS.into_iter().find(|p| p.id == id);
            known.map_or(id.clone(), |p| p.short_name.into())
        });
        let effort = one
            .effort
            .as_deref()
            .map(|e| format!("{} effort", effort_label(e)));
        let parts = [agent, one.model.clone(), effort];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        format!("{}: {}", capitalize(name), parts.join(", "))
    })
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
    let who = get("who").and_then(|who| Choice::deserialize(who).ok());
    lines.extend(who.iter().flat_map(chosen));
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
        Some(true) => format!("Agents may work here: {why}"),
        _ => format!("Agents may not work here: {why}. They read in a sandbox and change nothing."),
    });
    let on = |k: &str| get(k).and_then(|w| w.as_bool()) == Some(true);
    if on("blocked") {
        lines.push(COUNCIL_BLOCKED.into());
    } else if on("unaccepted") {
        lines.push(detached_core::council::mode::UNACCEPTED_STANDIN.into());
    }
    lines
}
