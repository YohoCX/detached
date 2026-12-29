use std::collections::HashMap;
use std::path::Path;

use agent_client_protocol::v1::schema::*;
use detached_core::adapters::Provider;
use detached_core::backend::{
    self, Account, Answer, Chip, ChipKind, Config, Model, Part, SlashCommand, StopReason, Tool,
    Update,
};
use detached_core::said::Rule;
use serde_json::{Value, json};

use crate::ACP_PLAN_ID;

pub(super) fn uri(path: &Path) -> String {
    let p = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    out.push_str(if p.starts_with('/') { "" } else { "/" });
    for b in p.bytes() {
        match b {
            b if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A URI's last segment, percent-decoded.
fn uri_name(uri: &str) -> String {
    let seg = uri.rsplit('/').next().unwrap_or_default().as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < seg.len() {
        let hex = seg
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match (seg[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn canonical_option(o: &SessionConfigOption) -> String {
    match o.category {
        Some(SessionConfigOptionCategory::Model) => "model".into(),
        Some(SessionConfigOptionCategory::Mode) => "mode".into(),
        Some(SessionConfigOptionCategory::ThoughtLevel) => "effort".into(),
        _ => match o.id.to_string().as_str() {
            "reasoning_effort" | "thought_level" => "effort".into(),
            id => id.into(),
        },
    }
}

/// The `model` option's choices, with their names; efforts come with the `effort` option.
pub(super) fn models(options: &[SessionConfigOption]) -> Vec<Model> {
    let model = options.iter().find(|o| canonical_option(o) == "model");
    let Some(SessionConfigKind::Select(s)) = model.map(|o| &o.kind) else {
        return vec![];
    };
    let all: Vec<&SessionConfigSelectOption> = match &s.options {
        SessionConfigSelectOptions::Ungrouped(v) => v.iter().collect(),
        SessionConfigSelectOptions::Grouped(g) => g.iter().flat_map(|g| &g.options).collect(),
        _ => vec![],
    };
    let model = |o: &&SessionConfigSelectOption| Model {
        value: o.value.to_string(),
        resolved: None,
        label: o.name.clone(),
        auto: false,
        efforts: vec![],
        images: None,
    };
    all.iter().map(model).collect()
}

pub(super) fn configs(
    provider: &Provider,
    options: Vec<SessionConfigOption>,
) -> (Vec<Config>, HashMap<String, String>) {
    let mut out = vec![];
    let mut wire_ids = HashMap::new();
    for o in options {
        let canonical = canonical_option(&o);
        let wire_id = o.id.to_string();
        let SessionConfigKind::Select(s) = o.kind else {
            continue;
        };
        wire_ids.insert(canonical.clone(), wire_id);
        let raw_values: Vec<String> = match s.options {
            SessionConfigSelectOptions::Ungrouped(v) => {
                v.into_iter().map(|o| o.value.to_string()).collect()
            }
            SessionConfigSelectOptions::Grouped(g) => (g.into_iter())
                .flat_map(|g| g.options)
                .map(|o| o.value.to_string())
                .collect(),
            _ => vec![],
        };
        let (value, values) = if canonical == "mode" {
            (
                provider.canonical_mode(&s.current_value.to_string()),
                raw_values
                    .into_iter()
                    .map(|v| provider.canonical_mode(&v))
                    .collect(),
            )
        } else {
            (s.current_value.to_string(), raw_values)
        };
        out.push(Config {
            id: canonical,
            value,
            values,
        });
    }
    (out, wire_ids)
}

pub(super) fn account(meta: Option<&Meta>) -> Option<Account> {
    let plan = meta?
        .get("antigravity")?
        .get("tier")?
        .get("name")?
        .as_str()?
        .trim();
    (!plan.is_empty()).then(|| Account {
        plan: plan.into(),
        email: None,
    })
}

pub(super) fn stop(s: agent_client_protocol::v1::schema::StopReason) -> StopReason {
    use agent_client_protocol::v1::schema::StopReason as S;
    match s {
        S::MaxTokens => StopReason::MaxTokens,
        S::MaxTurnRequests => StopReason::MaxTurnRequests,
        S::Refusal => StopReason::Refusal,
        S::Cancelled => StopReason::Cancelled,
        _ => StopReason::EndTurn,
    }
}

/// An ask's rule key and card description; an ask without raw input takes none.
pub(super) fn always_rule(t: &Tool) -> (Option<String>, Option<Rule>) {
    let Some(input) = t.input.as_ref() else {
        return (None, None);
    };
    let key = json!([t.kind, t.title, input]).to_string();
    let label = t.kind.as_deref().map_or("tool", backend::tool_label);
    let always = format!("this exact {label} call with the same input in this session");
    (Some(key), Some(Rule::Exact(always)))
}

/// A JSON enum value's name.
fn name(v: impl serde::Serialize) -> Option<String> {
    serde_json::to_value(v).ok()?.as_str().map(String::from)
}

fn tool_output(raw: Option<Value>, content: Option<&[ToolCallContent]>) -> Option<Value> {
    if let Some(raw) = raw {
        if let Some(text) = raw.as_object().and_then(|o| o.get("output")?.as_str()) {
            return Some(Value::String(text.into()));
        }
        return Some(raw);
    }
    let text: Vec<&str> = content
        .into_iter()
        .flatten()
        .filter_map(|c| match c {
            ToolCallContent::Content(c) => match &c.content {
                ContentBlock::Text(t) if !t.text.is_empty() => Some(t.text.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    (!text.is_empty()).then(|| Value::String(text.join("\n")))
}

fn tool_lines(content: Option<&[ToolCallContent]>) -> Option<(usize, usize)> {
    let mut saw = false;
    let mut totals = (0usize, 0usize);
    for c in content.into_iter().flatten() {
        if let ToolCallContent::Diff(d) = c {
            saw = true;
            totals.0 += d.new_text.lines().count();
            totals.1 += d.old_text.as_deref().map_or(0, |s| s.lines().count());
        }
    }
    saw.then_some(totals)
}

pub(super) fn tool(id: String, f: ToolCallUpdateFields) -> Tool {
    let lines = tool_lines(f.content.as_deref());
    let output = tool_output(f.raw_output, f.content.as_deref());
    Tool {
        id,
        title: f.title,
        kind: f.kind.and_then(name),
        status: f.status.and_then(name),
        input: f.raw_input,
        output,
        lines,
    }
}

fn text(c: ContentChunk) -> Option<String> {
    match c.content {
        ContentBlock::Text(t) => Some(t.text),
        _ => None,
    }
}

pub(super) fn update(provider: &Provider, u: SessionUpdate) -> Option<Update> {
    Some(match u {
        SessionUpdate::UserMessageChunk(c) => match c.content {
            ContentBlock::Text(t) if Chip::label_of(&t.text).is_some() => return None,
            ContentBlock::Text(t) => match Part::chip_of_text(&t.text) {
                Some(chip) => Update::Attached(vec![chip]),
                None => Update::User(t.text),
            },
            ContentBlock::Resource(r) => {
                let (uri, kind) = match r.resource {
                    EmbeddedResourceResource::TextResourceContents(t) => (t.uri, ChipKind::Text),
                    EmbeddedResourceResource::BlobResourceContents(b) => (b.uri, ChipKind::Link),
                    _ => return None,
                };
                let name = uri_name(&uri);
                Update::Attached(vec![Chip {
                    name,
                    kind,
                    saved: None,
                }])
            }
            ContentBlock::Image(i) => Update::Attached(vec![Chip::image(&i.mime_type)]),
            ContentBlock::ResourceLink(l) => Update::Attached(vec![Chip {
                name: l.name,
                kind: ChipKind::Link,
                saved: None,
            }]),
            _ => return None,
        },
        SessionUpdate::AgentMessageChunk(c) => Update::Text(text(c)?),
        SessionUpdate::AgentThoughtChunk(c) => Update::Thought(text(c)?),
        SessionUpdate::ToolCall(t) => {
            let lines = tool_lines(Some(&t.content));
            let output = tool_output(t.raw_output, Some(&t.content));
            Update::Tool(Box::new(Tool {
                id: t.tool_call_id.to_string(),
                title: Some(t.title),
                kind: name(t.kind),
                status: name(t.status),
                input: t.raw_input,
                output,
                lines,
            }))
        }
        SessionUpdate::ToolCallUpdate(t) => {
            let t = tool(t.tool_call_id.to_string(), t.fields);
            let empty = Tool {
                id: t.id.clone(),
                ..Tool::default()
            };
            // An update that only carried a piece of output, which `output` took.
            if t == empty {
                return None;
            }
            Update::Tool(Box::new(t))
        }
        SessionUpdate::Plan(p) => {
            if p.entries.is_empty() {
                return None;
            }
            let done = p
                .entries
                .iter()
                .filter(|e| e.status == PlanEntryStatus::Completed)
                .count();
            let total = p.entries.len();
            let status = if done == total {
                "completed"
            } else {
                "in_progress"
            };
            let lines: Vec<String> = p
                .entries
                .into_iter()
                .map(|e| {
                    let mark = match e.status {
                        PlanEntryStatus::Completed => "[x]",
                        PlanEntryStatus::InProgress => "[~]",
                        _ => "[ ]",
                    };
                    format!("{mark} {}", e.content)
                })
                .collect();
            Update::Tool(Box::new(Tool {
                id: ACP_PLAN_ID.into(),
                title: Some(format!("{done}/{total} completed")),
                kind: Some("plan".into()),
                status: Some(status.into()),
                output: Some(Value::String(lines.join("\n"))),
                ..Tool::default()
            }))
        }
        SessionUpdate::AvailableCommandsUpdate(c) => {
            let command = |c: AvailableCommand| SlashCommand {
                hint: match c.input {
                    Some(AvailableCommandInput::Unstructured(i)) => i.hint,
                    _ => String::new(),
                },
                name: c.name,
                description: c.description,
            };
            Update::Commands(c.available_commands.into_iter().map(command).collect())
        }
        SessionUpdate::UsageUpdate(u) => Update::Usage {
            used: u.used,
            size: u.size,
            cost: u.cost.map(|c| c.amount),
            parts: vec![],
        },
        SessionUpdate::ConfigOptionUpdate(c) => {
            Update::Config(configs(provider, c.config_options).0)
        }
        SessionUpdate::CurrentModeUpdate(m) => {
            Update::Mode(provider.canonical_mode(&m.current_mode_id.to_string()))
        }
        _ => return None,
    })
}

pub(super) fn tool_name(u: &SessionUpdate) -> Option<(String, String)> {
    match u {
        SessionUpdate::ToolCall(t) => Some((t.tool_call_id.to_string(), t.name.clone()?)),
        SessionUpdate::ToolCallUpdate(t) => {
            Some((t.tool_call_id.to_string(), t.fields.name.clone()?))
        }
        _ => None,
    }
}

/// A piece of a command's output: Codex sends it beside the call's update, as Zed takes it.
pub(super) fn output(u: &SessionUpdate) -> Option<(String, String)> {
    let (id, meta) = match u {
        SessionUpdate::ToolCall(t) => (&t.tool_call_id, &t.meta),
        SessionUpdate::ToolCallUpdate(t) => (&t.tool_call_id, &t.meta),
        _ => return None,
    };
    let data = meta.as_ref()?.get("terminal_output_delta")?["data"].as_str()?;
    Some((id.to_string(), data.to_string()))
}

/// The option for `answer`: `allow_once` or `reject_once`, never an `_always`.
pub(super) fn outcome(options: &[PermissionOption], answer: Answer) -> RequestPermissionOutcome {
    let kind = match answer {
        Answer::Allow | Answer::Answers(_) => PermissionOptionKind::AllowOnce,
        Answer::Reject | Answer::Refuse(_) => PermissionOptionKind::RejectOnce,
        Answer::Cancel => return RequestPermissionOutcome::Cancelled,
    };
    match options.iter().find(|o| o.kind == kind) {
        Some(o) => {
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(o.option_id.clone()))
        }
        None => RequestPermissionOutcome::Cancelled,
    }
}
