//! `files/read` and `files/complete`.

use std::path::Path;

use serde_json::{Value, json};

use super::State;
use super::fill::{BUILTINS, Env, Scope, placeholders};
use super::parse::{Body, HttpFile, Kind, Problem};
use super::parse::{SEPARATOR, comment, is_method, lines, parse, without_version};
use super::run::{body_path, environments};
use super::server::Host;

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

const HEADERS: [&str; 14] = [
    "Accept",
    "Accept-Encoding",
    "Accept-Language",
    "Authorization",
    "Cache-Control",
    "Content-Type",
    "Cookie",
    "If-Match",
    "If-None-Match",
    "Origin",
    "Referer",
    "User-Agent",
    "X-Api-Key",
    "X-Request-Id",
];

pub fn read(state: &State, host: &mut dyn Host, params: &Value) -> Result<Value, String> {
    let path = Path::new(params["path"].as_str().unwrap_or_default());
    let text = params["text"].as_str().ok_or("No text was given")?;
    let mut doc = parse(text);
    let mut problems = std::mem::take(&mut doc.problems);
    let envs = if text.contains("{{") {
        environments(host, path)
    } else {
        Ok(Vec::new())
    };
    match envs {
        Ok(envs) => problems.extend(unfilled(state, &envs, path, &doc)),
        Err(why) => problems.push(Problem {
            line: 1,
            error: false,
            text: format!("The environments cannot be read: {why}"),
        }),
    }
    problems.sort_by_key(|p| p.line);
    problems.dedup();
    let marks: Vec<Value> = doc
        .requests
        .iter()
        .map(|r| json!({"line": r.line, "title": r.title()}))
        .collect();
    let problems: Vec<Value> = problems
        .iter()
        .map(|p| {
            let level = if p.error { "error" } else { "warning" };
            json!({"line": p.line, "level": level, "message": p.text})
        })
        .collect();
    Ok(json!({
        "marks": marks,
        "colors": colors(text, &doc.kinds),
        "problems": problems,
        "environments": true,
    }))
}

/// What would stop a request in every environment.
fn unfilled(state: &State, envs: &[Env], path: &Path, doc: &HttpFile) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut kept = state.kept(path);
    for (name, _) in doc.requests.iter().flat_map(|r| &r.captures) {
        kept.entry(name.clone()).or_default();
    }
    let scope = Scope {
        variables: &doc.variables,
        kept: &kept,
        envs,
    };
    for request in &doc.requests {
        if let Err(found) = scope.request(request) {
            problems.extend(found);
        }
        if let Body::File(line, file) = &request.body
            && let Err(text) = body_path(path, file)
        {
            problems.push(Problem {
                line: *line,
                error: true,
                text,
            });
        }
    }
    problems
}

pub fn complete(state: &State, host: &mut dyn Host, params: &Value) -> Result<Value, String> {
    let path = Path::new(params["path"].as_str().unwrap_or_default());
    let text = params["text"].as_str().ok_or("No text was given")?;
    let at = (params["line"].as_u64().unwrap_or(1) as usize).saturating_sub(1);
    let column = params["column"].as_u64().unwrap_or(0) as usize;
    let line = lines(text).get(at).copied().unwrap_or_default();
    let caret = line.char_indices().nth(column).map_or(line.len(), |c| c.0);
    let (before, after) = line.split_at(caret);
    let doc = parse(text);

    let open = before.rsplit_once("{{").map(|(_, typed)| typed);
    let items = if let Some(typed) = open.filter(|typed| !typed.contains('}')) {
        let close = if after.starts_with("}}") { "" } else { "}}" };
        words(typed.trim_start(), close, names(state, host, path, &doc))
    } else {
        let typed = before.trim_start();
        match doc.kinds.get(at) {
            Some(Kind::Target) => words(typed, " ", METHODS.map(|m| (m.to_owned(), "method"))),
            Some(Kind::Header) => words(typed, ": ", HEADERS.map(|h| (h.to_owned(), "header"))),
            _ => Vec::new(),
        }
    };
    Ok(json!({"items": items}))
}

fn names(
    state: &State,
    host: &mut dyn Host,
    path: &Path,
    doc: &HttpFile,
) -> Vec<(String, &'static str)> {
    let mut names = Vec::new();
    let mut add = |name: &str, about| {
        if names.iter().all(|(known, _)| known != name) {
            names.push((name.to_owned(), about));
        }
    };
    doc.variables
        .keys()
        .for_each(|name| add(name, "in this file"));
    let captures = doc.requests.iter().flat_map(|r| &r.captures);
    captures.for_each(|(name, _)| add(name, "from a response"));
    let kept = state.kept(path);
    kept.keys().for_each(|name| add(name, "from a response"));
    for env in environments(host, path).unwrap_or_default() {
        env.secrets.iter().for_each(|name| add(name, "secret"));
        env.values.keys().for_each(|name| add(name, "environment"));
    }
    BUILTINS.iter().for_each(|(name, about)| add(name, about));
    names
}

fn words<'a>(
    typed: &str,
    end: &str,
    words: impl IntoIterator<Item = (String, &'a str)>,
) -> Vec<Value> {
    let typed = typed.to_lowercase();
    words
        .into_iter()
        .filter(|(word, _)| word.to_lowercase().starts_with(&typed))
        .map(|(word, about)| json!({"label": word, "insert": format!("{word}{end}"), "about": about}))
        .collect()
}

/// Colors one line from its start to its end.
struct Painter<'a> {
    line: usize,
    text: &'a str,
    at: usize,
    column: usize,
    colors: &'a mut Vec<Value>,
}

impl Painter<'_> {
    fn to(&mut self, end: usize, kind: Option<&str>) {
        let start = self.column;
        self.column += self.text[self.at..end].chars().count();
        self.at = end;
        if let Some(kind) = kind.filter(|_| start < self.column) {
            let color =
                json!({"line": self.line, "start": start, "end": self.column, "kind": kind});
            self.colors.push(color);
        }
    }

    fn filled(&mut self, end: usize, kind: Option<&str>) {
        let from = self.at;
        let text = self.text;
        for (span, _) in placeholders(&text[from..end]) {
            self.to(from + span.start, kind);
            self.to(from + span.end, Some("variable"));
        }
        self.to(end, kind);
    }
}

fn colors(text: &str, kinds: &[Kind]) -> Vec<Value> {
    let mut colors = Vec::new();
    for (at, (text, kind)) in lines(text).into_iter().zip(kinds).enumerate() {
        let end = text.len();
        let mut line = Painter {
            line: at + 1,
            text,
            at: 0,
            column: 0,
            colors: &mut colors,
        };
        match kind {
            Kind::Separator => {
                line.to(SEPARATOR.len(), Some("keyword"));
                line.to(end, Some("name"));
            }
            Kind::Comment => {
                let setting = comment(text.trim()).map(str::trim_start);
                if setting.is_some_and(|s| s.starts_with('@')) {
                    let key = text.find('@').unwrap_or(end);
                    let value = text[key..].find([' ', '\t', '=']);
                    line.to(key, Some("comment"));
                    line.to(value.map_or(end, |n| key + n), Some("keyword"));
                    line.to(end, Some("string"));
                } else {
                    line.to(end, Some("comment"));
                }
            }
            Kind::Script => line.to(end, Some("comment")),
            Kind::Variable => {
                line.to(text.find('=').unwrap_or(end), Some("variable"));
                line.to(end.min(line.at + 1), None);
                line.filled(end, Some("string"));
            }
            Kind::Target | Kind::Query => {
                let method = text.find([' ', '\t']).filter(|&n| is_method(&text[..n]));
                if *kind == Kind::Target
                    && let Some(method) = method
                {
                    line.to(method, Some("keyword"));
                }
                let url = without_version(text.trim_end()).len();
                line.filled(url.max(line.at), Some("string"));
                line.to(end, Some("keyword"));
            }
            Kind::Header => {
                line.to(text.find(':').unwrap_or(end), Some("name"));
                line.to(end.min(line.at + 1), None);
                line.filled(end, Some("string"));
            }
            Kind::File => {
                line.to(1, Some("keyword"));
                line.filled(end, Some("string"));
            }
            Kind::Body => line.filled(end, None),
        }
    }
    colors
}
