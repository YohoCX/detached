//! Sends a request through Detached and tells the answer.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::fill::{Env, Scope, plain};
use super::parse::{Body, HttpFile, Problem, Request, parse};
use super::script::Source;
use super::server::Host;
use super::{State, Values, git_dir};

/// Detached stops a plugin whose line is over 8 MB.
const MAX_SHOWN: usize = 2 << 20;
const MAX_BODY_FILE: u64 = 4 << 20;

pub fn run(state: &mut State, host: &mut dyn Host, params: &Value) -> Result<Value, String> {
    let path = Path::new(params["path"].as_str().unwrap_or_default());
    let doc = parse(params["text"].as_str().ok_or("No text was given")?);
    let mark = params["mark"].as_u64().ok_or("No request was picked")? as usize;
    let Some(request) = doc.requests.iter().find(|r| r.lines.contains(&mark)) else {
        let problem = doc.problems.iter().find(|p| p.line == mark);
        return Err(problem.map_or_else(|| format!("Line {mark} has no request"), in_words));
    };
    let call = prepare(
        state,
        host,
        path,
        &doc,
        request,
        name_of(&params["environment"]),
    )?;
    let sent = json!({"title": "Request", "kind": "text", "text": as_sent(&call)});
    Ok(match send(state, host, path, request, call) {
        Ok(answer) => json!({
            "title": answer.title(),
            "state": answer.state(),
            "parts": [
                answer.body_part(),
                {
                    "title": "Headers",
                    "kind": "table",
                    "columns": ["Header", "Value"],
                    "rows": answer.got["headers"],
                },
                sent,
            ],
        }),
        Err(why) => json!({
            "title": "Not sent",
            "state": "bad",
            "parts": [{"title": "Body", "kind": "text", "text": why}, sent],
        }),
    })
}

pub fn name_of(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

pub fn environments(host: &mut dyn Host, path: &Path) -> Result<Vec<Env>, String> {
    let params = match path.as_os_str().is_empty() {
        true => json!({}),
        false => json!({"path": path}),
    };
    Ok(Env::list(&host.call("host/environments", params)?))
}

/// What `host/send` takes: all names are filled but those of secrets.
pub fn prepare(
    state: &State,
    host: &mut dyn Host,
    path: &Path,
    doc: &HttpFile,
    request: &Request,
    environment: Option<&str>,
) -> Result<Value, String> {
    let broken = doc
        .problems
        .iter()
        .filter(|p| p.error && request.lines.contains(&p.line));
    let broken: Vec<_> = broken.map(in_words).collect();
    if !broken.is_empty() {
        return Err(broken.join("\n"));
    }

    let mut envs = Vec::new();
    if let Some(name) = environment {
        envs = environments(host, path)?;
        envs.retain(|env| env.name == name);
        if envs.is_empty() {
            return Err(format!("There is no environment `{name}`"));
        }
    }
    let scope = Scope {
        variables: &doc.variables,
        kept: &state.kept(path),
        envs: &envs,
    };
    let mut filled = scope.request(request);
    if let (Ok(filled), Body::File(line, file)) = (&mut filled, &request.body) {
        let text = read_body(path, file).map_err(|why| format!("Line {line}: {why}"))?;
        let mut problems = Vec::new();
        filled.body = Some(scope.text(*line, &text, &mut problems));
        if !problems.is_empty() {
            return Err(unfilled(host, path, environment, &problems));
        }
    }
    let filled = filled.map_err(|problems| unfilled(host, path, environment, &problems))?;

    let mut call = json!({
        "method": request.method,
        "url": with_scheme(filled.url),
        "headers": filled.headers,
        "redirects": request.redirects,
    });
    if let Some(name) = environment {
        call["environment"] = json!(name);
    }
    if let Some(body) = filled.body {
        call["body"] = json!(body);
    }
    if let Some(timeout) = request.timeout_ms {
        call["timeout_ms"] = json!(timeout);
    }
    Ok(call)
}

fn in_words(problem: &Problem) -> String {
    format!("Line {}: {}", problem.line, problem.text)
}

fn unfilled(
    host: &mut dyn Host,
    path: &Path,
    environment: Option<&str>,
    problems: &[Problem],
) -> String {
    let mut words: Vec<_> = problems.iter().map(in_words).collect();
    if environment.is_none()
        && let Ok(envs) = environments(host, path)
        && !envs.is_empty()
    {
        let names: Vec<_> = envs.into_iter().map(|env| env.name).collect();
        words.push(format!("No environment is chosen: {}", names.join(", ")));
    }
    words.join("\n")
}

/// `localhost:8080/x` is sent by http, as JetBrains' client does.
fn with_scheme(url: String) -> String {
    let start = url.split('/').next().unwrap_or_default();
    if start.is_empty() || start.ends_with(':') || start.starts_with("{{") {
        url
    } else {
        format!("http://{url}")
    }
}

/// A body file beside the request's file, from inside its repository only.
pub fn body_path(file: &Path, body: &str) -> Result<PathBuf, String> {
    let dir = file
        .parent()
        .ok_or("A body from a file needs `path`, the repository's folder")?;
    let real = |path: &Path| {
        fs::canonicalize(path).map_err(|why| format!("`{body}` cannot be read: {why}"))
    };
    let path = real(&dir.join(body))?;
    let git = git_dir(dir);
    let root = real(git.as_deref().and_then(Path::parent).unwrap_or(dir))?;
    if !path.starts_with(root) {
        return Err(format!("`{body}` is outside the repository's folder"));
    }
    if !path.is_file() {
        return Err(format!("`{body}` is not a file"));
    }
    Ok(path)
}

fn read_body(file: &Path, body: &str) -> Result<String, String> {
    let path = body_path(file, body)?;
    let size = fs::metadata(&path).map_or(0, |m| m.len());
    if size > MAX_BODY_FILE {
        return Err(format!("`{body}` is larger than 4 MB"));
    }
    let bytes = fs::read(&path).map_err(|why| format!("`{body}` cannot be read: {why}"))?;
    String::from_utf8(bytes).map_err(|_| format!("`{body}` is not text, only text can be sent"))
}

/// The request as text, with secrets by their names.
fn as_sent(call: &Value) -> String {
    let mut text = format!("{} {}", plain(&call["method"]), plain(&call["url"]));
    for header in call["headers"].as_array().into_iter().flatten() {
        text += &format!("\n{}: {}", plain(&header[0]), plain(&header[1]));
    }
    if let Some(body) = call["body"].as_str() {
        text += "\n\n";
        text += body;
    }
    cut(&text, MAX_SHOWN)
}

pub struct Answer {
    pub got: Value,
    /// Names that `client.global.set` found nothing for.
    missed: Vec<String>,
}

pub fn send(
    state: &mut State,
    host: &mut dyn Host,
    path: &Path,
    request: &Request,
    call: Value,
) -> Result<Answer, String> {
    let mut answer = Answer {
        got: host.call("host/send", call)?,
        missed: Vec::new(),
    };
    if request.captures.is_empty() {
        return Ok(answer);
    }
    let text = answer.text();
    let json: Value = text
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let mut kept = Values::new();
    let mut missed = Vec::new();
    for (name, source) in &request.captures {
        let value = match source {
            Source::Status => Some(answer.status().to_string()),
            Source::Header(header) => answer.header(header).map(str::to_owned),
            Source::Body(at) if at.is_empty() => text.map(str::to_owned),
            Source::Body(at) => json.pointer(at).filter(|v| !v.is_null()).map(plain),
        };
        match value {
            Some(value) => drop(kept.insert(name.clone(), value)),
            None => missed.push(name.clone()),
        }
    }
    state.keep(path, kept);
    answer.missed = missed;
    Ok(answer)
}

impl Answer {
    fn status(&self) -> u64 {
        self.got["status"].as_u64().unwrap_or(0)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.got["headers"].as_array()?.iter();
        headers
            .find(|h| h[0].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))?
            .get(1)?
            .as_str()
    }

    /// `None` for bytes.
    fn text(&self) -> Option<&str> {
        let bytes = self.got["base64"].as_bool().unwrap_or(false);
        self.got["body"].as_str().filter(|_| !bytes)
    }

    fn size(&self) -> String {
        let body = self.got["body"].as_str().unwrap_or_default();
        size(match self.text() {
            Some(text) => text.len(),
            None => body.trim_end_matches('=').len() * 3 / 4,
        })
    }

    pub fn title(&self) -> String {
        let reason = self.got["reason"].as_str().unwrap_or_default();
        let status = format!("{} {reason}", self.status());
        let ms = self.got["ms"].as_u64().unwrap_or(0);
        let mut title = format!("{}, {ms} ms, {}", status.trim_end(), self.size());
        for name in &self.missed {
            title += &format!(", no value for `{name}`");
        }
        title
    }

    fn state(&self) -> &'static str {
        match self.status() {
            0 | 400.. => "bad",
            301 | 302 | 303 | 307 | 308 => "warns",
            _ if !self.missed.is_empty() => "warns",
            _ => "good",
        }
    }

    /// The body as text of at most `max` bytes, or what it is when it is bytes.
    pub fn body(&self, max: usize) -> String {
        let Some(text) = self.text() else {
            let kind = self.header("content-type").unwrap_or("bytes");
            return format!("{kind}, {}", self.size());
        };
        let mut shown = cut(text, max);
        if self.got["cut"].as_bool().unwrap_or(false) {
            shown += "\n… the rest was too large to be read";
        }
        shown
    }

    fn body_part(&self) -> Value {
        let text = self.text().filter(|text| text.len() <= MAX_SHOWN);
        let json = text
            .filter(|text| text.trim_start().starts_with(['{', '[']))
            .filter(|text| serde_json::from_str::<Value>(text).is_ok())
            .map(indented)
            .filter(|json| json.len() <= MAX_SHOWN);
        match json {
            Some(json) => json!({"title": "Body", "kind": "json", "text": json}),
            None => json!({"title": "Body", "kind": "text", "text": self.body(MAX_SHOWN)}),
        }
    }
}

fn size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..0x10_0000 => format!("{} KB", (bytes + 512) / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let shown = &text[..text.floor_char_boundary(max)];
    format!("{shown}\n… {} of {}", size(shown.len()), size(text.len()))
}

/// Indents JSON as it is written: a parsed one would lose the order of its keys and long numbers.
fn indented(json: &str) -> String {
    let mut out = String::with_capacity(json.len() * 2);
    let (mut depth, mut quoted, mut escaped) = (0, false, false);
    for c in json.chars() {
        if quoted {
            out.push(c);
            quoted = escaped || c != '"';
            escaped = c == '\\' && !escaped;
            continue;
        }
        let line = |depth| format!("\n{}", "  ".repeat(depth));
        match c {
            '{' | '[' => {
                depth += 1;
                out.push(c);
                out += &line(depth);
            }
            '}' | ']' => {
                depth -= 1;
                let filled = out.trim_end().len();
                out.truncate(filled);
                if !out.ends_with(['{', '[']) {
                    out += &line(depth);
                }
                out.push(c);
            }
            ',' => {
                out.push(c);
                out += &line(depth);
            }
            ':' => out += ": ",
            c if c.is_whitespace() => {}
            c => {
                quoted = c == '"';
                out.push(c);
            }
        }
    }
    out
}
