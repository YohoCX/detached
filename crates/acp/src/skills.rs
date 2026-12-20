use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;

use detached_core::adapters::ANTIGRAVITY;
use detached_core::backend::{Kind, Spec};
use detached_core::error::Result;
use detached_core::skills::{self, Skill, Source};
use detached_core::state::AppState;
use tempfile::TempDir;

pub(super) struct Staged {
    pub(super) dir: TempDir,
    pub(super) instructions: String,
}

/// Copies active skills Antigravity does not read itself into a session-owned folder and builds
/// a progressive-disclosure index for the session system prompt.
pub(super) fn stage(core: &AppState, spec: &Spec) -> Result<Option<Staged>> {
    if spec.provider.id != ANTIGRAVITY.id {
        return Ok(None);
    }
    let list = selected(spec);
    if list.is_empty() {
        return Ok(None);
    }
    let root = core.cache_dir.join("acp-skills");
    std::fs::create_dir_all(&root)?;
    let dir = tempfile::Builder::new().prefix("agy-").tempdir_in(root)?;
    let mut entries = Vec::new();
    for skill in list {
        let dest = dir.path().join(&skill.name);
        if skills::copy(skill, &dest).is_ok() {
            let file = dest.join("SKILL.md");
            entries.push((skill.name.as_str(), file, skill.description.as_deref()));
        }
    }
    if entries.is_empty() {
        return Ok(None);
    }
    Ok(Some(Staged {
        instructions: format_index(&entries),
        dir,
    }))
}

fn selected(spec: &Spec) -> Vec<&Skill> {
    if !matches!(spec.kind, Kind::Chat | Kind::Verifier) {
        return vec![];
    }
    let chat = spec.kind == Kind::Chat;
    let allowed = |s: &Skill| {
        chat || !matches!(
            s.source,
            Source::Local | Source::Shared | Source::Project | Source::Plugin
        )
    };
    let mut seen = BTreeSet::new();
    spec.skills
        .iter()
        .filter(|s| allowed(s))
        .filter(|s| {
            s.trusted
                && !s.disabled
                && s.error.is_none()
                && if chat {
                    s.overridden.is_none()
                } else {
                    s.overridden
                        .is_none_or(|o| !matches!(o, Source::User | Source::Agents))
                }
                && seen.insert(s.name.as_str())
        })
        .filter(|s| s.source != Source::Agents)
        .collect()
}

fn format_index(entries: &[(&str, PathBuf, Option<&str>)]) -> String {
    let mut out = String::from("Detached skills (read the SKILL.md file before applying one):");
    for (name, path, desc) in entries {
        let _ = write!(out, "\n- {name} ({})", path.display());
        if let Some(desc) = desc.map(str::trim).filter(|d| !d.is_empty()) {
            out.push_str(": ");
            out.push_str(desc);
        }
    }
    out
}
