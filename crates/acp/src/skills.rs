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
    let dir = tempfile::tempdir_in(root)?;
    let mut entries = Vec::new();
    for skill in list {
        let dest = dir.path().join(&skill.name);
        if skills::copy(skill, &dest).is_ok() {
            let file = dest.join("SKILL.md");
            entries.push((format!("{} ({})", skill.name, file.display()), skill));
        }
    }
    if entries.is_empty() {
        return Ok(None);
    }
    Ok(Some(Staged {
        instructions: skills::index("read the SKILL.md file before applying one", entries),
        dir,
    }))
}

#[cfg(test)]
mod tests {
    use detached_core::adapters::CODEX;
    use detached_core::backend::Kind;
    use detached_core::git::testutil::Sandbox;
    use detached_core::store::{Kind as Store, RepoStore};

    use super::*;

    #[test]
    fn codex_gets_the_skills_too() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("main");
        let text = b"---\ndescription: Ships it\n---\nPush.".to_vec();
        let store = RepoStore::open(&sb.state, &repo).unwrap();
        let files = [("SKILL.md".into(), text)].into();
        (store.write(&sb.state, Store::Skills, "deploy", &files)).unwrap();
        let repo = repo.display().to_string();
        let mut spec = Spec::new(&CODEX, &repo, Kind::Chat);
        spec.skills = skills::Skills::load(&sb.state, Some(&repo)).unwrap().all;
        let staged = stage(&sb.state, &spec).unwrap().unwrap();
        assert!(staged.dir.path().join("deploy/SKILL.md").is_file());
        assert!(staged.instructions.ends_with("SKILL.md): Ships it"));
    }
}
