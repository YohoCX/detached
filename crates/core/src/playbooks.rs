use std::path::Path;

use crate::error::{Error, Result};
use crate::state::AppState;
use crate::store::{Kind, RepoStore};

const SCOPE: &str = "Estimate scope in work items, files and repositories likely to change, \
    decisions the owner must make, and whether the work fits in one agent context. Never estimate \
    time or usage. Leave those estimates to Detached. Revise the scope when the owner corrects it.";

pub fn load(name: &str, repo: Option<(&AppState, &Path)>) -> Result<String> {
    let builtin = match name {
        "work" => include_str!("playbooks/work.md"),
        "brainstorm" => include_str!("playbooks/brainstorm.md"),
        "plan-review" => include_str!("playbooks/plan-review.md"),
        "loop" => include_str!("playbooks/loop.md"),
        "cookbook" => include_str!("playbooks/cookbook.md"),
        "conductor" => include_str!("playbooks/conductor.md"),
        _ => return Err(Error::Other(format!("Unknown playbook: {name}"))),
    };
    let finish = |text: &str| match name {
        "cookbook" | "conductor" => text.trim().to_owned(),
        _ => format!("{}\n\n{SCOPE}", text.trim()),
    };
    let Some((core, repo)) = repo else {
        return Ok(finish(builtin));
    };
    let file = format!("{name}.md");
    let fallback = [(Default::default(), builtin.as_bytes().to_vec())].into();
    let mut files = RepoStore::open(core, repo)?
        .load(core, Kind::Playbooks, &file, Some(fallback))?
        .ok_or_else(|| Error::Other(format!("{file} needs acceptance on the Sharing page")))?;
    let bytes = files
        .remove(Path::new(""))
        .ok_or_else(|| Error::Other(format!("{file} must be a Markdown file")))?;
    let text =
        String::from_utf8(bytes).map_err(|_| Error::Other(format!("{file} is not UTF-8")))?;
    if text.trim().is_empty() {
        return Err(Error::Other(format!("{file} is empty")));
    }
    Ok(finish(&text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::store::Scope;

    #[test]
    fn the_playbooks_describe_the_work_and_estimate_scope() {
        for (name, expected) in [
            ("work", "call `work`"),
            ("brainstorm", "\"mode\": \"brainstorm\""),
            ("plan-review", "\"mode\": \"plan-review\""),
            ("loop", "`report_step`"),
        ] {
            let text = load(name, None).unwrap();
            assert!(text.contains(expected), "{text}");
            assert!(text.ends_with(SCOPE), "{text}");
        }
        assert!(!load("cookbook", None).unwrap().contains(SCOPE));
        assert!(!load("conductor", None).unwrap().contains(SCOPE));
        assert!(load("../work", None).is_err());
    }

    #[test]
    fn repo_playbooks_use_accepted_contents_and_local_precedence() {
        let sb = Sandbox::new();
        let repo = sb.path("repo");
        std::fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        let get = || load("work", Some((&sb.state, &repo)));
        assert_eq!(get().unwrap(), load("work", None).unwrap());

        let store = RepoStore::open(&sb.state, &repo).unwrap();
        let name = "work.md";
        let shared = store
            .path(&sb.state, Kind::Playbooks, Scope::Shared, name)
            .unwrap();
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::write(&shared, "Shared instructions.").unwrap();
        let accept_shared = || {
            let item = store
                .item(&sb.state, Kind::Playbooks, Scope::Shared, name)
                .unwrap();
            store.accept(&sb.state, &item).unwrap();
        };
        assert!(get().unwrap_err().to_string().contains("needs acceptance"));
        accept_shared();
        assert_eq!(get().unwrap(), format!("Shared instructions.\n\n{SCOPE}"));
        std::fs::write(&shared, "Edited instructions.").unwrap();
        assert!(get().unwrap_err().to_string().contains("needs acceptance"));
        accept_shared();
        assert_eq!(get().unwrap(), format!("Edited instructions.\n\n{SCOPE}"));

        let local = [(Default::default(), b"Local instructions.".to_vec())].into();
        store
            .write(&sb.state, Kind::Playbooks, name, &local)
            .unwrap();
        assert_eq!(get().unwrap(), format!("Local instructions.\n\n{SCOPE}"));
    }
}
