//! The skills in a repository, which are one for all its checkouts.

use std::collections::BTreeSet;
use std::path::Path;

use super::{Config, Folder, Skills, Source, entries};
use crate::error::Result;
use crate::settings::repo_defaults;
use crate::state::AppState;
use crate::store::{Kind, RepoStore, Scope};
use crate::trust;

impl Skills {
    /// `config` also gets what earlier versions could turn off in one worktree alone.
    pub(super) fn load_repo(
        &mut self,
        core: &AppState,
        repo: &str,
        trusted: bool,
        config: &mut Config,
    ) -> Result<()> {
        let store = RepoStore::open(core, repo.as_ref())?;
        let main = repo_defaults::main_checkout(&store.repo);
        let kept = keys_at(&config.disabled, &store.repo, &main);
        config.disabled.extend(kept);
        let repo_key = main.to_string_lossy().into_owned();
        for (source, scope, path) in [
            (
                Source::Local,
                Scope::Local,
                store.local.join("local/skills"),
            ),
            (Source::Shared, Scope::Shared, store.shared.join("skills")),
        ] {
            self.folders.push(Folder {
                source,
                plugin: None,
                present: path.is_dir(),
                path: path.clone(),
                on: true,
            });
            for entry in entries(&path) {
                match store.item(core, Kind::Skills, scope, &entry.0) {
                    Ok(i) if entry.1.join("SKILL.md").is_file() => self.add(
                        (source, Some(repo_key.clone()), None),
                        entry,
                        Some(i.hash),
                        i.trusted,
                        None,
                        &config.disabled,
                    ),
                    Ok(_) => {}
                    Err(e) => self.add(
                        (source, Some(repo_key.clone()), None),
                        entry,
                        None,
                        false,
                        Some(e.to_string()),
                        &config.disabled,
                    ),
                }
            }
        }
        let trusted = trusted || {
            let project = trust::project(&core.env(), repo.as_ref())?;
            trust::trusted(&core.config_dir, repo, &project)
        };
        self.load_folder(
            Source::Project,
            Some(repo_key),
            Some(Path::new(repo).join(".claude")),
            true,
            trusted,
            &config.disabled,
        );
        Ok(())
    }
}

/// The keys that skills of the checkout `from` have in `all`, as they are for `to`.
pub(crate) fn keys_at(all: &BTreeSet<String>, from: &Path, to: &Path) -> Vec<String> {
    let [from, to] = [from, to].map(|p| format!(":{}:", p.display()));
    let of = all.iter().filter(|key| key.contains(&from));
    of.map(|key| key.replacen(&from, &to, 1)).collect()
}

/// Whether two keys are of one skill, in any checkouts of its repository.
pub(crate) fn same_skill(a: &str, b: &str) -> bool {
    let of = |key: &str| {
        let (source, rest) = key.split_once(':')?;
        let (repo, name) = rest.rsplit_once(':')?;
        let repo = Path::new(repo);
        let repo = repo
            .is_absolute()
            .then(|| repo_defaults::main_checkout(repo))?;
        Some((source.to_owned(), repo, name.to_owned()))
    };
    a == b || of(a).is_some_and(|a| Some(a) == of(b))
}

#[cfg(test)]
mod tests {
    use super::super::BLOCK;
    use super::super::tests::{put, setup};
    use super::*;

    #[test]
    fn a_skill_turned_off_or_trusted_for_a_repository_is_so_in_its_worktrees() {
        let (sb, repo) = setup();
        let file = ".claude/skills/deploy/SKILL.md";
        let text = "---\nname: deploy\nallowed-tools: Bash\n---\nDeploy.";
        put(&Path::new(&repo).join(file), text);
        sb.commit(repo.as_ref(), file, text, "skill");
        let tree = sb.path("tree");
        let at = tree.display().to_string();
        sb.git(repo.as_ref(), &["worktree", "add", "-qb", "side", &at]);
        let project = trust::project(&sb.state.env(), repo.as_ref()).unwrap();
        trust::trust(&sb.state.config_dir, &repo, &project).unwrap();
        let load = |trusted| {
            let s = Skills::load_trusted(&sb.state, None, Some(&at), trusted).unwrap();
            s.all.into_iter().find(|s| s.name == "deploy").unwrap()
        };
        assert!(!load(false).loads());
        assert!(load(true).loads());

        let main = Skills::load(&sb.state, Some(&repo)).unwrap();
        let key = main.active().next().unwrap().key();
        assert_eq!(load(true).key(), key);
        let off = |key: String| {
            let change = |c: &mut Config| c.disabled = BTreeSet::from([key]);
            sb.state.change_block(BLOCK, change).unwrap();
        };
        off(key.clone());
        assert!(load(true).disabled);
        let real = |path: &str| crate::os::real(Path::new(path)).display().to_string();
        let old = key.replace(&real(&repo), &real(&at));
        assert!(old != key && same_skill(&old, &key));
        off(old);
        assert!(load(true).disabled);
        assert!(
            Skills::load(&sb.state, Some(&repo))
                .unwrap()
                .active()
                .next()
                .is_some()
        );
        assert!(!same_skill("plugin:a:x", "plugin:b:x"));
    }
}
