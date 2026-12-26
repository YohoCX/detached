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
    match reference {
        Ok(reference) => ComparisonBase::Selected {
            sha: worktree::sha(&env, repo, &reference).map_err(|e| e.to_string()),
            reference: reference.trim_start_matches("refs/remotes/").into(),
        },
        Err(error) => ComparisonBase::Unavailable(error.to_string()),
    }
}

/// The branch that `base` names, without its server.
pub(super) fn target_branch(env: &Env, repo: &Path, base: &ComparisonBase) -> Result<String> {
    let reference = match base {
        ComparisonBase::Selected { reference, .. } => reference,
        ComparisonBase::Unavailable(e) => return Err(Error::Other(e.clone())),
    };
    let resolve = |reference: &str| {
        out(
            env,
            repo,
            &[
                "rev-parse",
                "--symbolic-full-name",
                "--verify",
                "--end-of-options",
                reference,
            ],
            Kind::Read,
        )
    };
    let resolved = resolve(&format!("refs/remotes/{reference}")).or_else(|_| resolve(reference))?;
    let full = if resolved.trim_end().ends_with("/HEAD") {
        out(
            env,
            repo,
            &["symbolic-ref", "-q", resolved.trim()],
            Kind::Read,
        )?
    } else {
        resolved
    };
    let name = full.trim();
    let branch = name.strip_prefix("refs/heads/").or_else(|| {
        name.strip_prefix("refs/remotes/")?
            .split_once('/')
            .map(|(_, branch)| branch)
    });
    branch
        .filter(|b| !b.is_empty() && *b != "HEAD")
        .map(String::from)
        .ok_or_else(|| Error::Other("The saved base does not name a target branch.".into()))
}
