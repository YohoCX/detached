//! The values of a script and what they can do alone.

use std::cmp::Ordering;
use std::rc::Rc;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use ring::{digest, hmac};
use serde_json::Value;

#[derive(Clone)]
pub enum Js {
    /// Also for a number that is none.
    Undefined,
    Data(Rc<Value>),
    Function(Rc<Function>),
    /// What Detached gives, by its path.
    Host(&'static str),
    Hash(Rc<Hash>),
}

pub struct Function {
    pub params: Vec<String>,
    /// The token its body begins with.
    pub body: usize,
    pub is_block: bool,
    pub names: Rc<Vec<(String, Js)>>,
}

#[derive(Clone)]
pub struct Hash {
    /// As `crypto.sha256`.
    pub kind: &'static str,
    pub key: Option<String>,
    pub text: String,
    pub sum: Option<Vec<u8>>,
}

pub fn data(value: impl Into<Value>) -> Js {
    Js::Data(Rc::new(value.into()))
}

pub fn number(n: f64) -> Js {
    match n {
        n if n.is_nan() => Js::Undefined,
        // `3`, not `3.0`; from 2^53 on a float skips integers.
        n if n.fract() == 0.0 && n.abs() < 9e15 => data(n as i64),
        n => data(n),
    }
}

pub fn list(all: impl IntoIterator<Item = Js>) -> Js {
    data(all.into_iter().map(|js| js.json()).collect::<Value>())
}

impl Js {
    pub fn value(&self) -> &Value {
        match self {
            Self::Data(value) => value,
            _ => &Value::Null,
        }
    }

    pub fn json(&self) -> Value {
        self.value().clone()
    }

    pub fn text(&self) -> String {
        match (self, self.value()) {
            (Self::Undefined, _) => "undefined".into(),
            (_, Value::String(text)) => text.clone(),
            (_, value) => value.to_string(),
        }
    }

    pub fn is_nothing(&self) -> bool {
        matches!(self, Self::Undefined) || matches!(self, Self::Data(value) if value.is_null())
    }

    pub fn is_true(&self) -> bool {
        match self.value() {
            Value::Null => !matches!(self, Self::Undefined | Self::Data(_)),
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64() != Some(0.0),
            Value::String(text) => !text.is_empty(),
            _ => true,
        }
    }

    pub fn number(&self) -> f64 {
        match self.value() {
            Value::Null if matches!(self, Self::Data(_)) => 0.0,
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
            Value::String(text) if text.trim().is_empty() => 0.0,
            // Rust reads `inf` and `nan` too.
            Value::String(text) if !text.contains(['n', 'N']) => {
                text.trim().parse().unwrap_or(f64::NAN)
            }
            _ => f64::NAN,
        }
    }

    /// Whether it has the name of a secret in place of the value.
    pub fn is_secret(&self) -> bool {
        self.value().as_str().is_some_and(|text| text.contains('⟦'))
    }

    fn equals(&self, other: &Self, is_strict: bool) -> Result<bool, String> {
        if self.is_nothing() || other.is_nothing() {
            let same = matches!(self, Self::Undefined) == matches!(other, Self::Undefined);
            return Ok(self.is_nothing() && other.is_nothing() && (same || !is_strict));
        }
        Ok(match (self.value(), other.value()) {
            (Value::String(a), Value::String(b)) if a.is_empty() || b.is_empty() => a == b,
            _ if self.is_secret() || other.is_secret() => return Err(COMPARED.into()),
            (Value::Array(_) | Value::Object(_) | Value::Null, _) => false,
            (Value::Number(_), Value::Number(_)) => self.number() == other.number(),
            (a, b) if is_strict || (a.is_string() && b.is_string()) => a == b,
            _ => self.number() == other.number(),
        })
    }

    pub fn binary(&self, mark: &str, other: &Self) -> Result<Self, String> {
        let (a, b) = (self.number(), other.number());
        let plain =
            |js: &Self| js.is_nothing() || js.value().is_number() || js.value().is_boolean();
        let order = match (self.value(), other.value()) {
            (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
            _ => a.partial_cmp(&b),
        };
        Ok(match mark {
            "===" | "==" => data(self.equals(other, mark == "===")?),
            "!==" | "!=" => data(!self.equals(other, mark == "!==")?),
            "+" if plain(self) && plain(other) => number(a + b),
            "+" => data(self.text() + &other.text()),
            "-" => number(a - b),
            "*" => number(a * b),
            "/" => number(a / b),
            "%" => number(a % b),
            _ if self.is_secret() || other.is_secret() => return Err(COMPARED.into()),
            "<" => data(order.is_some_and(Ordering::is_lt)),
            "<=" => data(order.is_some_and(Ordering::is_le)),
            ">" => data(order.is_some_and(Ordering::is_gt)),
            _ => data(order.is_some_and(Ordering::is_ge)),
        })
    }

    pub fn member(&self, name: &str) -> Result<Self, String> {
        let place = || name.parse::<usize>().ok();
        let found = match self.value() {
            _ if self.is_nothing() => return Err(format!("There is nothing to take `{name}` of")),
            _ if self.is_secret() => return Err(COMPARED.into()),
            Value::Array(all) if name == "length" => return Ok(data(all.len())),
            Value::String(text) if name == "length" => return Ok(data(text.chars().count())),
            Value::Array(all) => place().and_then(|at| all.get(at)).cloned(),
            Value::String(text) => {
                let c = place().and_then(|at| text.chars().nth(at));
                c.map(|c| c.to_string().into())
            }
            value => value.get(name).cloned(),
        };
        Ok(found.map_or(Self::Undefined, data))
    }

    /// All methods but those that call a function back.
    pub fn method(&self, name: &str, args: &[Self]) -> Result<Self, String> {
        let first = args.first().unwrap_or(&Self::Undefined);
        let word = first.text();
        let keeps = matches!(name, "trim" | "replace" | "split" | "join");
        if !keeps && (first.is_secret() || self.is_secret()) {
            return Err(COMPARED.into());
        }
        if let Self::Hash(hash) = self {
            return Hash::clone(hash).method(name, word);
        }
        Ok(match (self.value(), name) {
            (Value::String(own), "trim") => data(own.trim()),
            (Value::String(own), "replace") => {
                let new = args.get(1).unwrap_or(&Self::Undefined).text();
                data(own.replacen(&word, &new, 1))
            }
            (Value::String(own), "split") if word.is_empty() => {
                list(own.chars().map(|c| data(c.to_string())))
            }
            (Value::String(own), "split") => list(own.split(&word).map(data)),
            (Value::String(own), "includes") => data(own.contains(&word)),
            (Value::String(own), "startsWith") => data(own.starts_with(&word)),
            (Value::String(own), "endsWith") => data(own.ends_with(&word)),
            (Value::String(own), "slice" | "substring") => data(cut(own, args, name == "slice")),
            (Value::String(own), "toLowerCase") => data(own.to_lowercase()),
            (Value::String(own), "toUpperCase") => data(own.to_uppercase()),
            (Value::Array(all), "includes") => {
                let mut same = all.iter().map(|one| data(one.clone()).equals(first, true));
                data(same.find(|same| *same != Ok(false)).unwrap_or(Ok(false))?)
            }
            (Value::Array(all), "join") => {
                let text = |one: &Value| match one {
                    Value::Null => String::new(),
                    one => data(one.clone()).text(),
                };
                let mark = if args.is_empty() { "," } else { &word };
                data(all.iter().map(text).collect::<Vec<_>>().join(mark))
            }
            _ => return Err(format!("This value has no `{name}`")),
        })
    }
}

const COMPARED: &str = "A script has only the name of a secret, it cannot compare, cut or hash it";

impl Hash {
    fn method(mut self, name: &str, word: String) -> Result<Js, String> {
        let hex = |sum: &Vec<u8>| {
            sum.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        match (name, &self.sum) {
            ("toHex", Some(sum)) => return Ok(data(hex(sum))),
            ("toBase64", Some(sum)) => return Ok(data(BASE64_STANDARD.encode(sum))),
            ("withTextSecret", None) => self.key = Some(word),
            ("updateWithText", None) => self.text += &word,
            ("digest", None) => self.sum = Some(self.digest()?),
            _ => return Err(format!("A hash has no `{name}` here")),
        }
        Ok(Js::Hash(Rc::new(self)))
    }

    fn digest(&self) -> Result<Vec<u8>, String> {
        let text = self.text.as_bytes();
        let sum = |kind| digest::digest(kind, text).as_ref().to_vec();
        Ok(match (self.kind, &self.key) {
            ("crypto.md5", None) => <md5::Md5 as md5::Digest>::digest(text).to_vec(),
            ("crypto.sha1", None) => sum(&digest::SHA1_FOR_LEGACY_USE_ONLY),
            ("crypto.sha256", None) => sum(&digest::SHA256),
            ("crypto.hmac.sha256", Some(key)) => {
                let key = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
                hmac::sign(&key, text).as_ref().to_vec()
            }
            _ => return Err("Only an HMAC takes `withTextSecret`, and it needs one".into()),
        })
    }
}

/// `slice`, or `substring`, which swaps its ends in place of counting from the last.
fn cut(text: &str, args: &[Js], is_slice: bool) -> String {
    let count = text.chars().count() as f64;
    let place = |at: usize, usual: f64| match args.get(at).map_or(f64::NAN, Js::number) {
        n if n.is_nan() => usual,
        n if n < 0.0 && is_slice => (count + n).max(0.0),
        n => n.clamp(0.0, count),
    };
    let (mut from, mut to) = (place(0, 0.0), place(1, count));
    if from > to && !is_slice {
        (from, to) = (to, from);
    }
    let len = (to - from).max(0.0) as usize;
    text.chars().skip(from as usize).take(len).collect()
}

pub fn parse_int(text: &str, radix: f64) -> f64 {
    let radix = if (2.0..=36.0).contains(&radix) {
        radix as u32
    } else {
        10
    };
    let text = text.trim_start();
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let digits: Vec<_> = digits.chars().map_while(|c| c.to_digit(radix)).collect();
    let more = |n, digit: &u32| n * f64::from(radix) + f64::from(*digit);
    match digits.iter().fold(0.0, more) {
        _ if digits.is_empty() => f64::NAN,
        n if text.starts_with('-') => -n,
        n => n,
    }
}
