//! Secret redaction for logs and process output.

use std::sync::LazyLock;

use regex::Regex;

/// Shorter values are left alone so common substrings are not masked.
const REDACT_FROM: usize = 4;
pub const REDACTED: &str = "[redacted]";

static PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    const RULES: [(&str, &str); 7] = [
        (
            r"([a-zA-Z][a-zA-Z0-9+.-]*://[^/\s:@]+:)[^/\s]+@",
            "${1}[redacted]@",
        ),
        // A name alone may be a token.
        (r"(?i)(https?://)[^/\s:@]+@", "${1}[redacted]@"),
        (
            r"(?i)\b(Bearer|Basic|Token)\s+[A-Za-z0-9._~+/=-]{8,}",
            "$1 [redacted]",
        ),
        (
            r#"(?i)\b(Private-Token|X-Api-Key|Api-Key)\s*[:=]\s*[^\s,;'"}\]]+"#,
            "$1: [redacted]",
        ),
        (
            r##"(?i)([?&][\w.-]*(?:token|secret|password|key|sig|signature)=)([^&\s'"#]+)"##,
            "${1}[redacted]",
        ),
        (
            r"\b(?:gh[pousr]_[A-Za-z0-9_]{16,}|github_pat_[A-Za-z0-9_]{16,}|glpat-[A-Za-z0-9_-]{12,}|gloas-[A-Za-z0-9_-]{12,}|gldt-[A-Za-z0-9_-]{12,}|glrt-[A-Za-z0-9_-]{12,}|sk-ant-[A-Za-z0-9_-]{16,}|sk-[A-Za-z0-9_-]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35})",
            REDACTED,
        ),
        // Variables, as a script prints them.
        (
            r#"\b([A-Z0-9_]*(?:TOKEN|SECRET|PASSWORD|PASSWD|KEY)[A-Z0-9_]*=)("[^"]*"|'[^']*'|\S+)"#,
            "${1}[redacted]",
        ),
    ];
    RULES
        .into_iter()
        .filter_map(|(pat, rep)| Regex::new(pat).ok().map(|re| (re, rep)))
        .collect()
});

/// Replaces credential patterns (URL passwords, auth headers, query tokens, API keys) in `input`.
pub fn text(input: &str) -> String {
    let mut out = input.to_owned();
    for (re, rep) in PATTERNS.iter() {
        if let std::borrow::Cow::Owned(next) = re.replace_all(&out, *rep) {
            out = next;
        }
    }
    out
}

/// Each line of each value long enough to redact, longest first.
pub(crate) fn redactions<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut all: Vec<String> = values
        .into_iter()
        .flat_map(str::lines)
        .filter(|l| l.chars().count() >= REDACT_FROM)
        .map(String::from)
        .collect();
    all.sort_by_key(|v| std::cmp::Reverse(v.len()));
    all
}

pub(crate) fn redact_str(text: &str, needles: &[String]) -> String {
    let mut out = text.to_string();
    for v in needles {
        out = out.replace(v.as_str(), REDACTED);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_urls_headers_query_params_and_known_tokens() {
        assert_eq!(
            text("fatal: https://alice:hunter2@git.example/repo.git rejected"),
            "fatal: https://alice:[redacted]@git.example/repo.git rejected"
        );
        assert_eq!(
            text("Authorization: Bearer secret-token-12345"),
            "Authorization: Bearer [redacted]"
        );
        assert_eq!(
            text("Private-Token: my-secret-header"),
            "Private-Token: [redacted]"
        );
        assert_eq!(
            text("GET https://api.example/v1?token=abc123&page=2"),
            "GET https://api.example/v1?token=[redacted]&page=2"
        );
        assert_eq!(
            text("https://blob.example/log?se=1&sig=a%2Fb&client_secret=x: refused"),
            "https://blob.example/log?se=1&sig=[redacted]&client_secret=[redacted] refused"
        );
        assert_eq!(
            text("'https://0123456789abcdef@git.example/x' https://ann:p@ss@git.example/x"),
            "'https://[redacted]@git.example/x' https://ann:[redacted]@git.example/x"
        );
        assert_eq!(
            text("key glpat-abcdefghijkl1234 and ghp_1234567890abcdef1234"),
            "key [redacted] and [redacted]"
        );
        assert_eq!(
            text("anthropic sk-ant-api03-1234567890abcdef"),
            "anthropic [redacted]"
        );
        assert_eq!(
            text("export DB_PASSWORD=\"two words\" API_KEY_2=x DEBUG=1"),
            "export DB_PASSWORD=[redacted] API_KEY_2=[redacted] DEBUG=1"
        );
        assert_eq!(
            text("Fetch failed: could not resolve host git.example"),
            "Fetch failed: could not resolve host git.example"
        );
    }
}
