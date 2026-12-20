//! The host's tools as an MCP server: `detached_read` and `detached_act`, a JSON-RPC message in and
//! its answer out, whatever carries them.

mod actions;
pub mod http;
mod schema;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use serde_json::{Value, json};

pub use actions::*;
use schema::tools;

use crate::backend::Tools;

pub const READ: &str = "detached_read";
pub const ACT: &str = "detached_act";
pub const TOOL: &str = "detached_tool";
pub const DIRECT_TOOL_BUDGET: usize = 12;
const SEARCH_LIMIT: usize = 8;

/// Whom the tools serve, which decides the actions they advertise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    Chat,
    /// A chat of a named session: it also starts workers and plan loops.
    Session,
    /// The session's own chat, which conducts its mission.
    Mission,
    /// A worker or draft chat: no `define`, `council`, `tracker`, `jira` or `forge`.
    Worker,
    /// A plan step's worker: `proc` and `report_step` alone.
    Step,
    /// A Council participant or untrusted role: reports alone.
    Participant,
}

/// A plugin MCP tool advertised through `detached-host` as `<prefix>__<tool.name>`.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginTool {
    pub plugin: String,
    pub prefix: String,
    pub exposure: crate::plugins::Exposure,
    pub tool: crate::plugins::mcp::ToolInfo,
}

/// Plugin MCP bridge for `detached-host`: lists enabled plugin tools and dispatches calls.
pub trait PluginHost: Send + Sync + 'static {
    fn list(&self) -> Vec<PluginTool>;
    fn list_cached(&self) -> Vec<PluginTool> {
        self.list()
    }
    fn call(&self, prefix: &str, tool: &str, arguments: Value) -> Result<Value, String>;
}

/// The server: `answer` takes each tool call, and its error goes back to the agent as the call's.
pub fn server(answer: impl Fn(Call) -> Result<Value, String> + Send + Sync + 'static) -> Tools {
    server_as(Role::Chat, answer)
}

pub fn server_as(
    role: Role,
    answer: impl Fn(Call) -> Result<Value, String> + Send + Sync + 'static,
) -> Tools {
    server_with(role, None, answer)
}

pub fn server_with(
    role: Role,
    plugins: Option<Arc<dyn PluginHost>>,
    answer: impl Fn(Call) -> Result<Value, String> + Send + Sync + 'static,
) -> Tools {
    let step = role == Role::Step;
    let allow_plugins = role != Role::Participant;
    Arc::new(move |m: Value| {
        let p = &m["params"];
        let result = match m["method"].as_str().unwrap_or_default() {
            "initialize" => {
                let caps = if step {
                    json!({"tools": {}})
                } else {
                    json!({"tools": {}, "prompts": {}})
                };
                json!({"protocolVersion": p["protocolVersion"],
                    "capabilities": caps,
                    "serverInfo": {"name": "detached-host", "version": env!("CARGO_PKG_VERSION")}})
            }
            "tools/list" => {
                let mut listed = tools(role);
                if allow_plugins
                    && let Some(plugins) = &plugins
                    && let Some(arr) = listed["tools"].as_array_mut()
                {
                    let (direct, brokered) = partition(plugins.list());
                    for pt in direct {
                        arr.push(direct_tool(&pt));
                    }
                    if !brokered.is_empty() {
                        arr.push(broker_tool(&brokered));
                    }
                }
                listed
            }
            "prompts/list" if !step => match prompts_list(&answer) {
                Ok(v) => v,
                Err((code, message)) => {
                    return json!({"jsonrpc": "2.0", "id": m["id"],
                        "error": {"code": code, "message": message}});
                }
            },
            "prompts/get" if !step => match prompts_get(&answer, p) {
                Ok(v) => v,
                Err((code, message)) => {
                    return json!({"jsonrpc": "2.0", "id": m["id"],
                        "error": {"code": code, "message": message}});
                }
            },
            "tools/call" => {
                let (name, args) = (p["name"].as_str().unwrap_or_default(), &p["arguments"]);
                if allow_plugins
                    && name == TOOL
                    && let Some(plugins) = &plugins
                {
                    handle_broker(plugins.as_ref(), args)
                } else if allow_plugins
                    && name != READ
                    && name != ACT
                    && let Some(plugins) = &plugins
                    && let Some((prefix, tool_name)) = name.split_once("__")
                {
                    call_plugin(plugins.as_ref(), prefix, tool_name, args)
                } else {
                    let call = match name {
                        READ if !step => args["query"]
                            .as_str()
                            .map(|q| Call::Read(q.into()))
                            .ok_or_else(|| "detached_read takes a `query` string".to_string()),
                        ACT => serde_json::from_value(args.clone())
                            .map(Call::Act)
                            .map_err(|e| format!("detached_act: {e}")),
                        _ => Err(format!("No tool {name}")),
                    };
                    let (text, error) = match call.and_then(|call| {
                        if step && !matches!(call, Call::Act(Act::Proc(_) | Act::ReportStep(_))) {
                            return Err("A plan step can only call proc or report_step.".into());
                        }
                        if matches!(role, Role::Participant | Role::Worker)
                            && matches!(
                                call,
                                Call::Act(Act::Jira(_) | Act::Tracker(_) | Act::Forge(_))
                            )
                        {
                            return Err(format!(
                                "This session cannot {}.",
                                match call {
                                    Call::Act(a) => a.name(),
                                    _ => "act",
                                }
                            ));
                        }
                        answer(call)
                    }) {
                        Ok(Value::String(s)) => (s, false),
                        Ok(v) => (v.to_string(), false),
                        Err(e) => (e, true),
                    };
                    json!({"content": [{"type": "text", "text": text}], "isError": error})
                }
            }
            _ if m.get("id").is_none() => json!({}),
            "ping" => json!({}),
            method => {
                return json!({"jsonrpc": "2.0", "id": m["id"],
                    "error": {"code": -32601, "message": format!("No method {method}")}});
            }
        };
        let id = m.get("id").cloned().unwrap_or(json!(0));
        json!({"jsonrpc": "2.0", "id": id, "result": result})
    })
}

fn skills_array(out: &Value) -> Result<Option<&[Value]>, (i32, String)> {
    if let Some(list) = out["data"]["skills"].as_array() {
        return Ok(Some(list.as_slice()));
    }
    if let Some(msg) = out["errors"][0]["message"].as_str() {
        return Err((-32603, msg.to_string()));
    }
    Ok(None)
}

fn prompts_list(answer: &impl Fn(Call) -> Result<Value, String>) -> Result<Value, (i32, String)> {
    let out =
        answer(Call::Read("{ skills { name description } }".into())).map_err(|e| (-32603, e))?;
    let prompts: Vec<Value> = skills_array(&out)?
        .unwrap_or(&[])
        .iter()
        .filter_map(|s| {
            let name = s["name"].as_str()?;
            let mut item = serde_json::Map::new();
            item.insert("name".into(), json!(name));
            if let Some(desc) = s["description"].as_str() {
                item.insert("description".into(), json!(desc));
            }
            Some(Value::Object(item))
        })
        .collect();
    Ok(json!({"prompts": prompts}))
}

fn prompts_get(
    answer: &impl Fn(Call) -> Result<Value, String>,
    params: &Value,
) -> Result<Value, (i32, String)> {
    let name = params["name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .ok_or_else(|| (-32602, "prompts/get needs a prompt `name`".to_string()))?;
    let query = format!(
        "{{ skills(name: {}) {{ name description body }} }}",
        json!(name)
    );
    let out = answer(Call::Read(query)).map_err(|e| (-32603, e))?;
    let skill = skills_array(&out)?
        .and_then(|list| list.first())
        .ok_or_else(|| (-32602, format!("No prompt {name}")))?;
    let body = skill["body"].as_str().ok_or_else(|| {
        let err = out["errors"][0]["message"]
            .as_str()
            .unwrap_or("Skill body could not be read");
        (-32603, err.to_string())
    })?;
    let mut res = serde_json::Map::new();
    if let Some(desc) = skill["description"].as_str() {
        res.insert("description".into(), json!(desc));
    }
    res.insert(
        "messages".into(),
        json!([{"role": "user", "content": {"type": "text", "text": body}}]),
    );
    Ok(Value::Object(res))
}

fn partition(tools: Vec<PluginTool>) -> (Vec<PluginTool>, Vec<PluginTool>) {
    let mut direct = Vec::new();
    let mut brokered = Vec::new();
    for pt in tools {
        if pt.exposure == crate::plugins::Exposure::Direct && direct.len() < DIRECT_TOOL_BUDGET {
            direct.push(pt);
        } else {
            brokered.push(pt);
        }
    }
    (direct, brokered)
}

fn direct_tool(pt: &PluginTool) -> Value {
    json!({
        "name": format!("{}__{}", pt.prefix, pt.tool.name),
        "description": pt.tool.description,
        "inputSchema": pt.tool.input_schema,
        "annotations": {
            "readOnlyHint": pt.tool.read_only,
            "destructiveHint": pt.tool.always_confirm,
        },
    })
}

fn broker_tool(brokered: &[PluginTool]) -> Value {
    let mut plugins: Vec<&str> = Vec::new();
    for pt in brokered {
        if !plugins.contains(&pt.plugin.as_str()) {
            plugins.push(&pt.plugin);
        }
    }
    let summary = match plugins.len() {
        ..=SEARCH_LIMIT => plugins.join(", "),
        n => format!(
            "{}, +{} more",
            plugins[..SEARCH_LIMIT].join(", "),
            n - SEARCH_LIMIT
        ),
    };
    let description = format!(
        "Search and call {} deferred plugin tool(s) ({summary}). \
         Call with {{\"op\": \"search\", \"query\": \"...\"}} (optional \"plugin\") for up to \
         {SEARCH_LIMIT} matching tool definitions with inputSchema, then \
         {{\"op\": \"call\", \"tool\": \"<prefix>__<name>\", \"arguments\": {{...}}}} to run one.",
        brokered.len()
    );
    json!({
        "name": TOOL,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": {
                "op": {"type": "string", "enum": ["search", "call"], "description": "search cached deferred tools or call one"},
                "query": {"type": "string", "description": "Keywords for op=search"},
                "plugin": {"type": "string", "description": "Optional plugin id or prefix filter for op=search"},
                "tool": {"type": "string", "description": "Full <prefix>__<name> tool name for op=call"},
                "arguments": {"type": "object", "description": "Arguments for op=call"},
            },
            "required": ["op"],
        },
    })
}

fn handle_broker(plugins: &dyn PluginHost, args: &Value) -> Value {
    match args["op"].as_str() {
        Some("search") => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            let plugin = args
                .get("plugin")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let (_, brokered) = partition(plugins.list_cached());
            let filtered: Vec<PluginTool> = brokered
                .into_iter()
                .filter(|pt| {
                    plugin.is_none_or(|f| {
                        pt.plugin.eq_ignore_ascii_case(f) || pt.prefix.eq_ignore_ascii_case(f)
                    })
                })
                .collect();
            let matched: Vec<PluginTool> = if query.is_empty() {
                filtered
            } else {
                let mut scored: Vec<(u32, PluginTool)> = filtered
                    .into_iter()
                    .filter_map(|pt| {
                        let score = search_score(&pt, query);
                        (score > 0).then_some((score, pt))
                    })
                    .collect();
                scored.sort_by_key(|a| std::cmp::Reverse(a.0));
                scored.into_iter().map(|(_, pt)| pt).collect()
            };
            let total = matched.len();
            let tools: Vec<Value> = matched
                .into_iter()
                .take(SEARCH_LIMIT)
                .map(|pt| {
                    json!({
                        "name": format!("{}__{}", pt.prefix, pt.tool.name),
                        "plugin": pt.plugin,
                        "description": pt.tool.description,
                        "inputSchema": pt.tool.input_schema,
                        "readOnly": pt.tool.read_only,
                    })
                })
                .collect();
            let text = json!({"tools": tools, "total": total}).to_string();
            json!({"content": [{"type": "text", "text": text}], "isError": false})
        }
        Some("call") => {
            let Some(full) = args.get("tool").and_then(Value::as_str) else {
                return tool_err("detached_tool call requires a `tool` string");
            };
            let Some((prefix, tool_name)) = full
                .split_once("__")
                .filter(|(p, t)| !p.is_empty() && !t.is_empty())
            else {
                return tool_err(format!("Invalid plugin tool name {full:?}"));
            };
            let call_args = match args.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => return tool_err("detached_tool call `arguments` must be an object"),
            };
            call_plugin(plugins, prefix, tool_name, &call_args)
        }
        _ => tool_err("detached_tool `op` must be \"search\" or \"call\""),
    }
}

fn search_score(pt: &PluginTool, query: &str) -> u32 {
    let q = query.to_ascii_lowercase();
    let full = format!("{}__{}", pt.prefix, pt.tool.name).to_ascii_lowercase();
    let name = pt.tool.name.to_ascii_lowercase();
    let plugin = pt.plugin.to_ascii_lowercase();
    let prefix = pt.prefix.to_ascii_lowercase();
    let desc = pt.tool.description.to_ascii_lowercase();
    let mut score = 0u32;
    if full == q || name == q {
        score += 100;
    } else if full.contains(&q) {
        score += 40;
    } else if desc.contains(&q) {
        score += 20;
    }
    for term in q
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        if name.contains(term) {
            score += 15;
        } else if prefix.contains(term) || plugin.contains(term) {
            score += 10;
        } else if desc.contains(term) {
            score += 5;
        }
    }
    score
}

fn call_plugin(plugins: &dyn PluginHost, prefix: &str, tool: &str, args: &Value) -> Value {
    let args = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    match plugins.call(prefix, tool, args) {
        Ok(raw) => raw,
        Err(e) => tool_err(e),
    }
}

fn tool_err(msg: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": msg.into()}], "isError": true})
}
