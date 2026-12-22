//! What narrows the log, and where it is kept while the log is closed.

use std::collections::HashMap;

use detached_core::types::LogRefs;
use gpui_kit::component::select::SelectItem;
use gpui_kit::{Global, SharedString};
use kernel::calls::ScopeId;

pub(super) const PATH: usize = 2;

/// The inputs of `Filters::fields`: id, placeholder and width.
pub(super) const FIELDS: [(&str, &str, f32); 3] = [
    ("log.text", "Text or hash", 180.),
    ("log.author", "Author", 120.),
    ("log.path", "Path", 120.),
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

#[derive(Default)]
pub(super) struct LogFilters(pub(super) HashMap<ScopeId, Filters>);

impl Global for LogFilters {}

#[derive(Clone)]
pub(super) struct Refs(pub(super) SharedString, pub(super) LogRefs);

impl SelectItem for Refs {
    type Value = LogRefs;

    fn title(&self) -> SharedString {
        self.0.clone()
    }

    fn value(&self) -> &LogRefs {
        &self.1
    }
}

pub(super) fn choices(names: &[String]) -> Vec<Refs> {
    let fixed = [("All branches", LogRefs::All), ("HEAD", LogRefs::Head)];
    let fixed = fixed.map(|(title, refs)| Refs(title.into(), refs));
    let branches = names.iter().map(|name| {
        let refs = LogRefs::Branch { name: name.clone() };
        Refs(name.clone().into(), refs)
    });
    fixed.into_iter().chain(branches).collect()
}
