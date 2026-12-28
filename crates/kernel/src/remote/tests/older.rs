//! What is built elsewhere and still talks to this build: the phone app, and Detached 0.11.3 on another computer.
//! Each sample is a message they send or read. This build reads it and writes it back whole.
//! `"key?"` is one the reader does without when it is empty. `within` says what a part of a message travels in.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Error, Map, Value};

use crate::calls::{Call, Reply, Request, Response};
use crate::pty;
use crate::remote::projection::{Control, Frame};
use crate::remote::{Welcome, devices};

#[derive(Deserialize)]
struct Older {
    within: Map<String, Value>,
    samples: Vec<Map<String, Value>>,
}

impl Older {
    /// The message that carries `part`, in the place of "@".
    fn whole<'a>(&'a self, kind: &'a str, part: Value) -> (&'a str, Value) {
        match self.within.get(kind).and_then(Value::as_object) {
            Some(outer) => {
                let (kind, outer) = outer.iter().next().unwrap();
                self.whole(kind, put(outer, &part))
            }
            None => (kind, part),
        }
    }
}

fn put(outer: &Value, part: &Value) -> Value {
    match outer {
        Value::Object(map) => {
            let keys = map
                .iter()
                .map(|(key, value)| (key.clone(), put(value, part)));
            Value::Object(keys.collect())
        }
        Value::Array(rows) => rows.iter().map(|row| put(row, part)).collect(),
        Value::String(s) if s == "@" => part.clone(),
        value => value.clone(),
    }
}

fn again<T: Serialize + DeserializeOwned>(sample: &Value) -> Result<Value, Error> {
    serde_json::to_value(serde_json::from_value::<T>(sample.clone())?)
}

fn read(kind: &str, sample: &Value) -> Result<Value, Error> {
    match kind {
        "request" => again::<Request>(sample),
        "call" => again::<Call>(sample),
        "control" => again::<Control>(sample),
        "ptyControl" => again::<pty::Control>(sample),
        "welcome" => again::<Welcome>(sample),
        "frame" => again::<Frame>(sample),
        "response" => again::<Response>(sample),
        "reply" => again::<Reply>(sample),
        "ptyEvent" => again::<pty::Event>(sample),
        "knock" => again::<Result<devices::Knock, String>>(sample),
        "deviceReply" => again::<Result<devices::Reply, String>>(sample),
        kind => panic!("no such message: {kind}"),
    }
}

fn plain(sample: &Value) -> Value {
    match sample {
        Value::Object(map) => {
            let bare =
                |(key, value): (&String, _)| (key.trim_end_matches('?').into(), plain(value));
            Value::Object(map.iter().map(bare).collect::<Map<_, _>>())
        }
        Value::Array(rows) => rows.iter().map(plain).collect(),
        value => value.clone(),
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty(),
        Value::Array(rows) => rows.is_empty(),
        Value::Object(map) => map.values().all(is_empty),
        Value::Bool(true) => false,
    }
}

/// Where `back` lacks something of `sample`.
fn lost(sample: &Value, back: &Value, at: &str) -> Option<String> {
    match (sample, back) {
        (Value::Object(sample), Value::Object(back)) => sample.iter().find_map(|(key, value)| {
            let name = key.trim_end_matches('?');
            let at = format!("{at}.{name}");
            match back.get(name) {
                Some(back) => lost(value, back, &at),
                None if name != key && is_empty(value) => None,
                None => Some(at),
            }
        }),
        (Value::Array(sample), Value::Array(back)) if sample.len() == back.len() => {
            let mut rows = sample.iter().zip(back);
            rows.find_map(|(sample, back)| lost(sample, back, at))
        }
        _ if sample == back => None,
        _ => Some(format!("{at}, {sample}, which comes back as {back}")),
    }
}

fn check(who: &str, samples: &str) {
    let older: Older = serde_json::from_str(samples).unwrap();
    let mut wrong = vec![];
    for (part, sample) in older.samples.iter().flatten() {
        let (kind, whole) = older.whole(part, sample.clone());
        let fault = match read(kind, &plain(&whole)) {
            Err(error) => format!("this build does not read it: {error}"),
            Ok(back) => match lost(&whole, &back, kind) {
                Some(at) => format!("this build has lost {at}"),
                None => continue,
            },
        };
        let sample = plain(sample);
        wrong.push(format!(
            "{who} still sends or reads this {part}, and {fault}\n    {sample}"
        ));
    }
    let all = older.samples.len();
    assert!(all > 0);
    assert!(
        wrong.is_empty(),
        "{} of {all}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_phone_app_is_still_understood() {
    check("The phone app", include_str!("older/phone.json"));
}

#[test]
fn detached_0_11_3_is_still_understood() {
    check("Detached 0.11.3", include_str!("older/0.11.3.json"));
}
