//! `files/read` and `files/complete`.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;

use serde_json::{Value, json};

use super::State;
use super::fill::{BUILTINS, Env, Scope, placeholders};
use super::form::{Form, is_json};
use super::parse::{Body, HttpFile, Kind, Problem, Request};
use super::parse::{SEPARATOR, comment, is_method, lines, parse, without_version};
use super::run::{body_name, body_path, environments, name_of};
use super::script::{Kind as Word, lex};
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
    let lines = lines(text);
    let mut problems = std::mem::take(&mut doc.problems);
    let needs_env = text.contains("{{")
        || doc
            .requests
            .iter()
            .any(|r| matches!(r.body, Body::File(..)) || !r.before.is_empty());
    let envs = if needs_env {
        environments(host, path)
    } else {
        Ok(Vec::new())
    };
    let asked = name_of(&params["environment"]).unwrap_or_default();
    let known = envs.as_deref().unwrap_or_default();
    let at = known.iter().position(|env| env.name == asked);
    let picked = at.map_or(&[][..], |at| &known[at..=at]);
    let kept = state.kept(path, asked);
    let scope = Scope {
        variables: &doc.variables,
        kept: &kept,
        envs: picked,
        ..Scope::default()
    };
    match &envs {
        Ok(all) => {
            // With none picked, a name is fine that any of them has.
            let envs = if asked.is_empty() { all } else { picked };
            problems.extend(unfilled(Scope { envs, ..scope }, path, &doc));
        }
        Err(why) => problems.push(Problem {
            line: 1,
            error: false,
            text: format!("The environments cannot be read: {why}"),
            name: None,
        }),
    }
    problems.sort_by(|a, b| (a.line, &a.text).cmp(&(b.line, &b.text)));
    problems.dedup();
    let form = Form {
        doc: &doc,
        lines: &lines,
        path,
        scope,
    };
    let having = |name: &str| {
        let has = |env: &&Env| !env.name.is_empty() && env.has(name);
        known
            .iter()
            .filter(has)
            .map(|env| env.name.clone())
            .collect()
    };
    let marks: Vec<Value> = doc
        .requests
        .iter()
        .map(|r| json!({"line": r.line, "title": r.title()}))
        .collect();
    Ok(json!({
        "marks": marks,
        "colors": colors(&lines, &doc),
        "problems": problems.iter().flat_map(|p| shown(p, &lines)).collect::<Vec<_>>(),
        "environments": true,
        "cards": form.cards(),
        "variables": form.variables(having),
    }))
}

/// One about a name is said at each place in its line where the name stands.
fn shown(problem: &Problem, lines: &[&str]) -> Vec<Value> {
    let level = if problem.error { "error" } else { "warning" };
    let whole = json!({"line": problem.line, "level": level, "message": problem.text});
    let line = lines.get(problem.line - 1).copied().unwrap_or_default();
    let count = |at: usize| line[..at].chars().count();
    let places = placeholders(line).into_iter();
    let places = places.filter(|(_, name)| Some(*name) == problem.name.as_deref());
    let mut all: Vec<_> = places
        .map(|(span, _)| {
            let mut one = whole.clone();
            one["start"] = json!(count(span.start));
            one["end"] = json!(count(span.end));
            one
        })
        .collect();
    if all.is_empty() {
        all.push(whole);
    }
    all
}

/// What would stop a request.
fn unfilled(scope: Scope, path: &Path, doc: &HttpFile) -> Vec<Problem> {
    let blank = |name: &String| (name.clone(), String::new());
    let mut kept = scope.kept.clone();
    let notes = doc.requests.iter().flat_map(Request::notes);
    kept.extend(notes.flat_map(|notes| &notes.sets).map(blank));
    let mut problems = Vec::new();
    for request in &doc.requests {
        let made = Scope {
            own: &request.own().map(blank).collect(),
            kept: &kept,
            ..scope
        };
        if let Err(found) = made.request(request) {
            problems.extend(found);
        }
        if let Body::File(line, file) = &request.body {
            let of_scripts = body_name(made, *line, file);
            match (of_scripts, body_name(scope, *line, file)) {
                (Err(found), _) => problems.extend(found),
                (_, Ok(file)) => {
                    problems.extend(body_path(path, &file).err().map(|text| Problem {
                        line: *line,
                        error: true,
                        text,
                        name: None,
                    }))
                }
                // A script has yet to make its name.
                _ => {}
            }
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
    let notes = doc.requests.iter().flat_map(Request::notes);
    let made = notes.flat_map(|notes| notes.sets.iter().chain(&notes.own));
    made.for_each(|name| add(name, "from a script"));
    let kept = state.names(path);
    kept.iter().for_each(|name| add(name, "from a script"));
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
        if end <= self.at || !self.text.is_char_boundary(end) {
            return;
        }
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
        for (span, _) in placeholders(text.get(from..end).unwrap_or_default()) {
            self.to(from + span.start, kind);
            self.to(from + span.end, Some("variable"));
        }
        self.to(end, kind);
    }
}

/// By line, the parts of it that have a color, in bytes.
type Spans = BTreeMap<usize, Vec<(Range<usize>, &'static str)>>;

const KEYWORDS: &str = "const let var if else return function true false null undefined for while \
    new typeof throw try catch async await";

/// The colors of JavaScript and of JSON, in a text that begins at `line` and `column`.
fn code_colors(text: &str, (line, column): (usize, usize), spans: &mut Spans) {
    for token in lex(text) {
        let word = &text[token.span];
        let kind = match token.kind {
            Word::Comment => "comment",
            Word::Number(_) => "number",
            Word::Text(_) => "string",
            Word::Name if KEYWORDS.split(' ').any(|own| own == word) => "keyword",
            _ => continue,
        };
        let shift = if token.line == 0 { column } else { 0 };
        let mut start = shift + token.column;
        for (at, part) in word.split('\n').enumerate() {
            let line = spans.entry(line + token.line + at).or_default();
            line.push((start..start + part.len(), kind));
            start = 0;
        }
    }
}

fn code_spans(doc: &HttpFile, lines: &[&str]) -> Spans {
    let mut spans = Spans::new();
    for request in &doc.requests {
        for script in request.before.iter().chain(&request.after) {
            let start = (script.line, script.column);
            let count = script.text.matches('\n').count();
            spans
                .entry(script.line)
                .or_default()
                .push((0..script.column, "comment"));
            code_colors(&script.text, start, &mut spans);
            let last = script.line + count;
            let end = lines[last - 1].rfind("%}").unwrap_or_default();
            spans
                .entry(last)
                .or_default()
                .push((end..end + 2, "comment"));
            for line in script.line..last {
                spans.entry(line).or_default();
            }
        }
        if let Body::Text(body) = &request.body
            && body.first().is_some_and(|(_, line)| is_json(line))
        {
            let text: Vec<_> = body.iter().map(|(_, line)| line.as_str()).collect();
            // Lines of handlers may stand between those of the body.
            let mut own = Spans::new();
            code_colors(&text.join("\n"), (0, 0), &mut own);
            for (at, colors) in own {
                spans.entry(body[at].0).or_default().extend(colors);
            }
        }
    }
    spans
}

fn colors(lines: &[&str], doc: &HttpFile) -> Vec<Value> {
    let spans = code_spans(doc, lines);
    let mut colors = Vec::new();
    for (at, (text, kind)) in lines.iter().zip(&doc.kinds).enumerate() {
        let end = text.len();
        let mut line = Painter {
            line: at + 1,
            text,
            at: 0,
            column: 0,
            colors: &mut colors,
        };
        if let Some(spans) = spans.get(&(at + 1)) {
            for (span, kind) in spans {
                line.filled(span.start, None);
                line.filled(span.end, Some(kind));
            }
            line.filled(end, None);
            continue;
        }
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
