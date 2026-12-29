//! What the variables of a form hold, in words, and what a run of a card needs of them.

use std::ops::Range;

use detached_core::plugins::files::{Card, Piece, ReadResult, Variable, VariableState};
use kit::controls::Holds;

pub(super) fn holds(state: VariableState) -> Holds {
    match state {
        VariableState::Value => Holds::Value,
        VariableState::Secret => Holds::Secret,
        VariableState::Made => Holds::Made,
        VariableState::Missing => Holds::Nothing,
    }
}

pub(super) fn find<'a>(read: &'a ReadResult, name: &str) -> Option<&'a Variable> {
    read.variables.iter().find(|v| v.name == name)
}

pub(in crate::files) fn is_known(read: &ReadResult, name: &str) -> bool {
    find(read, name).is_some()
}

pub(super) fn card_at(read: &ReadResult, line: u32) -> Option<&Card> {
    read.cards.iter().find(|card| card.line == line)
}

/// `Made by “Get a token”`.
pub(super) fn maker(read: &ReadResult, variable: &Variable) -> Option<String> {
    if variable.state != VariableState::Made {
        return None;
    }
    let card = card_at(read, variable.from?)?;
    Some(format!("Made by “{}”", card.title))
}

pub(super) fn no_value(environment: Option<&str>) -> String {
    match environment {
        Some(name) => format!("No value in {name}"),
        None => "No value".into(),
    }
}

/// What it holds, in one line.
pub(super) fn value(read: &ReadResult, of: &Variable, environment: Option<&str>) -> String {
    match of.state {
        VariableState::Value => of.text.clone().unwrap_or_default(),
        VariableState::Secret => "Secret".into(),
        VariableState::Made => {
            (maker(read, of)).unwrap_or_else(|| of.text.clone().unwrap_or_default())
        }
        VariableState::Missing => no_value(environment),
    }
}

/// Its name, what it holds and where that is kept.
pub(super) fn tip(read: &ReadResult, name: &str, environment: Option<&str>) -> String {
    let Some(of) = find(read, name) else {
        return format!("{name}\n{}", no_value(environment));
    };
    let made = of.text.clone().filter(|_| of.state == VariableState::Made);
    let place = (of.state != VariableState::Missing).then(|| of.place.clone());
    let lines = [
        Some(name.to_owned()),
        made,
        Some(value(read, of, environment)),
        place,
    ];
    let lines: Vec<_> = lines
        .into_iter()
        .flatten()
        .filter(|l| !l.is_empty())
        .collect();
    lines.join("\n")
}

/// Whether what has this name is better hidden at first.
pub(super) fn sounds_secret(name: &str) -> bool {
    const ANYWHERE: [&str; 9] = [
        "secret",
        "token",
        "password",
        "passphrase",
        "pwd",
        "key",
        "credential",
        "cookie",
        "jwt",
    ];
    /// Parts of ordinary words too, as of `author` and `shipping`.
    const WHOLE: [&str; 4] = ["pass", "auth", "pin", "session"];
    let mut words = String::new();
    for c in name.chars() {
        if c.is_uppercase() && words.ends_with(char::is_lowercase) {
            words.push(' ');
        }
        words.push(if c.is_alphabetic() { c } else { ' ' });
    }
    let (name, words) = (name.to_lowercase(), words.to_lowercase());
    ANYWHERE.iter().any(|word| name.contains(word))
        || words.split_whitespace().any(|word| WHOLE.contains(&word))
}

/// Each `{{name}}` of a text, with its bytes.
pub(in crate::files) fn named(text: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = at + text[at..].find("{{")?;
        let end = start + text[start..].find("}}")? + 2;
        at = end;
        Some((start..end, text[start + 2..end - 2].trim()))
    })
}

/// The names the card at `line` and those that run before it need and that have no value.
pub(in crate::files) fn missing_for(read: &ReadResult, line: u32) -> Vec<String> {
    let Some(card) = card_at(read, line) else {
        return Vec::new();
    };
    let first = card.first.iter().filter_map(|line| card_at(read, *line));
    let mut names: Vec<String> = Vec::new();
    for card in first.chain([card]) {
        if let Some(lacks) = &card.lacks {
            for name in lacks {
                if !names.iter().any(|n| n == name) {
                    names.push(name.clone());
                }
            }
            continue;
        }
        let values = card.rows.iter().map(|row| &row.value);
        let pieces = values.chain([&card.head]).flatten();
        let used = pieces.filter_map(|piece| match piece {
            Piece::Variable(name) => Some(name.as_str()),
            Piece::Text(_) => None,
        });
        let in_code = card.code.iter().flat_map(|code| named(&code.text));
        for name in used.chain(in_code.map(|(_, name)| name)) {
            let missing = find(read, name).is_some_and(|v| v.state == VariableState::Missing);
            if missing && !names.iter().any(|n| n == name) {
                names.push(name.to_owned());
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use detached_core::plugins::files::{Code, Row};

    use super::*;

    fn variable(name: &str, state: VariableState, text: Option<&str>) -> Variable {
        Variable {
            name: name.into(),
            state,
            text: text.map(Into::into),
            source: text
                .filter(|_| state == VariableState::Value)
                .map(Into::into),
            place: "shared.json, dev".into(),
            from: (state == VariableState::Made).then_some(1),
        }
    }

    fn read() -> ReadResult {
        let uses = |name: &str| vec![Piece::Variable(name.into())];
        ReadResult {
            cards: vec![
                Card {
                    line: 1,
                    title: "Get a token".into(),
                    head: uses("host"),
                    rows: vec![Row {
                        name: "id".into(),
                        value: uses("id"),
                    }],
                    ..Card::default()
                },
                Card {
                    line: 9,
                    head: uses("auth"),
                    first: vec![1],
                    code: vec![Code {
                        text: "{\"a\": {{ size }}, \"b\": {{id}}, \"c\": {{$uuid}}}".into(),
                        ..Code::default()
                    }],
                    ..Card::default()
                },
            ],
            variables: vec![
                variable("host", VariableState::Value, Some("https://dev")),
                variable("id", VariableState::Missing, None),
                variable("size", VariableState::Missing, None),
                variable("auth", VariableState::Made, None),
                variable("password", VariableState::Secret, None),
            ],
            ..ReadResult::default()
        }
    }

    #[test]
    fn a_name_that_sounds_like_a_secret_is_hidden_at_first() {
        let secret = [
            "API_KEY",
            "dbPassword",
            "passphrase",
            "DB_PASS",
            "pwd",
            "auth",
            "basicAuth",
            "credentials",
            "sessionCookie",
            "id.jwt",
            "cardPin",
            "SESSION",
            "PIN2",
        ];
        let open = [
            "host",
            "author",
            "authority",
            "shipping",
            "compass",
            "bypassed",
            "opinion",
            "id",
        ];
        for name in secret {
            assert!(sounds_secret(name), "{name}");
        }
        for name in open {
            assert!(!sounds_secret(name), "{name}");
        }
    }

    #[test]
    fn a_run_asks_for_all_that_it_and_those_before_it_lack() {
        assert_eq!(missing_for(&read(), 1), ["id"]);
        assert_eq!(missing_for(&read(), 9), ["id", "size"]);
        assert!(missing_for(&read(), 5).is_empty());

        let mut with_lacks = read();
        with_lacks.cards[0].lacks = Some(vec!["auth".into(), "host".into()]);
        with_lacks.cards[1].lacks = Some(vec!["host".into(), "note".into()]);
        assert_eq!(missing_for(&with_lacks, 9), ["auth", "host", "note"]);
    }

    #[test]
    fn a_tip_says_what_a_name_holds_and_where_it_is_kept() {
        let says = |name| tip(&read(), name, Some("dev"));
        assert_eq!(says("host"), "host\nhttps://dev\nshared.json, dev");
        assert_eq!(says("password"), "password\nSecret\nshared.json, dev");
        assert_eq!(says("id"), "id\nNo value in dev");
        assert_eq!(
            says("auth"),
            "auth\nMade by “Get a token”\nshared.json, dev"
        );
        assert_eq!(tip(&read(), "id", None), "id\nNo value");
    }

    #[test]
    fn names_are_found_in_a_line() {
        let found: Vec<_> = named("GET {{host}}/{{ id }}?{{").collect();
        assert_eq!(found, [(4..12, "host"), (13..21, "id")]);
    }
}
