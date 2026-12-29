use detached_core::backend::Spec;
use detached_core::error::Result;
use detached_core::skills;
use detached_core::state::AppState;
use tempfile::TempDir;

pub(super) struct Staged {
    pub(super) dir: TempDir,
    pub(super) instructions: String,
}

/// Copies active skills the agent does not read itself into a session-owned folder and builds
/// a progressive-disclosure index for the session system prompt.
pub(super) fn stage(core: &AppState, spec: &Spec) -> Result<Option<Staged>> {
    let list = skills::selected(spec);
    if list.is_empty() {
        return Ok(None);
    }
    let root = core.cache_dir.join("acp-skills");
    std::fs::create_dir_all(&root)?;
    let prefix = format!("{}-", spec.provider.id);
    let dir = tempfile::Builder::new().prefix(&prefix).tempdir_in(root)?;
    let mut entries = Vec::new();
    for skill in list {
        let dest = dir.path().join(&skill.name);
        if skills::copy(skill, &dest).is_ok() {
            let file = dest.join("SKILL.md").display().to_string();
            let desc = skill.description.as_deref();
            entries.push((skill.name.as_str(), Some(file), desc));
        }
    }
    if entries.is_empty() {
        return Ok(None);
    }
    Ok(Some(Staged {
        instructions: skills::format_index(
            "Detached skills (read the SKILL.md file before applying one):",
            entries,
        ),
        dir,
    }))
}

#[cfg(test)]
mod tests {
    use detached_core::adapters::CODEX;
    use detached_core::backend::{Kind, Spec};
    use detached_core::git::testutil::Sandbox;
    use detached_core::skills::{Skill, Source};

    use super::stage;

    #[test]
    fn stages_active_skills_for_any_acp_provider() {
        let sb = Sandbox::new();
        let make = |name: &str, source: Source, disabled: bool| {
            let dir = sb.path(&format!("src/{name}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), format!("Body of {name}")).unwrap();
            Skill {
                name: name.into(),
                source,
                repo: None,
                plugin: None,
                path: dir,
                description: Some(format!("Use {name}")),
                hash: None,
                trusted: true,
                disabled,
                error: None,
                overridden: None,
            }
        };
        let mut spec = Spec::new(&CODEX, &sb.path("repo").display().to_string(), Kind::Chat);
        spec.skills = vec![
            make("local-s", Source::Local, false),
            make("agents-s", Source::Agents, false),
            make("off-s", Source::User, true),
        ];
        let staged = stage(&sb.state, &spec).unwrap().expect("staged");
        let dir = staged.dir.path().to_path_buf();
        assert!(dir.join("local-s/SKILL.md").is_file());
        assert!(!dir.join("agents-s").exists());
        assert!(!dir.join("off-s").exists());
        assert!(staged.instructions.contains("local-s ("));
        assert!(staged.instructions.contains(": Use local-s"));
        assert!(!staged.instructions.contains("agents-s"));
        assert!(!staged.instructions.contains("off-s"));
        drop(staged);
        assert!(!dir.exists());
    }
}
