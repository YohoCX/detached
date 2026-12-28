//! What a mission's work is compared with.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::Member;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, out};
use crate::git::{compare, log, worktree};
use crate::state::AppState;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComparisonBase {
    Selected {
        reference: String,
        sha: std::result::Result<String, String>,
    },
    Unavailable(String),
}

impl Member {
    pub fn base_ref(&self) -> ComparisonBase {
        self.comparison_base.clone().unwrap_or_else(|| {
            if self.base_sha.is_empty() {
                ComparisonBase::Unavailable("No comparison base was recorded".into())
            } else {
                ComparisonBase::Selected {
                    reference: self.base_sha.chars().take(7).collect(),
                    sha: Ok(self.base_sha.clone()),
                }
            }
        })
    }

    /// The refs its work is compared with; None when they are looked for each time.
    pub fn target_refs(&self) -> Option<[String; 2]> {
        match self.base_ref() {
            ComparisonBase::Selected { reference, sha } => {
                sha.is_ok().then(|| compare::target_refs(&reference))
            }
            ComparisonBase::Unavailable(_) => None,
        }
    }

    /// Its base; where the server names no default branch, the point its work left the local one.
    pub(crate) fn base_here(&self, env: &Env) -> ComparisonBase {
        let base = self.base_ref();
        let unnamed = matches!(&base, ComparisonBase::Selected { reference, sha: Err(_) }
            if reference == "origin/HEAD");
        let left = || {
            let repo = Path::new(&self.repo);
            let branch = compare::default_base(env, repo)
                .or_else(|_| out(env, repo, &["symbolic-ref", "-q", "HEAD"], Kind::Read))
                .ok()?;
            let branch = branch.trim();
            let name = branch.strip_prefix("refs/heads/");
            Some(ComparisonBase::Selected {
                sha: Ok(log::merge_base(env, repo, branch, &self.base_sha).ok()?),
                reference: name
                    .unwrap_or(branch.trim_start_matches("refs/remotes/"))
                    .into(),
            })
        };
        unnamed.then(left).flatten().unwrap_or(base)
    }
}

/// The branch that `repo` stands on, or its commit.
fn head_name(env: &Env, repo: &Path) -> Result<String> {
    let read = |args: &[&str]| out(env, repo, args, Kind::Read);
    let name = read(&["symbolic-ref", "-q", "--short", "HEAD"])
        .or_else(|_| read(&["rev-parse", "HEAD"]))?;
    Ok(name.trim().into())
}

pub(super) fn comparison_base(
    core: &AppState,
    repo: &Path,
    base: Option<&str>,
    recipe_base: Result<Option<String>>,
) -> ComparisonBase {
    let env = core.env();
    let reference = match base {
        Some(base) => {
            if base.starts_with("origin/")
                && let Ok(sha) = worktree::sha(&env, repo, &format!("refs/remotes/{base}"))
            {
                return ComparisonBase::Selected {
                    reference: base.into(),
                    sha: Ok(sha),
                };
            }
            Ok(base.into())
        }
        None => recipe_base.and_then(|base| match base {
            Some(base) => worktree::recipe_base(&env, repo, &base),
            None => Ok("refs/remotes/origin/HEAD".into()),
        }),
    };
    // The main checkout may stand elsewhere later.
    let named = reference.and_then(|r| match r.as_str() {
        "HEAD" => head_name(&env, repo),
        _ => Ok(r),
    });
    match named {
        Ok(reference) => ComparisonBase::Selected {
            sha: worktree::sha(&env, repo, &reference).map_err(|e| e.to_string()),
            reference: reference.trim_start_matches("refs/remotes/").into(),
        },
        Err(error) => ComparisonBase::Unavailable(error.to_string()),
    }
}

/// The branch that `base` names, without its server; the default one for a tag or a commit.
pub(super) fn target_branch(env: &Env, repo: &Path, base: &ComparisonBase) -> Result<String> {
    let reference = match base {
        ComparisonBase::Selected { reference, .. } => reference,
        ComparisonBase::Unavailable(e) => return Err(Error::Other(e.clone())),
    };
    match compare::branch_of(env, repo, reference) {
        Ok(Some(branch)) => Ok(branch),
        Err(e) if !reference.ends_with("/HEAD") => Err(e),
        _ => compare::default_branch(env, repo),
    }
}
