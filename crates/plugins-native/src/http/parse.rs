//! The format of `.http` and `.rest` files. Lines count from 1.

use std::collections::BTreeMap;
use std::ops::Range;

use super::script::{Notes, Script};

pub const SEPARATOR: &str = "###";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Separator,
    Comment,
    Variable,
    Script,
    Target,
    Query,
    Header,
    Body,
    File,
}

#[derive(Debug, Default)]
pub struct HttpFile {
    pub requests: Vec<Request>,
    /// The last `@name = value` of a name wins.
    pub variables: BTreeMap<String, (usize, String)>,
    pub problems: Vec<Problem>,
    /// What each line is.
    pub kinds: Vec<Kind>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub error: bool,
    pub text: String,
    /// The `{{name}}` it is about.
    pub name: Option<String>,
}

#[derive(Debug, Default)]
pub struct Request {
    /// After its `###`.
    pub heading: Option<String>,
    /// By `# @name`.
    pub name: Option<String>,
    /// The comments under its `###`.
    pub about: Vec<String>,
    /// From its `###` to the next one.
    pub lines: Range<usize>,
    pub line: usize,
    pub method: String,
    pub url: Vec<(usize, String)>,
    pub headers: Vec<(usize, String, String)>,
    pub body: Body,
    pub timeout_ms: Option<u64>,
    pub redirects: bool,
    pub before: Vec<Script>,
    pub after: Vec<Script>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Body {
    #[default]
    None,
    Text(Vec<(usize, String)>),
    File(usize, String),
}

impl Request {
    /// The scripts that are understood, those before the request first.
    pub fn notes(&self) -> impl Iterator<Item = &Notes> {
        let scripts = self.before.iter().chain(&self.after);
        scripts.filter_map(|script| script.read.as_ref().ok())
    }

    /// The names its scripts set for it alone, in time to be sent.
    pub fn own(&self) -> impl Iterator<Item = &String> {
        let before = self.before.iter();
        let notes = before.filter_map(|script| script.read.as_ref().ok());
        notes.flat_map(|notes| &notes.own)
    }

    pub fn has_type(&self, kind: &str) -> bool {
        self.headers.iter().any(|(_, name, value)| {
            name.eq_ignore_ascii_case("content-type")
                && value.to_ascii_lowercase().starts_with(kind)
        })
    }

    pub fn url(&self) -> String {
        self.url.iter().map(|(_, part)| part.as_str()).collect()
    }

    pub fn title(&self) -> String {
        (self.heading.clone())
            .or_else(|| self.name.clone())
            .unwrap_or_else(|| format!("{} {}", self.method, path_of(&self.url())))
    }
}

fn path_of(url: &str) -> &str {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    match rest.find('/') {
        Some(at) => &rest[at..],
        None if rest.starts_with("{{") => rest,
        None => "/",
    }
}

pub fn lines(text: &str) -> Vec<&str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

pub fn parse(text: &str) -> HttpFile {
    let lines = lines(text);
    let mut parser = Parser {
        file: HttpFile {
            kinds: vec![Kind::Body; lines.len()],
            ..HttpFile::default()
        },
        lines: &lines,
        at: 0,
        end: 0,
    };
    while parser.at < lines.len() {
        let next = lines[parser.at + 1..]
            .iter()
            .position(|line| line.starts_with(SEPARATOR));
        parser.end = next.map_or(lines.len(), |n| parser.at + 1 + n);
        parser.block();
        parser.at = parser.end;
    }
    parser.file
}

struct Parser<'a> {
    file: HttpFile,
    lines: &'a [&'a str],
    /// How many lines are read, so also the number of the last one.
    at: usize,
    end: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a str> {
        (self.at < self.end).then(|| self.lines[self.at])
    }

    fn take(&mut self, kind: Kind) -> Option<&'a str> {
        let line = self.peek()?;
        self.file.kinds[self.at] = kind;
        self.at += 1;
        Some(line)
    }

    fn problem(&mut self, line: usize, error: bool, text: &str) {
        self.file.problems.push(Problem {
            line,
            error,
            text: text.to_owned(),
            name: None,
        });
    }

    fn block(&mut self) {
        let mut request = Request {
            lines: self.at + 1..self.end + 1,
            redirects: true,
            ..Request::default()
        };
        if let Some(title) = self.peek().and_then(|line| line.strip_prefix(SEPARATOR)) {
            self.take(Kind::Separator);
            let title = title.trim_start_matches('#').trim();
            request.heading = (!title.is_empty()).then(|| title.to_owned());
        }
        self.preamble(&mut request);
        let Some(target) = self.take(Kind::Target) else {
            return;
        };
        self.target(target, &mut request);
        self.headers(&mut request);
        self.body(&mut request);
        let why = match request.method.as_str() {
            _ if request.url.is_empty() => "The request has no URL",
            "GRAPHQL" | "GRPC" | "WEBSOCKET" => "Only HTTP requests are supported",
            _ => return self.file.requests.push(request),
        };
        self.problem(request.line, true, why);
    }

    fn preamble(&mut self, request: &mut Request) {
        while let Some(line) = self.peek().map(str::trim) {
            if let Some(text) = comment(line) {
                self.take(Kind::Comment);
                self.setting(text.trim(), request);
            } else if let Some(variable) = line.strip_prefix('@') {
                self.take(Kind::Variable);
                match variable.split_once('=').map(|(n, v)| (n.trim(), v.trim())) {
                    Some((name, value)) if !name.is_empty() && !name.contains(' ') => {
                        let value = (self.at, value.to_owned());
                        self.file.variables.insert(name.to_owned(), value);
                    }
                    _ => self.problem(self.at, true, "A variable is written `@name = value`"),
                }
            } else if line.starts_with('<') {
                self.take(Kind::Script);
                request.before.extend(self.script(false));
            } else if line.is_empty() {
                self.take(Kind::Target);
            } else {
                return;
            }
        }
    }

    fn setting(&mut self, text: &str, request: &mut Request) {
        let Some(setting) = text.strip_prefix('@') else {
            request.about.push(text.trim_matches(['#', ' ']).to_owned());
            return;
        };
        let (key, value) = setting
            .split_once([' ', '\t', '='])
            .unwrap_or((setting, ""));
        let value = value.trim_start_matches(['=', ' ', '\t']);
        match key {
            "name" if !value.is_empty() => request.name = Some(value.to_owned()),
            "no-redirect" => request.redirects = false,
            "timeout" => {
                request.timeout_ms = timeout_ms(value);
                if request.timeout_ms.is_none() {
                    let text = "A timeout is written `# @timeout 30`, in seconds";
                    self.problem(self.at, true, text);
                }
            }
            _ => {}
        }
    }

    fn target(&mut self, line: &str, request: &mut Request) {
        let line = without_version(line.trim());
        let (method, url) = match line.split_once([' ', '\t']) {
            Some((method, url)) if is_method(method) => (method, url.trim_start()),
            None if line.bytes().all(|b| b.is_ascii_uppercase()) => (line, ""),
            _ => ("GET", line),
        };
        request.line = self.at;
        request.method = method.to_ascii_uppercase();
        if !url.is_empty() {
            request.url.push((self.at, url.to_owned()));
        }
        while let Some(line) = self.peek()
            && line.starts_with([' ', '\t'])
            && !line.trim().is_empty()
        {
            if comment(line.trim()).is_some() {
                self.take(Kind::Comment);
            } else {
                self.take(Kind::Query);
                let part = without_version(line.trim());
                request.url.push((self.at, part.to_owned()));
            }
        }
    }

    fn headers(&mut self, request: &mut Request) {
        while let Some(line) = self.peek()
            && !is_after_response(line)
        {
            if comment(line.trim()).is_some() {
                self.take(Kind::Comment);
                continue;
            }
            self.take(Kind::Header);
            if line.trim().is_empty() {
                return;
            }
            match line.split_once(':').map(|(n, v)| (n.trim(), v.trim())) {
                Some((name, value)) if is_header_name(name) => {
                    let header = (self.at, name.to_owned(), value.to_owned());
                    request.headers.push(header);
                }
                _ => self.problem(
                    self.at,
                    true,
                    "A header is written `Name: value`; a body needs an empty line before it",
                ),
            }
        }
    }

    fn body(&mut self, request: &mut Request) {
        let mut body = Vec::new();
        while let Some(line) = self.peek() {
            if !is_after_response(line) {
                self.take(Kind::Body);
                body.push((self.at, line));
                continue;
            }
            self.take(Kind::Script);
            let at = self.at;
            if line.starts_with(">>") {
                self.problem(at, false, "Saving a response to a file is not supported");
            } else if line.starts_with('>') {
                request.after.extend(self.script(true));
            }
        }
        let said = |(_, line): &&(usize, &str)| !line.trim().is_empty() && comment(line).is_none();
        let said: Vec<_> = body.iter().filter(said).collect();
        let file = match said[..] {
            [] => None,
            [(at, line)] if let Some(path) = body_file(line) => Some((*at, path)),
            _ => return self.text_body(&body, request),
        };
        // Comments after a request without a text are about the next one.
        for (at, _) in &body {
            self.file.kinds[at - 1] = Kind::Comment;
        }
        if let Some((at, path)) = file {
            self.file.kinds[at - 1] = Kind::File;
            request.body = Body::File(at, path.to_owned());
        }
    }

    fn text_body(&mut self, body: &[(usize, &str)], request: &mut Request) {
        let blank = |(_, line): &&(usize, &str)| line.trim().is_empty();
        let from = body.iter().take_while(blank).count();
        let to = body.len() - body.iter().rev().take_while(blank).count();
        for (at, line) in &body[from..to] {
            if body_file(line).is_some() {
                let text = "A file is sent only as the whole body, by `< ./file`";
                self.problem(*at, true, text);
            }
        }
        let owned = |(at, line): &(usize, &str)| (*at, (*line).to_owned());
        request.body = Body::Text(body[from..to].iter().map(owned).collect());
    }

    /// Reads a script that starts on the last read line up to its `%}`.
    fn script(&mut self, is_after: bool) -> Option<Script> {
        let at = self.at;
        let mut line = self.lines[at - 1];
        let Some(column) = line.find("{%").map(|start| start + 2) else {
            let text = "A script in its own file is not run; the request is still sent";
            self.problem(at, false, text);
            return None;
        };
        line = &line[column..];
        let mut text = String::new();
        while !line.contains("%}") {
            text = text + line + "\n";
            let Some(next) = self.take(Kind::Script) else {
                self.problem(at, false, "A script ends with `%}`; this one is not run");
                return None;
            };
            line = next;
        }
        text += line.split("%}").next().unwrap_or_default();
        let script = Script::new(text, (at, column), is_after);
        if let Err((line, what)) = &script.read {
            let text = format!(
                "The script is not run, it has {what}, which is not understood; the request is still sent"
            );
            self.problem(*line, false, &text);
        }
        Some(script)
    }
}

pub fn is_method(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
}

/// Also with `{{name}}` inside.
fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~{}".contains(&b))
}

pub fn comment(line: &str) -> Option<&str> {
    line.strip_prefix("//").or_else(|| line.strip_prefix('#'))
}

/// The path of `< ./file`, or of `<@ ./file`; names are filled in both.
fn body_file(line: &str) -> Option<&str> {
    let path = line.strip_prefix('<')?;
    let path = path.strip_prefix('@').unwrap_or(path);
    (path.starts_with([' ', '\t']) && !path.trim().is_empty()).then(|| path.trim())
}

fn is_after_response(line: &str) -> bool {
    ["<> ", ">> ", ">>! "].iter().any(|s| line.starts_with(s))
        || line.strip_prefix('>').is_some_and(|rest| {
            let rest = rest.trim();
            rest.starts_with("{%") || rest.ends_with(".js")
        })
}

pub fn without_version(line: &str) -> &str {
    match line.rsplit_once([' ', '\t']) {
        Some((head, version)) if version.starts_with("HTTP/") => head.trim_end(),
        _ => line,
    }
}

fn timeout_ms(text: &str) -> Option<u64> {
    let digits = text.trim_end_matches(|c: char| !c.is_ascii_digit());
    let number = u64::from(digits.parse::<u32>().ok().filter(|&n| n > 0)?);
    match text[digits.len()..].trim() {
        "ms" => Some(number),
        "" | "s" => Some(number * 1000),
        "m" => Some(number * 60_000),
        _ => None,
    }
}
