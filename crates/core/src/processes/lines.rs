//! A process's output as lines: plain, redacted, a long one cut.

use regex::Regex;

use super::{Output, REDACTED, redact_str};

/// A line longer than this keeps its start alone.
pub(super) const LINE: usize = 16 * 1024;

/// Output cut into lines, each plain and redacted. A line past `LINE` keeps its start, redacted
/// over `LINE` and the longest value, so a value begun before the cut is redacted whole.
pub(super) struct Lines {
    pub(super) pending: Vec<u8>,
    /// The rest of a cut line, dropped up to its newline.
    pub(super) skipping: bool,
    pub(super) redact: Vec<String>,
    pub(super) ready: Option<Regex>,
}

impl Lines {
    pub(super) fn feed(&mut self, bytes: &[u8], out: &dyn Fn(Output)) {
        self.pending.extend_from_slice(bytes);
        let window = LINE + self.redact.first().map_or(0, String::len);
        loop {
            match self.pending.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    let line: Vec<u8> = self.pending.drain(..=i).collect();
                    if !std::mem::take(&mut self.skipping) {
                        self.emit(&line[..i], true, out);
                    }
                }
                None if self.skipping => return self.pending.clear(),
                None if self.pending.len() >= window => {
                    let line = std::mem::take(&mut self.pending);
                    self.emit(&line, false, out);
                    self.skipping = true;
                    return;
                }
                None => return,
            }
        }
    }

    pub(super) fn flush(&mut self, out: &dyn Fn(Output)) {
        let line = std::mem::take(&mut self.pending);
        if !line.is_empty() && !self.skipping {
            self.emit(&line, true, out);
        }
    }

    /// `raw` redacted before and after its escapes go, since a value may hold an escape's place,
    /// and only then trimmed. `whole` is false for a line's start, whose end may hold the start of
    /// a value.
    fn emit(&mut self, raw: &[u8], whole: bool, out: &dyn Fn(Output)) {
        let text = String::from_utf8_lossy(raw);
        let ready = (self.ready.as_ref()).is_some_and(|r| r.is_match(&tidy(&strip(&text))));
        let mut line = self.redacted(&strip(&self.redacted(&text)));
        if !whole {
            self.mask_tail(&mut line);
        }
        let mut line = tidy(&line);
        if !whole || line.len() > LINE {
            let mut cut = LINE.min(line.len());
            while !line.is_char_boundary(cut) {
                cut -= 1;
            }
            line.truncate(cut);
            line.push_str(" … (line cut)");
        }
        out(Output::Line(line));
        if ready {
            self.ready = None;
            out(Output::Ready);
        }
    }

    fn redacted(&self, text: &str) -> String {
        redact_str(text, &self.redact)
    }

    /// Redacts the longest end of `line` that a value starts with.
    fn mask_tail(&self, line: &mut String) {
        let starts = |v: &String| {
            (1..v.len())
                .rev()
                .find(|&k| v.is_char_boundary(k) && line.ends_with(&v[..k]))
        };
        if let Some(k) = self.redact.iter().filter_map(starts).max() {
            line.truncate(line.len() - k);
            line.push_str(REDACTED);
        }
    }
}

/// `line` without terminal escapes and the control characters but tab and carriage return.
pub(super) fn strip(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => _ = chars.find(|c| ('@'..='~').contains(c)),
                Some(']') => _ = chars.find(|&c| c == '\x07' || c == '\x1b'),
                _ => {}
            },
            '\t' | '\r' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// `line` without what a carriage return overwrote and its trailing blanks.
pub(super) fn tidy(line: &str) -> String {
    let line = line.trim_end_matches('\r').rsplit('\r').next();
    line.unwrap_or_default().trim_end().to_string()
}
