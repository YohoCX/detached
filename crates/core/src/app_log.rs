//! What went wrong, as Settings shows it: the last 200 lines of the log file that the app also told the person.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{logger, utc};

pub const MAX_ENTRIES: usize = 200;
const PART: &str = "notice";
const CLEARED: &str = "The list of what went wrong was cleared";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Unix seconds.
    pub at: i64,
    pub level: Level,
    pub text: String,
    pub count: u32,
}

pub fn keep(data_dir: &Path, level: Level, text: &str) {
    logger::push_to(
        logger::path(data_dir).into(),
        level,
        PART,
        text.into(),
        false,
    );
}

/// The list begins anew here; the file keeps its lines.
pub fn clear(data_dir: &Path) {
    keep(data_dir, Level::Info, CLEARED);
}

/// What was said before `now`, in Unix milliseconds, oldest first. A repeat is where it was said last.
pub fn load(data_dir: &Path, now: u64) -> Vec<Entry> {
    logger::flush();
    let file = logger::path(data_dir);
    let mut entries: Vec<Entry> = Vec::new();
    let old = (1..=logger::OLD).rev().map(|n| logger::old(&file, n));
    for file in old.chain([file.clone()]) {
        let text = fs::read(file).unwrap_or_default();
        for (ms, mut entry) in String::from_utf8_lossy(&text).lines().filter_map(read) {
            if entry.text == CLEARED {
                entries.clear();
            } else if ms < now as i64 {
                let same = |e: &Entry| e.level == entry.level && e.text == entry.text;
                if let Some(before) = entries.iter().position(same) {
                    entry.count += entries.remove(before).count;
                }
                entries.push(entry);
                if entries.len() > MAX_ENTRIES {
                    entries.remove(0);
                }
            }
        }
    }
    entries
}

fn read(line: &str) -> Option<(i64, Entry)> {
    let (part, text) = line.get(37..)?.split_once(' ')?;
    if part != PART {
        return None;
    }
    let (day, time, offset) = (line.get(..10)?, line.get(11..23)?, line.get(24..30)?);
    let ms = utc::rfc3339_ms(&format!("{day}T{time}{offset}"))?;
    let level = match line.get(31..36)? {
        "error" => Level::Error,
        "warn " => Level::Warn,
        _ => Level::Info,
    };
    let entry = Entry {
        at: ms / 1000,
        level,
        text: text.trim_start().replace(logger::BREAK, "\n"),
        count: 1,
    };
    Some((ms, entry))
}

#[cfg(test)]
mod tests {
    use crate::os;

    use super::*;

    #[test]
    fn the_list_is_read_from_the_file_with_repeats_joined_until_it_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let later = || os::now_ms() + 1000;
        assert!(load(dir, later()).is_empty());

        for i in 0..210 {
            keep(
                dir,
                Level::Error,
                &format!("err {i}\nBearer top-secret-token-{i:04}"),
            );
        }
        keep(dir, Level::Error, "err 50\nBearer top-secret-token-0050");
        let loaded = load(dir, later());
        assert_eq!(loaded.len(), MAX_ENTRIES);
        assert_eq!(loaded[0].text, "err 10\nBearer [redacted]");
        let last = loaded.last().unwrap();
        assert_eq!((last.text.lines().next(), last.count), (Some("err 50"), 2));
        assert!((os::now() - last.at).abs() < 60, "{last:?}");
        assert!(load(dir, 0).is_empty(), "what this run said is not old");
        let file = logger::path(dir);
        fs::rename(&file, logger::old(&file, 5)).unwrap();
        assert!(load(dir, later()) == loaded, "a turned file still counts");

        clear(dir);
        keep(dir, Level::Warn, "after");
        let texts: Vec<_> = load(dir, later()).into_iter().map(|e| e.text).collect();
        assert_eq!(texts, ["after"]);
    }
}
