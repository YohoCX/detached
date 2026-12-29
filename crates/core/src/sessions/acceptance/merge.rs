use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Commit, ancestor, base_sha, clean, stray};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::{compare, status, worktree};
use crate::sessions::{ComparisonBase, Member, MemberState};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Merge {
    NoCommits,
    AlreadyMerged,
    FastForward { head: String, tree: Option<PathBuf> },
    Rebase { head: String, tree: Option<PathBuf> },
}

pub(super) struct PlanInput<'a> {
    pub(super) env: &'a Env,
    pub(super) member: &'a Member,
    pub(super) base: &'a ComparisonBase,
    pub(super) commit: &'a std::result::Result<Commit, String>,
    pub(super) target: &'a std::result::Result<String, String>,
    pub(super) stray: Option<&'a (String, bool)>,
    pub(super) trees: Option<&'a [worktree::Linked]>,
    pub(super) base_merge: Option<&'a str>,
}

pub(super) struct MergePlan {
    pub(super) behind: std::result::Result<u32, String>,
    pub(super) merge: std::result::Result<Merge, String>,
    pub(super) merged: bool,
    pub(super) loose: bool,
}

pub(super) fn plan_merge(input: PlanInput<'_>) -> MergePlan {
    let PlanInput {
        env,
        member,
        base,
        commit,
        target,
        stray,
        trees,
        base_merge,
    } = input;
    let (repo, checkout, state) = (
        Path::new(&member.repo),
        Path::new(&member.path),
        member.state,
    );
    let server = match base {
        ComparisonBase::Selected { reference, .. } => Some(reference.as_str()),
        ComparisonBase::Unavailable(_) => None,
    };
    let (mut target_head, mut server_head) = (None, None);
    let behind = match (state, target, server) {
        (MemberState::Ready, Ok(target), Some(from)) => {
            compare::behind_with_refs(env, checkout, from, target)
                .map(|(n, th, sh)| {
                    (target_head, server_head) = (th, sh);
                    n
                })
                .map_err(|e| e.to_string())
        }
        (MemberState::Ready, Err(why), _) => Err(why.clone()),
        (state, ..) => Err(state.label().to_lowercase()),
    };
    let here_ref = target.as_ref().ok().map(|t| format!("refs/heads/{t}"));
    let base_pair = base_sha(base).ok().zip(base_merge);
    let (merged_here, merged) = commit
        .as_ref()
        .map(|c| c.sha.as_str())
        .ok()
        .or(stray.map(|(sha, _)| sha.as_str()))
        .map_or((None, false), |sha| {
            merged_into(
                env,
                repo,
                sha,
                base_pair,
                here_ref.as_deref().map(|r| (r, target_head.as_deref())),
                server.map(|s| (s, server_head.as_deref())),
            )
        });
    let bare = || merged && !stray::worked(env, checkout, target.as_deref().ok());
    let loose =
        stray.is_some_and(|(sha, clean)| !clean || !merged && !stray::on_a_branch(env, repo, sha));
    let hints = PreviewHints {
        trees,
        target_head: target_head.as_deref(),
        merged_here,
        base_merge,
    };
    let merge = match (commit, stray) {
        (Ok(c), _) if c.clean && (c.ahead == Ok(0) || bare()) => Ok(Merge::NoCommits),
        (Ok(c), _) => c
            .ahead
            .as_ref()
            .and(target.as_ref())
            .map_err(Clone::clone)
            .and_then(|target| {
                merge_preview(env, repo, c, base, target, &hints).map_err(|e| e.to_string())
            }),
        (Err(_), Some((_, true))) if merged => Ok(match bare() {
            true => Merge::NoCommits,
            false => Merge::AlreadyMerged,
        }),
        (Err(why), _) => Err(why.clone()),
    };
    MergePlan {
        behind,
        merge,
        merged,
        loose,
    }
}

struct PreviewHints<'a> {
    trees: Option<&'a [worktree::Linked]>,
    target_head: Option<&'a str>,
    merged_here: Option<bool>,
    base_merge: Option<&'a str>,
}

/// Whether `sha` is already in the local target branch, or in its server ref.
fn merged_into(
    env: &Env,
    repo: &Path,
    sha: &str,
    base: Option<(&str, &str)>,
    target: Option<(&str, Option<&str>)>,
    server: Option<(&str, Option<&str>)>,
) -> (Option<bool>, bool) {
    let check = |target_ref: &str, resolved: Option<&str>| -> bool {
        if resolved == Some(sha) {
            return true;
        }
        if let (Some((base_sha, merge_base)), Some(resolved)) = (base, resolved)
            && resolved == base_sha
        {
            return merge_base == sha;
        }
        ancestor(env, repo, sha, resolved.unwrap_or(target_ref)).unwrap_or(false)
    };
    let merged_here = target.map(|(name, resolved)| check(name, resolved));
    if merged_here == Some(true) {
        return (merged_here, true);
    }
    let same_target = match (target, server) {
        (Some((_, Some(t))), Some((_, Some(s)))) => t == s,
        (Some((t_name, _)), Some((s_name, None))) => {
            t_name.strip_prefix("refs/heads/") == Some(s_name)
        }
        _ => false,
    };
    let merged_server =
        !same_target && server.is_some_and(|(name, resolved)| check(name, resolved));
    (merged_here, merged_server)
}

fn merge_preview(
    env: &Env,
    repo: &Path,
    commit: &Commit,
    base: &ComparisonBase,
    target: &str,
    hints: &PreviewHints<'_>,
) -> Result<Merge> {
    if !commit.clean {
        return Err(Error::Other(
            "Commit or stash the session worktree's changes first.".into(),
        ));
    }
    if target == commit.branch {
        return Err(Error::Other("The worktree is on the target branch.".into()));
    }
    let head = match hints.target_head {
        Some(head) => head.to_owned(),
        None => worktree::sha(env, repo, &format!("refs/heads/{target}"))?,
    };
    let merged = match hints.merged_here {
        Some(merged) => merged,
        None => ancestor(env, repo, &commit.sha, &head)?,
    };
    if merged {
        return Ok(Merge::AlreadyMerged);
    }
    let base = base_sha(base)?;
    let base_anc_commit = || match hints.base_merge {
        Some(m) => Ok(m == base),
        None => ancestor(env, repo, base, &commit.sha),
    };
    let ff = if head == base {
        base_anc_commit()?
    } else {
        ancestor(env, repo, &head, &commit.sha)?
    };
    let base_anc_head = if head == base {
        true
    } else {
        ancestor(env, repo, base, &head)?
    };
    if !base_anc_head || (!ff && !base_anc_commit()?) {
        return Err(Error::Other(format!(
            "{target} cannot fast-forward to this commit."
        )));
    }
    let owned_trees;
    let trees = match hints.trees {
        Some(trees) => trees,
        None => {
            owned_trees = worktree::all_linked(env, repo)?;
            &owned_trees
        }
    };
    let tree = trees
        .iter()
        .find(|t| t.branch.as_deref() == Some(target))
        .map(|t| t.path.clone());
    if let Some(tree) = &tree {
        require_clean_target(env, tree, target, &head)?;
    }
    Ok(if ff {
        Merge::FastForward { head, tree }
    } else {
        Merge::Rebase { head, tree }
    })
}

pub(super) fn require_clean_target(env: &Env, tree: &Path, branch: &str, head: &str) -> Result<()> {
    let st = status::summary(env, tree)?;
    let stands = st.branch.as_deref() == Some(branch) && st.head.as_deref() == Some(head);
    let why = match clean(&st) {
        true if stands => return Ok(()),
        true => "has just moved. Try again",
        false => "has changes that are not committed. Commit or stash them first",
    };
    Err(Error::Other(format!("{branch} {why}")))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::sessions::acceptance::review;
    use crate::sessions::adopt;

    #[test]
    fn review_avoids_duplicate_worktree_head_and_ancestor_queries() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let tree = sb.path("topic");
        let at = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "topic", &at]);
        sb.commit(&tree, "work.txt", "work\n", "work");
        let set = adopt(&sb.state, &ws, "Topic", &[at]).unwrap();

        let trace = sb.path("git.trace");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("GIT_TRACE".into(), trace.display().to_string()));
        let read = || -> Vec<String> {
            fs::read_to_string(&trace)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
                .collect()
        };

        let ff = review(&sb.state, &ws, &set);
        assert!(matches!(ff[0].merge, Ok(Merge::FastForward { .. })));
        let ran = read();
        let check = |label: &str, cmds: &[String], max_total: usize| {
            let wt = cmds
                .iter()
                .filter(|c| c.starts_with("git worktree"))
                .count();
            let head = cmds
                .iter()
                .filter(|c| c.starts_with("git rev-parse") && c.ends_with(" HEAD"))
                .count();
            let all = cmds.join("\n");
            assert!(wt <= 1, "{label}: {wt} worktree calls:\n{all}");
            assert_eq!(head, 0, "{label}: redundant rev-parse HEAD:\n{all}");
            assert!(
                cmds.len() <= max_total,
                "{label}: {} of {max_total} git calls:\n{all}",
                cmds.len()
            );
        };
        check("fast-forward", &ran, 11);

        sb.commit(&repo, "main.txt", "main\n", "main");
        let before = read().len();
        let rebase = review(&sb.state, &ws, &set);
        assert!(matches!(rebase[0].merge, Ok(Merge::Rebase { .. })));
        check("rebase", &read()[before..], 12);
    }
}
