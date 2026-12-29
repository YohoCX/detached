use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::wire;
use crate::backend::{History, Past, Tool, Update};
use crate::error::{Error, Result};
use crate::state::AppState;
use crate::{chat_index, jsonl, os, proc};
use serde_json::{Value, json};

pub fn home(core: &AppState) -> Option<PathBuf> {
    let env = core.env();
    let var = proc::parent(&env);
    let dir = |key: &str| var(key).filter(|p| !p.is_empty()).map(PathBuf::from);
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    dir("CODEX_HOME").or_else(|| Some(dir(home)?.join(".codex")))
}

pub(crate) fn rollouts(
    home: &Path,
    errors: &mut Vec<String>,
    include_archived: bool,
    keep: impl Fn(&str) -> bool,
) -> BTreeMap<String, PathBuf> {
    let mut all = BTreeMap::<String, PathBuf>::new();
    for name in std::iter::once("sessions").chain(include_archived.then_some("archived_sessions")) {
        let dir = home.join(name);
        match dir.metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                errors.push(format!("{} is not a directory.", dir.display()));
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                errors.push(format!("{}: {error}", dir.display()));
                continue;
            }
        }
        walk_files(&dir, errors, &mut |path| {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                return;
            };
            let name = name.strip_suffix(".zst").unwrap_or(name);
            let Some(ids) = name
                .strip_prefix("rollout-")
                .and_then(|s| s.strip_suffix(".jsonl"))
                .and_then(|s| s.get(20..))
            else {
                return;
            };
            let id = ids.split('_').next().unwrap_or_default();
            if id.len() != 36
                || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                || !keep(id)
            {
                return;
            }
            let newer = |old: &PathBuf| {
                let plain = |p: &Path| p.extension().is_some_and(|e| e == "jsonl");
                path.metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .cmp(&old.metadata().ok().and_then(|m| m.modified().ok()))
                    .then_with(|| plain(&path).cmp(&plain(old)))
                    .is_gt()
            };
            if all.get(id).is_none_or(newer) {
                all.insert(id.into(), path);
            }
        });
    }
    all
}

fn walk_files(dir: &Path, errors: &mut Vec<String>, visit: &mut impl FnMut(PathBuf)) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(format!("{}: {error}", dir.display()));
            return;
        }
    };
    let mut children = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => children.push(entry),
            Err(error) => errors.push(error.to_string()),
        }
    }
    children.sort_by_key(std::fs::DirEntry::file_name);
    for entry in children {
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(error) => {
                errors.push(format!("{}: {error}", entry.path().display()));
                continue;
            }
        };
        if kind.is_dir() {
            walk_files(&entry.path(), errors, visit);
        } else if kind.is_file() {
            visit(entry.path());
        }
    }
}

pub(super) fn archived(core: &AppState, id: &str) -> bool {
    let Some(home) = home(core) else {
        return false;
    };
    let mut errors = vec![];
    let found = rollouts(&home, &mut errors, true, |sid| sid == id);
    match found.get(id) {
        Some(path) => path.starts_with(home.join("archived_sessions")),
        None => errors.is_empty(),
    }
}

pub(crate) fn open(path: &Path) -> Result<Box<dyn BufRead>> {
    let file = File::open(path)?;
    if path.extension().is_some_and(|e| e == "zst") {
        let mut decoder = zstd::stream::read::Decoder::new(file)?;
        decoder.window_log_max(27)?;
        return Ok(Box::new(BufReader::new(decoder)));
    }
    Ok(Box::new(BufReader::new(file)))
}

fn real(path: &Path) -> PathBuf {
    os::real(path)
}

pub(super) fn past(
    core: &AppState,
    folders: &[String],
    known: Option<&BTreeMap<String, chat_index::Entry>>,
) -> History {
    let mut history = History::default();
    let Some(home) = home(core) else {
        return history;
    };
    if home.is_file() {
        history
            .errors
            .push(format!("{} is not a directory.", home.display()));
        return history;
    }
    let include_archived = known.is_none();
    let paths = rollouts(&home, &mut history.errors, include_archived, |id| {
        known.is_none_or(|known| known.contains_key(id))
    });
    if paths.is_empty() && !include_archived {
        return history;
    }
    let places: HashMap<_, _> = folders.iter().map(|p| (real(Path::new(p)), p)).collect();
    let mut titles = HashMap::new();
    let index = home.join("session_index.jsonl");
    match File::open(&index) {
        Ok(file) => {
            for row in jsonl::records(BufReader::new(file)) {
                match row {
                    Ok(row) => {
                        if let (Some(id), Some(title)) =
                            (row["id"].as_str(), row["thread_name"].as_str())
                            && paths.contains_key(id)
                        {
                            titles.insert(id.to_string(), title.to_string());
                        }
                    }
                    Err(error) if include_archived => {
                        history.errors.push(format!("{}: {error}", index.display()));
                    }
                    Err(_) => {}
                }
            }
        }
        Err(error) if include_archived && error.kind() != io::ErrorKind::NotFound => {
            history.errors.push(format!("{}: {error}", index.display()));
        }
        Err(_) => {}
    }
    for (id, path) in paths {
        let title = titles.remove(&id);
        match metadata(id, &path, &places, title, include_archived) {
            Ok(chat) => history.chats.extend(chat),
            Err(error) => history.errors.push(format!("{}: {error}", path.display())),
        }
    }
    history.chats.sort_by_key(|p| std::cmp::Reverse(p.modified));
    history
}

fn metadata(
    id: String,
    path: &Path,
    places: &HashMap<PathBuf, &String>,
    mut title: Option<String>,
    strict_title: bool,
) -> Result<Option<Past>> {
    let mut rows = jsonl::records(open(path)?);
    let Some(meta) = rows.next().transpose()? else {
        return Ok(None);
    };
    if meta["type"] != "session_meta" {
        return Ok(None);
    }
    let Some(cwd) = meta["payload"]["cwd"]
        .as_str()
        .and_then(|p| places.get(&real(Path::new(p))))
    else {
        return Ok(None);
    };
    if title.is_none() {
        for row in rows {
            let row = match row {
                Err(_) if !strict_title => break,
                row => row?,
            };
            if let Some(message) = user(&row) {
                let line = message.lines().map(str::trim).find(|line| !line.is_empty());
                title = line.map(|line| line.chars().take(200).collect());
                break;
            }
        }
    }
    let modified = path
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    Ok(Some(Past {
        id,
        title: title
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Untitled".into()),
        modified,
        cwd: Some((*cwd).clone()),
        tag: None,
        model: None,
        provider: String::new(),
        owned: false,
    }))
}

fn user(row: &Value) -> Option<&str> {
    (row["type"] == "event_msg" && row["payload"]["type"] == "user_message")
        .then(|| row["payload"]["message"].as_str())
        .flatten()
}

/// The message of `row`: in the parts it was `sent` in when those are its own, else its words and
/// pictures.
fn said(message: &str, row: &Value, sent: Value) -> Vec<Update> {
    let mut parts = sent.as_array().cloned().unwrap_or_default();
    // The agent puts tags of its own around a picture.
    let tag = |text: &str| text.starts_with("<image") || text == "</image>";
    parts.retain(|part| !part["text"].as_str().is_some_and(tag));
    let texts: String = parts
        .iter()
        .filter_map(|part| part["text"].as_str())
        .collect();
    if texts != message || parts.is_empty() {
        parts = vec![json!({"type": "text", "text": message})];
        parts.retain(|_| !message.is_empty());
        for key in ["images", "local_images"] {
            let images = row["payload"][key].as_array().into_iter().flatten();
            parts.extend(images.map(|url| json!({"type": "image", "url": url})));
        }
    }
    wire::message(&parts.into())
}

pub(super) fn transcript(core: &AppState, id: &str) -> Result<Vec<Update>> {
    let missing = || Error::Other("The transcript is unavailable.".into());
    let path = rollouts(&home(core).ok_or_else(missing)?, &mut vec![], true, |sid| {
        sid == id
    })
    .remove(id)
    .ok_or_else(missing)?;
    let mut out = vec![];
    let mut turns = vec![];
    // The parts of the last message, which come before the row that shows it.
    let mut sent = Value::Null;
    for row in jsonl::records(open(&path)?) {
        let row = row?;
        let p = &row["payload"];
        if let Some(message) = user(&row) {
            turns.push(out.len());
            out.extend(said(message, &row, sent.take()));
            out.push(Update::Break);
        } else if row["type"] == "event_msg" && p["type"] == "thread_rolled_back" {
            let keep = turns
                .len()
                .saturating_sub(p["num_turns"].as_u64().unwrap_or(0) as usize);
            if let Some(&at) = turns.get(keep) {
                out.truncate(at);
                turns.truncate(keep);
            }
        } else if row["type"] == "response_item" {
            match p["type"].as_str() {
                Some("message") if p["role"] == "user" => sent = p["content"].clone(),
                Some("message") if p["role"] == "assistant" => {
                    let text = p["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !text.is_empty() {
                        out.extend([Update::Text(text), Update::Break]);
                    }
                }
                Some(
                    "function_call"
                    | "custom_tool_call"
                    | "function_call_output"
                    | "custom_tool_call_output",
                ) => {
                    let Some(id) = p["call_id"].as_str() else {
                        continue;
                    };
                    let value = |key: &str| p.get(key).filter(|v| !v.is_null()).cloned();
                    out.push(Update::Tool(Box::new(Tool {
                        id: id.into(),
                        title: p["name"].as_str().map(String::from),
                        input: value("arguments").or_else(|| value("input")),
                        output: value("output"),
                        ..Tool::default()
                    })));
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_files_sorts_recurses_and_skips_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("b");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(dir.path().join("c.txt"), "c").unwrap();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        std::fs::write(sub.join("nested.txt"), "n").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("a.txt"), dir.path().join("link-file"))
                .unwrap();
            std::os::unix::fs::symlink(dir.path(), sub.join("loop")).unwrap();
        }
        let mut seen = Vec::new();
        let mut errors = Vec::new();
        walk_files(dir.path(), &mut errors, &mut |p| {
            seen.push(p.strip_prefix(dir.path()).unwrap().to_path_buf());
        });
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            seen,
            vec![
                PathBuf::from("a.txt"),
                PathBuf::from("b").join("nested.txt"),
                PathBuf::from("c.txt"),
            ]
        );
    }
}
