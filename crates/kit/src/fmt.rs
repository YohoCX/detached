//! Shared display-text formatting helpers.

use std::cmp::Ordering;
use std::iter::{self, Peekable};
use std::str::Chars;

pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map_or(String::new(), |f| f.to_uppercase().chain(chars).collect())
}

/// Formats a token count compactly: `500`, `1.2k`, `1.5M`.
pub fn tokens(n: u64) -> String {
    match n {
        1_000_000.. => format!("{:.1}M", n as f64 / 1e6),
        1_000.. => format!("{:.1}k", n as f64 / 1e3),
        _ => n.to_string(),
    }
}

/// Returns the first `len` Unicode scalar values of `sha` without byte-slicing.
pub fn short_sha(sha: &str, len: usize) -> &str {
    sha.char_indices().nth(len).map_or(sha, |(i, _)| &sha[..i])
}

/// Formats `1234567` as `"1,234,567"`.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Formats a byte count with binary `B` / `KB` / `MB` units.
pub fn human_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

/// Formats a count with singular/plural noun: `"1 repo"`, `"2 repos"`.
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `Ns`, `Mm SSs` or `Hh MMm`; empty for None.
pub fn took(secs: Option<u64>) -> String {
    let Some(secs) = secs else {
        return String::new();
    };
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s:02}s"),
        _ => format!("{h}h {m:02}m"),
    }
}

/// Orders names ignoring case and comparing runs of ASCII digits by value.
pub fn natural(a: &str, b: &str) -> Ordering {
    fn number(s: &mut Peekable<Chars>) -> (usize, String) {
        let n: String = iter::from_fn(|| s.next_if(char::is_ascii_digit)).collect();
        let n = n.trim_start_matches('0');
        (n.len(), n.into())
    }
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let o = match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => Ordering::Less,
            (_, None) => Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                number(&mut a).cmp(&number(&mut b))
            }
            (Some(x), Some(y)) => {
                a.next();
                b.next();
                x.to_lowercase().cmp(y.to_lowercase())
            }
        };
        if o.is_ne() {
            return o;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn took_formats_durations() {
        let got = [None, Some(0), Some(59), Some(65), Some(3600 + 125)].map(took);
        assert_eq!(got, ["", "0s", "59s", "1m 05s", "1h 02m"]);
    }

    #[test]
    fn formats_tokens_compactly() {
        assert_eq!(tokens(0), "0");
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(1_000), "1.0k");
        assert_eq!(tokens(4_200), "4.2k");
        assert_eq!(tokens(170_000), "170.0k");
        assert_eq!(tokens(1_500_000), "1.5M");
    }

    #[test]
    fn shortens_sha_on_char_boundaries() {
        assert_eq!(short_sha("abcdef0123456789", 7), "abcdef0");
        assert_eq!(short_sha("abcdef0123456789", 10), "abcdef0123");
        assert_eq!(short_sha("abc", 7), "abc");
        assert_eq!(short_sha("", 7), "");
        assert_eq!(short_sha("abcdef", 0), "");
        assert_eq!(short_sha("abcdefé0", 7), "abcdefé");
        assert_eq!(short_sha("éééééééé", 7), "ééééééé");
    }

    #[test]
    fn separates_thousands() {
        let got = [0, 999, 1_000, 1_234, 100_000, 1_234_567].map(thousands);
        assert_eq!(got, ["0", "999", "1,000", "1,234", "100,000", "1,234,567"]);
    }

    #[test]
    fn formats_human_bytes_and_counts() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(human_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(count(0, "repo", "repos"), "0 repos");
        assert_eq!(count(1, "repo", "repos"), "1 repo");
        assert_eq!(count(2, "repo", "repos"), "2 repos");
    }

    #[test]
    fn natural_sorts_numbers_by_value_and_ignores_case() {
        let mut names = [
            "part_10.rs",
            "part_2.rs",
            "part_1.rs",
            "B.rs",
            "a.rs",
            "x01",
            "x1",
        ];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            [
                "a.rs",
                "B.rs",
                "part_1.rs",
                "part_2.rs",
                "part_10.rs",
                "x01",
                "x1",
            ]
        );
    }
}
