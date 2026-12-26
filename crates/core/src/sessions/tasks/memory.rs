//! What a mission remembers outside its chat, in `memory.md` beside its list.

use std::fmt::Write;
use std::path::Path;

use super::{List, State};
use crate::error::Result;
use crate::state::AppState;

const FILE: &str = "memory.md";

/// The setting, off until asked for, that lets a full conversation go on as a new one.
pub const FRESH_START: &str = "freshStart";

/// Goal, decisions, tasks and where the lead stopped.
pub fn text(list: &List) -> String {
    let mut text = String::new();
    let mut part = |name: &str, body: &str| {
        if !body.is_empty() {
            _ = write!(text, "## {name}\n\n{body}\n\n");
        }
    };
    part("Goal", &list.goal);
    let decided: Vec<_> = list
        .decided
        .iter()
        .map(|d| format!("- {}", d.text))
        .collect();
    part("Decided", &decided.join("\n"));
    for state in [
        State::Now,
        State::Next,
        State::Waiting,
        State::Stuck,
        State::Later,
        State::Done,
    ] {
        let tasks = list.tasks.iter().filter(|t| t.state == state).map(|t| {
            let more = match state {
                State::Done => t.report.as_deref(),
                _ => t.why.as_deref(),
            };
            let more = more.map(|m| format!(". {}", m.replace('\n', " ")));
            format!("- {}: {}{}", t.id, t.title, more.unwrap_or_default())
        });
        part(state.label(), &tasks.collect::<Vec<_>>().join("\n"));
    }
    part("Where we stopped", &list.stopped);
    text.trim_end().to_owned() + "\n"
}

pub(super) fn save(list_file: &Path, list: &List) -> Result<()> {
    crate::store::atomic(&list_file.with_file_name(FILE), text(list).as_bytes())
}

pub fn read(core: &AppState, workspace: &str, session: &str) -> Result<String> {
    Ok(text(&super::list(core, workspace, session)?))
}
