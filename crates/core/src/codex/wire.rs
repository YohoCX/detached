use serde_json::{Value, json};

use crate::backend::{
    self, Answer, Ask, Cause, Choice, Failure, Kind, Limit, Mode, Model, Part, Prompt, Question,
    StopReason, Tool, Turn, TurnConfig, Update,
};

pub(super) fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub(super) fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// The sandbox, its policy, when the agent asks, and who answers. A guarded chat with full rights
/// asks about each command, also from its helpers' threads, and Detached allows the ordinary ones.
pub(super) fn policy(
    mode: Mode,
    kind: Kind,
    guarded: bool,
) -> (&'static str, Value, &'static str, &'static str) {
    match (kind, mode) {
        (Kind::Verifier | Kind::Untrusted | Kind::Draft, _) => (
            "read-only",
            json!({"type": "readOnly", "networkAccess": false}),
            "never",
            "user",
        ),
        (_, Mode::Ask | Mode::Plan) => (
            "read-only",
            json!({"type": "readOnly", "networkAccess": false}),
            "on-request",
            "user",
        ),
        (_, Mode::Full) => (
            "danger-full-access",
            json!({"type": "dangerFullAccess"}),
            if guarded { "untrusted" } else { "never" },
            "user",
        ),
        (_, mode) => (
            "workspace-write",
            json!({
                "type": "workspaceWrite", "writableRoots": [], "networkAccess": false,
                "excludeTmpdirEnvVar": false, "excludeSlashTmp": false
            }),
            "on-request",
            if mode == Mode::Auto {
                "auto_review"
            } else {
                "user"
            },
        ),
    }
}

pub(super) fn model<'a>(models: &'a [Value], id: &str) -> Option<&'a Value> {
    models.iter().find(|m| m["id"] == id || m["model"] == id)
}

pub(super) fn to_model(v: &Value) -> Option<Model> {
    Some(Model {
        value: v["id"].as_str()?.into(),
        resolved: v["model"].as_str().map(String::from),
        label: v["displayName"].as_str()?.into(),
        auto: true,
        efforts: efforts(v),
        images: Some(images(v)),
    })
}

/// Whether `model` takes images; one that does not say takes them.
pub(super) fn images(model: &Value) -> bool {
    let takes = model["inputModalities"].as_array();
    takes.is_none_or(|m| m.iter().any(|v| v == "image"))
}

pub(super) fn efforts(v: &Value) -> Vec<String> {
    array(&v["supportedReasoningEfforts"])
        .iter()
        .filter_map(|e| e["reasoningEffort"].as_str().map(String::from))
        .collect()
}

pub(super) fn prompt(p: &Prompt) -> Value {
    let mut input = vec![];
    if !p.text.is_empty() {
        input.push(json!({"type": "text", "text": p.text}));
    }
    for (i, part) in p.parts.iter().enumerate() {
        input.extend(p.label(i).map(|l| json!({"type": "text", "text": l})));
        let v = match part {
            Part::Image { mime, data } => {
                let url = format!("data:{mime};base64,{}", backend::base64(data));
                json!({"type": "image", "url": url})
            }
            Part::File { .. } => json!({"type": "text", "text": part.as_text()}),
        };
        input.push(v);
    }
    Value::Array(input)
}

fn value(v: &Value, key: &str) -> Option<Value> {
    v.get(key).filter(|x| !x.is_null()).cloned()
}

fn tail_string(s: String) -> Option<Value> {
    if s.is_empty() {
        None
    } else if s.len() > backend::TOOL_OUTPUT {
        Some(Value::String(backend::output_tail(&s).into()))
    } else {
        Some(Value::String(s))
    }
}

fn output(v: &Value, key: &str) -> Option<Value> {
    match v.get(key)? {
        Value::Null => None,
        Value::String(s) => Some(Value::String(backend::output_tail(s).into())),
        other => {
            let serialized = other.to_string();
            if serialized.len() > backend::TOOL_OUTPUT {
                Some(Value::String(backend::output_tail(&serialized).into()))
            } else {
                Some(other.clone())
            }
        }
    }
}

pub(super) fn tool(v: &Value) -> Option<Tool> {
    let mut tool = Tool {
        id: v["id"].as_str()?.into(),
        status: v["status"].as_str().map(|s| match s {
            "inProgress" => "in_progress".into(),
            "declined" => "denied".into(),
            s => s.into(),
        }),
        ..Tool::default()
    };
    let (kind, title) = match v["type"].as_str()? {
        "commandExecution" => {
            tool.input = Some(json!({
                "command": v["command"],
                "cwd": v["cwd"],
                "processId": v["processId"],
            }));
            tool.output = output(v, "aggregatedOutput");
            ("execute", format!("Run {}", text(&v["command"])))
        }
        "fileChange" => {
            let changes = array(&v["changes"]);
            let paths = changes
                .iter()
                .filter_map(|c| c["path"].as_str())
                .collect::<Vec<_>>();
            let diff = changes
                .iter()
                .filter_map(|c| c["diff"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let lines = diff.lines().fold((0, 0), |(add, remove), line| {
                (
                    add + usize::from(line.starts_with('+') && !line.starts_with("+++ ")),
                    remove + usize::from(line.starts_with('-') && !line.starts_with("--- ")),
                )
            });
            tool.lines = (lines != (0, 0)).then_some(lines);
            tool.input = value(v, "changes");
            tool.output = tail_string(diff);
            ("edit", paths.join(", "))
        }
        "mcpToolCall" | "dynamicToolCall" => {
            tool.input = value(v, "arguments");
            tool.output = output(v, "error").or_else(|| {
                let items = v["result"]["content"]
                    .as_array()
                    .or_else(|| v["contentItems"].as_array())?;
                let output = items
                    .iter()
                    .filter_map(|i| i["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                tail_string(output)
            });
            ("other", text(&v["tool"]).into())
        }
        "webSearch" => ("search", text(&v["query"]).into()),
        "imageView" => ("read", text(&v["path"]).into()),
        "collabAgentToolCall" => {
            tool.input = value(v, "prompt");
            tool.output = output(v, "agentsStates");
            ("other", text(&v["tool"]).into())
        }
        _ => return None,
    };
    tool.kind = Some(kind.into());
    tool.title = Some(title);
    Some(tool)
}

pub(super) fn ask(id: &Value, method: &str, p: &Value, earlier: Option<&Tool>) -> Option<Ask> {
    let (kind, title) = match method {
        "item/commandExecution/requestApproval" => (
            "execute",
            p["command"]
                .as_str()
                .map(|s| format!("Run {s}"))
                .or_else(|| {
                    p["networkApprovalContext"]["host"]
                        .as_str()
                        .map(|s| format!("Connect to {s}"))
                })
                .or_else(|| earlier.and_then(|t| t.title.clone()))
                .unwrap_or_else(|| "Run command".into()),
        ),
        "item/fileChange/requestApproval" => (
            "edit",
            earlier
                .and_then(|t| t.title.clone())
                .unwrap_or_else(|| "Edit files".into()),
        ),
        "item/permissions/requestApproval" => ("other", "Additional permissions".into()),
        "item/tool/requestUserInput" => ("other", "Codex asks".into()),
        _ => return None,
    };
    let questions = questions(p)
        .into_iter()
        .map(|(q, question)| Question {
            question,
            header: text(&q["header"]).into(),
            multi: false,
            options: array(&q["options"])
                .iter()
                .filter_map(|o| {
                    Some(Choice {
                        label: o["label"].as_str()?.into(),
                        description: text(&o["description"]).into(),
                    })
                })
                .collect(),
            kind: Default::default(),
        })
        .collect();
    let mut input = p.clone();
    if let Some(changes) = earlier
        .filter(|_| kind == "edit")
        .and_then(|t| t.input.clone())
    {
        input["changes"] = changes;
    }
    let rule = p["command"].as_str().zip(p["cwd"].as_str()).filter(|_| {
        kind == "execute"
            && p["networkApprovalContext"].is_null()
            && p["additionalPermissions"].is_null()
            && decision(p, "accept")
    });
    let tool_id = p["itemId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map_or_else(|| id.to_string(), str::to_owned);
    Some(Ask {
        tool: Tool {
            id: tool_id,
            kind: Some(kind.into()),
            title: Some(title),
            input: Some(input),
            ..Tool::default()
        },
        key: rule.map(|(command, cwd)| json!(["codex", cwd, command]).to_string()),
        always: rule.map(|(command, cwd)| format!("the command {command} in {cwd}").into()),
        options: vec![],
        questions,
        danger: None,
    })
}

fn decision(p: &Value, picked: &str) -> bool {
    p["availableDecisions"]
        .as_array()
        .is_none_or(|decisions| decisions.iter().any(|v| v == picked))
}

/// The questions by what they are answered to: one asked twice gets a number.
fn questions(p: &Value) -> Vec<(&Value, String)> {
    let mut all: Vec<(&Value, String)> = vec![];
    for q in array(&p["questions"]) {
        let (Some(words), Some(_)) = (q["question"].as_str(), q["header"].as_str()) else {
            continue;
        };
        let numbered = (2..).map(|n| format!("{words} ({n})"));
        let mut names = std::iter::once(words.to_owned()).chain(numbered);
        let name = names.find(|name| all.iter().all(|(_, other)| other != name));
        all.push((q, name.unwrap_or_default()));
    }
    all
}

pub(super) fn answer(method: &str, p: &Value, answer: Answer) -> Value {
    match method {
        "item/tool/requestUserInput" => {
            let mut answers = serde_json::Map::new();
            if let Answer::Answers(picked) = answer {
                for (q, key) in questions(p) {
                    if let Some((id, answer)) = q["id"].as_str().zip(picked.get(&key)) {
                        answers.insert(id.into(), json!({"answers": [answer]}));
                    }
                }
            }
            json!({"answers": answers})
        }
        "item/permissions/requestApproval" => {
            let permissions = match answer {
                Answer::Allow => p["permissions"].clone(),
                _ => json!({}),
            };
            json!({"permissions": permissions, "scope": "turn"})
        }
        _ => {
            let choice = match answer {
                Answer::Allow if decision(p, "accept") => "accept",
                Answer::Reject | Answer::Refuse(_) if decision(p, "decline") => "decline",
                _ => "cancel",
            };
            json!({"decision": choice})
        }
    }
}

pub(super) fn thought(v: &Value) -> String {
    [array(&v["summary"]), array(&v["content"])]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a person sent: the words, then the files by their names in the chat.
pub(super) fn message(content: &Value) -> Vec<Update> {
    let mut out = vec![];
    let mut words = vec![];
    let (mut chips, mut label) = (vec![], None);
    for input in array(content) {
        match input["type"].as_str() {
            Some("text" | "input_text") => {
                let t = text(&input["text"]);
                if let Some(name) = backend::Chip::label_of(t) {
                    label = Some(name);
                } else if let Some(chip) = Part::chip_of_text(t) {
                    chips.push(chip.named(label.take()));
                } else {
                    words.push(t);
                }
            }
            Some("image" | "localImage" | "input_image") => {
                let url = input.get("url").or(input.get("image_url"));
                let mime = url
                    .map_or("", text)
                    .strip_prefix("data:")
                    .and_then(|v| v.split(';').next())
                    .unwrap_or("image/png");
                chips.push(backend::Chip::image(mime).named(label.take()));
            }
            _ => {}
        }
    }
    if !words.is_empty() {
        out.push(Update::User(words.join("\n")));
    }
    if !chips.is_empty() {
        out.push(Update::Attached(chips));
    }
    out
}

pub(super) fn past_turn(turn: &Value) -> Vec<Update> {
    let mut out = vec![];
    for item in array(&turn["items"]) {
        match item["type"].as_str() {
            Some("userMessage") => {
                out.extend(message(&item["content"]));
            }
            Some("agentMessage" | "plan") => out.push(Update::Text(text(&item["text"]).into())),
            Some("reasoning") => out.push(Update::Thought(thought(item))),
            _ => out.extend(tool(item).map(|t| Update::Tool(Box::new(t)))),
        }
        out.push(Update::Break);
    }
    out.push(Update::PastTurn(TurnConfig::default()));
    out
}

pub(super) fn turn(
    v: &Value,
    tokens: Option<(u64, u64)>,
    cache_read: Option<u64>,
) -> std::result::Result<Turn, Failure> {
    let stop = match v["status"].as_str() {
        Some("interrupted") => StopReason::Cancelled,
        Some("completed") => StopReason::EndTurn,
        _ => {
            return Err(Failure {
                text: v["error"]["message"]
                    .as_str()
                    .unwrap_or("Codex did not finish the turn.")
                    .into(),
                cause: cause(&v["error"]),
            });
        }
    };
    Ok(Turn {
        stop,
        tokens,
        cache_read,
        cache_write: None,
    })
}

/// A failed turn's cause from `codexErrorInfo`: a name, or an object with the name as its key.
fn cause(error: &Value) -> Option<Cause> {
    let info = &error["codexErrorInfo"];
    let (kind, body) = match info.as_object().and_then(|m| m.iter().next()) {
        Some((k, v)) => (k.as_str(), v),
        None => (info.as_str().unwrap_or_default(), &Value::Null),
    };
    let status = body["httpStatusCode"].as_u64();
    let transient = |status| backend::transient(Some(status), None, "");
    match kind {
        "usageLimitExceeded" | "rateLimitExceeded" => Some(Cause::UsageLimitExceeded),
        "serverOverloaded"
        | "internalServerError"
        | "responseStreamConnectionFailed"
        | "responseStreamDisconnected" => Some(Cause::Transient),
        "httpConnectionFailed" | "responseTooManyFailedAttempts" => status
            .map_or(kind == "httpConnectionFailed", transient)
            .then_some(Cause::Transient),
        "" | "other" => {
            backend::transient(None, None, error["message"].as_str().unwrap_or_default())
                .then_some(Cause::Transient)
        }
        _ => None,
    }
}

pub(super) fn limits(v: &Value) -> Vec<Limit> {
    let read_at = crate::os::now_ms();
    let single = &v["rateLimits"];
    let snapshots: Vec<_> = v["rateLimitsByLimitId"]
        .as_object()
        .filter(|m| !m.is_empty())
        .map_or_else(
            || vec![(None, single)],
            |m| m.iter().map(|(id, v)| (Some(id.as_str()), v)).collect(),
        );
    snapshots
        .into_iter()
        .flat_map(|(id, snapshot)| {
            let id = snapshot["limitId"].as_str().or(id);
            // A limit beside the main one is named after the model it counts.
            let name = snapshot["limitName"].as_str();
            let of = name.filter(|_| id.is_some_and(|id| id != "codex"));
            let of = Vec::from_iter(of.map(str::to_ascii_lowercase));
            let name = name.or(id);
            ["primary", "secondary"].into_iter().filter_map(move |key| {
                let w = &snapshot[key];
                let mins = w["windowDurationMins"].as_u64();
                let window = match mins {
                    Some(300) => "5h".into(),
                    Some(10080) => "Week".into(),
                    Some(m) if m % 60 == 0 => format!("{}h", m / 60),
                    Some(m) => format!("{m}m"),
                    None => "Limit".into(),
                };
                let name = match name {
                    Some(name) if id.unwrap_or(name) != "codex" && window == "Week" => name.into(),
                    Some(name) if id.unwrap_or(name) != "codex" => format!("{name} {window}"),
                    _ => window,
                };
                Some(Limit {
                    name,
                    used: w["usedPercent"].as_f64()?,
                    resets: w["resetsAt"].as_u64().and_then(|s| s.checked_mul(1000)),
                    read_at,
                    of: of.clone(),
                    disabled: false,
                })
            })
        })
        .collect()
}
