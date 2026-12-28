//! Plugins that take files (`[[files]]`): discovery, `files/read`, `files/run`, `files/complete`.

mod form;

use std::path::Path;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::mcp::{self, Service};
use super::pipe::{HostFn, RpcCall};
use super::rpc::CALL_TIMEOUT;
use super::schema::FileHandler;
use super::{Cmd, Plugin, Scope, State, list, other};
use crate::error::{Error, Result};
use crate::state::{AppState, Cancel};

pub use form::{Card, Code, Keep, Piece, Row, Step, Variable, VariableState};

pub const MAX_TEXT_BYTES: usize = 2 << 20;
pub const MAX_PARTS: usize = 16;
pub const MAX_PART_BYTES: usize = 512 << 10;
pub const MAX_RUN_BYTES: usize = 2 << 20;
pub const MAX_TABLE_ROWS: usize = 1000;
pub const MAX_TABLE_COLS: usize = 64;
pub const MAX_COMPLETIONS: usize = 200;
const MAX_COLORS: usize = 100_000;
const MAX_LINE_NOTES: usize = 5_000;
const MAX_LABEL_CHARS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taker {
    pub scope: Scope,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub line: u32,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorKind {
    Keyword,
    String,
    Number,
    Comment,
    Name,
    Variable,
    Type,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color {
    pub line: u32,
    /// In characters, as `end`.
    pub start: usize,
    pub end: usize,
    pub kind: ColorKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProblemLevel {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub line: u32,
    pub level: ProblemLevel,
    pub message: String,
    /// In characters, as `end`; without them it is about the whole line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadResult {
    #[serde(default)]
    pub marks: Vec<Mark>,
    #[serde(default)]
    pub colors: Vec<Color>,
    #[serde(default)]
    pub problems: Vec<Problem>,
    #[serde(default)]
    pub environments: bool,
    /// The file as a form; empty when the plugin gives none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<Card>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    /// The plugin is busy and this is its answer to an earlier text, or none: read again later.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub late: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    #[default]
    Good,
    Warns,
    Bad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartKind {
    Json,
    Text,
    Markdown,
    Table,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    #[serde(default)]
    pub title: String,
    pub kind: PartKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunResult {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: RunState,
    #[serde(default)]
    pub parts: Vec<Part>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Completion {
    pub label: String,
    pub insert: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompleteResult {
    #[serde(default)]
    pub items: Vec<Completion>,
}

pub struct RunInput<'a> {
    pub path: &'a Path,
    pub text: &'a str,
    /// The line of the mark.
    pub mark: u32,
    pub environment: Option<&'a str>,
}

pub struct CompleteInput<'a> {
    pub path: &'a Path,
    pub text: &'a str,
    pub line: u32,
    /// In characters.
    pub column: u32,
}

/// Active plugins (on and accepted) that take `path` by its last extension or whole file name.
pub fn takes(state: &AppState, ws: Option<&str>, path: &Path) -> Result<Vec<Taker>> {
    let mut plugins: Vec<(Plugin, Option<String>)> = list(state, ws)?
        .into_iter()
        .filter(|p| !p.shadowed && p.state == State::On)
        .filter_map(|p| {
            let handler = p.manifest.files.iter().find(|h| h.matches(path))?;
            let private = handler.private.clone();
            Some((p, private))
        })
        .collect();
    plugins.sort_by_key(|(p, _)| (p.scope == Scope::Global, p.manifest.id.clone()));
    Ok(plugins
        .into_iter()
        .map(|(p, private)| {
            let name = if p.manifest.name.is_empty() {
                p.manifest.id.clone()
            } else {
                p.manifest.name
            };
            Taker {
                scope: p.scope,
                id: p.manifest.id,
                name,
                private,
            }
        })
        .collect())
}

/// While the plugin waits for a server or the owner, answers with what it said last.
pub fn read(
    state: &AppState,
    plugin: &Plugin,
    (path, text): (&Path, &str),
    environment: Option<&str>,
    cancel: &Cancel,
    host: Option<&mut HostFn<'_>>,
) -> Result<ReadResult> {
    check_text_size(text)?;
    let (idx, handler) = handler_for(plugin, path)?;
    let files = &state.plugin_files;
    let busy = || files.is_busy(plugin);
    let late = || ReadResult {
        late: true,
        ..files.last_read(plugin, path).unwrap_or_default()
    };
    if busy() {
        return Ok(late());
    }
    let mut params = json!({
        "path": path.to_string_lossy(),
        "text": text,
    });
    if let Some(env) = environment {
        params["environment"] = json!(env);
    }
    let call = RpcCall {
        gives_way: Some(&busy),
        ..call("files/read", params, cancel)
    };
    let read = match invoke(state, plugin, (idx, handler), call, host) {
        Err(Error::Cancelled) if !cancel.load(Ordering::SeqCst) => return Ok(late()),
        read => parse_read_result(&read?, text)?,
    };
    files.remember_read(plugin, path, read.clone());
    Ok(read)
}

pub fn run(
    state: &AppState,
    plugin: &Plugin,
    input: &RunInput<'_>,
    cancel: &Cancel,
    host: Option<&mut HostFn<'_>>,
) -> Result<RunResult> {
    check_text_size(input.text)?;
    let (idx, handler) = handler_for(plugin, input.path)?;
    let mut params = json!({
        "path": input.path.to_string_lossy(),
        "text": input.text,
        "mark": input.mark,
    });
    if let Some(env) = input.environment {
        params["environment"] = json!(env);
    }
    let call = call("files/run", params, cancel);
    let val = invoke(state, plugin, (idx, handler), call, host)?;
    parse_run_result(&val)
}

pub fn complete(
    state: &AppState,
    plugin: &Plugin,
    input: &CompleteInput<'_>,
    cancel: &Cancel,
    host: Option<&mut HostFn<'_>>,
) -> Result<CompleteResult> {
    check_text_size(input.text)?;
    let (idx, handler) = handler_for(plugin, input.path)?;
    let params = json!({
        "path": input.path.to_string_lossy(),
        "text": input.text,
        "line": input.line,
        "column": input.column,
    });
    let call = call("files/complete", params, cancel);
    let val = invoke(state, plugin, (idx, handler), call, host)?;
    parse_complete_result(&val)
}

fn call<'a>(method: &'a str, params: Value, cancel: &'a Cancel) -> RpcCall<'a> {
    RpcCall {
        alone: true,
        ..RpcCall::new(method, params, CALL_TIMEOUT, cancel)
    }
}

pub fn check_text_size(text: &str) -> Result<()> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(other(format!(
            "File is larger than {} MB",
            MAX_TEXT_BYTES >> 20
        )));
    }
    Ok(())
}

fn handler_for<'a>(plugin: &'a Plugin, path: &Path) -> Result<(usize, &'a FileHandler)> {
    plugin.require_on()?;
    plugin
        .manifest
        .files
        .iter()
        .enumerate()
        .find(|(_, h)| h.matches(path))
        .ok_or_else(|| {
            other(format!(
                "{} does not take {}",
                plugin.manifest.name,
                path.display()
            ))
        })
}

fn invoke(
    state: &AppState,
    plugin: &Plugin,
    (idx, handler): (usize, &FileHandler),
    call: RpcCall<'_>,
    host: Option<&mut HostFn<'_>>,
) -> Result<Value> {
    if plugin.manifest.files_shares_mcp(handler) {
        mcp::request_with_host(state, plugin, Service::Mcp, call, host)
    } else {
        state
            .plugin_rpc
            .call_with(state, plugin, Cmd::Files(idx), call, host)
    }
}

pub(super) fn parse_read_result(value: &Value, text: &str) -> Result<ReadResult> {
    object(value, "files/read")?;
    let lengths: Vec<usize> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).chars().count())
        .collect();
    let line = |item: &Value| {
        let line: u32 = field(item, "line")?;
        let length = lengths.get(usize::try_from(line).ok()?.checked_sub(1)?)?;
        Some((line, *length))
    };
    let inside = |line: &u32| *line > 0 && (*line as usize) <= lengths.len();
    let mark = |item: &Value| {
        Some(Mark {
            line: line(item)?.0,
            title: label(item.get("title")?.as_str()?),
        })
    };
    let color = |item: &Value| {
        let (line, length) = line(item)?;
        let (start, end) = (field(item, "start")?, field(item, "end")?);
        let kind = field(item, "kind")?;
        (start < end && end <= length).then_some(Color {
            line,
            start,
            end,
            kind,
        })
    };
    let problem = |item: &Value| {
        let (line, length) = line(item)?;
        let span = field(item, "start").zip(field(item, "end"));
        let span = span.filter(|(start, end)| start < end && *end <= length);
        Some(Problem {
            line,
            level: field(item, "level")?,
            message: label(item.get("message")?.as_str()?),
            start: span.map(|span| span.0),
            end: span.map(|span| span.1),
        })
    };
    Ok(ReadResult {
        marks: items(value, "marks")
            .filter_map(mark)
            .take(MAX_LINE_NOTES)
            .collect(),
        colors: items(value, "colors")
            .filter_map(color)
            .take(MAX_COLORS)
            .collect(),
        problems: items(value, "problems")
            .filter_map(problem)
            .take(MAX_LINE_NOTES)
            .collect(),
        environments: field(value, "environments").unwrap_or(false),
        cards: items(value, "cards")
            .filter_map(|item| form::card(item, inside))
            .take(MAX_LINE_NOTES)
            .collect(),
        variables: items(value, "variables")
            .take(MAX_LINE_NOTES)
            .filter_map(|item| form::variable(item, inside).transpose())
            .collect::<Result<Vec<_>>>()?,
        late: false,
    })
}

pub(super) fn parse_run_result(value: &Value) -> Result<RunResult> {
    object(value, "files/run")?;
    let mut parts = Vec::new();
    let mut truncated = None;
    let mut budget = MAX_RUN_BYTES;
    for item in items(value, "parts") {
        let Some(kind) = field(item, "kind") else {
            continue;
        };
        if parts.len() >= MAX_PARTS {
            truncated = Some(format!("Cut at {MAX_PARTS} parts"));
            break;
        }
        if budget == 0 {
            truncated = Some("Remaining parts were cut".into());
            break;
        }
        let (part, used) = parse_part(item, kind, MAX_PART_BYTES.min(budget));
        budget = budget.saturating_sub(used);
        parts.push(part);
    }
    Ok(RunResult {
        title: words(value, "title"),
        // A state this build does not know is not shown as good.
        state: value.get("state").map_or(RunState::Good, |state| {
            RunState::deserialize(state).unwrap_or(RunState::Warns)
        }),
        parts,
        truncated,
    })
}

fn parse_part(item: &Value, kind: PartKind, limit: usize) -> (Part, usize) {
    if kind == PartKind::Table {
        return parse_table_part(item, limit);
    }
    let raw = item.get("text").and_then(Value::as_str).unwrap_or_default();
    let cut = raw.floor_char_boundary(limit);
    let part = Part {
        title: words(item, "title"),
        kind,
        text: Some(printable(&raw[..cut])),
        columns: Vec::new(),
        rows: Vec::new(),
        truncated: (cut < raw.len()).then(|| format!("Cut at {} KB", limit.div_ceil(1024))),
    };
    (part, cut)
}

fn parse_table_part(item: &Value, limit: usize) -> (Part, usize) {
    let columns: Vec<String> = items(item, "columns")
        .take(MAX_TABLE_COLS)
        .map(|column| label(&cell_text(column)))
        .collect();
    let mut used: usize = columns.iter().map(String::len).sum();
    let mut truncated = (items(item, "columns").count() > MAX_TABLE_COLS)
        .then(|| format!("Cut at {MAX_TABLE_COLS} columns"));
    let mut rows = Vec::new();
    for cells in items(item, "rows").filter_map(Value::as_array) {
        let row: Vec<String> = cells.iter().take(MAX_TABLE_COLS).map(cell_text).collect();
        let bytes: usize = row.iter().map(String::len).sum();
        if rows.len() >= MAX_TABLE_ROWS || used + bytes > limit {
            truncated = Some(format!("Cut at {} rows", rows.len()));
            break;
        }
        used += bytes;
        rows.push(row);
    }
    let part = Part {
        title: words(item, "title"),
        kind: PartKind::Table,
        text: None,
        columns,
        rows,
        truncated,
    };
    (part, used)
}

pub(super) fn parse_complete_result(value: &Value) -> Result<CompleteResult> {
    object(value, "files/complete")?;
    let completion = |item: &Value| {
        Some(Completion {
            label: Some(label(item.get("label")?.as_str()?)).filter(|l| !l.trim().is_empty())?,
            insert: printable(item.get("insert")?.as_str()?),
            about: item.get("about").and_then(Value::as_str).map(label),
        })
    };
    Ok(CompleteResult {
        items: items(value, "items")
            .filter_map(completion)
            .take(MAX_COMPLETIONS)
            .collect(),
    })
}

fn object(value: &Value, method: &str) -> Result<()> {
    if value.is_object() {
        return Ok(());
    }
    Err(other(format!("{method} response must be a JSON object")))
}

fn items<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn field<'a, T: Deserialize<'a>>(item: &'a Value, key: &str) -> Option<T> {
    T::deserialize(item.get(key)?).ok()
}

fn words(item: &Value, key: &str) -> String {
    label(item.get(key).and_then(Value::as_str).unwrap_or_default())
}

/// One line for the screen.
fn label(text: &str) -> String {
    let chars = text.chars().take(MAX_LABEL_CHARS);
    chars
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

fn cell_text(cell: &Value) -> String {
    match cell {
        Value::String(text) => text.replace(char::is_control, " "),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests;
