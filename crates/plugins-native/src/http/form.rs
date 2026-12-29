//! The file as cards with fields, and what its variables have.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Value, json};

use super::fill::{Found, Scope, form_line, has_secret, is_builtin, placeholders};
use super::parse::{Body, HttpFile, Kind, Request};
use super::run::{body_name, read_body};
use super::script::Script;

/// What fits one line of a card, in characters.
const ONE_LINE: usize = 60;

pub struct Form<'a> {
    pub doc: &'a HttpFile,
    /// The text by lines.
    pub lines: &'a [&'a str],
    pub path: &'a Path,
    /// With no more than one environment.
    pub scope: Scope<'a>,
}

impl Form<'_> {
    pub fn cards(&self) -> Vec<Value> {
        let requests = self.doc.requests.iter().enumerate();
        requests
            .map(|(at, request)| self.card(at, request))
            .collect()
    }

    fn card(&self, at: usize, request: &Request) -> Value {
        let headers = request.headers.iter();
        let mut rows: Vec<_> = headers.map(|(_, name, value)| row(name, value)).collect();
        let mut code = Vec::new();
        match &request.body {
            Body::None => {}
            Body::File(_, file) => rows.push(row("File", file)),
            Body::Text(lines) => body(request, lines, &mut rows, &mut code),
        }
        let mut steps = Vec::new();
        for (when, scripts) in [("Before", &request.before), ("After", &request.after)] {
            for script in scripts {
                match &script.read {
                    Ok(notes) => {
                        let step = |step| json!({"when": when, "text": step});
                        steps.extend(notes.steps.iter().map(step));
                    }
                    Err(_) => {
                        let title = format!("Script {}", when.to_lowercase());
                        code.push(json!({"title": title, "language": "javascript", "text": unindented(script)}));
                    }
                }
            }
        }
        let lacks: Vec<_> = self
            .lacks(request)
            .into_iter()
            .filter(|name| self.maker(name, at).is_none())
            .collect();
        json!({
            "line": request.line,
            "title": request.title(),
            "about": request.about.join(" ").trim(),
            "kind": request.method,
            "head": pieces(&request.url()),
            "rows": rows,
            "steps": steps,
            "code": code,
            "first": self.first(at),
            "lacks": lacks,
        })
    }

    /// The lines of the requests whose scripts set what the one at `at` lacks, in dependency order.
    fn first(&self, at: usize) -> Vec<usize> {
        fn visit(form: &Form, one: usize, seen: &mut BTreeSet<usize>, out: &mut Vec<usize>) {
            for name in form.lacks(&form.doc.requests[one]) {
                if let Some(maker) = form.maker(&name, one)
                    && seen.insert(maker)
                {
                    visit(form, maker, seen, out);
                    out.push(maker);
                }
            }
        }
        let mut seen = BTreeSet::from([at]);
        let mut order = Vec::new();
        visit(self, at, &mut seen, &mut order);
        order
            .into_iter()
            .map(|ix| self.doc.requests[ix].line)
            .collect()
    }

    /// The names a request uses that have no value yet.
    fn lacks(&self, request: &Request) -> Vec<String> {
        let file_body = match &request.body {
            Body::File(line, file) => body_name(self.scope, *line, file)
                .ok()
                .and_then(|name| read_body(self.path, &name).ok()),
            _ => None,
        };
        let mut texts: Vec<&str> = request.url.iter().map(|(_, part)| part.as_str()).collect();
        let headers = request.headers.iter();
        texts.extend(headers.flat_map(|(_, name, value)| [name.as_str(), value]));
        match &request.body {
            Body::None => {}
            Body::File(_, file) => {
                texts.push(file);
                if let Some(body) = file_body.as_deref() {
                    texts.push(body);
                }
            }
            Body::Text(lines) => texts.extend(lines.iter().map(|(_, line)| line.as_str())),
        }
        let mut names: Vec<_> = texts.into_iter().flat_map(names_in).collect();
        let before = request
            .before
            .iter()
            .filter_map(|script| script.read.as_ref().ok());
        let (mut gets, mut sets) = (Vec::new(), Vec::new());
        for notes in before {
            gets.extend(notes.gets.iter().map(String::as_str));
            sets.extend(notes.sets.iter().chain(&notes.own).map(String::as_str));
        }
        names.extend(gets);

        let mut lacks = Vec::new();
        let mut seen = BTreeSet::new();
        let mut at = 0;
        while at < names.len() {
            let name = names[at];
            at += 1;
            if !seen.insert(name) || is_builtin(name) || sets.contains(&name) {
                continue;
            }
            match self.scope.find(name) {
                None => lacks.push(name.to_owned()),
                Some(Found::File(_, text) | Found::Value(_, text)) => names.extend(names_in(text)),
                Some(Found::Script(_) | Found::Secret(_)) => {}
            }
        }
        lacks
    }

    /// The nearest request before the one at `than` whose scripts set `name`, else the first after it.
    fn maker(&self, name: &str, than: usize) -> Option<usize> {
        let sets = |at: &usize| {
            let mut notes = self.doc.requests[*at].notes();
            notes.any(|notes| notes.sets.iter().any(|own| own == name))
        };
        let mut before = (0..than).rev();
        before
            .find(sets)
            .or_else(|| (than + 1..self.doc.requests.len()).find(sets))
    }

    /// Every name used in the file, once. `others` has the names of environments that have one.
    pub fn variables(&self, others: impl Fn(&str) -> Vec<String>) -> Vec<Value> {
        let mut seen = BTreeSet::new();
        let mut variables = Vec::new();
        for (line, kind) in self.lines.iter().zip(&self.doc.kinds) {
            if matches!(kind, Kind::Separator | Kind::Comment | Kind::Script) {
                continue;
            }
            for name in names_in(line) {
                if !is_builtin(name) && seen.insert(name) {
                    let mut variable = self.variable(name, &others);
                    variable["name"] = json!(name);
                    variables.push(variable);
                }
            }
        }
        variables
    }

    fn variable(&self, name: &str, others: impl Fn(&str) -> Vec<String>) -> Value {
        let requests = &self.doc.requests;
        let sets = |request: &&Request| {
            let mut sets = request.notes().flat_map(|notes| &notes.sets);
            sets.any(|own| own == name)
        };
        let lacks = |request: &Request| self.lacks(request).iter().any(|own| own == name);
        let maker = requests.iter().find(sets).or_else(|| {
            let mut own = requests.iter();
            let maker = own.find(|request| request.own().any(|own| own == name))?;
            (!requests.iter().any(lacks)).then_some(maker)
        });
        let place = |env: &super::fill::Env| {
            let place = env.places.get(name).map(String::as_str);
            let place = [place.unwrap_or_default(), &env.name];
            place
                .into_iter()
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let value = |text: &str| match text.contains("{{$") {
            true => text.to_owned(),
            false => self.scope.filled(name).unwrap_or_else(|| text.to_owned()),
        };
        match (self.scope.find(name), maker) {
            (Some(Found::File(line, text)), _) => json!({
                "state": "value",
                "text": value(text),
                "source": text,
                "place": "In this file",
                "from": line,
            }),
            (Some(Found::Value(env, text)), _) => json!({
                "state": "value",
                "text": value(text),
                "source": text,
                "place": place(env),
            }),
            (Some(Found::Secret(env)), _) => json!({"state": "secret", "place": place(env)}),
            (Some(Found::Script(text)), maker) => json!({
                "state": "made",
                "text": Some(text).filter(|text| !has_secret(text)),
                "place": made_by(maker),
                "from": maker.map(|request| request.line),
            }),
            (None, Some(maker)) => {
                json!({"state": "made", "place": made_by(Some(maker)), "from": maker.line})
            }
            (None, None) => {
                let others = others(name).join(", ");
                let place = Some(others).filter(|others| !others.is_empty());
                let place = place.map(|others| format!("In {others}"));
                json!({"state": "missing", "place": place.unwrap_or_default()})
            }
        }
    }
}

fn made_by(maker: Option<&Request>) -> String {
    match maker {
        Some(request) => format!("Set by {}", request.title()),
        None => "Set by another file".into(),
    }
}

fn names_in(text: &str) -> impl Iterator<Item = &str> {
    placeholders(text).into_iter().map(|(_, name)| name)
}

fn row(name: &str, value: &str) -> Value {
    json!({"name": name, "value": pieces(value)})
}

fn pieces(text: &str) -> Vec<Value> {
    let mut pieces = Vec::new();
    let mut at = 0;
    let names = placeholders(text).into_iter();
    for (span, name) in names.filter(|(_, name)| !is_builtin(name)) {
        if at < span.start {
            pieces.push(json!({"text": text[at..span.start]}));
        }
        pieces.push(json!({"variable": name}));
        at = span.end;
    }
    if at < text.len() {
        pieces.push(json!({"text": text[at..]}));
    }
    pieces
}

fn body(
    request: &Request,
    lines: &[(usize, String)],
    rows: &mut Vec<Value>,
    code: &mut Vec<Value>,
) {
    let lines: Vec<_> = lines.iter().map(|(_, line)| line.as_str()).collect();
    if request.has_type("application/x-www-form-urlencoded") {
        let fields: String = lines.into_iter().map(form_line).collect();
        for field in fields.split('&').filter(|field| !field.is_empty()) {
            let (name, value) = field.split_once('=').unwrap_or((field, ""));
            rows.push(row(name, value));
        }
        return;
    }
    let is_json = lines.first().is_some_and(|line| is_json(line));
    let line = lines
        .iter()
        .map(|line| line.trim())
        .collect::<Vec<_>>()
        .join(" ");
    if is_json && line.chars().count() <= ONE_LINE {
        rows.push(row("JSON", &line));
    } else {
        let language = if is_json { "json" } else { "" };
        code.push(json!({"title": "Body", "language": language, "text": lines.join("\n")}));
    }
}

/// By the first line of a body.
pub fn is_json(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with(['{', '[']) && !line.starts_with("{{")
}

/// The script without the spaces that all its lines begin with.
fn unindented(script: &Script) -> String {
    let text = script.text.trim_end();
    let text = text.trim_start_matches('\n');
    let indent = |line: &str| line.len() - line.trim_start().len();
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    let least = lines.map(indent).min().unwrap_or(0);
    let lines = text
        .lines()
        .map(|line| line.get(least..).unwrap_or_default());
    lines.collect::<Vec<_>>().join("\n")
}
