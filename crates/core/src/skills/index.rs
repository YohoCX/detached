//! What a session is told of its skills, and a look into their folders.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::{Skill, Source};
use crate::backend::{Kind, Spec};
use crate::error::{Error, Result};

/// The skills that go to `spec`, without those its agent reads itself.
pub fn selected(spec: &Spec) -> Vec<&Skill> {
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

/// The list of `skills` by the names to read them by.
pub fn index<'a>(how: &str, skills: impl IntoIterator<Item = (String, &'a Skill)>) -> String {
    let mut out = format!("Detached skills ({how}):");
    for (name, skill) in skills {
        out += &format!("\n- {name}");
        if let Some(about) = skill.description.as_deref().map(str::trim)
            && !about.is_empty()
        {
            out += &format!(": {about}");
        }
    }
    out
}

/// Whether a link is in the folder; an error when not all of it can be read.
pub(super) fn has_links(dir: &Path) -> Result<bool> {
    let mut found = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            found |= has_links(&entry.path())?;
        } else if kind.is_file() {
            fs::File::open(entry.path())?;
        } else if kind.is_symlink() {
            found = true;
        } else {
            return Err(Error::Other("Items cannot contain special files".into()));
        }
    }
    Ok(found)
}
