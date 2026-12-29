//! Turns what is typed in the Issues search bar into JQL.

fn strip_word<'a>(s: &'a str, word: &str) -> Option<&'a str> {
    let head = s.get(..word.len())?;
    if !head.eq_ignore_ascii_case(word) {
        return None;
    }
    let rest = &s[word.len()..];
    rest.chars()
        .next()
        .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
        .then_some(rest)
}

fn strip_field(s: &str) -> Option<&str> {
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        return (end > 0).then(|| &rest[end + 1..]);
    }
    let first = s.chars().next()?;
    if !first.is_ascii_alphabetic() && first != '_' {
        return None;
    }
    let mut rest =
        s.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if let Some(after) = rest.strip_prefix('[')
        && let Some((digits, tail)) = after.split_once(']')
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
    {
        rest = tail;
    }
    Some(rest)
}

fn is_jql(typed: &str) -> bool {
    let mut s = typed.trim_start_matches(|c: char| c == '(' || c.is_whitespace());
    if let Some(rest) = strip_word(s, "order")
        .and_then(|r| r.strip_prefix(char::is_whitespace))
        .and_then(|r| strip_word(r.trim_start(), "by"))
    {
        return rest.starts_with(char::is_whitespace) && !rest.trim().is_empty();
    }
    if let Some(rest) =
        strip_word(s, "not").filter(|r| r.starts_with(|c: char| c.is_whitespace() || c == '('))
    {
        s = rest.trim_start_matches(|c: char| c == '(' || c.is_whitespace());
    }
    let Some(after_field) = strip_field(s) else {
        return false;
    };
    let spaced = after_field.starts_with(char::is_whitespace);
    let rest = after_field.trim_start();
    let sym = ["!=", "!~", "<=", ">="]
        .into_iter()
        .find_map(|op| rest.strip_prefix(op))
        .or_else(|| {
            rest.strip_prefix('=')
                .filter(|t| !t.starts_with(['=', '>']))
        })
        .or_else(|| rest.strip_prefix('~'))
        .or_else(|| {
            rest.strip_prefix('<')
                .filter(|t| !t.starts_with(['<', '>']))
        })
        .or_else(|| rest.strip_prefix('>').filter(|t| !t.starts_with('>')));
    if let Some(tail) = sym {
        return !tail.trim().is_empty();
    }
    if !spaced {
        return false;
    }
    let after_not = strip_word(rest, "not").and_then(|t| t.strip_prefix(char::is_whitespace));
    let op = after_not.map_or(rest, str::trim_start);
    if let Some(tail) = strip_word(op, "in") {
        return tail.trim_start().starts_with('(');
    }
    if let Some(tail) = strip_word(rest, "is").and_then(|t| t.strip_prefix(char::is_whitespace)) {
        let tail = tail.trim_start();
        let tail = strip_word(tail, "not")
            .and_then(|t| t.strip_prefix(char::is_whitespace))
            .map_or(tail, str::trim_start);
        return strip_word(tail, "empty").is_some() || strip_word(tail, "null").is_some();
    }
    strip_word(rest, "was")
        .and_then(|t| t.strip_prefix(char::is_whitespace))
        .is_some_and(|t| !t.trim().is_empty())
}

/// What is typed as a query: words are looked for in the text, a key and a query are taken as they are.
pub(super) fn jql_of(typed: &str) -> String {
    let trimmed = typed.trim();
    let is_key = trimmed.split_once('-').is_some_and(|(project, n)| {
        project.starts_with(|c: char| c.is_ascii_alphabetic())
            && project
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
    });
    if is_key {
        return format!("key = {}", trimmed.to_ascii_uppercase());
    }
    if is_jql(trimmed) {
        return trimmed.into();
    }
    let words = trimmed.replace(['"', '\\'], " ");
    format!("text ~ \"{}\" ORDER BY updated DESC", words.trim())
}

#[cfg(test)]
mod tests {
    use super::jql_of;

    #[test]
    fn words_a_key_and_a_query_are_each_looked_for_their_own_way() {
        let found = |typed| jql_of(typed);
        assert_eq!(found("DET-101"), "key = DET-101");
        assert_eq!(found("det-101"), "key = DET-101");
        assert_eq!(found("status = Done"), "status = Done");
        assert_eq!(found("project in (DET, OPS)"), "project in (DET, OPS)");
        for query in [
            "project in(DET, OPS)",
            "project not in (DET)",
            "assignee is EMPTY",
            "assignee is not EMPTY",
            "status was Done",
            "status != Done",
            "updated >= -7d",
            "(project = DET OR project = OPS)",
            "NOT status = Done",
            "\"Story Points\" = 5",
            "cf[10001] = 5",
            "order by created",
        ] {
            assert_eq!(found(query), query, "{query}");
        }
        let words = "text ~ \"slow log in\" ORDER BY updated DESC";
        assert_eq!(
            found("slow \"log\" in"),
            words.replace("log in", " log  in")
        );
        assert_eq!(found("slow log in"), words);
        for text in ["a -> b", "a => b", "error in login", "login is broken"] {
            assert_eq!(
                found(text),
                format!("text ~ \"{text}\" ORDER BY updated DESC")
            );
        }
    }
}
