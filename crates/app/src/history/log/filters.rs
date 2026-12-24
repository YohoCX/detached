//! What narrows the log, and where it is kept while the log is closed.

use std::collections::HashMap;

use detached_core::types::LogRefs;
use gpui_kit::{Global, SharedString};
use kernel::calls::ScopeId;

pub(super) const PATH: usize = 2;

/// The inputs of `Filters::fields`: id, placeholder and the most letters of room.
pub(super) const FIELDS: [(&str, &str, usize); 3] = [
    ("log.text", "Text or hash", 24),
    ("log.author", "Author", 16),
    ("log.path", "Path", 16),
];

/// Filters kept while the panel is closed.
#[derive(Clone, PartialEq)]
pub(super) struct Filters {
    pub(super) repo: Option<String>,
    pub(super) refs: LogRefs,
    /// Text or hash, author and path, as typed.
    pub(super) fields: [String; 3],
}

impl Default for Filters {
    fn default() -> Self {
        Filters {
            repo: None,
            refs: LogRefs::All,
            fields: Default::default(),
        }
    }
}

impl Filters {
    /// The lines whose history it shows.
    pub(super) fn lines(&self) -> Option<String> {
        match &self.refs {
            LogRefs::Lines { start, end, .. } => Some(format!("Lines {start}–{end}")),
            _ => None,
        }
    }

    /// Whether nothing narrows the log.
    pub(super) fn are_empty(&self) -> bool {
        self.refs == LogRefs::All && self.fields.iter().all(|f| f.trim().is_empty())
    }
}

#[derive(Default)]
pub(super) struct LogFilters(pub(super) HashMap<ScopeId, Filters>);

impl Global for LogFilters {}

/// The revisions to pick from: `lines` too, while the log shows the history of some.
pub(super) fn choices(names: &[String], lines: Option<&LogRefs>) -> Vec<(SharedString, LogRefs)> {
    let fixed = [("All branches", LogRefs::All), ("HEAD", LogRefs::Head)];
    let fixed = fixed.map(|(title, refs)| (title.into(), refs));
    let branches = names.iter().map(|name| {
        let refs = LogRefs::Branch { name: name.clone() };
        (name.clone().into(), refs)
    });
    let lines = lines.map(|refs| ("Selected lines".into(), refs.clone()));
    fixed.into_iter().chain(branches).chain(lines).collect()
}
