use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MIN_POLL_SECS: u64 = 10;
pub const MIN_SCHEDULE_SECS: u64 = 60;

/// The icons a tab may name, all of Lucide.
pub const TAB_ICONS: &[&str] = &[
    "activity",
    "archive",
    "bell",
    "book-open",
    "bot",
    "bug",
    "calendar",
    "chart-column",
    "chart-line",
    "clock",
    "cloud",
    "code",
    "database",
    "file-text",
    "folder",
    "git-branch",
    "globe",
    "image",
    "inbox",
    "key",
    "link",
    "list-todo",
    "mail",
    "message-square",
    "package",
    "rocket",
    "server",
    "shield",
    "square-terminal",
    "tag",
    "users",
    "workflow",
];

pub const HOOK_EVENTS: &[&str] = &[
    "session.started",
    "session.waiting",
    "session.finished",
    "mr.opened",
    "mr.merged",
    "pipeline.failed",
    "issue.transitioned",
    "branch.created",
    "council.finished",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub detached: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub themes: Vec<String>,
    #[serde(default)]
    pub tabs: Vec<Tab>,
    #[serde(default)]
    pub actions: Vec<GlobalAction>,
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    pub worktree: Option<Worktree>,
    #[serde(default)]
    pub tracker: Option<DaemonDef>,
    #[serde(default)]
    pub mcp: Option<Mcp>,
    #[serde(default)]
    pub docs: Option<Docs>,
    /// Left out when empty: an older app linked to this host refuses fields it does not know.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileHandler>,
    #[serde(default)]
    pub secrets: Vec<Secret>,
    #[serde(default)]
    pub hooks: Vec<Hook>,
    #[serde(default)]
    pub settings: Vec<SettingDef>,
    #[serde(default)]
    pub binary: BTreeMap<String, Binary>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaemonDef {
    #[serde(default)]
    pub run: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Docs {
    #[serde(default)]
    pub run: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileHandler {
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub run: Option<Vec<String>>,
    #[serde(default)]
    pub private: Option<String>,
}

impl FileHandler {
    pub fn matches(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        if self.names.iter().any(|n| n == name) {
            return true;
        }
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| self.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exposure {
    #[default]
    Direct,
    Search,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginFilter {
    Exclude(BTreeSet<String>),
    Allow(BTreeSet<String>),
}

impl Default for PluginFilter {
    fn default() -> Self {
        Self::Exclude(BTreeSet::new())
    }
}

impl PluginFilter {
    pub fn allows(&self, id: &str) -> bool {
        match self {
            Self::Exclude(off) => !off.contains(id),
            Self::Allow(on) => on.contains(id),
        }
    }

    pub fn narrowed(&self, requested: Option<&[String]>) -> Self {
        match requested {
            None => self.clone(),
            Some(ids) => Self::Allow(ids.iter().filter(|id| self.allows(id)).cloned().collect()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mcp {
    pub run: Vec<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub always_confirm: Vec<String>,
    #[serde(default)]
    pub exposure: Exposure,
    #[serde(default)]
    pub binary: BTreeMap<String, Binary>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binary {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Secret {
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<String>,
}

impl Secret {
    pub fn summary(&self) -> String {
        let mut desc = self.name.clone();
        if self.required {
            desc.push_str(" (required)");
        }
        if let Some(def) = &self.default {
            desc.push_str(&format!(" (default: {def})"));
        }
        desc
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub id: String,
    pub on: Vec<String>,
    #[serde(default)]
    pub branches: Vec<String>,
    pub run: Vec<String>,
}

impl Hook {
    pub fn matches(&self, event: &str, branch: Option<&str>) -> bool {
        self.on.iter().any(|e| e == event)
            && (self.branches.is_empty()
                || branch.is_some_and(|b| self.branches.iter().any(|g| glob_match(g, b))))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingDef {
    pub key: String,
    pub title: String,
    pub kind: SettingKind,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub default: Option<SettingValue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    String,
    Bool,
    Enum,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    Bool(bool),
    String(String),
}

impl SettingValue {
    pub fn as_str(&self) -> &str {
        match self {
            Self::String(s) => s,
            Self::Bool(true) => "true",
            Self::Bool(false) => "false",
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::String(_) => None,
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        match value {
            Value::Bool(b) => Some(Self::Bool(*b)),
            Value::String(s) => Some(Self::String(s.clone())),
            _ => None,
        }
    }

    pub(super) fn to_json(&self) -> Value {
        match self {
            Self::Bool(b) => Value::Bool(*b),
            Self::String(s) => Value::String(s.clone()),
        }
    }
}

pub(super) fn setting_values(raw: &BTreeMap<String, Value>) -> BTreeMap<String, SettingValue> {
    raw.iter()
        .filter_map(|(k, v)| Some((k.clone(), SettingValue::from_json(v)?)))
        .collect()
}

impl SettingDef {
    pub fn env_key(&self) -> String {
        format!("PLUGIN_OPT_{}", self.key.to_ascii_uppercase())
    }

    pub fn default_value(&self) -> SettingValue {
        if let Some(d) = &self.default
            && self.accepts(d)
        {
            return d.clone();
        }
        match self.kind {
            SettingKind::String => SettingValue::String(String::new()),
            SettingKind::Bool => SettingValue::Bool(false),
            SettingKind::Enum => {
                SettingValue::String(self.options.first().cloned().unwrap_or_default())
            }
        }
    }

    pub fn accepts(&self, value: &SettingValue) -> bool {
        match (self.kind, value) {
            (SettingKind::String, SettingValue::String(_)) => true,
            (SettingKind::Bool, SettingValue::Bool(_)) => true,
            (SettingKind::Enum, SettingValue::String(s)) => self.options.contains(s),
            _ => false,
        }
    }

    pub fn resolve(&self, saved: &BTreeMap<String, SettingValue>) -> SettingValue {
        saved
            .get(&self.key)
            .filter(|v| self.accepts(v))
            .cloned()
            .unwrap_or_else(|| self.default_value())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worktree {
    pub install: Vec<String>,
    pub teardown: Vec<String>,
    pub profile: Option<String>,
    pub base: Option<String>,
    #[serde(default)]
    pub copies: Vec<String>,
    pub removes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub id: String,
    pub title: String,
    pub source: Option<Vec<String>>,
    #[serde(default)]
    pub columns: Vec<(String, String)>,
    #[serde(default)]
    pub actions: Vec<Action>,
    pub tui: Option<Vec<String>>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub poll_secs: Option<u64>,
    /// One of `TAB_ICONS`; left out when none, for an older app linked to this host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

impl Tab {
    /// What is wrong with its icon, if anything.
    pub(super) fn icon_problem(&self) -> Option<String> {
        let icon = self.icon.as_deref().filter(|i| !TAB_ICONS.contains(i))?;
        let known = TAB_ICONS.join(", ");
        Some(format!(
            "Tab {}: there is no icon {icon}, take one of {known}",
            self.id
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub id: String,
    pub every_secs: u64,
    pub run: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub id: String,
    pub title: String,
    pub run: Vec<String>,
    pub confirm: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionOutput {
    #[default]
    Status,
    Notice,
    Clipboard,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalAction {
    pub id: String,
    pub title: String,
    pub run: Vec<String>,
    pub confirm: Option<String>,
    #[serde(default)]
    pub output: ActionOutput,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionContext {
    pub repo: Option<PathBuf>,
    pub branch: Option<String>,
    pub head: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", from = "String")]
pub enum NoticeLevel {
    #[default]
    Info,
    Warn,
    Error,
}

impl From<String> for NoticeLevel {
    fn from(word: String) -> Self {
        match word.to_ascii_lowercase().as_str() {
            "warn" | "warning" => Self::Warn,
            "error" => Self::Error,
            _ => Self::Info,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginNotice {
    #[serde(default)]
    pub level: NoticeLevel,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginInbox {
    pub session: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginOutput {
    pub notice: Option<PluginNotice>,
    pub inbox: Option<PluginInbox>,
}

impl Manifest {
    /// Every argv it lists.
    pub fn commands(&self) -> impl Iterator<Item = &Vec<String>> {
        self.tabs
            .iter()
            .flat_map(|t| (t.source.iter().chain(&t.tui)).chain(t.actions.iter().map(|a| &a.run)))
            .chain(self.actions.iter().map(|a| &a.run))
            .chain(self.worktree.iter().flat_map(|w| [&w.install, &w.teardown]))
            .chain(self.schedules.iter().map(|s| &s.run))
            .chain(self.tracker.iter().filter_map(|t| t.run.as_ref()))
            .chain(self.mcp.iter().map(|m| &m.run))
            .chain(self.hooks.iter().map(|h| &h.run))
            .chain(self.docs.iter().filter_map(|d| d.run.as_ref()))
            .chain(self.files.iter().filter_map(|f| f.run.as_ref()))
    }

    pub fn docs_shares_mcp(&self) -> bool {
        match (&self.docs, &self.mcp) {
            (Some(d), Some(m)) => d.run.as_deref().is_none_or(|run| run == m.run.as_slice()),
            _ => false,
        }
    }

    pub fn files_shares_mcp(&self, handler: &FileHandler) -> bool {
        match &self.mcp {
            Some(m) => handler
                .run
                .as_deref()
                .is_none_or(|run| run == m.run.as_slice()),
            None => false,
        }
    }

    pub fn mcp_prefix(&self) -> &str {
        self.mcp
            .as_ref()
            .and_then(|m| m.prefix.as_deref())
            .unwrap_or(&self.id)
    }

    pub fn binaries(&self) -> &BTreeMap<String, Binary> {
        if !self.binary.is_empty() {
            &self.binary
        } else {
            self.mcp.as_ref().map_or(&self.binary, |m| &m.binary)
        }
    }

    /// Warning for an already-installed tracker whose runner is unpinned; install and update refuse it.
    pub fn tracker_warning(&self) -> Option<String> {
        let run = self.tracker.as_ref()?.run.as_deref()?;
        super::check_runner(run, "[tracker]")
            .err()
            .map(|e| e.to_string())
    }

    pub fn themes_only(&self) -> bool {
        !self.themes.is_empty()
            && self.tabs.is_empty()
            && self.actions.is_empty()
            && self.schedules.is_empty()
            && self.worktree.is_none()
            && self.tracker.is_none()
            && self.mcp.is_none()
            && self.docs.is_none()
            && self.files.is_empty()
            && self.hooks.is_empty()
    }
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut back) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            back = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            back += 1;
            ti = back;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}
