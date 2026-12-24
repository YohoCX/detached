//! The scripts around a request: `< {% … %}` before it and `> {% … %}` after it.

mod lex;
mod run;
mod value;

#[cfg(test)]
mod tests;

use super::Values;
use super::fill::Scope;
use run::{HOLE, Stop, run};
use value::{Js, data};

pub use lex::{Kind, lex};

/// A script of the file.
#[derive(Debug)]
pub struct Script {
    /// Where its text begins: the line, and the place in it in bytes.
    pub line: usize,
    pub column: usize,
    pub text: String,
    /// What it does, or the line and the words of the first thing that is not understood.
    pub read: Result<Notes, (usize, String)>,
}

/// What a script does, without a run.
#[derive(Debug, Default)]
pub struct Notes {
    /// The names of `client.global.set` and of `request.variables.set`.
    pub sets: Vec<String>,
    pub own: Vec<String>,
    /// The names of `client.global.get`.
    pub gets: Vec<String>,
    /// In words.
    pub steps: Vec<String>,
}

impl Notes {
    fn add(&mut self, path: &str, args: &[Js], in_test: bool) {
        let text = args.first().map(Js::text).unwrap_or_default();
        let is_known = args.first().is_some_and(|name| name.value().is_string());
        let name = Some(text.clone()).filter(|name| is_known && !name.contains(HOLE));
        let called = name.clone().unwrap_or_else(|| "a variable".into());
        let step = match path {
            "client.global.set" => {
                self.sets.extend(name);
                format!("sets {called}")
            }
            "request.variables.set" => {
                self.own.extend(name);
                format!("sets {called}")
            }
            "client.global.get" => return self.gets.extend(name),
            "client.global.clear" => format!("clears {called}"),
            "client.test" => format!("checks “{text}”"),
            "client.assert" if in_test => return,
            "client.assert" => match args.get(1).map(Js::value) {
                Some(message) if message.is_string() => format!("checks “{}”", args[1].text()),
                _ => "checks the answer".into(),
            },
            _ => return,
        };
        if !self.steps.contains(&step) {
            self.steps.push(step);
        }
    }
}

/// The answer, as a script has it.
pub struct Response {
    status: u64,
    body: Js,
    headers: Vec<(String, String)>,
}

impl Response {
    pub fn new(status: u64, body: Option<&str>, headers: Vec<(String, String)>) -> Self {
        let body = body.unwrap_or_default();
        let json = serde_json::from_str::<serde_json::Value>(body);
        Self {
            status,
            body: json.map_or_else(|_| data(body), data),
            headers,
        }
    }

    fn header(&self, name: &str) -> Option<String> {
        let mut headers = self.headers.iter();
        let found = headers.find(|(own, _)| own.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.clone())
    }
}

/// What a script may ask for.
#[derive(Clone, Copy)]
pub struct Around<'a> {
    pub scope: Scope<'a>,
    /// None before the request.
    pub response: Option<&'a Response>,
}

/// What the scripts around one request made.
#[derive(Default)]
pub struct Made {
    pub globals: Values,
    /// For this request alone.
    pub own: Values,
    /// Each check, and why it failed.
    pub checks: Vec<(String, Option<String>)>,
    pub log: Vec<String>,
    /// Names that were set to nothing.
    pub missed: Vec<String>,
}

impl Script {
    pub fn new(text: String, (line, column): (usize, usize), is_after: bool) -> Self {
        let empty = Response::new(0, None, Vec::new());
        let around = Around {
            scope: Scope::default(),
            response: is_after.then_some(&empty),
        };
        let read = run(&text, around, &mut Made::default(), false);
        Self {
            read: read.map_err(|stop| (line + stop.line, stop.why)),
            line,
            column,
            text,
        }
    }

    /// Whether it came to its end; if not, a failed check says why.
    pub fn run(&self, around: Around, made: &mut Made) -> bool {
        let Err(Stop { line, why }) = run(&self.text, around, made, true) else {
            return true;
        };
        let place = format!("Script, line {}", self.line + line);
        made.checks.push((place, Some(why)));
        false
    }
}
