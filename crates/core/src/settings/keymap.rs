use std::collections::BTreeMap;
use std::io::ErrorKind;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{FileProblem, lock, read_json};
use crate::error::{Error, Result};
use crate::state::AppState;

/// Per-action terminal key routing overrides in `keymap.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalKeys {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shell: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub app: Vec<String>,
}

impl TerminalKeys {
    pub fn is_empty(&self) -> bool {
        self.shell.is_empty() && self.app.is_empty()
    }
}

/// Parsed `keymap.json`: action chord overrides plus the optional `terminal` block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    pub overrides: BTreeMap<String, String>,
    pub terminal: TerminalKeys,
}

impl<'de> Deserialize<'de> for Keymap {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let map = serde_json::Map::<String, Value>::deserialize(d)?;
        let mut out = Keymap::default();
        for (k, v) in map {
            if k == "terminal" {
                out.terminal = serde_json::from_value(v).map_err(serde::de::Error::custom)?;
            } else if let Value::String(s) = v {
                out.overrides.insert(k, s);
            } else if !v.is_object() {
                return Err(serde::de::Error::custom(format!(
                    "expected string chord for {k}"
                )));
            }
        }
        Ok(out)
    }
}

impl AppState {
    /// User overrides from `keymap.json`: action id -> chord, e.g. `"file.goto": "Cmd+Shift+N"`.
    pub fn keymap_overrides(&self) -> BTreeMap<String, String> {
        self.read_keymap().map(|k| k.overrides).unwrap_or_default()
    }

    pub fn read_keymap(&self) -> std::result::Result<Keymap, FileProblem> {
        read_json(&self.config_dir.join("keymap.json"), false).map(Option::unwrap_or_default)
    }

    /// Gives each action of `edits` its chord, or takes it back, in one write.
    pub fn write_keymap_overrides(
        &self,
        expected: &Keymap,
        edits: &[(&str, Option<&str>)],
    ) -> Result<Keymap> {
        let _lock = lock(self)?;
        let path = self.config_dir.join("keymap.json");
        let mut raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == ErrorKind::NotFound => "{\n}\n".into(),
            Err(e) => return Err(e.into()),
        };
        let mut current: Keymap = serde_json::from_str(&raw)?;
        if &current != expected {
            return Err(Error::Other(
                "Keymap changed on disk. Reload it before making changes.".into(),
            ));
        }
        for &(id, chord) in edits {
            match chord {
                Some(chord) => {
                    let encoded = serde_json::to_string(chord)?;
                    edit_keymap_entry(&mut raw, id, Some(&encoded))?;
                    current.overrides.insert(id.into(), chord.into());
                }
                None if current.overrides.remove(id).is_some() => {
                    edit_keymap_entry(&mut raw, id, None)?;
                }
                None => {}
            }
        }
        if &current != expected {
            crate::store::atomic(&path, raw.as_bytes())?;
        }
        Ok(current)
    }

    pub fn write_keymap_terminal(
        &self,
        expected: &Keymap,
        terminal: TerminalKeys,
    ) -> Result<Keymap> {
        let _lock = lock(self)?;
        let path = self.config_dir.join("keymap.json");
        let mut raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == ErrorKind::NotFound => "{\n}\n".into(),
            Err(e) => return Err(e.into()),
        };
        let mut current: Keymap = serde_json::from_str(&raw)?;
        if &current != expected {
            return Err(Error::Other(
                "Keymap changed on disk. Reload it before making changes.".into(),
            ));
        }
        if terminal.is_empty() {
            edit_keymap_entry(&mut raw, "terminal", None)?;
        } else {
            let encoded = serde_json::to_string(&terminal)?;
            edit_keymap_entry(&mut raw, "terminal", Some(&encoded))?;
        }
        current.terminal = terminal;
        crate::store::atomic(&path, raw.as_bytes())?;
        Ok(current)
    }
}

type KeymapEntry = (
    usize,
    usize,
    usize,
    usize,
    Option<usize>,
    usize,
    Option<usize>,
);

fn scan_keymap_entry(raw: &str, id: &str) -> Result<(usize, usize, Option<KeymapEntry>)> {
    let begin = raw
        .find('{')
        .ok_or_else(|| Error::Other("Expected a keymap object".into()))?;
    let skip = |i: usize| raw.len() - raw[i..].trim_start().len();
    let take_string = |i: usize| -> Result<(String, usize)> {
        let mut json = serde_json::Deserializer::from_str(&raw[i..]).into_iter::<String>();
        let value = json
            .next()
            .transpose()?
            .ok_or_else(|| Error::Other("Expected a keymap string".into()))?;
        Ok((value, i + json.byte_offset()))
    };
    let take_value = |i: usize| -> Result<usize> {
        let mut json = serde_json::Deserializer::from_str(&raw[i..]).into_iter::<Value>();
        json.next()
            .transpose()?
            .ok_or_else(|| Error::Other("Expected a keymap value".into()))?;
        Ok(i + json.byte_offset())
    };
    let mut at = skip(begin + 1);
    let mut prev_end = None;
    let mut found = None;
    while raw.as_bytes()[at] != b'}' {
        let key_start = at;
        let (key, next) = take_string(at)?;
        let val_start = skip(skip(next) + 1);
        let val_end = take_value(val_start)?;
        let after_val = skip(val_end);
        let comma = (raw.as_bytes()[after_val] == b',').then_some(after_val);
        let next_at = comma.map_or(after_val, |c| skip(c + 1));
        if key == id {
            found = Some((
                key_start, val_start, val_end, after_val, comma, next_at, prev_end,
            ));
        }
        prev_end = Some(val_end);
        at = next_at;
    }
    Ok((begin, at, found))
}

fn edit_keymap_entry(raw: &mut String, id: &str, encoded: Option<&str>) -> Result<()> {
    let Some(encoded) = encoded else {
        loop {
            let (begin, _, found) = scan_keymap_entry(raw, id)?;
            let Some((key_start, _, val_end, after_val, comma, next_at, prev_end)) = found else {
                return Ok(());
            };
            if comma.is_some() {
                raw.replace_range(key_start..next_at, "");
            } else if let Some(prev_end) = prev_end {
                raw.replace_range(prev_end..val_end, "");
            } else {
                let inner = if raw[begin + 1..after_val].contains("\r\n") {
                    "\r\n"
                } else if raw[begin + 1..after_val].contains('\n') {
                    "\n"
                } else {
                    ""
                };
                raw.replace_range(begin + 1..after_val, inner);
            }
        }
    };
    let (begin, at, found) = scan_keymap_entry(raw, id)?;
    if let Some((_, val_start, val_end, ..)) = found {
        raw.replace_range(val_start..val_end, encoded);
        return Ok(());
    }
    let id = serde_json::to_string(id)?;
    let existing = &raw[begin + 1..at];
    let empty = existing.trim().is_empty();
    let suffix = if existing.contains('\n') {
        let indent = existing
            .lines()
            .find_map(|line| {
                let key = line.trim_start();
                key.starts_with('"')
                    .then_some(&line[..line.len() - key.len()])
            })
            .unwrap_or("  ");
        let newline = if existing.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        format!("{newline}{indent}{id}: {encoded}")
    } else {
        format!(" {id}: {encoded}")
    };
    let comma = if empty { "" } else { "," };
    let insert = raw[..at].trim_end().len();
    raw.insert_str(insert, &format!("{comma}{suffix}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(raw: &mut String, id: &str, chord: Option<&str>) {
        let encoded = chord.map(|c| serde_json::to_string(c).unwrap());
        edit_keymap_entry(raw, id, encoded.as_deref()).unwrap();
    }

    #[test]
    fn keymap_edit_preserves_order_and_whitespace() {
        let mut raw =
            "{\r\n\t\"unknown\": \"Keep\",\r\n\t\"file.goto\"  :  \"Cmd+O\"\r\n}\r\n".to_string();
        edit(&mut raw, "file.goto", Some("Ctrl+G R"));
        assert_eq!(
            raw,
            "{\r\n\t\"unknown\": \"Keep\",\r\n\t\"file.goto\"  :  \"Ctrl+G R\"\r\n}\r\n"
        );
        edit(&mut raw, "file.save", Some(""));
        assert!(raw.ends_with("\"Ctrl+G R\",\r\n\t\"file.save\": \"\"\r\n}\r\n"));
        let map: Keymap = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            map.overrides.get("unknown").map(String::as_str),
            Some("Keep")
        );
        edit(&mut raw, "file.goto", None);
        assert_eq!(
            raw,
            "{\r\n\t\"unknown\": \"Keep\",\r\n\t\"file.save\": \"\"\r\n}\r\n"
        );
        edit(&mut raw, "file.save", None);
        assert_eq!(raw, "{\r\n\t\"unknown\": \"Keep\"\r\n}\r\n");
        edit(&mut raw, "unknown", None);
        assert_eq!(raw, "{\r\n}\r\n");
        let empty: Keymap = serde_json::from_str(&raw).unwrap();
        assert!(empty.overrides.is_empty());

        let mut dup =
            "{\n  \"file.goto\": \"Ctrl+1\",\n  \"unknown\": \"Keep\",\n  \"file.goto\": \"Ctrl+2\"\n}\n"
                .to_string();
        edit(&mut dup, "file.goto", None);
        assert_eq!(dup, "{\n  \"unknown\": \"Keep\"\n}\n");
        let map: Keymap = serde_json::from_str(&dup).unwrap();
        assert!(!map.overrides.contains_key("file.goto"));
        assert_eq!(
            map.overrides.get("unknown").map(String::as_str),
            Some("Keep")
        );
    }

    #[test]
    fn keymap_preserves_terminal_and_unknown_blocks() {
        let mut raw =
            "{\n  \"future\": {\"a\": 1},\n  \"terminal\": {\"shell\": [\"session.switch\"]}\n}\n"
                .to_string();
        let parsed: Keymap = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.terminal.shell, ["session.switch"]);
        assert!(parsed.overrides.is_empty());
        edit(&mut raw, "file.goto", Some("Ctrl+P"));
        let after: Keymap = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            after.overrides.get("file.goto").map(String::as_str),
            Some("Ctrl+P")
        );
        assert_eq!(after.terminal.shell, ["session.switch"]);
        assert!(raw.contains("\"future\": {\"a\": 1}"));
    }
}
