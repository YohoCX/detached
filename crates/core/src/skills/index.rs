use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::backend::{Kind, Spec};
use crate::skills::{Skill, Source};

/// Active skills for `spec` that the provider does not read from `~/.agents/skills` itself.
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

/// Progressive-disclosure skill index for a session's system instructions.
pub fn format_index<'a>(
    header: &str,
    entries: impl IntoIterator<Item = (&'a str, Option<String>, Option<&'a str>)>,
) -> String {
    let mut out = String::from(header);
    for (name, place, desc) in entries {
        let _ = write!(out, "\n- {name}");
        if let Some(place) = place {
            let _ = write!(out, " ({place})");
        }
        if let Some(desc) = desc.map(str::trim).filter(|d| !d.is_empty()) {
            out.push_str(": ");
            out.push_str(desc);
        }
    }
    out
}
