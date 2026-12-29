//! Sends a request through Detached and tells the answer.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use super::fill::{Env, Scope, is_form, placeholders, plain};
use super::parse::{Body, HttpFile, Problem, Request, parse};
use super::script::{Around, Made, Response, Script};
use super::server::Host;
use super::{State, git_dir};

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
    let environment = name_of(&params["environment"]);
    let sent = send(state, host, path, (&doc, request), environment)?;
    Ok(json!({"title": sent.title(), "state": sent.state(), "parts": sent.parts()}))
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

/// Runs a request with its scripts; an error is one that kept it from being sent.
pub fn send(
    state: &mut State,
    host: &mut dyn Host,
    path: &Path,
    (doc, request): (&HttpFile, &Request),
    environment: Option<&str>,
) -> Result<Sent, String> {
    let broken = doc
        .problems
        .iter()
        .filter(|p| p.error && request.lines.contains(&p.line));
    let broken: Vec<_> = broken.map(in_words).collect();
    if !broken.is_empty() {
        return Err(broken.join("\n"));
    }

    let name = environment.unwrap_or_default();
    let scripted = !(request.before.is_empty() && request.after.is_empty());
    let (all, unread) = match environments(host, path) {
        Err(why) if environment.is_none() && !scripted => (Vec::new(), Some(why)),
        all => (all?, None),
    };
    let (envs, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|env| env.name == name);
    if environment.is_some() && envs.is_empty() {
        return Err(format!("There is no environment `{name}`"));
    }
    let kept = state.kept(path, name);
    let mut made = Made {
        globals: kept.clone(),
        ..Made::default()
    };
    let scope = Scope {
        variables: &doc.variables,
        kept: &kept,
        envs: &envs,
        ..Scope::default()
    };
    let run_all = |scripts: &[Script], response: Option<&Response>, made: &mut Made| {
        let around = Around { scope, response };
        let mut known = scripts.iter().filter(|script| script.read.is_ok());
        known.all(|script| script.run(around, made))
    };
    let goes_on = run_all(&request.before, None, &mut made);
    state.keep(path, name, made.globals.clone());
    if !goes_on {
        return Ok(Sent {
            call: Value::Null,
            answer: Err("The script before the request stopped".into()),
            made,
        });
    }

    let filled = Scope {
        own: &made.own,
        kept: &made.globals,
        ..scope
    };
    let mut call = prepare(filled, path, request).map_err(|problems| {
        let mut words: Vec<_> = problems.iter().map(in_words).collect();
        if environment.is_none() && !others.is_empty() {
            let names: Vec<_> = others.iter().map(|env| env.name.as_str()).collect();
            words.push(format!("Choose an environment: {}", names.join(", ")));
        }
        words.extend(unread);
        words.join("\n")
    })?;
    if environment.is_some() {
        call["environment"] = json!(name);
    }
    let answer = host.call("host/send", call.clone()).map(Answer);
    if let Ok(answer) = &answer
        && !request.after.is_empty()
    {
        run_all(&request.after, Some(&answer.response()), &mut made);
        state.keep(path, name, made.globals.clone());
    }
    Ok(Sent { call, answer, made })
}

/// The path of a body's file with its names filled; a secret is not put into one.
pub fn body_name(scope: Scope, line: usize, file: &str) -> Result<String, Vec<Problem>> {
    let mut problems = Vec::new();
    let filled = scope.text(line, file, &mut problems);
    let secrets = placeholders(&filled).into_iter();
    problems.extend(secrets.map(|(_, name)| Problem {
        line,
        error: true,
        text: format!("The secret `{name}` cannot be in the name of a file"),
        name: Some(name.to_owned()),
    }));
    match problems.is_empty() {
        true => Ok(filled),
        false => Err(problems),
    }
}

/// What `host/send` takes: all names are filled but those of secrets.
fn prepare(scope: Scope, path: &Path, request: &Request) -> Result<Value, Vec<Problem>> {
    let mut filled = scope.request(request)?;
    if let Body::File(line, file) = &request.body {
        let file = body_name(scope, *line, file)?;
        let text = read_body(path, &file).map_err(|text| {
            vec![Problem {
                line: *line,
                error: true,
                text,
                name: None,
            }]
        })?;
        let mut problems = Vec::new();
        filled.body = Some(match is_form(&filled.headers) {
            true => scope.form(*line, &text, &mut false, &mut problems),
            false => scope.text(*line, &text, &mut problems),
        });
        if !problems.is_empty() {
            return Err(problems);
        }
    }

    let mut call = json!({
        "method": request.method,
        "url": with_scheme(filled.url),
        "headers": filled.headers,
        "redirects": request.redirects,
    });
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
    if !path.starts_with(&root) {
        return Err(format!("`{body}` is outside the repository's folder"));
    }
    let mut inside = path.strip_prefix(&root).unwrap_or(&path).components();
    let part = |part: Option<Component>, name: &str| {
        part.is_some_and(|part| part.as_os_str().eq_ignore_ascii_case(name))
    };
    if part(inside.next(), ".git") && !part(inside.next(), "detached") {
        return Err(format!("`{body}` is git's own and is not sent"));
    }
    if !path.is_file() {
        return Err(format!("`{body}` is not a file"));
    }
    Ok(path)
}

pub(super) fn read_body(file: &Path, body: &str) -> Result<String, String> {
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

pub struct Sent {
    /// Null when it was not sent.
    call: Value,
    pub answer: Result<Answer, String>,
    made: Made,
}

impl Sent {
    pub fn title(&self) -> String {
        let mut title = match &self.answer {
            Ok(answer) => answer.title(),
            Err(_) => "Not sent".into(),
        };
        for name in &self.made.missed {
            title += &format!(", no value for `{name}`");
        }
        title
    }

    fn state(&self) -> &'static str {
        match &self.answer {
            _ if self.made.checks.iter().any(|(_, failed)| failed.is_some()) => "bad",
            Err(_) => "bad",
            Ok(answer) if answer.state() == "good" && !self.made.missed.is_empty() => "warns",
            Ok(answer) => answer.state(),
        }
    }

    /// Each check of the scripts and how it ended.
    pub fn checks(&self) -> Vec<[String; 2]> {
        let checks = self.made.checks.iter().map(|(name, failed)| {
            let result = match failed {
                None => "Passed".into(),
                Some(why) => format!("Failed: {why}"),
            };
            [name.clone(), result]
        });
        checks.collect()
    }

    fn parts(&self) -> Vec<Value> {
        let text =
            |title: &str, text: String| json!({"title": title, "kind": "text", "text": text});
        let table = |title: &str, columns: [&str; 2], rows: Value| json!({"title": title, "kind": "table", "columns": columns, "rows": rows});
        let mut parts = Vec::new();
        if !self.made.checks.is_empty() {
            parts.push(table("Tests", ["Test", "Result"], json!(self.checks())));
        }
        match &self.answer {
            Ok(answer) => {
                parts.push(answer.body_part());
                let headers = answer.0["headers"].clone();
                parts.push(table("Headers", ["Header", "Value"], headers));
            }
            Err(why) => parts.push(text("Body", why.clone())),
        }
        if !self.call.is_null() {
            parts.push(text("Request", as_sent(&self.call)));
        }
        if !self.made.log.is_empty() {
            parts.push(text("Log", self.made.log.join("\n")));
        }
        parts
    }
}

/// What `host/send` gave.
pub struct Answer(Value);

impl Answer {
    fn response(&self) -> Response {
        let headers = self.0["headers"].as_array().into_iter().flatten();
        let headers = headers.map(|header| (plain(&header[0]), plain(&header[1])));
        Response::new(self.status(), self.text(), headers.collect())
    }

    fn status(&self) -> u64 {
        self.0["status"].as_u64().unwrap_or(0)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.0["headers"].as_array()?.iter();
        headers
            .find(|h| h[0].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))?
            .get(1)?
            .as_str()
    }

    /// `None` for bytes.
    fn text(&self) -> Option<&str> {
        let bytes = self.0["base64"].as_bool().unwrap_or(false);
        self.0["body"].as_str().filter(|_| !bytes)
    }

    fn size(&self) -> String {
        let body = self.0["body"].as_str().unwrap_or_default();
        size(match self.text() {
            Some(text) => text.len(),
            None => body.trim_end_matches('=').len() * 3 / 4,
        })
    }

    fn title(&self) -> String {
        let reason = self.0["reason"].as_str().unwrap_or_default();
        let status = format!("{} {reason}", self.status());
        let ms = self.0["ms"].as_u64().unwrap_or(0);
        format!("{}, {ms} ms, {}", status.trim_end(), self.size())
    }

    fn state(&self) -> &'static str {
        match self.status() {
            0 | 400.. => "bad",
            301 | 302 | 303 | 307 | 308 => "warns",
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
        if self.0["cut"].as_bool().unwrap_or(false) {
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
