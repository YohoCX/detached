//! A file as cards with fields, and the values its variables have in an environment.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{MAX_PART_BYTES, field, items, label, other, printable, words};
use crate::error::Result;

/// Of rows, pieces, steps and the like in one card.
const MAX_FIELDS: usize = 200;

/// What one mark runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    /// The line of its mark.
    pub line: u32,
    pub title: String,
    pub about: String,
    /// One word before the head, as `POST`.
    pub kind: String,
    pub head: Vec<Piece>,
    pub rows: Vec<Row>,
    pub steps: Vec<Step>,
    pub code: Vec<Code>,
    /// Lines of the marks that run before it, since they make what it uses.
    pub first: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Piece {
    Text(String),
    /// By its name.
    Variable(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    pub name: String,
    pub value: Vec<Piece>,
}

/// What happens around the run, in words: `Before`, `sets import_run`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    pub when: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Code {
    pub title: String,
    /// The name of a `highlight::Language`.
    pub language: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub state: VariableState,
    /// Its value; never that of a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Uncut text as written, with any `{{names}}`; never set for a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Where it is kept, in words.
    #[serde(default)]
    pub place: String,
    /// The line of the mark or file variable that makes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VariableState {
    Value,
    Secret,
    /// A run makes it; `text` says what it is once it ran.
    Made,
    Missing,
}

/// Where a filled-in variable goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Keep {
    /// `http-client.env.json` beside the file or above it.
    File,
    /// The env store of Detached, out of git.
    Secret,
    /// Memory, until Detached closes.
    Once,
}

pub(super) fn card(item: &Value, inside: impl Fn(&u32) -> bool) -> Option<Card> {
    let line = field(item, "line").filter(&inside)?;
    let row = |row: &Value| Row {
        name: words(row, "name"),
        value: pieces(row, "value"),
    };
    let step = |step: &Value| Step {
        when: words(step, "when"),
        text: words(step, "text"),
    };
    let first = items(item, "first").filter_map(|line| u32::deserialize(line).ok());
    Some(Card {
        line,
        title: words(item, "title"),
        about: words(item, "about"),
        kind: words(item, "kind"),
        head: pieces(item, "head"),
        rows: items(item, "rows").take(MAX_FIELDS).map(row).collect(),
        steps: items(item, "steps").take(MAX_FIELDS).map(step).collect(),
        code: items(item, "code").take(MAX_FIELDS).map(code).collect(),
        first: first
            .filter(|first| *first != line && inside(first))
            .take(MAX_FIELDS)
            .collect(),
    })
}

fn pieces(item: &Value, key: &str) -> Vec<Piece> {
    items(item, key)
        .filter_map(|piece| Piece::deserialize(piece).ok())
        .map(|piece| match piece {
            Piece::Text(text) => Piece::Text(label(&text)),
            Piece::Variable(name) => Piece::Variable(label(&name)),
        })
        .take(MAX_FIELDS)
        .collect()
}

fn code(item: &Value) -> Code {
    let text = item.get("text").and_then(Value::as_str).unwrap_or_default();
    Code {
        title: words(item, "title"),
        language: words(item, "language"),
        text: printable(&text[..text.floor_char_boundary(MAX_PART_BYTES)]),
    }
}

pub(super) fn variable(item: &Value, inside: impl Fn(&u32) -> bool) -> Result<Option<Variable>> {
    let Some(state) = field(item, "state") else {
        return Ok(None);
    };
    let Some(name) = Some(words(item, "name")).filter(|name| !name.trim().is_empty()) else {
        return Ok(None);
    };
    let shown = matches!(state, VariableState::Value | VariableState::Made);
    let text = item.get("text").and_then(Value::as_str);
    let source = match item
        .get("source")
        .and_then(Value::as_str)
        .filter(|_| state == VariableState::Value)
    {
        Some(raw) if raw.len() > MAX_PART_BYTES => {
            return Err(other(format!(
                "Variable `{name}` exceeds {} KB",
                MAX_PART_BYTES / 1024
            )));
        }
        Some(raw) => Some(raw.to_owned()),
        None => None,
    };
    Ok(Some(Variable {
        name,
        state,
        text: text.filter(|_| shown).map(label),
        source,
        place: words(item, "place"),
        from: field(item, "from").filter(inside),
    }))
}
