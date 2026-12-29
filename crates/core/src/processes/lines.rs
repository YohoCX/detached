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
    pub(super) shown: bool,
    pub(super) redact: Vec<String>,
    pub(super) ready: Option<Regex>,
}

impl Lines {
    pub(super) fn feed(&mut self, bytes: &[u8], out: &dyn Fn(Output)) {
        if !bytes.is_empty() {
            self.shown = false;
        }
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

    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty() && !self.skipping && !self.shown
    }

    pub(super) fn open(&mut self, out: &dyn Fn(Output)) {
        if !self.has_pending() {
            return;
        }
        self.shown = true;
        let (line, ready) = self.prepare(&self.pending, false, false);
        if !line.is_empty() || ready {
            out(Output::Open(line));
            if ready {
                self.ready = None;
                out(Output::Ready);
            }
        }
    }

    pub(super) fn flush(&mut self, out: &dyn Fn(Output)) {
        let line = std::mem::take(&mut self.pending);
        self.shown = false;
        if !line.is_empty() && !self.skipping {
            self.emit(&line, true, out);
        }
    }

    fn emit(&mut self, raw: &[u8], whole: bool, out: &dyn Fn(Output)) {
        let (line, ready) = self.prepare(raw, whole, !whole);
        out(Output::Line(line));
        if ready {
            self.ready = None;
            out(Output::Ready);
        }
    }

    /// `raw` redacted before and after its escapes go, since a value may hold an escape's place,
    /// and only then trimmed. `whole` is false when the end may hold the start of a value.
    fn prepare(&self, raw: &[u8], whole: bool, cut: bool) -> (String, bool) {
        let text = String::from_utf8_lossy(raw);
        let ready = (self.ready.as_ref()).is_some_and(|r| r.is_match(&tidy(&strip(&text))));
        let mut line = tidy(&self.redacted(&strip(&self.redacted(&text))));
        if !whole {
            self.mask_tail(&mut line);
        }
        if cut || line.len() > LINE {
            let mut end = LINE.min(line.len());
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            line.truncate(end);
            line.push_str(" … (line cut)");
        }
        (line, ready)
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
