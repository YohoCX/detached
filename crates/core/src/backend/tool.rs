mod own;

use serde_json::Value;

use super::{Model, Tool};

/// Provider-independent tool kind parsed from a tool's wire name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Execute,
    Read,
    Edit,
    Write,
    NotebookEdit,
    Delete,
    Move,
    Search,
    Fetch,
    Think,
    Plan,
    Other,
}

impl ToolKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "execute" => Some(Self::Execute),
            "read" => Some(Self::Read),
            "edit" => Some(Self::Edit),
            "write" => Some(Self::Write),
            "notebook_edit" => Some(Self::NotebookEdit),
            "delete" => Some(Self::Delete),
            "move" => Some(Self::Move),
            "search" => Some(Self::Search),
            "fetch" => Some(Self::Fetch),
            "think" => Some(Self::Think),
            "plan" => Some(Self::Plan),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    /// Changes a file that is there.
    pub const fn edits(self) -> bool {
        matches!(self, Self::Edit | Self::NotebookEdit)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Execute => "Run",
            Self::Read => "Read",
            Self::Edit => "Edit",
            Self::Write => "Write",
            Self::NotebookEdit => "NotebookEdit",
            Self::Delete => "Delete",
            Self::Move => "Move",
            Self::Search => "Search",
            Self::Fetch => "Fetch",
            Self::Think => "Think",
            Self::Plan => "Plan",
            Self::Other => "Tool",
        }
    }

    pub const fn is_file(self) -> bool {
        matches!(
            self,
            Self::Read | Self::Edit | Self::Write | Self::NotebookEdit
        )
    }
}

pub fn tool_label(kind: &str) -> &str {
    ToolKind::parse(kind).map_or(kind, |k| k.label())
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandInput {
    pub command: String,
    pub extra: Vec<(String, Value)>,
}

pub(crate) fn command_object(input: Option<&Value>, field: &str) -> Option<CommandInput> {
    let obj = input?.as_object()?;
    let command = obj.get(field)?.as_str()?.to_string();
    let extra = obj
        .iter()
        .filter(|(k, _)| k.as_str() != field)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Some(CommandInput { command, extra })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditHunk {
    pub old: String,
    pub new: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditBody {
    Write(String),
    Replace {
        hunks: Vec<EditHunk>,
        replace_all: bool,
    },
    Patch(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEdit {
    pub path: Option<String>,
    pub body: EditBody,
}

impl Tool {
    pub fn tool_kind(&self) -> Option<ToolKind> {
        self.kind
            .as_deref()
            .and_then(|raw| ToolKind::parse(raw).or_else(|| crate::adapters::parse_tool_kind(raw)))
    }

    pub fn label(&self) -> &str {
        if let Some(own) = self.own() {
            return own.verb;
        }
        self.tool_kind()
            .map_or_else(|| self.kind.as_deref().unwrap_or(""), |k| k.label())
    }

    pub fn is_command(&self) -> bool {
        self.tool_kind() == Some(ToolKind::Execute)
    }

    pub fn is_file_tool(&self) -> bool {
        self.tool_kind().is_some_and(ToolKind::is_file)
    }

    pub fn command(&self) -> Option<CommandInput> {
        crate::claude::tool::command(self).or_else(|| crate::codex::tool::command(self))
    }

    pub fn edits(&self) -> Vec<FileEdit> {
        if let Some(edits) = crate::claude::tool::edits(self) {
            return edits;
        }
        if let Some(edits) = crate::codex::tool::edits(self) {
            return edits;
        }
        if self.tool_kind() == Some(ToolKind::Edit)
            && let Some(input) = self.input.as_ref().filter(|v| !v.is_null())
            && let Some(patch) = input["patch"].as_str().or_else(|| input["diff"].as_str())
        {
            return vec![FileEdit {
                path: None,
                body: EditBody::Patch(patch.into()),
            }];
        }
        vec![]
    }

    /// The path a file tool acts on, and whether relative paths are accepted.
    pub fn file_path(&self) -> Option<(&str, bool)> {
        if !self.is_file_tool() {
            return None;
        }
        if let Some(v) = self.input.as_ref() {
            if let Some(p) = crate::claude::tool::file_path(v) {
                return Some((p, true));
            }
            if let Some(p) = ["Path", "path", "TargetFile", "AbsolutePath"]
                .into_iter()
                .find_map(|k| v[k].as_str().filter(|s| !s.is_empty()))
            {
                return Some((p, true));
            }
            if let Some(found) = crate::codex::tool::file_path(v) {
                return found.map(|p| (p, true));
            }
        }
        self.title
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|p| (p, false))
    }
}

pub fn format_model_id(id: &str) -> String {
    crate::claude::tool::format_model_id(id).unwrap_or_else(|| id.to_string())
}

pub fn model_label(id: &str, models: &[Model]) -> String {
    Model::find(models, id).map_or_else(|| format_model_id(id), |m| m.label.clone())
}

/// Splits a model id into its lowercase word runs (family) and number runs (version).
fn family_version(id: &str) -> (Vec<String>, Vec<u64>) {
    let (mut words, mut numbers) = (Vec::new(), Vec::new());
    let bytes = id.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            words.push(id[start..i].to_ascii_lowercase());
        } else if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(n) = id[start..i].parse::<u64>() {
                numbers.push(n);
            }
        } else {
            i += 1;
        }
    }
    (words, numbers)
}

impl Model {
    /// The newest model of each family, keeping `models`'s order.
    pub fn newest(models: &[Self]) -> Vec<&Self> {
        let mut best: Vec<(Vec<String>, Vec<u64>, usize)> = Vec::new();
        for (i, m) in models.iter().enumerate() {
            let (family, version) = family_version(&m.value);
            if let Some(slot) = best.iter_mut().find(|(f, _, _)| *f == family) {
                if version > slot.1 {
                    slot.1 = version;
                    slot.2 = i;
                }
            } else {
                best.push((family, version, i));
            }
        }
        let mut keep: Vec<usize> = best.into_iter().map(|(_, _, i)| i).collect();
        keep.sort_unstable();
        keep.into_iter().map(|i| &models[i]).collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn formats_model_ids_without_leaking_provider_rules() {
        assert_eq!(format_model_id("claude-opus-4-5-20251101"), "Opus 4.5");
        assert_eq!(
            format_model_id("claude-sonnet-4-5-20250929[1m]"),
            "Sonnet 4.5 (1M)"
        );
        assert_eq!(format_model_id("claude-fable-5-1"), "Fable 5.1");
        assert_eq!(format_model_id("good"), "Good");
        assert_eq!(format_model_id("gpt-5.4-codex"), "gpt-5.4-codex");
    }

    #[test]
    fn newest_keeps_the_latest_of_each_model_family() {
        let m = |value: &str| Model {
            value: value.into(),
            label: value.into(),
            ..Model::default()
        };
        let models = vec![
            m("default"),
            m("claude-3-5-sonnet-20241022"),
            m("claude-opus-4-5-20251101"),
            m("claude-sonnet-4-5-20250929"),
            m("claude-opus-4-6"),
            m("claude-sonnet-5-6"),
            m("claude-haiku-4-5"),
            m("gpt-5.4-codex"),
            m("gpt-5.5-codex"),
            m("gpt-5.4-mini"),
            m("gpt-5.5-mini"),
            m("gemini-2.5-flash"),
            m("gemini-3.8-flash"),
        ];
        let picked: Vec<&str> = Model::newest(&models)
            .into_iter()
            .map(|m| m.value.as_str())
            .collect();
        assert_eq!(
            picked,
            [
                "default",
                "claude-opus-4-6",
                "claude-sonnet-5-6",
                "claude-haiku-4-5",
                "gpt-5.5-codex",
                "gpt-5.5-mini",
                "gemini-3.8-flash",
            ]
        );
    }

    #[test]
    fn parses_command_tools_across_providers() {
        let claude = Tool {
            kind: Some("Bash".into()),
            input: Some(json!({"command": "cargo test", "timeout": 5000})),
            ..Tool::default()
        };
        assert!(claude.is_command());
        assert_eq!(
            claude.command(),
            Some(CommandInput {
                command: "cargo test".into(),
                extra: vec![("timeout".into(), json!(5000))],
            })
        );

        let codex = Tool {
            kind: Some("execute".into()),
            input: Some(json!({"command": "ls -la", "cwd": "/tmp"})),
            ..Tool::default()
        };
        assert!(codex.is_command());
        assert_eq!(
            codex.command(),
            Some(CommandInput {
                command: "ls -la".into(),
                extra: vec![("cwd".into(), json!("/tmp"))],
            })
        );

        let read = Tool {
            kind: Some("Read".into()),
            input: Some(json!({"file_path": "a.rs"})),
            ..Tool::default()
        };
        assert!(!read.is_command());
        assert_eq!(read.command(), None);
    }

    #[test]
    fn parses_edits_for_claude_codex_and_acp() {
        let edit = Tool {
            kind: Some("Edit".into()),
            title: Some("src/lib.rs".into()),
            input: Some(json!({
                "file_path": "src/lib.rs",
                "old_string": "a",
                "new_string": "b",
                "replace_all": true
            })),
            ..Tool::default()
        };
        assert_eq!(
            edit.edits(),
            vec![FileEdit {
                path: Some("src/lib.rs".into()),
                body: EditBody::Replace {
                    hunks: vec![EditHunk {
                        old: "a".into(),
                        new: "b".into(),
                    }],
                    replace_all: true,
                },
            }]
        );

        let multi = Tool {
            kind: Some("MultiEdit".into()),
            input: Some(json!({
                "file_path": "a.rs",
                "edits": [
                    {"old_string": "x", "new_string": "y"},
                    {"old_string": "p", "new_string": "q"}
                ]
            })),
            ..Tool::default()
        };
        assert_eq!(
            multi.edits(),
            vec![FileEdit {
                path: Some("a.rs".into()),
                body: EditBody::Replace {
                    hunks: vec![
                        EditHunk {
                            old: "x".into(),
                            new: "y".into(),
                        },
                        EditHunk {
                            old: "p".into(),
                            new: "q".into(),
                        },
                    ],
                    replace_all: false,
                },
            }]
        );

        let write = Tool {
            kind: Some("Write".into()),
            input: Some(json!({"file_path": "notes.txt", "content": "one\ntwo"})),
            ..Tool::default()
        };
        assert_eq!(
            write.edits(),
            vec![FileEdit {
                path: Some("notes.txt".into()),
                body: EditBody::Write("one\ntwo".into()),
            }]
        );

        let codex = Tool {
            kind: Some("edit".into()),
            input: Some(json!({
                "changes": [{"path": "a.rs", "diff": "@@ -1 +1 @@\n-old\n+new"}]
            })),
            ..Tool::default()
        };
        assert_eq!(
            codex.edits(),
            vec![FileEdit {
                path: Some("a.rs".into()),
                body: EditBody::Patch("@@ -1 +1 @@\n-old\n+new".into()),
            }]
        );

        let patch = Tool {
            kind: Some("edit".into()),
            title: Some("src/patch.rs".into()),
            input: Some(json!({"patch": "@@ -1 +1 @@\n-before\n+after"})),
            ..Tool::default()
        };
        assert_eq!(
            patch.edits(),
            vec![FileEdit {
                path: None,
                body: EditBody::Patch("@@ -1 +1 @@\n-before\n+after".into()),
            }]
        );
    }

    #[test]
    fn extracts_file_paths_for_file_tools() {
        let nb = Tool {
            kind: Some("NotebookEdit".into()),
            input: Some(json!({"notebook_path": "nb.ipynb"})),
            ..Tool::default()
        };
        assert!(nb.is_file_tool());
        assert_eq!(nb.label(), "NotebookEdit");
        assert_eq!(nb.file_path(), Some(("nb.ipynb", true)));

        let single = Tool {
            kind: Some("edit".into()),
            input: Some(json!([{"path": "README.md"}])),
            ..Tool::default()
        };
        assert_eq!(single.file_path(), Some(("README.md", true)));

        let multi = Tool {
            kind: Some("edit".into()),
            title: Some("a.rs, b.rs".into()),
            input: Some(json!([{"path": "a.rs"}, {"path": "b.rs"}])),
            ..Tool::default()
        };
        assert_eq!(multi.file_path(), None);

        let fallback = Tool {
            kind: Some("Read".into()),
            title: Some("/abs/file.rs".into()),
            ..Tool::default()
        };
        assert_eq!(fallback.file_path(), Some(("/abs/file.rs", false)));
    }

    #[test]
    fn tool_kind_parse_speaks_canonical_names_and_providers_own_wire_ids() {
        assert_eq!(ToolKind::parse("execute"), Some(ToolKind::Execute));
        assert_eq!(ToolKind::parse("write"), Some(ToolKind::Write));
        assert_eq!(
            ToolKind::parse("notebook_edit"),
            Some(ToolKind::NotebookEdit)
        );
        assert_eq!(ToolKind::parse("Bash"), None);
        assert_eq!(tool_label("execute"), "Run");
        assert_eq!(tool_label("Bash"), "Bash");
        assert_eq!(
            crate::adapters::CLAUDE.parse_tool_kind("Bash"),
            Some(ToolKind::Execute)
        );
        let bash = Tool {
            kind: Some("Bash".into()),
            ..Tool::default()
        };
        assert_eq!(bash.label(), "Run");
    }
}
