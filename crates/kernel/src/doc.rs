//! The documents tabs show, as plain data.

use detached_core::types::{Project, Side};
use serde::{Deserialize, Serialize};

use crate::calls::HostedPty;

/// A file at `rev` (None is the working tree), or with `doc` set an MR page or job log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub repo: String,
    pub rev: Option<String>,
    pub path: String,
    pub line: Option<u32>,
    pub doc: Option<DocRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DocRef {
    Mr {
        repo: String,
        number: u64,
    },
    Job {
        repo: String,
        project: Project,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pipeline: Option<u64>,
        id: u64,
        name: String,
    },
    CheckLog {
        repo: String,
        id: String,
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiffDoc {
    pub repo: String,
    pub path: String,
    pub orig_path: Option<String>,
    pub left: Side,
    pub right: Side,
}

/// Maximum length of a user-assigned terminal tab title, in Unicode scalar values.
pub const TERMINAL_TITLE_MAX: usize = 64;

/// Normalizes a custom terminal tab title: replaces controls with spaces, trims, caps at 64 chars.
/// Returns `None` when empty so the tab falls back to its automatic title.
pub fn normalize_terminal_title(raw: &str) -> Option<String> {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return None;
    }
    let capped: String = trimmed.chars().take(TERMINAL_TITLE_MAX).collect();
    let capped = capped.trim_end();
    (!capped.is_empty()).then(|| capped.to_owned())
}

/// A document in a tab.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Doc {
    File(Location),
    Council {
        repo: String,
        task: String,
        round: String,
    },
    CouncilTask {
        repo: String,
        task: String,
    },
    CouncilStats {
        repo: String,
    },
    Diff(DiffDoc),
    Mr {
        repo: String,
        number: u64,
    },
    Job {
        repo: String,
        project: Project,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pipeline: Option<u64>,
        id: u64,
        name: String,
    },
    CheckLog {
        repo: String,
        id: String,
        name: String,
    },
    /// The `n`th chat open on `repo`.
    Chat {
        repo: String,
        #[serde(default)]
        n: u32,
    },
    Log {
        repo: String,
    },
    Process {
        repo: String,
    },
    Tool {
        name: String,
        tab: String,
    },
    Plugin {
        workspace: String,
        plugin: String,
        tab: String,
        cwd: String,
    },
    ExternalDoc {
        workspace: String,
        provider: String,
        id: String,
        #[serde(default)]
        title: String,
    },
    SessionOverview,
    /// Also what layouts saved while the archive was a tab have in its place.
    #[serde(alias = "SessionArchive")]
    NewTab,
    PastChat {
        repo: String,
        provider: String,
        id: String,
        title: String,
    },
    /// A file no workspace repo holds, by its absolute path.
    Loose(String),
    /// A shell moved out of the Terminal app; after a restart, a new one in `cwd`.
    Terminal {
        id: u64,
        cwd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The shell its machine keeps for every window.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hosted: Option<HostedPty>,
    },
}

impl Doc {
    /// Every `kind`.
    pub const KINDS: [&str; 19] = [
        "file",
        "loose",
        "diff",
        "mr",
        "job",
        "check-log",
        "chat",
        "log",
        "process",
        "tool",
        "plugin",
        "external-doc",
        "session-overview",
        "new-tab",
        "past-chat",
        "terminal",
        "council",
        "council-task",
        "council-stats",
    ];

    pub fn repo(&self) -> Option<&str> {
        match self {
            Self::File(loc) => Some(&loc.repo),
            Self::Diff(doc) => Some(&doc.repo),
            Self::Terminal { cwd, .. } => Some(cwd),
            Self::Plugin { cwd, .. } => (!cwd.is_empty()).then_some(cwd.as_str()),
            Self::Log { repo }
            | Self::Process { repo }
            | Self::Chat { repo, .. }
            | Self::Council { repo, .. }
            | Self::CouncilTask { repo, .. }
            | Self::CouncilStats { repo }
            | Self::Mr { repo, .. }
            | Self::Job { repo, .. }
            | Self::CheckLog { repo, .. }
            | Self::PastChat { repo, .. } => Some(repo),
            _ => None,
        }
    }

    /// The name the dock finds this document's behavior by.
    pub fn kind(&self) -> &'static str {
        match self {
            Doc::File(_) => "file",
            Doc::Loose(_) => "loose",
            Doc::Council { .. } => "council",
            Doc::CouncilTask { .. } => "council-task",
            Doc::CouncilStats { .. } => "council-stats",
            Doc::Diff(_) => "diff",
            Doc::Mr { .. } => "mr",
            Doc::Job { .. } => "job",
            Doc::CheckLog { .. } => "check-log",
            Doc::Chat { .. } => "chat",
            Doc::Log { .. } => "log",
            Doc::Process { .. } => "process",
            Doc::Tool { .. } => "tool",
            Doc::Plugin { .. } => "plugin",
            Doc::ExternalDoc { .. } => "external-doc",
            Doc::SessionOverview => "session-overview",
            Doc::NewTab => "new-tab",
            Doc::PastChat { .. } => "past-chat",
            Doc::Terminal { .. } => "terminal",
        }
    }

    /// Constructs a terminal document with no custom title.
    pub fn terminal(id: u64, cwd: String) -> Self {
        Self::Terminal {
            id,
            cwd,
            title: None,
            hosted: None,
        }
    }

    /// The same terminal, on the shell `pty`.
    pub fn hosted_by(mut self, pty: Option<HostedPty>) -> Self {
        if let Self::Terminal { hosted, .. } = &mut self {
            *hosted = pty;
        }
        self
    }

    /// Sets or clears (when empty) the manual title on a `Doc::Terminal`.
    pub fn set_terminal_title(&mut self, raw: &str) -> bool {
        let Self::Terminal { title, .. } = self else {
            return false;
        };
        let next = normalize_terminal_title(raw);
        if *title == next {
            return false;
        }
        *title = next;
        true
    }
}

impl From<Location> for Doc {
    fn from(mut loc: Location) -> Doc {
        match loc.doc.take() {
            Some(DocRef::Mr { repo, number }) => Doc::Mr { repo, number },
            Some(DocRef::Job {
                repo,
                project,
                pipeline,
                id,
                name,
            }) => Doc::Job {
                repo,
                project,
                pipeline,
                id,
                name,
            },
            Some(DocRef::CheckLog { repo, id, name }) => Doc::CheckLog { repo, id, name },
            None => Doc::File(loc),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_location_with_a_doc_shows_the_doc() {
        let mr = DocRef::Mr {
            repo: "/r".into(),
            number: 7,
        };
        let loc = Location {
            repo: "/r".into(),
            rev: None,
            path: String::new(),
            line: None,
            doc: Some(mr),
        };
        assert_eq!(
            Doc::from(loc),
            Doc::Mr {
                repo: "/r".into(),
                number: 7
            }
        );
    }

    #[test]
    fn plugin_doc_reports_its_cwd_as_repo() {
        let doc = Doc::Plugin {
            workspace: "ws".into(),
            plugin: "p".into(),
            tab: "t".into(),
            cwd: "/repos/web".into(),
        };
        assert_eq!(doc.repo(), Some("/repos/web"));
    }

    #[test]
    fn terminal_title_normalizes_caps_resets_and_deserializes_legacy_json() {
        let legacy: Doc = serde_json::from_str(r#"{"Terminal":{"id":7,"cwd":"/repo"}}"#).unwrap();
        assert_eq!(legacy, Doc::terminal(7, "/repo".into()));

        let mut doc = legacy;
        let long = format!("  {}\n\t ", "a".repeat(80));
        assert!(doc.set_terminal_title(&long));
        assert_eq!(
            doc,
            Doc::Terminal {
                id: 7,
                cwd: "/repo".into(),
                title: Some("a".repeat(TERMINAL_TITLE_MAX)),
                hosted: None,
            }
        );

        let spaced_at_cap = format!("{}   tail", "b".repeat(TERMINAL_TITLE_MAX - 2));
        assert!(doc.set_terminal_title(&spaced_at_cap));
        assert_eq!(
            doc,
            Doc::Terminal {
                id: 7,
                cwd: "/repo".into(),
                title: Some("b".repeat(TERMINAL_TITLE_MAX - 2)),
                hosted: None,
            }
        );

        let json = serde_json::to_string(&doc).unwrap();
        assert_eq!(serde_json::from_str::<Doc>(&json).unwrap(), doc);

        assert!(doc.set_terminal_title("   \t  "));
        assert_eq!(
            doc,
            Doc::Terminal {
                id: 7,
                cwd: "/repo".into(),
                title: None,
                hosted: None,
            }
        );
        assert!(!doc.set_terminal_title(""));
    }
}
