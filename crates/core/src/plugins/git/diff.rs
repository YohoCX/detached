use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use super::super::{inside, other};
use crate::error::Result;
use crate::store::Files;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionDiff {
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    #[serde(default)]
    pub changed: Vec<String>,
}

impl SectionDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestDiff {
    pub old_version: String,
    pub new_version: String,
    pub commands: SectionDiff,
    pub secrets: SectionDiff,
    pub hooks: SectionDiff,
    pub mcp: SectionDiff,
    pub skills: SectionDiff,
    #[serde(default, skip_serializing_if = "SectionDiff::is_empty")]
    pub binaries: SectionDiff,
    #[serde(default, skip_serializing_if = "SectionDiff::is_empty")]
    pub playbooks: SectionDiff,
}

impl ManifestDiff {
    pub fn is_empty(&self) -> bool {
        self.old_version == self.new_version
            && self.commands.is_empty()
            && self.secrets.is_empty()
            && self.hooks.is_empty()
            && self.mcp.is_empty()
            && self.skills.is_empty()
            && self.binaries.is_empty()
            && self.playbooks.is_empty()
    }
}

pub(in crate::plugins) fn diff_plugin(
    old_files: &Files,
    new_files: &Files,
) -> Result<ManifestDiff> {
    let old = if old_files.is_empty() {
        toml::Table::new()
    } else {
        parse_table(old_files)?
    };
    let new = parse_table(new_files)?;
    let str_field = |t: &toml::Table, k: &str| {
        t.get(k)
            .and_then(toml::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Ok(ManifestDiff {
        old_version: str_field(&old, "version"),
        new_version: str_field(&new, "version"),
        commands: diff_sets(extract_commands(&old), extract_commands(&new)),
        secrets: diff_sets(extract_secrets(&old), extract_secrets(&new)),
        hooks: diff_sets(extract_hooks(&old), extract_hooks(&new)),
        mcp: diff_sets(extract_mcp(&old), extract_mcp(&new)),
        skills: diff_blobs(
            extract_skills(&old, old_files),
            extract_skills(&new, new_files),
        ),
        binaries: diff_sets(extract_binaries(&old), extract_binaries(&new)),
        playbooks: diff_blobs(extract_playbooks(old_files), extract_playbooks(new_files)),
    })
}

fn parse_table(files: &Files) -> Result<toml::Table> {
    let bytes = files
        .get(Path::new("plugin.toml"))
        .ok_or_else(|| other("No plugin.toml in the folder"))?;
    let text = std::str::from_utf8(bytes).map_err(|_| other("plugin.toml is not UTF-8"))?;
    toml::from_str(text).map_err(|e| other(format!("plugin.toml: {}", e.message())))
}

fn diff_sets(old: BTreeSet<String>, new: BTreeSet<String>) -> SectionDiff {
    SectionDiff {
        added: new.difference(&old).cloned().collect(),
        removed: old.difference(&new).cloned().collect(),
        changed: Vec::new(),
    }
}

fn diff_blobs(old: BTreeMap<String, &[u8]>, new: BTreeMap<String, &[u8]>) -> SectionDiff {
    let mut diff = SectionDiff::default();
    for (k, v) in &new {
        match old.get(k) {
            None => diff.added.push(k.clone()),
            Some(prev) if prev != v => diff.changed.push(k.clone()),
            Some(_) => {}
        }
    }
    diff.removed
        .extend(old.keys().filter(|k| !new.contains_key(*k)).cloned());
    diff
}

fn strs(v: Option<&toml::Value>) -> impl Iterator<Item = &str> {
    v.and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
}

fn fmt_argv(v: &toml::Value) -> Option<String> {
    let parts: Vec<&str> = strs(Some(v)).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn tables<'a>(t: &'a toml::Table, key: &str) -> impl Iterator<Item = &'a toml::Table> {
    t.get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
}

fn str_val<'a>(t: &'a toml::Table, key: &str) -> Option<&'a str> {
    t.get(key).and_then(toml::Value::as_str)
}

fn extract_commands(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for tab in tables(t, "tabs") {
        let id = str_val(tab, "id").unwrap_or("?");
        for (key, label) in [("source", "source"), ("tui", "tui")] {
            if let Some(cmd) = tab.get(key).and_then(fmt_argv) {
                out.insert(format!("tab {id} {label}: {cmd}"));
            }
        }
        for a in tables(tab, "actions") {
            let aid = str_val(a, "id").unwrap_or("?");
            if let Some(cmd) = a.get("run").and_then(fmt_argv) {
                out.insert(format!("tab {id} action {aid}: {cmd}"));
            }
        }
    }
    if let Some(wt) = t.get("worktree").and_then(toml::Value::as_table) {
        for key in ["install", "teardown"] {
            if let Some(cmd) = wt.get(key).and_then(fmt_argv) {
                out.insert(format!("worktree {key}: {cmd}"));
            }
        }
    }
    for (section, label) in [("actions", "action"), ("schedules", "schedule")] {
        for item in tables(t, section) {
            let id = str_val(item, "id").unwrap_or("?");
            if let Some(cmd) = item.get("run").and_then(fmt_argv) {
                out.insert(format!("{label} {id}: {cmd}"));
            }
        }
    }
    for section in ["tracker", "docs"] {
        if let Some(cmd) = t
            .get(section)
            .and_then(toml::Value::as_table)
            .and_then(|s| s.get("run"))
            .and_then(fmt_argv)
        {
            out.insert(format!("{section}: {cmd}"));
        }
    }
    for f in tables(t, "files") {
        let (exts, names) = (join_strs(f.get("extensions")), join_strs(f.get("names")));
        let target = match (exts.is_empty(), names.is_empty()) {
            (false, false) => format!("{exts}, {names}"),
            (false, true) => exts,
            _ => names,
        };
        let run = f
            .get("run")
            .and_then(fmt_argv)
            .unwrap_or_else(|| "(mcp)".into());
        let priv_part = str_val(f, "private")
            .map(|p| format!(" (private: {p})"))
            .unwrap_or_default();
        out.insert(format!("files [{target}]{priv_part}: {run}"));
    }
    out
}

fn join_strs(v: Option<&toml::Value>) -> String {
    strs(v).collect::<Vec<_>>().join(", ")
}

fn extract_secrets(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for s in tables(t, "secrets") {
        let Some(name) = str_val(s, "name") else {
            continue;
        };
        let mut desc = name.to_string();
        if s.get("required").and_then(toml::Value::as_bool) == Some(true) {
            desc.push_str(" (required)");
        }
        if let Some(def) = str_val(s, "default") {
            desc.push_str(&format!(" (default: {def})"));
        }
        out.insert(desc);
    }
    out
}

fn extract_hooks(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for h in tables(t, "hooks") {
        let id = str_val(h, "id").unwrap_or("?");
        let on = join_strs(h.get("on"));
        let branches = join_strs(h.get("branches"));
        let run = h.get("run").and_then(fmt_argv).unwrap_or_default();
        let mut line = format!("{id} [{on}]");
        if !branches.is_empty() {
            line.push_str(&format!(" ({branches})"));
        }
        if !run.is_empty() {
            line.push_str(&format!(" -> {run}"));
        }
        out.insert(line);
    }
    out
}

fn extract_mcp(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(mcp) = t.get("mcp").and_then(toml::Value::as_table) else {
        return out;
    };
    if let Some(cmd) = mcp.get("run").and_then(fmt_argv) {
        out.insert(format!("run: {cmd}"));
    }
    for key in ["prefix", "exposure"] {
        if let Some(val) = str_val(mcp, key) {
            out.insert(format!("{key}: {val}"));
        }
    }
    for (key, label) in [("tools", "tool"), ("always_confirm", "always_confirm")] {
        for item in strs(mcp.get(key)) {
            out.insert(format!("{label}: {item}"));
        }
    }
    out
}

fn extract_binaries(t: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let top = t.get("binary").and_then(toml::Value::as_table);
    let mcp = t
        .get("mcp")
        .and_then(toml::Value::as_table)
        .and_then(|m| m.get("binary"))
        .and_then(toml::Value::as_table);
    for table in top.into_iter().chain(mcp) {
        for (target, val) in table {
            let Some(bin) = val.as_table() else {
                continue;
            };
            let url = str_val(bin, "url").unwrap_or_default();
            let sha = str_val(bin, "sha256").unwrap_or_default();
            out.insert(format!("{target}: {url} ({sha})"));
        }
    }
    out
}

fn join_components<'a>(comps: impl Iterator<Item = Component<'a>>) -> String {
    comps
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn extract_skills<'a>(t: &toml::Table, files: &'a Files) -> BTreeMap<String, &'a [u8]> {
    let mut out = BTreeMap::new();
    let explicit = str_val(t, "skills");
    let dir = explicit.unwrap_or("skills");
    let Ok(base) = inside(dir) else {
        return out;
    };
    for (path, bytes) in files {
        let Ok(rel) = path.strip_prefix(&base) else {
            continue;
        };
        if rel.file_name() != Some("SKILL.md".as_ref()) {
            continue;
        }
        let name = rel
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| join_components(p.components()))
            .unwrap_or_else(|| dir.to_string());
        out.insert(name, bytes.as_slice());
    }
    if out.is_empty() && explicit.is_some() {
        out.insert(dir.to_string(), &[]);
    }
    out
}

fn extract_playbooks(files: &Files) -> BTreeMap<String, &[u8]> {
    let mut out = BTreeMap::new();
    for (path, bytes) in files {
        let mut comps = path.components();
        let Some(Component::Normal(first)) = comps.next() else {
            continue;
        };
        if !first.eq_ignore_ascii_case("playbooks") {
            continue;
        }
        let rel = join_components(comps);
        if !rel.is_empty() {
            out.insert(rel, bytes.as_slice());
        }
    }
    out
}
