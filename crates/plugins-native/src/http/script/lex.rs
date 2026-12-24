//! The words of JavaScript, also good for the colors of JSON.

use std::ops::Range;

/// A longer mark stands before the one it begins with.
const MARKS: [&str; 33] = [
    "...", "===", "!==", "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.", "{", "}", "(", ")",
    "[", "]", ".", ",", ";", ":", "?", "<", ">", "+", "-", "*", "/", "%", "!", "=", "`",
];

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Name,
    Number(f64),
    /// Also a piece of a template, which is a "`", pieces, values between `${` and `}`, and a "`".
    Text(String),
    Mark(&'static str),
    Comment,
    Odd,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: Kind,
    pub span: Range<usize>,
    /// From 0, as `column`, which is in bytes.
    pub line: usize,
    pub column: usize,
}

pub fn lex(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let (mut at, mut line, mut line_start) = (0, 0, 0);
    let mut open = Vec::new();
    while at < text.len() {
        let rest = &text[at..];
        let (kind, len) = match open.last() {
            Some('`') => in_template(rest),
            _ => token(rest),
        };
        match kind {
            Some(Kind::Mark("{" | "${")) => open.push('{'),
            Some(Kind::Mark("}")) => drop(open.pop()),
            Some(Kind::Mark("`")) if open.last() == Some(&'`') => drop(open.pop()),
            Some(Kind::Mark("`")) => open.push('`'),
            _ => {}
        }
        tokens.extend(kind.map(|kind| Token {
            kind,
            span: at..at + len,
            line,
            column: at - line_start,
        }));
        if let Some(last) = rest[..len].rfind('\n') {
            line += rest[..len].matches('\n').count();
            line_start = at + last + 1;
        }
        at += len;
    }
    tokens
}

/// What `rest` begins with, `None` for spaces, and its length.
fn token(rest: &str) -> (Option<Kind>, usize) {
    let run = |goes_on: fn(char) -> bool| rest.find(|c| !goes_on(c)).unwrap_or(rest.len());
    let in_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    match rest.chars().next().unwrap_or(' ') {
        c if c.is_whitespace() => (None, run(char::is_whitespace)),
        '/' if rest.starts_with("//") => (Some(Kind::Comment), run(|c| c != '\n')),
        '/' if rest.starts_with("/*") => match rest[2..].find("*/") {
            Some(end) => (Some(Kind::Comment), end + 4),
            None => (Some(Kind::Odd), rest.len()),
        },
        quote @ ('"' | '\'') => {
            let (text, len) = text(&rest[1..], |rest| rest.starts_with([quote, '\n']));
            match rest[1 + len..].starts_with(quote) {
                true => (Some(Kind::Text(text)), len + 2),
                false => (Some(Kind::Odd), len + 1),
            }
        }
        c if c.is_ascii_digit() => {
            let len = run(|c| c.is_ascii_alphanumeric() || c == '.');
            let number = rest[..len].parse();
            (Some(number.map_or(Kind::Odd, Kind::Number)), len)
        }
        c if in_word(c) => (Some(Kind::Name), run(in_word)),
        c => match MARKS.iter().find(|mark| rest.starts_with(**mark)) {
            Some(mark) => (Some(Kind::Mark(mark)), mark.len()),
            None => (Some(Kind::Odd), c.len_utf8()),
        },
    }
}

fn in_template(rest: &str) -> (Option<Kind>, usize) {
    let mark = ["`", "${"].into_iter().find(|mark| rest.starts_with(mark));
    if let Some(mark) = mark {
        return (Some(Kind::Mark(mark)), mark.len());
    }
    let (text, len) = text(rest, |rest| rest.starts_with('`') || rest.starts_with("${"));
    (Some(Kind::Text(text)), len)
}

/// The text up to where it `ends`, without its escapes, and its length with them.
fn text(rest: &str, ends: impl Fn(&str) -> bool) -> (String, usize) {
    let mut out = String::new();
    let mut chars = rest.chars();
    while !chars.as_str().is_empty() && !ends(chars.as_str()) {
        match chars.next().unwrap_or_default() {
            '\\' => match chars.next().unwrap_or('\\') {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '\n' => {}
                'u' if let Some(hex) = chars.as_str().get(..4) => {
                    let code = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
                    out.push(code.unwrap_or('\u{fffd}'));
                    chars = chars.as_str()[4..].chars();
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
    (out, rest.len() - chars.as_str().len())
}
