//! Headless contract test and fake host for `[[files]]` plugins.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::files::{
    self, ColorKind, CompleteResult, PartKind, ProblemLevel, ReadResult, RunResult, RunState,
};
use super::super::mcp::Server;
use super::super::pipe::{HostFn, RpcCall};
use super::super::rpc::Daemon;
use super::super::{FileHandler, Manifest, expand_plugin_dir, other, valid_file_name};
use super::{TestEnv, TestOptions, TestReport, test_env};
use crate::error::{Error, Result};
use crate::proc;
use crate::state::Cancel;

const RUN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct FileRunReport {
    pub mark: String,
    pub title: String,
    pub state: RunState,
    pub parts: usize,
}

#[derive(Clone, Debug)]
pub struct FileCaseReport {
    pub path: String,
    pub marks: usize,
    pub colors: usize,
    pub problems: usize,
    pub completions: usize,
    pub ran: Option<FileRunReport>,
    pub latency: Duration,
}

#[derive(Clone, Debug)]
pub struct FilesTestReport {
    pub handlers: usize,
    pub cases: Vec<FileCaseReport>,
}

struct TestHost {
    private_dir: tempfile::TempDir,
    has_private: bool,
}

impl TestHost {
    fn new(manifest: &Manifest) -> Result<Self> {
        Ok(Self {
            private_dir: tempfile::tempdir()?,
            has_private: manifest.files.iter().any(|f| f.private.is_some()),
        })
    }

    fn handle(&self, reading: bool, method: &str, params: Value) -> Result<Value> {
        match method {
            "host/environments" => Ok(json!({
                "environments": [{
                    "name": "test",
                    "values": { "HOST": "https://example.test" },
                    "secrets": ["TOKEN"],
                    "places": { "HOST": "http-client.env.json", "TOKEN": "Kept in Detached" },
                }]
            })),
            "host/send" => Err(other("A test sends nothing")),
            "host/private/list" => self.private_list(),
            "host/private/write" => self.private_write(reading, &params),
            _ => Err(other("method not found")),
        }
    }

    fn private_list(&self) -> Result<Value> {
        if !self.has_private {
            return Err(other("The plugin has no private files"));
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(self.private_dir.path())? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            entries.push((name, entry.path()));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let files: Vec<_> = entries
            .into_iter()
            .map(|(name, path)| json!({ "name": name, "path": path }))
            .collect();
        Ok(json!({ "files": files }))
    }

    fn private_write(&self, reading: bool, params: &Value) -> Result<Value> {
        if !self.has_private {
            return Err(other("The plugin has no private files"));
        }
        if reading {
            return Err(other("Only a run writes files"));
        }
        let (Some(name), Some(text)) = (params["name"].as_str(), params["text"].as_str()) else {
            return Err(other("host/private/write takes name and text"));
        };
        if !valid_file_name(name) || name == ".detached-trash" {
            return Err(other(format!("{name:?} is not a valid private file name")));
        }
        let path = self.private_dir.path().join(name);
        fs::write(&path, text)?;
        Ok(json!({ "path": path }))
    }
}

enum Target<'a> {
    Mcp(&'a Server),
    Daemon(Daemon),
}

impl Target<'_> {
    fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: &Cancel,
        host: &mut HostFn<'_>,
    ) -> Result<Value> {
        let call = RpcCall {
            alone: true,
            ..RpcCall::new(method, params, timeout, cancel)
        };
        match self {
            Self::Mcp(srv) => srv.request_with_host(call, None, Some(host)),
            Self::Daemon(daemon) => daemon.call_with(call, Some(host)),
        }
    }

    fn finish(self) -> String {
        match self {
            Self::Mcp(_) => String::new(),
            Self::Daemon(daemon) => daemon.finish(),
        }
    }
}

pub(super) fn test_files(
    dir: &Path,
    m: &Manifest,
    opts: &TestOptions,
    cancel: &Cancel,
) -> Result<TestReport> {
    let env_cfg = test_env(m, &opts.env)?;
    let timeout = opts.timeout.unwrap_or(RUN_TIMEOUT);
    let started = Instant::now();
    let (report, stderr) = check_files(dir, m, None, &env_cfg, timeout, cancel)?;
    let total_latency = started.elapsed();
    Ok(TestReport {
        plugin_id: m.id.clone(),
        prefix: m.mcp_prefix().to_owned(),
        server_name: None,
        server_version: None,
        protocol_version: None,
        init_latency: Duration::ZERO,
        op_latency: total_latency,
        total_latency,
        tools: Vec::new(),
        call: None,
        hook: None,
        tracker: None,
        files: Some(report),
        stderr,
    })
}

/// Tests every `[[files]]` handler against matching files in `examples/` (or an empty sample).
pub(super) fn check_files(
    dir: &Path,
    m: &Manifest,
    mcp_server: Option<&Server>,
    env_cfg: &TestEnv,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<(FilesTestReport, String)> {
    let path_var = env_cfg
        .vars
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.as_os_str())
        .unwrap_or_default();
    let host = TestHost::new(m)?;
    let examples = collect_examples(dir, &m.files)?;
    let mut cases = Vec::new();
    let mut stderr = String::new();
    for (handler, files) in m.files.iter().zip(examples) {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let target = if let Some(srv) = mcp_server
            && m.files_shares_mcp(handler)
        {
            Target::Mcp(srv)
        } else {
            let run = handler
                .run
                .as_ref()
                .ok_or_else(|| other("[[files]] needs run or an [mcp] server"))?;
            let spec = proc::Spec {
                program: super::runner::resolve_program(dir, m, &run[0], path_var, cancel)?,
                args: run[1..].iter().map(|a| expand_plugin_dir(a, dir)).collect(),
                cwd: dir.to_path_buf(),
                env: env_cfg.vars.clone(),
                temporary_dir: None,
            };
            Target::Daemon(Daemon::spawn(&spec, String::new(), env_cfg.redact.clone())?)
        };
        let inputs: Vec<(String, String, String)> = if files.is_empty() {
            let sample = sample_file_path(handler);
            vec![(sample.clone(), sample, String::new())]
        } else {
            files
                .into_iter()
                .map(|(display, full)| {
                    let text =
                        fs::read_to_string(&full).map_err(|e| other(format!("{display}: {e}")))?;
                    files::check_text_size(&text)?;
                    Ok((display, full.to_string_lossy().into_owned(), text))
                })
                .collect::<Result<Vec<_>>>()?
        };
        for (display, wire_path, text) in inputs {
            let case = run_case(
                &target,
                &host,
                (&display, &wire_path, &text),
                timeout,
                cancel,
            )?;
            cases.push(case);
        }
        let err_out = target.finish();
        if !err_out.trim().is_empty() {
            if !stderr.is_empty() {
                stderr.push('\n');
            }
            stderr.push_str(err_out.trim_end());
        }
    }
    Ok((
        FilesTestReport {
            handlers: m.files.len(),
            cases,
        },
        stderr,
    ))
}

fn run_case(
    target: &Target<'_>,
    host: &TestHost,
    (display, wire_path, text): (&str, &str, &str),
    timeout: Duration,
    cancel: &Cancel,
) -> Result<FileCaseReport> {
    let started = Instant::now();
    let read_params = json!({ "path": wire_path, "text": text });
    let raw_read = {
        let mut serve = |method: &str, params: Value| host.handle(true, method, params);
        target.call(
            "files/read",
            read_params.clone(),
            timeout,
            cancel,
            &mut serve,
        )?
    };
    let read =
        validate_read_result(&raw_read, text).map_err(|e| other(format!("{display}: {e}")))?;
    let first = text.split('\n').next().unwrap_or_default();
    let column = first.strip_suffix('\r').unwrap_or(first).chars().count();
    let complete_params = json!({
        "path": wire_path,
        "text": text,
        "line": 1,
        "column": column,
    });
    let raw_complete = {
        let mut serve = |method: &str, params: Value| host.handle(true, method, params);
        target.call(
            "files/complete",
            complete_params,
            timeout,
            cancel,
            &mut serve,
        )?
    };
    let complete =
        validate_complete_result(&raw_complete).map_err(|e| other(format!("{display}: {e}")))?;
    let ran = if let Some(first) = read.marks.first() {
        let mut run_params = json!({
            "path": wire_path,
            "text": text,
            "mark": first.line,
        });
        if read.environments {
            run_params["environment"] = json!("test");
        }
        let raw_run = {
            let mut serve = |method: &str, params: Value| host.handle(false, method, params);
            target.call("files/run", run_params, timeout, cancel, &mut serve)?
        };
        let run = validate_run_result(&raw_run).map_err(|e| other(format!("{display}: {e}")))?;
        let raw_again = {
            let mut serve = |method: &str, params: Value| host.handle(true, method, params);
            target.call("files/read", read_params, timeout, cancel, &mut serve)?
        };
        validate_read_result(&raw_again, text)
            .map_err(|e| other(format!("{display} (second read after run): {e}")))?;
        Some(FileRunReport {
            mark: first.title.clone(),
            title: run.title,
            state: run.state,
            parts: run.parts.len(),
        })
    } else {
        None
    };
    Ok(FileCaseReport {
        path: display.to_owned(),
        marks: read.marks.len(),
        colors: read.colors.len(),
        problems: read.problems.len(),
        completions: complete.items.len(),
        ran,
        latency: started.elapsed(),
    })
}

fn sample_file_path(h: &FileHandler) -> String {
    match h.names.first() {
        Some(name) => name.clone(),
        None => format!("sample.{}", h.extensions[0]),
    }
}

fn collect_examples(dir: &Path, handlers: &[FileHandler]) -> Result<Vec<Vec<(String, PathBuf)>>> {
    let mut by_handler = vec![Vec::new(); handlers.len()];
    let root = dir.join("examples");
    let Ok(meta) = fs::symlink_metadata(&root) else {
        return Ok(by_handler);
    };
    if !meta.is_dir() {
        return Ok(by_handler);
    }
    let mut found = Vec::new();
    walk_examples(&root, &root, &mut found)?;
    found.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel, path) in found {
        if let Some(idx) = handlers.iter().position(|h| h.matches(&path)) {
            by_handler[idx].push((rel, path));
        }
    }
    Ok(by_handler)
}

fn walk_examples(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            walk_examples(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let parts = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned());
            let display = std::iter::once("examples".to_owned())
                .chain(parts)
                .collect::<Vec<_>>()
                .join("/");
            out.push((display, path));
        }
    }
    Ok(())
}

pub(super) fn validate_read_result(value: &Value, text: &str) -> Result<ReadResult> {
    let Some(obj) = value.as_object() else {
        return Err(other("files/read response must be a JSON object"));
    };
    let lengths: Vec<usize> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).chars().count())
        .collect();
    if let Some(marks) = obj.get("marks") {
        let marks = marks
            .as_array()
            .ok_or_else(|| other("files/read: `marks` must be an array"))?;
        for (i, item) in marks.iter().enumerate() {
            let Some(m) = item.as_object() else {
                return Err(other(format!("marks[{i}] must be a JSON object")));
            };
            check_line(&format!("marks[{i}]"), m, &lengths)?;
            if !m
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                return Err(other(format!(
                    "marks[{i}].title must be a non-empty string"
                )));
            }
        }
    }
    if let Some(colors) = obj.get("colors") {
        let colors = colors
            .as_array()
            .ok_or_else(|| other("files/read: `colors` must be an array"))?;
        for (i, item) in colors.iter().enumerate() {
            validate_color(i, item, &lengths)?;
        }
    }
    if let Some(problems) = obj.get("problems") {
        let problems = problems
            .as_array()
            .ok_or_else(|| other("files/read: `problems` must be an array"))?;
        for (i, item) in problems.iter().enumerate() {
            validate_problem(i, item, &lengths)?;
        }
    }
    if let Some(envs) = obj.get("environments")
        && !envs.is_boolean()
    {
        return Err(other("files/read: `environments` must be a boolean"));
    }
    files::parse_read_result(value, text)
}

fn check_line(
    what: &str,
    obj: &serde_json::Map<String, Value>,
    lengths: &[usize],
) -> Result<(u32, usize)> {
    let Some(raw) = obj.get("line") else {
        return Err(other(format!("{what}: missing `line`")));
    };
    let Some(line) = raw.as_u64() else {
        return Err(other(format!(
            "{what}: line {raw} is not a positive integer"
        )));
    };
    let max = lengths.len();
    let outside = || {
        other(format!(
            "{what}: line {line} is outside the file (1..={max})"
        ))
    };
    let line_u32 = u32::try_from(line).map_err(|_| outside())?;
    let idx = usize::try_from(line_u32)
        .ok()
        .and_then(|n| n.checked_sub(1))
        .ok_or_else(outside)?;
    let &len = lengths.get(idx).ok_or_else(outside)?;
    Ok((line_u32, len))
}

fn validate_color(i: usize, item: &Value, lengths: &[usize]) -> Result<()> {
    let Some(c) = item.as_object() else {
        return Err(other(format!("colors[{i}] must be a JSON object")));
    };
    let (line, line_len) = check_line(&format!("colors[{i}]"), c, lengths)?;
    let start = c
        .get("start")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| other(format!("colors[{i}] on line {line}: invalid `start`")))?;
    let end = c
        .get("end")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| other(format!("colors[{i}] on line {line}: invalid `end`")))?;
    if start >= end {
        return Err(other(format!(
            "colors[{i}] on line {line}: start ({start}) must be before end ({end})"
        )));
    }
    if end > line_len {
        return Err(other(format!(
            "colors[{i}] on line {line}: end ({end}) is past the end of line {line} (length {line_len})"
        )));
    }
    let Some(kind) = c.get("kind") else {
        return Err(other(format!("colors[{i}] on line {line}: missing `kind`")));
    };
    if serde_json::from_value::<ColorKind>(kind.clone()).is_err() {
        return Err(other(format!(
            "colors[{i}] on line {line}: unknown color kind {kind}"
        )));
    }
    Ok(())
}

fn validate_problem(i: usize, item: &Value, lengths: &[usize]) -> Result<()> {
    let Some(p) = item.as_object() else {
        return Err(other(format!("problems[{i}] must be a JSON object")));
    };
    let (line, _) = check_line(&format!("problems[{i}]"), p, lengths)?;
    let Some(level) = p.get("level") else {
        return Err(other(format!(
            "problems[{i}] on line {line}: missing `level`"
        )));
    };
    if serde_json::from_value::<ProblemLevel>(level.clone()).is_err() {
        return Err(other(format!(
            "problems[{i}] on line {line}: unknown problem level {level}"
        )));
    }
    if !p.get("message").is_some_and(Value::is_string) {
        return Err(other(format!(
            "problems[{i}] on line {line}: `message` must be a string"
        )));
    }
    Ok(())
}

pub(super) fn validate_run_result(value: &Value) -> Result<RunResult> {
    let Some(obj) = value.as_object() else {
        return Err(other("files/run response must be a JSON object"));
    };
    if let Some(title) = obj.get("title")
        && !title.is_string()
    {
        return Err(other("files/run: `title` must be a string"));
    }
    if let Some(state) = obj.get("state")
        && serde_json::from_value::<RunState>(state.clone()).is_err()
    {
        return Err(other(format!(
            "files/run: unknown state {state} (expected good, warns, or bad)"
        )));
    }
    if let Some(parts) = obj.get("parts") {
        let parts = parts
            .as_array()
            .ok_or_else(|| other("files/run: `parts` must be an array"))?;
        for (i, item) in parts.iter().enumerate() {
            validate_part(i, item)?;
        }
    }
    files::parse_run_result(value)
}

fn validate_part(i: usize, item: &Value) -> Result<()> {
    let Some(p) = item.as_object() else {
        return Err(other(format!("parts[{i}] must be a JSON object")));
    };
    if let Some(title) = p.get("title")
        && !title.is_string()
    {
        return Err(other(format!("parts[{i}].title must be a string")));
    }
    let Some(raw_kind) = p.get("kind") else {
        return Err(other(format!("parts[{i}]: missing `kind`")));
    };
    let kind: PartKind = serde_json::from_value(raw_kind.clone()).map_err(|_| {
        other(format!(
            "parts[{i}]: unknown part kind {raw_kind} (expected json, text, markdown, or table)"
        ))
    })?;
    if kind == PartKind::Table {
        let Some(cols) = p.get("columns").and_then(Value::as_array) else {
            return Err(other(format!(
                "parts[{i}]: table part needs a `columns` array"
            )));
        };
        if let Some(rows) = p.get("rows") {
            let rows = rows
                .as_array()
                .ok_or_else(|| other(format!("parts[{i}]: table `rows` must be an array")))?;
            for (r, row) in rows.iter().enumerate() {
                let cells = row
                    .as_array()
                    .ok_or_else(|| other(format!("parts[{i}].rows[{r}] must be an array")))?;
                if cells.len() != cols.len() {
                    return Err(other(format!(
                        "parts[{i}].rows[{r}]: row has {} cell(s), expected {} to match columns",
                        cells.len(),
                        cols.len()
                    )));
                }
            }
        }
    } else if !p.get("text").is_some_and(Value::is_string) {
        return Err(other(format!("parts[{i}]: part needs a string `text`")));
    }
    Ok(())
}

pub(super) fn validate_complete_result(value: &Value) -> Result<CompleteResult> {
    let Some(obj) = value.as_object() else {
        return Err(other("files/complete response must be a JSON object"));
    };
    if let Some(items) = obj.get("items") {
        let items = items
            .as_array()
            .ok_or_else(|| other("files/complete: `items` must be an array"))?;
        for (i, item) in items.iter().enumerate() {
            let Some(entry) = item.as_object() else {
                return Err(other(format!("items[{i}] must be a JSON object")));
            };
            if !entry
                .get("label")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                return Err(other(format!(
                    "items[{i}].label must be a non-empty string"
                )));
            }
            if !entry.get("insert").is_some_and(Value::is_string) {
                return Err(other(format!("items[{i}].insert must be a string")));
            }
            if let Some(about) = entry.get("about")
                && !about.is_string()
                && !about.is_null()
            {
                return Err(other(format!("items[{i}].about must be a string")));
            }
        }
    }
    files::parse_complete_result(value)
}
