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
}

impl Env {
    pub fn list(answer: &Value) -> Vec<Self> {
        let list = answer["environments"].as_array().into_iter().flatten();
        list.map(|env| Self {
            name: plain(&env["name"]),
            values: env["values"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| (name.clone(), plain(value)))
                .collect(),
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

pub struct Scope<'a> {
    pub variables: &'a BTreeMap<String, (usize, String)>,
    pub kept: &'a Values,
    pub envs: &'a [Env],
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

impl Scope<'_> {
    /// All of a request but a body that lies in a file.
    pub fn request(&self, request: &Request) -> Result<Filled, Vec<Problem>> {
        let mut problems = Vec::new();
        let mut fill = |line: usize, text: &str| self.text(line, text, &mut problems);
        let url = request.url.iter().map(|(at, part)| fill(*at, part));
        let url: String = url.collect();
        let headers: Vec<_> = request
            .headers
            .iter()
            .map(|(at, name, value)| (fill(*at, name), fill(*at, value)))
            .collect();
        let has_type = |kind: &str| {
            headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("content-type")
                    && value.to_ascii_lowercase().starts_with(kind)
            })
        };
        let form = has_type("application/x-www-form-urlencoded");
        let newline = match form {
            true => "",
            false if has_type("multipart/") => "\r\n",
            false => "\n",
        };
        let body = match &request.body {
            Body::Text(lines) => {
                let lines = lines.iter().map(|(at, line)| match form {
                    true => fill(*at, &form_line(line)),
                    false => fill(*at, line),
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
        self.expand(line, text, &mut Vec::new(), problems)
    }

    fn expand<'t>(
        &'t self,
        line: usize,
        text: &'t str,
        within: &mut Vec<&'t str>,
        problems: &mut Vec<Problem>,
    ) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (span, name) in placeholders(text) {
            out.push_str(&text[at..span.start]);
            at = span.end;
            match self.value(line, name, within, problems) {
                Ok(value) => out.push_str(&value),
                Err(text) => problems.push(Problem {
                    line,
                    error: true,
                    text,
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
        let (line, text) = if let Some((line, text)) = self.variables.get(name) {
            (*line, text)
        } else if let Some(text) = self.kept.get(name) {
            // A server must not name a secret that Detached would then fill in.
            if text.contains("{{") || text.contains('⟦') {
                return Err(format!(
                    "`{name}` was kept from a response with a secret in it, so it is not sent"
                ));
            }
            return Ok(text.clone());
        } else if self
            .envs
            .iter()
            .any(|e| e.secrets.iter().any(|s| s == name))
        {
            return Ok(format!("{{{{{name}}}}}"));
        } else if let Some(text) = self.envs.iter().find_map(|e| e.values.get(name)) {
            (line, text)
        } else {
            return Err(format!("Unknown variable `{name}`"));
        };
        if within.contains(&name) {
            return Err(format!("Variable `{name}` refers to itself"));
        }
        within.push(name);
        let value = self.expand(line, text, within, problems);
        within.pop();
        Ok(value)
    }
}

/// `a = 1 & b = 2 &` without the spaces that only set it out.
fn form_line(line: &str) -> String {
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
