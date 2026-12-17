//! A scripted stdio MCP server for tests: one read-only tool (`read_item`) and one writing tool
//! (`write_item`). `read_item` keys: `pid`, `env`, `env:<NAME>`, `crash`, `hang`, or any text.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};

use serde_json::{Value, json};

fn main() {
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    let hang_init = cli_args.iter().any(|a| a == "--hang-init");
    let with_destructive = cli_args.iter().any(|a| a == "--with-destructive");
    let long_tool = cli_args.iter().any(|a| a == "--long-tool");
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
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fake-mcp", "version": "0.1.0"},
                }
            }),
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            "tools/list" => {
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
