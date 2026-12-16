use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use detached_core::adapters::ANTIGRAVITY;
use detached_core::backend::{History, Past, Tool, Update};
use detached_core::error::{Error, Result};
use detached_core::state::AppState;
use detached_core::{chat_index, os, proc};
use serde_json::Value;

const MAX_RECORD: u64 = 8 * 1024 * 1024;

fn records(mut reader: impl BufRead) -> impl Iterator<Item = Result<Value>> {
    let mut line = Vec::new();
    let mut done = false;
    std::iter::from_fn(move || {
        while !done {
            line.clear();
            match reader
                .by_ref()
                .take(MAX_RECORD + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => done = true,
                Ok(n) if n as u64 > MAX_RECORD => {
                    done = true;
                    return Some(Err(Error::Other("Rollout record exceeds 8 MiB.".into())));
                }
                Ok(_) => {
                    if let Ok(row) = serde_json::from_slice(&line) {
                        return Some(Ok(row));
                    }
                }
                Err(error) => {
                    done = true;
                    return Some(Err(error.into()));
                }
            }
        }
        None
    })
}

fn real(path: &Path) -> PathBuf {
    os::canonical(path).unwrap_or_else(|_| path.into())
}

fn antigravity_home(core: &AppState) -> Option<PathBuf> {
    let env = core.env();
    let var = proc::parent(&env);
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    var(key)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .map(|p| p.join(".gemini").join("antigravity-cli"))
}

fn antigravity_log(home: &Path, id: &str) -> Option<PathBuf> {
    let logs = home.join("brain").join(id).join(".system_generated/logs");
    ["transcript_full.jsonl", "transcript.jsonl"]
        .into_iter()
        .map(|name| logs.join(name))
        .find(|p| p.is_file())
}

fn tool_kind(name: &str) -> &str {
    match name {
        "read_file" | "view_file" | "view_file_outline" | "view_code_item" => "read",
        "edit_file"
        | "write_file"
        | "write_to_file"
        | "replace_file_content"
        | "multi_replace_file_content" => "edit",
        "run_command" => "execute",
        "grep_search" | "find_by_name" | "list_dir" | "search_web" => "search",
        "read_url_content" => "fetch",
        other => other,
    }
}

fn strip_user_request(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("<USER_REQUEST>")
        && let Some((body, _)) = rest.split_once("</USER_REQUEST>")
    {
        return body.trim();
    }
    trimmed
}

pub(super) fn past(
    core: &AppState,
    folders: &[String],
    known: Option<&BTreeMap<String, chat_index::Entry>>,
) -> History {
    let mut history = History::default();
    let Some(home) = antigravity_home(core) else {
        return history;
    };
    let owned_index;
    let index = match known {
        Some(known) => known,
        None => {
            owned_index = chat_index::index(core);
            &owned_index
        }
    };
    let places: HashMap<_, _> = folders.iter().map(|p| (real(Path::new(p)), p)).collect();
    for (id, entry) in index {
        if entry.owner.as_deref() != Some(ANTIGRAVITY.id) {
            continue;
        }
        let Some(cwd) = entry
            .cwd
            .as_deref()
            .and_then(|p| places.get(&real(Path::new(p))))
        else {
            continue;
        };
        let Some(path) = antigravity_log(&home, id) else {
            continue;
        };
        let mut title = None;
        match File::open(&path) {
            Ok(reader) => {
                for row in records(BufReader::new(reader)) {
                    let Ok(row) = row else { break };
                    if row["type"] == "USER_INPUT"
                        && let Some(content) = row["content"].as_str()
                    {
                        let body = strip_user_request(content);
                        title = body
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .map(|l| l.chars().take(200).collect::<String>());
                        break;
                    }
                }
            }
            Err(error) => {
                history.errors.push(format!("{}: {error}", path.display()));
                continue;
            }
        }
        let modified = path
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        history.chats.push(Past {
            id: id.clone(),
            title: title
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Untitled".into()),
            modified,
            cwd: Some((*cwd).clone()),
            tag: None,
            model: None,
            provider: String::new(),
            owned: false,
        });
    }
    history.chats.sort_by_key(|p| std::cmp::Reverse(p.modified));
    history
}

pub(super) fn transcript(core: &AppState, id: &str) -> Result<Vec<Update>> {
    let missing = || Error::Other("The transcript is unavailable.".into());
    let home = antigravity_home(core).ok_or_else(missing)?;
    let path = antigravity_log(&home, id).ok_or_else(missing)?;
    let mut out = vec![];
    let mut seq = 0usize;
    let mut batch = None;
    for row in records(BufReader::new(File::open(&path)?)) {
        let row = row?;
        if row["type"] != "GENERIC" {
            batch = None;
        }
        match row["type"].as_str() {
            Some("USER_INPUT") => {
                if let Some(content) = row["content"].as_str() {
                    let body = strip_user_request(content);
                    if !body.is_empty() {
                        out.extend([Update::User(body.into()), Update::Break]);
                    }
                }
            }
            Some("PLANNER_RESPONSE") => {
                if let Some(thinking) = row["thinking"].as_str().filter(|s| !s.trim().is_empty()) {
                    out.extend([Update::Thought(thinking.trim().into()), Update::Break]);
                }
                if let Some(calls) = row["tool_calls"].as_array() {
                    let first = out.len();
                    for call in calls {
                        seq += 1;
                        let name = call["name"].as_str().unwrap_or("tool");
                        out.push(Update::Tool(Box::new(Tool {
                            id: format!("step-{seq}"),
                            title: Some(name.into()),
                            kind: Some(tool_kind(name).into()),
                            status: Some("completed".into()),
                            input: call.get("args").cloned(),
                            ..Tool::default()
                        })));
                    }
                    batch = row["step_index"]
                        .as_u64()
                        .map(|step| (step, first..out.len()));
                }
                if let Some(content) = row["content"].as_str().filter(|s| !s.trim().is_empty()) {
                    out.extend([Update::Text(content.into()), Update::Break]);
                }
            }
            Some("GENERIC") if row["source"] == "MODEL" => {
                // A batch's results use the steps immediately after its planner response.
                if let Some((step, calls)) = &batch
                    && let Some(offset) = row["step_index"]
                        .as_u64()
                        .and_then(|result| result.checked_sub(*step))
                        .and_then(|offset| offset.checked_sub(1))
                        .and_then(|offset| usize::try_from(offset).ok())
                    && let Some(at) = calls
                        .start
                        .checked_add(offset)
                        .filter(|at| calls.contains(at))
                    && let Update::Tool(tool) = &mut out[at]
                {
                    tool.output = row
                        .get("content")
                        .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                        .or_else(|| row.get("error"))
                        .cloned();
                    let status = match row["status"].as_str() {
                        Some("ERROR") => "failed",
                        Some("RUNNING") => "in_progress",
                        _ => "completed",
                    };
                    tool.status = Some(status.into());
                }
            }
            _ => {}
        }
    }
    Ok(out)
}
