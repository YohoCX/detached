//! A scripted stdio MCP server for tests: one read-only tool (`read_item`) and one writing tool
//! (`write_item`). `read_item` keys: `pid`, `env`, `env:<NAME>`, `crash`, `hang`, or any text.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

fn wait_gate(gate: &str) {
    let (_tx, rx) = mpsc::channel::<()>();
    while !Path::new(gate).exists() {
        let _ = rx.recv_timeout(Duration::from_millis(10));
    }
}

fn main() {
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    let hang_init = cli_args.iter().any(|a| a == "--hang-init");
    let reject_init = cli_args.iter().any(|a| a == "--reject-init");
    let init_gate = cli_args
        .iter()
        .find_map(|a| a.strip_prefix("--init-gate="))
        .map(str::to_owned);
    let list_gate = cli_args
        .iter()
        .find_map(|a| a.strip_prefix("--list-gate="))
        .map(str::to_owned);
    let with_destructive = cli_args.iter().any(|a| a == "--with-destructive");
    let long_tool = cli_args.iter().any(|a| a == "--long-tool");
    let docs_tag = cli_args
        .iter()
        .find_map(|a| a.strip_prefix("--docs-tag="))
        .unwrap_or_default();
    eprintln!("fake_mcp ready pid={}", std::process::id());
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut lines = stdin.lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let method = msg["method"].as_str().unwrap_or_default();
        let params = &msg["params"];
        let reply = match method {
            "initialize" if hang_init => {
                while lines.next().is_some() {}
                return;
            }
            "initialize" if reject_init => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": "initialize is not supported"},
            }),
            "initialize" => {
                if let Some(gate) = &init_gate {
                    eprintln!("fake_mcp init-waiting pid={}", std::process::id());
                    wait_gate(gate);
                }
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "fake-mcp", "version": "0.1.0"},
                    }
                })
            }
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            "tools/list" => {
                if let Some(gate) = &list_gate {
                    eprintln!("fake_mcp list-waiting pid={}", std::process::id());
                    wait_gate(gate);
                }
                let mut tools = vec![
                    json!({
                        "name": "read_item",
                        "description": "Read an item.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"key": {"type": "string"}},
                            "required": ["key"],
                        },
                        "annotations": {"readOnlyHint": true},
                    }),
                    json!({
                        "name": "write_item",
                        "description": "Write an item.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "key": {"type": "string"},
                                "value": {"type": "string"},
                            },
                            "required": ["key", "value"],
                        },
                        "annotations": {"readOnlyHint": false},
                    }),
                ];
                if with_destructive {
                    tools.push(json!({
                        "name": "delete_item",
                        "description": "Delete an item.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"key": {"type": "string"}},
                            "required": ["key"],
                        },
                        "annotations": {"readOnlyHint": false, "destructiveHint": true},
                    }));
                }
                if long_tool {
                    tools.push(json!({
                        "name": "a_tool_with_a_name_far_too_long_for_the_limit",
                        "description": "Too long.",
                        "inputSchema": {"type": "object", "properties": {}},
                        "annotations": {"readOnlyHint": true},
                    }));
                }
                json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools}})
            }
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let args = &params["arguments"];
                let result = match name {
                    "read_item" => match args["key"].as_str().unwrap_or_default() {
                        "pid" => ok_text(std::process::id().to_string()),
                        "cwd" => ok_text(
                            std::env::current_dir()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default(),
                        ),
                        "args" => ok_text(json!(cli_args).to_string()),
                        "env" => {
                            let env: BTreeMap<String, String> = std::env::vars().collect();
                            ok_text(json!(env).to_string())
                        }
                        "crash" => {
                            eprintln!("fake_mcp crashing on request");
                            std::process::exit(1);
                        }
                        "hang" => {
                            while lines.next().is_some() {}
                            return;
                        }
                        "wait_cancel" => {
                            eprintln!("fake_mcp waiting");
                            for line in lines.by_ref().flatten() {
                                if let Ok(v) = serde_json::from_str::<Value>(line.trim())
                                    && v["method"].as_str() == Some("notifications/cancelled")
                                {
                                    eprintln!("fake_mcp cancelled {}", v["params"]["requestId"]);
                                    break;
                                }
                            }
                            continue;
                        }
                        "invalid_utf8" => {
                            let _ = stdout.write_all(b"noise \xff\xfe line\n");
                            let head = format!(
                                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"bad:"
                            );
                            let _ = stdout.write_all(head.as_bytes());
                            let _ = stdout.write_all(b"\xff");
                            let _ = stdout.write_all(b"ok\"}],\"isError\":false}}\n");
                            let _ = stdout.flush();
                            continue;
                        }
                        "oversized" => {
                            let chunk = vec![b'a'; 64 * 1024];
                            for _ in 0..130 {
                                if stdout.write_all(&chunk).is_err() {
                                    break;
                                }
                            }
                            let _ = stdout.write_all(b"\n");
                            let _ = stdout.flush();
                            continue;
                        }
                        k if k.starts_with("stderr_env:") => {
                            let val = std::env::var(&k[11..]).unwrap_or_default();
                            eprintln!("leaked: {val}");
                            ok_text("logged".into())
                        }
                        k if k.starts_with("env:") => {
                            let val = std::env::var(&k[4..]).unwrap_or_default();
                            ok_text(val)
                        }
                        k => ok_text(format!("read:{k}")),
                    },
                    "write_item" => {
                        let key = args["key"].as_str().unwrap_or_default();
                        let value = args["value"].as_str().unwrap_or_default();
                        ok_text(format!("wrote:{key}={value}"))
                    }
                    "delete_item" => {
                        let key = args["key"].as_str().unwrap_or_default();
                        ok_text(format!("deleted:{key}"))
                    }
                    other => json!({
                        "content": [{"type": "text", "text": format!("No tool {other}")}],
                        "isError": true,
                    }),
                };
                json!({"jsonrpc": "2.0", "id": id, "result": result})
            }
            "docs/search" => {
                let query = params["query"].as_str().unwrap_or_default();
                let limit = params["limit"].as_u64().unwrap_or(10) as usize;
                if query == "crash" {
                    eprintln!("fake_mcp docs crashing on search");
                    std::process::exit(1);
                }
                if query == "hang" {
                    while lines.next().is_some() {}
                    return;
                }
                let hits = if query == "pid" {
                    vec![json!({
                        "id": "pid",
                        "title": format!("PID {}", std::process::id()),
                        "collection": "Runtime",
                        "snippet": std::process::id().to_string(),
                        "updated": 1797400000,
                    })]
                } else if let Some(var) = query.strip_prefix("env:") {
                    let val = std::env::var(var).unwrap_or_default();
                    vec![json!({
                        "id": format!("env:{var}"),
                        "title": format!("Env {var}"),
                        "snippet": val,
                    })]
                } else {
                    let q = query.to_ascii_lowercase();
                    fake_docs(docs_tag)
                        .into_iter()
                        .filter(|d| {
                            d.title.to_ascii_lowercase().contains(&q)
                                || d.snippet.to_ascii_lowercase().contains(&q)
                                || d.markdown.to_ascii_lowercase().contains(&q)
                                || d.id.to_ascii_lowercase().contains(&q)
                        })
                        .take(limit)
                        .map(|d| {
                            json!({
                                "id": d.id,
                                "title": d.title,
                                "collection": d.collection,
                                "url": d.url,
                                "snippet": d.snippet,
                                "updated": d.updated,
                            })
                        })
                        .collect()
                };
                json!({"jsonrpc": "2.0", "id": id, "result": {"hits": hits}})
            }
            "docs/get" => {
                let doc_id = params["id"].as_str().unwrap_or_default();
                if doc_id == "pid" {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "id": "pid",
                            "title": "PID",
                            "markdown": std::process::id().to_string(),
                        }
                    })
                } else if let Some(var) = doc_id.strip_prefix("env:") {
                    let val = std::env::var(var).unwrap_or_default();
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "id": doc_id,
                            "title": format!("Env {var}"),
                            "markdown": val,
                        }
                    })
                } else if let Some(d) = fake_docs(docs_tag).into_iter().find(|d| d.id == doc_id) {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "id": d.id,
                            "title": d.title,
                            "collection": d.collection,
                            "url": d.url,
                            "markdown": d.markdown,
                            "updated": d.updated,
                        }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {"code": -32004, "message": format!("Document {doc_id} not found")},
                    })
                }
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("No method {other}")},
            }),
        };
        if writeln!(stdout, "{reply}").is_err() || stdout.flush().is_err() {
            break;
        }
    }
}

fn ok_text(text: String) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": false})
}

struct FakeDoc {
    id: String,
    title: String,
    collection: String,
    url: String,
    snippet: String,
    markdown: String,
    updated: i64,
}

fn fake_docs(tag: &str) -> Vec<FakeDoc> {
    let prefix = if tag.is_empty() {
        String::new()
    } else {
        format!("{tag}: ")
    };
    vec![
        FakeDoc {
            id: "doc_rate_limit".into(),
            title: format!("{prefix}API Rate Limits"),
            collection: "Architecture".into(),
            url: "https://docs.example.test/doc/api-rate-limits".into(),
            snippet: "Rate limit policy for public endpoints.".into(),
            markdown: format!("# {prefix}API Rate Limits\n\nMax 100 requests per minute."),
            updated: 1_797_400_000,
        },
        FakeDoc {
            id: "doc_auth_guide".into(),
            title: format!("{prefix}Auth Token Rotation"),
            collection: "Security".into(),
            url: "https://docs.example.test/doc/auth-token-rotation".into(),
            snippet: "Rotate API keys every quarter.".into(),
            markdown: format!(
                "# {prefix}Auth Token Rotation\n\nStore keys in the encrypted vault."
            ),
            updated: 1_797_400_100,
        },
    ]
}
