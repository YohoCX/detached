//! Fills `{{name}}` in a request. A secret keeps its name, for Detached to fill.

use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::Values;
use super::parse::{Body, Problem, Request};

pub const BUILTINS: [(&str, &str); 4] = [
    ("$uuid", "a random UUID"),
    ("$timestamp", "seconds since 1970"),
    ("$isoTimestamp", "the time in UTC"),
    ("$randomInt", "a number from 0 to 999"),
];

pub struct Env {
    pub name: String,
    pub values: Values,
    pub secrets: Vec<String>,
    /// Where each name is kept, in words.
    pub places: Values,
}

impl Env {
    pub fn has(&self, name: &str) -> bool {
        self.values.contains_key(name) || self.secrets.iter().any(|own| own == name)
    }

    pub fn list(answer: &Value) -> Vec<Self> {
        let list = answer["environments"].as_array().into_iter().flatten();
        let pairs = |all: &Value| {
            let all = all.as_object().into_iter().flatten();
            all.map(|(name, value)| (name.clone(), plain(value)))
                .collect()
        };
        list.map(|env| Self {
            name: plain(&env["name"]),
            values: pairs(&env["values"]),
            places: pairs(&env["places"]),
            secrets: env["secrets"]
                .as_array()
                .into_iter()
                .flatten()
                .map(plain)
                .collect(),
        })
        .collect()
    }
}

/// A string without its quotes, any other JSON as it is.
pub fn plain(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

#[derive(Clone, Copy)]
pub struct Scope<'a> {
    /// What scripts set for this request alone.
    pub own: &'a Values,
    pub variables: &'a BTreeMap<String, (usize, String)>,
    pub kept: &'a Values,
    pub envs: &'a [Env],
}

impl Default for Scope<'_> {
    fn default() -> Self {
        Self {
            own: const { &BTreeMap::new() },
            variables: const { &BTreeMap::new() },
            kept: const { &BTreeMap::new() },
            envs: &[],
        }
    }
}

/// Where a name has its value.
pub enum Found<'a> {
    /// With its line.
    File(usize, &'a str),
    Script(&'a str),
    Secret(&'a Env),
    Value(&'a Env, &'a str),
}

pub struct Filled {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// Where each `{{name}}` stands, and its name.
pub fn placeholders(text: &str) -> Vec<(Range<usize>, &str)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(close) = text[at..].find("}}").map(|n| at + n) {
        if let Some(open) = text[at..close].rfind("{{").map(|n| at + n) {
            let name = text[open + 2..close].trim();
            if !name.is_empty() && !name.contains(['{', '}', '\n']) {
                found.push((open..close + 2, name));
            }
        }
        at = close + 2;
    }
    found
}

pub fn is_builtin(name: &str) -> bool {
    BUILTINS.iter().any(|(own, _)| *own == name)
}

impl<'a> Scope<'a> {
    pub fn find(&self, name: &str) -> Option<Found<'a>> {
        if let Some(text) = self.own.get(name) {
            return Some(Found::Script(text));
        }
        if let Some((line, text)) = self.variables.get(name) {
            return Some(Found::File(*line, text));
        }
        if let Some(text) = self.kept.get(name) {
            return Some(Found::Script(text));
        }
        let mut envs = self.envs.iter();
        if let Some(env) = envs.find(|env| env.secrets.iter().any(|own| own == name)) {
            return Some(Found::Secret(env));
        }
        let mut values = self.envs.iter();
        values.find_map(|env| Some(Found::Value(env, env.values.get(name)?)))
    }

    /// The value of `name` with all names in it filled but those of secrets.
    pub fn filled(&self, name: &str) -> Option<String> {
        let mut problems = Vec::new();
        let text = self.text(0, &format!("{{{{{name}}}}}"), &mut problems);
        problems.is_empty().then_some(text)
    }

    /// As `filled`, with secrets as Detached writes them in an answer.
    pub fn for_script(&self, name: &str) -> Option<String> {
        let value = self.filled(name)?;
        let mut text = String::new();
        let mut at = 0;
        for (span, name) in placeholders(&value) {
            text += &format!("{}⟦{name}⟧", &value[at..span.start]);
            at = span.end;
        }
        Some(text + &value[at..])
    }

    /// All of a request but a body that lies in a file.
    pub fn request(&self, request: &Request) -> Result<Filled, Vec<Problem>> {
        let mut problems = Vec::new();
        let mut fill = |line: usize, text: &str| self.text(line, text, &mut problems);
        let url = request.url.iter().map(|(at, part)| fill(*at, part));
        let url: String = url.collect();
        let headers: Vec<_> = request
            .headers
            .iter()
            .map(|(at, name, value)| {
                let name = fill(*at, name);
                let value = match name.eq_ignore_ascii_case("authorization") {
                    true => fill(*at, &basic(value)),
                    false => fill(*at, value),
                };
                (name, value)
            })
            .collect();
        let form = is_form(&headers);
        let newline = match form {
            true => "",
            false if has_type(&headers, "multipart/") => "\r\n",
            false => "\n",
        };
        let body = match &request.body {
            Body::Text(lines) => {
                let mut in_value = false;
                let lines = lines.iter().map(|(at, line)| match form {
                    true => self.form(*at, &form_line(line), &mut in_value, &mut problems),
                    false => self.text(*at, line, &mut problems),
                });
                Some(lines.collect::<Vec<_>>().join(newline))
            }
            _ => None,
        };
        if problems.is_empty() {
            Ok(Filled { url, headers, body })
        } else {
            Err(problems)
        }
    }

    pub fn text(&self, line: usize, text: &str, problems: &mut Vec<Problem>) -> String {
        self.expand(line, text, false, &mut Vec::new(), problems)
    }

    /// A form's text with the values in it encoded; a name that stands for whole pairs is filled as
    /// it is. `in_value` goes from line to line.
    pub fn form(
        &self,
        line: usize,
        text: &str,
        in_value: &mut bool,
        problems: &mut Vec<Problem>,
    ) -> String {
        let pairs = text.split('&').enumerate().map(|(n, pair)| {
            *in_value = pair.contains('=') || n == 0 && *in_value;
            self.expand(line, pair, *in_value, &mut Vec::new(), problems)
        });
        pairs.collect::<Vec<_>>().join("&")
    }

    fn expand<'t>(
        &'t self,
        line: usize,
        text: &'t str,
        encode: bool,
        within: &mut Vec<&'t str>,
        problems: &mut Vec<Problem>,
    ) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (span, name) in placeholders(text) {
            out.push_str(&text[at..span.start]);
            at = span.end;
            let value = self.value(line, name, within, problems);
            // Two braces that meet here would make a secret's name nobody wrote.
            let value = value.and_then(|value| {
                let joins = out.ends_with('{') && value.starts_with('{');
                match joins && !value.starts_with("{{") {
                    true => Err(format!("`{name}` begins with a brace after another one")),
                    false => Ok(value),
                }
            });
            match value {
                Ok(value) if encode => out.push_str(&form_encoded(&value)),
                Ok(value) => out.push_str(&value),
                Err(text) => problems.push(Problem {
                    line,
                    error: true,
                    text,
                    name: Some(name.to_owned()),
                }),
            }
        }
        out + &text[at..]
    }

    fn value<'t>(
        &'t self,
        line: usize,
        name: &'t str,
        within: &mut Vec<&'t str>,
        problems: &mut Vec<Problem>,
    ) -> Result<String, String> {
        if let Some(value) = builtin(name) {
            return Ok(value);
        }
        let (line, text) = match self.find(name) {
            Some(Found::File(line, text)) => (line, text),
            Some(Found::Value(_, text)) => (line, text),
            Some(Found::Secret(_)) => return Ok(format!("{{{{{name}}}}}")),
            // A server must not name a secret that Detached would then fill in.
            Some(Found::Script(text)) if has_secret(text) => {
                return Err(format!(
                    "`{name}` was kept from a response with a secret in it, so it is not sent"
                ));
            }
            Some(Found::Script(text)) => return Ok(text.to_owned()),
            None => return Err(format!("Unknown variable `{name}`")),
        };
        if within.contains(&name) {
            return Err(format!("Variable `{name}` refers to itself"));
        }
        within.push(name);
        let value = self.expand(line, text, false, within, problems);
        within.pop();
        Ok(value)
    }
}

/// Whether a value that a script made has a secret's name in it, or the brace one could begin with.
pub fn has_secret(text: &str) -> bool {
    text.contains("{{") || text.contains('⟦') || text.ends_with('{')
}

fn has_type(headers: &[(String, String)], kind: &str) -> bool {
    headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type") && value.to_ascii_lowercase().starts_with(kind)
    })
}

pub fn is_form(headers: &[(String, String)]) -> bool {
    has_type(headers, "application/x-www-form-urlencoded")
}

/// Percent-encoded, but for the names of secrets: Detached encodes their values.
fn form_encoded(value: &str) -> String {
    let encoded = |text: &str| -> String {
        let byte = |b: u8| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).into()
            }
            _ => format!("%{b:02X}"),
        };
        text.bytes().map(byte).collect()
    };
    let mut out = String::new();
    let mut at = 0;
    for (span, _) in placeholders(value) {
        out += &encoded(&value[at..span.start]);
        out += &value[span.clone()];
        at = span.end;
    }
    out + &encoded(&value[at..])
}

/// `Basic name password` with a colon between the two, while it is still seen where one ends.
fn basic(value: &str) -> String {
    let text = value.trim();
    let Some((scheme, rest)) = text.split_once(char::is_whitespace) else {
        return value.to_owned();
    };
    let rest = rest.trim_start();
    let names = placeholders(rest);
    let mut outside = rest
        .char_indices()
        .filter(|(at, _)| names.iter().all(|(span, _)| !span.contains(at)));
    let has_colon = outside.clone().any(|(_, c)| c == ':');
    let gap = outside.find(|(_, c)| c.is_whitespace());
    match gap {
        Some((at, _)) if !has_colon && scheme.eq_ignore_ascii_case("basic") => {
            format!("Basic {}:{}", &rest[..at], rest[at..].trim_start())
        }
        _ => value.to_owned(),
    }
}

/// `a = 1 & b = 2 &` without the spaces that only set it out.
pub fn form_line(line: &str) -> String {
    let pair = |pair: &str| match pair.split_once('=') {
        Some((name, value)) => format!("{}={}", name.trim(), value.trim()),
        None => pair.trim().to_owned(),
    };
    line.split('&').map(pair).collect::<Vec<_>>().join("&")
}

fn builtin(name: &str) -> Option<String> {
    let seconds = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    };
    match name {
        "$uuid" => Some(uuid()),
        "$timestamp" => Some(seconds().to_string()),
        "$isoTimestamp" => Some(iso_utc(seconds())),
        "$randomInt" => Some((random() % 1000).to_string()),
        _ => None,
    }
}

fn random() -> u64 {
    RandomState::new().hash_one(0)
}

fn uuid() -> String {
    let bits = u128::from(random()) << 64 | u128::from(random());
    let version_4 = bits & !(0xf << 76) & !(0b11 << 62) | 0x4 << 76 | 0b10 << 62;
    let hex = format!("{version_4:032x}");
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    parts.join("-")
}

pub fn iso_utc(seconds: u64) -> String {
    let (hour, minute, second) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    // Days since 0000-03-01, so that a leap day ends its year.
    let days = seconds / 86_400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = era * 400 + year + next;
    format!("{year:04}-{month:02}-{date:02}T{hour:02}:{minute:02}:{second:02}Z")
}
