//! Hides secrets' values in what a server answers as `⟦name⟧`, and puts them back for the person.

use std::collections::BTreeMap;
use std::iter;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

use crate::base64;
use crate::plugins::files::{PartKind, RunResult};

/// The least length of a sent secret that is hidden, in characters.
pub(super) const MIN_SECRET_LEN: usize = 4;
/// One that was not sent is hidden from this length on: `true` or a port would break most answers.
const MIN_UNSENT_LEN: usize = 8;
/// `\ud83d\ude00`, the longest form of a character.
const LONGEST_FORM: usize = 12;

pub(super) struct Redactor {
    /// What to look for and the secret's name, the longest first.
    needles: Vec<(String, String)>,
    /// Which needles may start with a byte.
    starts: Vec<Vec<usize>>,
}

impl Redactor {
    pub fn new(sent: &BTreeMap<String, String>, others: &BTreeMap<String, String>) -> Self {
        let long = |value: &str, least| value.chars().count() >= least;
        let sent = sent.iter().filter(|(_, v)| long(v, MIN_SECRET_LEN));
        let others = others.iter().filter(|(_, v)| long(v, MIN_UNSENT_LEN));
        let mut needles = Vec::new();
        for (name, value) in sent.chain(others) {
            // A value kept with its line end comes back without it.
            let trimmed = value.trim();
            let bare = (trimmed != value && long(trimmed, MIN_UNSENT_LEN)).then_some(trimmed);
            for value in iter::once(value.as_str()).chain(bare) {
                needles.extend(forms(value).into_iter().map(|form| (form, name.clone())));
            }
        }
        Self::of(needles)
    }

    fn of(mut needles: Vec<(String, String)>) -> Self {
        // Stable, so that a value two secrets share goes by the name of the sent one.
        needles.sort_by_key(|(needle, _)| std::cmp::Reverse(needle.len()));
        let mut starts = vec![Vec::new(); 256];
        for (ix, (needle, _)) in needles.iter().enumerate() {
            let Some(c) = needle.chars().next() else {
                continue;
            };
            let mut utf8 = [0; 4];
            let mut first = vec![c.encode_utf8(&mut utf8).as_bytes()[0], b'%', b'\\', b'&'];
            if c == ' ' {
                first.push(b'+');
            }
            first.sort_unstable();
            first.dedup();
            for byte in first {
                starts[byte as usize].push(ix);
            }
        }
        Self { needles, starts }
    }

    /// Hides `text` too, as a form of `name`: a Basic header has the user in it.
    pub fn and(self, name: &str, text: &str) -> Self {
        let mut needles = self.needles;
        needles.push((text.to_owned(), name.to_owned()));
        Self::of(needles)
    }

    pub fn text(&self, text: &str) -> String {
        String::from_utf8_lossy(&self.bytes(text.as_bytes(), false)).into_owned()
    }

    /// Of a `cut` text also the beginning of a value at its end is taken away.
    pub fn bytes(&self, text: &[u8], cut: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            let mut found = self.starts[rest[0] as usize].iter().filter_map(|&ix| {
                let (needle, name) = &self.needles[ix];
                Some((matched(needle, rest, cut)?, name))
            });
            match found.next() {
                Some((Some(len), name)) => {
                    out.extend_from_slice(marker(name).as_bytes());
                    at += len;
                }
                Some((None, _)) => break,
                None => {
                    out.push(rest[0]);
                    at += 1;
                }
            }
        }
        out
    }
}

/// Puts the marks that stand outside of quotes, as for a number, into quotes with what is around
/// them, so that JSON stays JSON.
pub(super) fn quote_marks(json: &str) -> String {
    static PARTS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""(?:[^"\\]|\\.)*"|[\w.+-]*(?:⟦[^⟧]*⟧[\w.+-]*)+"#).unwrap());
    let quoted = PARTS.replace_all(json, |part: &Captures| match part[0].starts_with('"') {
        true => part[0].to_owned(),
        false => Value::from(&part[0]).to_string(),
    });
    quoted.into_owned()
}

/// The value itself and its Base64, alone or in the middle of a longer text.
fn forms(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let mut forms = vec![value.to_owned()];
    if value.is_ascii() {
        // UTF-16, in both orders.
        forms.push(value.chars().flat_map(|c| [c, '\0']).collect());
        forms.push(value.chars().flat_map(|c| ['\0', c]).collect());
    }
    for encode in [base64::encode, base64::encode_url_no_pad] {
        forms.push(encode(bytes).trim_end_matches('=').to_owned());
        for before in 0..3 {
            let shifted = encode(&[&vec![0; before][..], bytes].concat());
            // Only the characters that no neighbor has a part in.
            let whole = (before * 8).div_ceil(6)..(before + bytes.len()) * 8 / 6;
            forms.push(shifted[whole].to_owned());
        }
    }
    forms.sort();
    forms.dedup();
    forms.retain(|form| form.len() >= MIN_SECRET_LEN);
    forms
}

/// How much of `text` is `needle`, each character as it is or escaped for a URL, JSON or HTML;
/// `Some(None)` when a cut text ends inside of it.
fn matched(needle: &str, text: &[u8], cut: bool) -> Option<Option<usize>> {
    // `\\` is one escaped backslash or two of them, so both readings are tried.
    let read = |longest: bool| {
        let mut end = 0;
        for c in needle.chars() {
            let rest = &text[end..];
            if cut && ends_inside(rest) {
                return Some(None);
            }
            let lengths = lengths(c, rest);
            end += if longest {
                lengths.max()
            } else {
                lengths.min()
            }?;
        }
        Some(Some(end))
    };
    read(true).or_else(|| read(false))
}

fn ends_inside(rest: &[u8]) -> bool {
    match rest.first() {
        None => true,
        Some(first) => {
            rest.len() < LONGEST_FORM && (matches!(first, b'%' | b'\\' | b'&') || *first >= 0x80)
        }
    }
}

/// The lengths of `c` at the beginning of `text`, by its forms.
fn lengths(c: char, text: &[u8]) -> impl Iterator<Item = usize> {
    let mut utf8 = [0; 4];
    let utf8 = c.encode_utf8(&mut utf8).as_bytes();
    let raw = text.starts_with(utf8).then_some(utf8.len());
    let plus = (c == ' ' && text.first() == Some(&b'+')).then_some(1);
    let mut percent = None;
    let mut named = None;
    match text.first() {
        Some(b'%') => {
            let same = |(at, byte): (usize, &u8)| {
                text.get(at * 3) == Some(&b'%') && hex(text, at * 3 + 1, 2) == Some((*byte).into())
            };
            percent = utf8.iter().enumerate().all(same).then_some(utf8.len() * 3);
        }
        Some(b'\\') => named = json_escape(c, text),
        Some(b'&') => {
            let forms: &[&[u8]] = match c {
                '&' => &[b"&amp;", b"&#38;"],
                '<' => &[b"&lt;", b"&#60;"],
                '>' => &[b"&gt;", b"&#62;"],
                '"' => &[b"&quot;", b"&#34;"],
                '\'' => &[b"&#39;", b"&#x27;", b"&apos;"],
                _ => &[],
            };
            named = (forms.iter().find(|form| text.starts_with(form))).map(|form| form.len());
        }
        _ => {}
    }
    [raw, plus, percent, named].into_iter().flatten()
}

fn json_escape(c: char, text: &[u8]) -> Option<usize> {
    if text.get(1) == Some(&b'u') {
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        let same = |(at, unit): (usize, &u16)| {
            text.get(at * 6..at * 6 + 2) == Some(b"\\u")
                && hex(text, at * 6 + 2, 4) == Some((*unit).into())
        };
        return units
            .iter()
            .enumerate()
            .all(same)
            .then_some(units.len() * 6);
    }
    let short = match c {
        '\n' => b'n',
        '\r' => b'r',
        '\t' => b't',
        '\u{8}' => b'b',
        '\u{c}' => b'f',
        '"' | '\\' | '/' => c as u8,
        _ => return None,
    };
    (text.get(1) == Some(&short)).then_some(2)
}

fn hex(text: &[u8], at: usize, len: usize) -> Option<u32> {
    let digits = std::str::from_utf8(text.get(at..at + len)?).ok()?;
    u32::from_str_radix(digits, 16).ok()
}

pub(super) fn marker(name: &str) -> String {
    format!("⟦{name}⟧")
}

/// Puts the values back in place of `⟦name⟧`.
pub(super) fn unmask_run(result: &mut RunResult, values: &BTreeMap<String, String>) {
    let plain = |text: &mut String| *text = unmask(text, |name| values.get(name).cloned());
    let json = |text: &mut String| {
        *text = unmask(text, |name| {
            let quoted = serde_json::to_string(values.get(name)?).ok()?;
            Some(quoted[1..quoted.len() - 1].to_owned())
        });
    };
    plain(&mut result.title);
    for part in &mut result.parts {
        plain(&mut part.title);
        if let Some(text) = &mut part.text {
            match part.kind {
                PartKind::Json => json(text),
                _ => plain(text),
            }
        }
        part.columns.iter_mut().for_each(plain);
        part.rows.iter_mut().flatten().for_each(plain);
    }
}

fn unmask(text: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split('⟦');
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        let known = part
            .split_once('⟧')
            .and_then(|(name, after)| Some((value(name)?, after)));
        match known {
            Some((value, after)) => {
                out.push_str(&value);
                out.push_str(after);
            }
            None => {
                out.push('⟦');
                out.push_str(part);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets(all: &[(&str, &str)]) -> BTreeMap<String, String> {
        let own = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        all.iter().map(own).collect()
    }

    fn redactor(all: &[(&str, &str)]) -> Redactor {
        Redactor::new(&secrets(all), &BTreeMap::new())
    }

    #[test]
    fn a_value_is_found_in_every_form_and_mix_of_forms() {
        let value = "a/b+c \"é😀\"&\n<z>\\";
        let hide = redactor(&[("T", value)]);
        let ascii = r#"a\/b+c \"\u00e9\ud83d\uDE00\"\u0026\n\u003cz\u003e\\"#;
        let url = "a%2Fb%2Bc%20%22%C3%A9%f0%9f%98%80%22%26%0A%3Cz%3E%5C";
        let half = "a/b%2bc+%22é😀%22&%0A%3Cz%3E%5c";
        let html = "a/b+c &quot;é😀&#34;&amp;\n&lt;z&gt;\\";
        let json = serde_json::to_string(value).unwrap();
        for form in [value, ascii, url, half, html, &json[1..json.len() - 1]] {
            assert_eq!(hide.text(&format!("<{form}>")), "<⟦T⟧>", "{form}");
        }
        let query = base64::encode(value.as_bytes()).replace('/', "%2F");
        assert_eq!(hide.text(query.trim_end_matches('=')), "⟦T⟧");
    }

    #[test]
    fn base64_with_the_value_in_its_middle_and_utf_16_do_not_give_it_away() {
        let value = "hunter2-secret";
        let hide = redactor(&[("P", value)]);
        for before in ["", "u", "us", "user:", "{\"password\":\""] {
            let whole = format!("{before}{value}\"}}");
            for form in [
                base64::encode(whole.as_bytes()),
                base64::encode_url_no_pad(whole.as_bytes()),
            ] {
                let shown = hide.text(&form);
                assert!(shown.contains("⟦P⟧"), "{shown}");
                let left = shown.replace("⟦P⟧", "").len();
                assert!(left <= (before.len() + 2) * 4 / 3 + 6, "{shown}");
            }
        }
        for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
            let text: Vec<u8> = value.encode_utf16().flat_map(bytes).collect();
            assert_eq!(hide.bytes(&text, false), "⟦P⟧".as_bytes());
        }
    }

    #[test]
    fn the_longer_value_wins_and_a_name_is_not_searched() {
        let hide = redactor(&[("LONG", "abcd1234"), ("SHORT", "abcd"), ("X", "LONG")]);
        assert_eq!(hide.text("abcd1234 abcd LONG"), "⟦LONG⟧ ⟦SHORT⟧ ⟦X⟧");
    }

    #[test]
    fn a_cut_text_does_not_end_with_the_beginning_of_a_value() {
        let hide = redactor(&[("T", "secret/value")]);
        for end in ["s", "secret", "secret/valu", "secret%2", "secret\\"] {
            let shown = hide.bytes(format!("text {end}").as_bytes(), true);
            assert_eq!(String::from_utf8(shown).unwrap(), "text ", "{end}");
        }
        assert_eq!(
            hide.bytes(b"text secret/value", true),
            "text ⟦T⟧".as_bytes()
        );
        assert_eq!(hide.text("text secret"), "text secret");
    }

    #[test]
    fn what_was_not_sent_is_hidden_only_when_it_is_long() {
        let others = secrets(&[("DEBUG", "true"), ("KEY", "long-enough")]);
        let hide = Redactor::new(&secrets(&[("PIN", "1234")]), &others);
        assert_eq!(
            hide.text(r#"{"ok":true,"pin":"1234","key":"long-enough"}"#),
            r#"{"ok":true,"pin":"⟦PIN⟧","key":"⟦KEY⟧"}"#
        );
    }

    #[test]
    fn values_come_back_once_and_keep_json_valid() {
        let values = secrets(&[("A", "x\"⟦B⟧"), ("B", "b")]);
        let part = |kind| crate::plugins::files::Part {
            title: String::new(),
            kind,
            text: Some("{\"k\":\"⟦A⟧⟦no⟧\"}".into()),
            columns: Vec::new(),
            rows: Vec::new(),
            truncated: None,
        };
        let mut result = RunResult {
            title: "⟦B⟧ ⟦".into(),
            parts: vec![part(PartKind::Json), part(PartKind::Text)],
            ..Default::default()
        };
        unmask_run(&mut result, &values);
        assert_eq!(result.title, "b ⟦");
        let text = |ix: usize| result.parts[ix].text.as_deref().unwrap();
        assert_eq!(text(0), "{\"k\":\"x\\\"⟦B⟧⟦no⟧\"}");
        assert_eq!(text(1), "{\"k\":\"x\"⟦B⟧⟦no⟧\"}");
    }
}
