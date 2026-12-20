//! GraphQL tokenizer for `host::gql`.

use std::fmt;

use super::{ParseError, Pos, err};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind<'a> {
    Name(&'a str),
    Int(i64),
    Float(f64),
    Str(String),
    Spread,
    Punct(u8),
    Eof,
}

impl fmt::Display for Kind<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(s) => write!(f, "`{s}`"),
            Self::Int(n) => write!(f, "`{n}`"),
            Self::Float(n) => write!(f, "`{n}`"),
            Self::Str(_) => f.write_str("string"),
            Self::Spread => f.write_str("`...`"),
            Self::Punct(b) => write!(f, "`{}`", *b as char),
            Self::Eof => f.write_str("end of input"),
        }
    }
}

pub(super) struct Lexer<'a> {
    src: &'a str,
    offset: usize,
    line: usize,
    col: usize,
}

impl<'a> Lexer<'a> {
    pub(super) fn new(src: &'a str) -> Self {
        Self {
            src,
            offset: 0,
            line: 1,
            col: 1,
        }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.offset..]
    }

    fn pos(&self) -> Pos {
        Pos {
            line: self.line,
            column: self.col,
        }
    }

    fn peek_byte(&self) -> Option<u8> {
        self.rest().as_bytes().first().copied()
    }

    fn peek_char(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump_ascii(&mut self) {
        self.offset += 1;
        self.col += 1;
    }

    fn bump_char(&mut self) {
        let Some(ch) = self.rest().chars().next() else {
            return;
        };
        self.offset += ch.len_utf8();
        if matches!(ch, '\r' | '\n') {
            if ch == '\r' && self.rest().starts_with('\n') {
                self.offset += 1;
            }
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
    }

    fn eat_digits(&mut self) -> usize {
        let mut n = 0;
        while self.peek_byte().is_some_and(|b| b.is_ascii_digit()) {
            self.bump_ascii();
            n += 1;
        }
        n
    }

    fn skip_ignored(&mut self) {
        loop {
            match self.peek_char() {
                Some(' ' | '\t' | ',' | '\n' | '\r' | '\u{FEFF}') => {
                    self.bump_char();
                }
                Some('#') => {
                    while let Some(ch) = self.peek_char()
                        && !matches!(ch, '\n' | '\r')
                    {
                        self.bump_char();
                    }
                }
                _ => break,
            }
        }
    }

    pub(super) fn next_token(&mut self) -> Result<(Kind<'a>, Pos), ParseError> {
        self.skip_ignored();
        let pos = self.pos();
        let Some(b) = self.peek_byte() else {
            return Ok((Kind::Eof, pos));
        };
        match b {
            b'!' | b'$' | b'(' | b')' | b':' | b'=' | b'@' | b'[' | b']' | b'{' | b'}' => {
                self.bump_ascii();
                Ok((Kind::Punct(b), pos))
            }
            b'.' if self.rest().starts_with("...") => {
                self.offset += 3;
                self.col += 3;
                Ok((Kind::Spread, pos))
            }
            b'"' => Ok((Kind::Str(self.read_string(pos)?), pos)),
            b'-' | b'0'..=b'9' => Ok((self.read_number(pos)?, pos)),
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = self.offset;
                while self
                    .peek_byte()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    self.bump_ascii();
                }
                Ok((Kind::Name(&self.src[start..self.offset]), pos))
            }
            _ => err(
                pos,
                format!("unexpected `{}`", self.peek_char().unwrap_or('\0')),
            ),
        }
    }

    fn read_string(&mut self, start: Pos) -> Result<String, ParseError> {
        self.bump_ascii();
        let mut out = String::new();
        loop {
            let ch_pos = self.pos();
            match self.peek_char() {
                None | Some('\n' | '\r') => return err(start, "unterminated string"),
                Some('"') => {
                    self.bump_ascii();
                    return Ok(out);
                }
                Some('\\') => {
                    self.bump_ascii();
                    out.push(self.read_escape(ch_pos)?);
                }
                Some(ch) => {
                    self.bump_char();
                    out.push(ch);
                }
            }
        }
    }

    fn read_escape(&mut self, pos: Pos) -> Result<char, ParseError> {
        let ch = match self.peek_char() {
            Some('"') => '"',
            Some('\\') => '\\',
            Some('/') => '/',
            Some('b') => '\u{0008}',
            Some('f') => '\u{000C}',
            Some('n') => '\n',
            Some('r') => '\r',
            Some('t') => '\t',
            Some('u') => {
                self.bump_ascii();
                let code = self.read_hex4(pos)?;
                let scalar = if (0xD800..=0xDBFF).contains(&code) {
                    if !self.rest().starts_with("\\u") {
                        return err(pos, "unpaired unicode surrogate");
                    }
                    self.offset += 2;
                    self.col += 2;
                    let low = self.read_hex4(pos)?;
                    if !(0xDC00..=0xDFFF).contains(&low) {
                        return err(pos, "invalid unicode surrogate pair");
                    }
                    0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00))
                } else {
                    code
                };
                return char::from_u32(scalar).ok_or_else(|| ParseError {
                    pos,
                    message: "invalid unicode escape".into(),
                });
            }
            Some(c) => return err(pos, format!("invalid escape `\\{c}`")),
            None => return err(pos, "unterminated escape"),
        };
        self.bump_ascii();
        Ok(ch)
    }

    fn read_hex4(&mut self, pos: Pos) -> Result<u32, ParseError> {
        let mut val = 0u32;
        for _ in 0..4 {
            let Some(d) = self.peek_byte().and_then(|b| (b as char).to_digit(16)) else {
                return err(pos, "invalid unicode escape");
            };
            self.bump_ascii();
            val = (val << 4) | d;
        }
        Ok(val)
    }

    fn read_number(&mut self, start: Pos) -> Result<Kind<'a>, ParseError> {
        let from = self.offset;
        if self.peek_byte() == Some(b'-') {
            self.bump_ascii();
        }
        match self.peek_byte() {
            Some(b'0') => {
                self.bump_ascii();
                if self.eat_digits() > 0 {
                    return err(start, "invalid number: leading zero");
                }
            }
            Some(b'1'..=b'9') => {
                self.eat_digits();
            }
            _ => return err(start, "expected digit after `-`"),
        }
        let mut is_float = false;
        if self.peek_byte() == Some(b'.') {
            is_float = true;
            self.bump_ascii();
            if self.eat_digits() == 0 {
                return err(start, "expected digit after `.`");
            }
        }
        if matches!(self.peek_byte(), Some(b'e' | b'E')) {
            is_float = true;
            self.bump_ascii();
            if matches!(self.peek_byte(), Some(b'+' | b'-')) {
                self.bump_ascii();
            }
            if self.eat_digits() == 0 {
                return err(start, "expected digit in exponent");
            }
        }
        if self
            .peek_byte()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'.')
        {
            return err(start, "invalid number");
        }
        let raw = &self.src[from..self.offset];
        if is_float {
            let Some(f) = raw.parse::<f64>().ok().filter(|f| f.is_finite()) else {
                return err(start, "invalid float");
            };
            Ok(Kind::Float(f))
        } else {
            let Ok(n) = raw.parse::<i64>() else {
                return err(start, "invalid integer");
            };
            Ok(Kind::Int(n))
        }
    }
}
