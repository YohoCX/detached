//! The escapes of a terminal.

/// The bytes of the escape that `s` begins with.
pub(crate) fn escape_len(s: &str) -> usize {
    let b = s.as_bytes();
    let next_char = |tail: &str| tail.chars().next().map_or(0, char::len_utf8);
    match b.get(1) {
        Some(b'[') => {
            let params = b[2..]
                .iter()
                .take_while(|&&c| (0x30..=0x3f).contains(&c))
                .count();
            let mid = b[2 + params..]
                .iter()
                .take_while(|&&c| (0x20..=0x2f).contains(&c))
                .count();
            let end = 2 + params + mid;
            if b.get(end).is_some_and(|&f| (0x40..=0x7e).contains(&f)) {
                return end + 1;
            }
        }
        Some(b']') => {
            let k = 2 + b[2..]
                .iter()
                .take_while(|&&c| c != 0x07 && c != 0x1b)
                .count();
            match b.get(k) {
                Some(0x07) => return k + 1,
                Some(0x1b) if b.get(k + 1) == Some(&b'\\') => return k + 2,
                _ => return b.len(),
            }
        }
        Some(b'(' | b')' | b'*' | b'+') => return 2 + next_char(&s[2..]),
        _ => {}
    }
    1 + next_char(&s[1..])
}

/// `text` without terminal escapes and control characters other than newline, return and tab.
pub fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if matches!(c, '\n' | '\r' | '\t') || !c.is_control() {
            out.push(c);
        }
        rest = match c {
            '\x1b' => &rest[escape_len(rest)..],
            c => &rest[c.len_utf8()..],
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{escape_len, strip};

    #[test]
    fn escape_len_measures_csi_osc_charset_and_two_byte_escapes() {
        assert_eq!(escape_len("\x1b[1;32mrest"), 7);
        assert_eq!(escape_len("\x1b]0;title\x07rest"), 10);
        assert_eq!(escape_len("\x1b]8;;https://ex.com\x1b\\rest"), 21);
        assert_eq!(escape_len("\x1b]0;unterminated"), 16);
        assert_eq!(escape_len("\x1b(Brest"), 3);
        assert_eq!(escape_len("\x1b)0rest"), 3);
        assert_eq!(escape_len("\x1b=rest"), 2);
        assert_eq!(escape_len("\x1b"), 1);
    }

    #[test]
    fn strip_removes_escapes_and_keeps_lines() {
        assert_eq!(
            strip("\x1b[31merror:\x1b[0m bad\n\t\x1b]8;;https://ex.com\x1b\\link\x1b]8;;\x1b\\\n"),
            "error: bad\n\tlink\n"
        );
    }
}
