//! Terminal escape sequence length for ANSI strippers.

/// Byte length of the escape sequence starting at `s` (`s` begins with `\x1b`).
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

#[cfg(test)]
mod tests {
    use super::escape_len;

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
}
