//! Whose a worktree is.

use detached_core::any_path;
use detached_core::council::{fix as council_fix, tree as council_tree};
use detached_core::sessions::Workset;
use detached_core::sessions::tasks::tree as task_tree;
use kernel::workset::tasks::Tasks;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    Mission(String),
    Agent,
    Hand,
}

impl Owner {
    pub fn label(&self) -> String {
        match self {
            Self::Mission(name) => format!("the mission {name}"),
            Self::Agent => "an agent's".into(),
            Self::Hand => "by hand".into(),
        }
    }

    pub fn removable(&self) -> bool {
        !matches!(self, Self::Mission(_))
    }
}

pub(crate) fn worktree_owner(
    path: &str,
    branch: Option<&str>,
    sessions: &[Workset],
    tasks: Option<&Tasks>,
    same_path: impl Fn(&str, &str) -> bool,
) -> Owner {
    for set in sessions {
        if set
            .members
            .iter()
            .any(|m| m.claims_path() && same_path(&m.path, path))
        {
            return Owner::Mission(set.name.clone());
        }
    }
    if let Some(tasks) = tasks {
        let owns = tasks.values().any(|list| {
            let runs = list
                .tasks
                .iter()
                .filter_map(|t| t.run.as_ref())
                .chain(&list.over);
            runs.into_iter()
                .any(|r| !r.tree.is_empty() && same_path(&r.tree, path))
        });
        if owns {
            return Owner::Agent;
        }
    }
    if let Some(b) = branch
        && [task_tree::PREFIX, council_tree::PREFIX, council_fix::PREFIX]
            .into_iter()
            .any(|p| b.starts_with(&format!("{p}/")))
    {
        return Owner::Agent;
    }
    let norm = any_path::slashed(path);
    if norm.contains("/trees/tasks/") || norm.contains("/trees/trusted/") {
        return Owner::Agent;
    }
    Owner::Hand
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_worktree_owners() {
        let set: Workset = serde_json::from_value(serde_json::json!({
            "id": "s1",
            "name": "Login by link",
            "created": 1,
            "members": [{
                "repo": "/ws/web",
                "path": "/wt/fix-login",
                "branch": "fix-login",
                "base_sha": "abc",
                "state": "ready",
            }],
        }))
        .unwrap();
        assert_eq!(
            worktree_owner("/wt/fix-login", Some("fix-login"), &[set], None, |a, b| a
                == b),
            Owner::Mission("Login by link".into())
        );
        assert_eq!(
            worktree_owner("/wt/fix", Some("detached-task/s/1"), &[], None, |a, b| a
                == b),
            Owner::Agent
        );
        assert_eq!(
            worktree_owner("/wt/fix", Some("detached-fix/r/f1"), &[], None, |a, b| a
                == b),
            Owner::Agent
        );
        assert_eq!(
            worktree_owner("/data/trees/trusted/r/pinned", None, &[], None, |a, b| a
                == b),
            Owner::Agent
        );
        assert_eq!(
            worktree_owner(r"C:\data\trees\tasks\r\pinned", None, &[], None, |a, b| a
                == b),
            Owner::Agent
        );
        assert_eq!(
            worktree_owner("/wt/try-forms", Some("try-forms"), &[], None, |a, b| a == b),
            Owner::Hand
        );
    }
}
