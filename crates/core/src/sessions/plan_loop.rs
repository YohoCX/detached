use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{acceptance::ancestor, worker_checkout};
use crate::adapters::Provider;
use crate::backend::AgentChoice;
use crate::docs::Docs;
use crate::error::{Error, Result};
use crate::git::runner::{Kind, out};
use crate::git::{arg, locked, snapshot, status};
use crate::processes::{self, Agents, gate};
use crate::state::AppState;
use crate::trust;
use crate::types::{RepoInfo, RepoStatus};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub repo: String,
    pub branch: String,
    pub steps: Vec<Step>,
    #[serde(default, rename = "requestId", skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<u64>,
    #[serde(default, skip_serializing_if = "AgentChoice::is_empty")]
    pub agent: AgentChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub item: String,
    pub check: String,
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepReport {
    pub sha: String,
    pub summary: String,
}

pub enum Recovery {
    Verify(StepReport),
    Rerun {
        head: String,
        backup: Option<String>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Guard {
    pub trust: String,
    /// The settings' `Project::key`: bytes may move while it stays. Empty in an old baseline.
    #[serde(default)]
    pub key: String,
    /// Whether `trust` is the user's yes; only a fresh observation says.
    #[serde(skip)]
    pub trusted: bool,
    /// Local branches other than the stage; empty for one checked out in a worktree.
    pub heads: BTreeMap<String, String>,
}

impl Guard {
    pub fn check(&self, current: &Self) -> Result<()> {
        for (name, oid) in self.heads.iter().filter(|(_, oid)| !oid.is_empty()) {
            if current
                .heads
                .get(name)
                .is_none_or(|now| !now.is_empty() && now != oid)
            {
                return Err(Error::Other(format!(
                    "Branch {name} moved outside the plan. Continuing accepts the current branches."
                )));
            }
        }
        if self.trust != current.trust && (self.key.is_empty() || self.key != current.key) {
            return Err(Error::Other(
                "The stage checkout's agent settings changed.".into(),
            ));
        }
        if self.trust == current.trust {
            current.require_trusted()?;
        }
        Ok(())
    }

    /// The baseline of a plan: the settings must be the user's yes.
    pub fn require_trusted(&self) -> Result<()> {
        if self.trusted {
            return Ok(());
        }
        Err(Error::Other(
            "Trust the stage checkout's agent settings before continuing.".into(),
        ))
    }
}

impl Plan {
    pub fn guard(
        &self,
        core: &AppState,
        owner: &(String, String),
        provider: &Provider,
    ) -> Result<Guard> {
        worker_checkout(core, &owner.0, &owner.1, &self.repo)?;
        let project = trust::project(&core.env(), Path::new(&self.repo))?;
        if let Some(why) = project.refuses(provider.trust) {
            return Err(Error::Other(format!(
                "{} cannot run here: {why}",
                provider.name
            )));
        }
        let trusted = trust::trusted(&core.config_dir, &self.repo, &project);
        let refs = out(
            &core.env(),
            Path::new(&self.repo),
            &[
                "for-each-ref",
                "--format=%(refname:strip=2)%00%(objectname)%00%(worktreepath)",
                "refs/heads",
            ],
            Kind::Read,
        )?;
        let heads = refs
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\0');
                let (name, oid) = (parts.next()?, parts.next()?);
                let checked_out = parts.next().is_some_and(|path| !path.is_empty());
                (name != self.branch).then(|| {
                    (
                        name.to_owned(),
                        if checked_out { "" } else { oid }.to_owned(),
                    )
                })
            })
            .collect();
        Ok(Guard {
            trust: project.fingerprint,
            key: project.key,
            trusted,
            heads,
        })
    }

    pub fn prepare(&self, core: &AppState, owner: &(String, String)) -> Result<String> {
        if self.budget == Some(0) {
            return Err(Error::Other(
                "Give the plan a positive token budget.".into(),
            ));
        }
        if self.branch.trim().is_empty()
            || self.steps.is_empty()
            || self
                .steps
                .iter()
                .any(|s| s.item.trim().is_empty() || s.check.trim().is_empty())
        {
            return Err(Error::Other(
                "Give the plan a stage branch and each step an item and a check.".into(),
            ));
        }
        let (_, head) = self.checkout(core, owner, true)?;
        if processes::get(core, Path::new(&self.repo), gate::NAME)?.agents != Agents::Start {
            return Err(Error::Other(
                "The check process must let agents start it.".into(),
            ));
        }
        Ok(head)
    }

    pub fn step_checkout(
        &self,
        core: &AppState,
        owner: &(String, String),
        base: &str,
        resuming: bool,
    ) -> Result<(RepoInfo, String)> {
        let (info, head) = self.checkout(core, owner, !resuming)?;
        if head != base
            && (!resuming || !ancestor(&core.env(), Path::new(&self.repo), base, &head)?)
        {
            return Err(Error::Other(format!(
                "Stage HEAD {head} moved from the approved or verified commit {base}."
            )));
        }
        Ok((info, head))
    }

    fn checkout(
        &self,
        core: &AppState,
        owner: &(String, String),
        clean: bool,
    ) -> Result<(RepoInfo, String)> {
        let (info, status, head) = self.stage(core, owner)?;
        if clean && !status.changes.is_empty() {
            return Err(dirty_stage());
        }
        Ok((info, head))
    }

    fn stage(
        &self,
        core: &AppState,
        owner: &(String, String),
    ) -> Result<(RepoInfo, RepoStatus, String)> {
        crate::knowledge::require_writable(core, Path::new(&self.repo))?;
        let info = worker_checkout(core, &owner.0, &owner.1, &self.repo)?;
        let status = status::status(&core.env(), Path::new(&self.repo))?;
        let head = status
            .head
            .clone()
            .filter(|_| status.branch.as_deref() == Some(&self.branch))
            .ok_or_else(|| {
                Error::Other(format!(
                    "Check out stage branch {} at a commit.",
                    self.branch
                ))
            })?;
        if status.in_progress.is_some() {
            return Err(dirty_stage());
        }
        Ok((info, status, head))
    }

    pub fn recover(
        &self,
        core: &AppState,
        owner: &(String, String),
        dispatched_head: &str,
        attempt: &str,
        report: Option<StepReport>,
    ) -> Result<Recovery> {
        if attempt.is_empty() || !attempt.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error::Other("Invalid plan dispatch id.".into()));
        }
        let repo = Path::new(&self.repo);
        let env = core.env();
        locked(core, repo, || {
            let (_, status, head) = self.stage(core, owner)?;
            if head != dispatched_head && !ancestor(&env, repo, arg(dispatched_head)?, &head)? {
                return Err(Error::Other(format!(
                    "Stage HEAD {head} moved away from the dispatched commit {dispatched_head}."
                )));
            }
            let prefix = format!("refs/detached/loop/{attempt}/");
            let mut backup = None;
            if !status.changes.is_empty() {
                backup = Some(snapshot::back_up_dirty(&env, repo, &head, &prefix)?);
                self.checkout(core, owner, true)?;
            } else {
                let refs = out(
                    &env,
                    repo,
                    &["for-each-ref", "--format=%(refname)", &prefix],
                    Kind::Read,
                )?;
                if let Some(name) = refs.lines().next() {
                    backup = name.rsplit_once('/').map(|(dir, _)| format!("{dir}/"));
                }
            }
            if backup.is_some() {
                return Ok(Recovery::Rerun { head, backup });
            }
            match report {
                Some(report) => Ok(Recovery::Verify(report)),
                None if head != dispatched_head => Ok(Recovery::Verify(StepReport {
                    sha: head,
                    summary: status
                        .last_commit
                        .filter(|commit| !commit.subject.is_empty())
                        .map_or_else(
                            || "Recovered a commit from the interrupted step.".into(),
                            |commit| commit.subject,
                        ),
                })),
                None => Ok(Recovery::Rerun { head, backup: None }),
            }
        })
    }

    pub fn verify(
        &self,
        core: &AppState,
        owner: &(String, String),
        base: &str,
        report: &StepReport,
    ) -> Result<()> {
        let (_, head) = self.checkout(core, owner, true)?;
        if head != report.sha {
            return Err(Error::Other(format!(
                "Reported SHA {} differs from stage HEAD {head}.",
                report.sha
            )));
        }
        if head == base || !ancestor(&core.env(), Path::new(&self.repo), base, &head)? {
            return Err(Error::Other(format!(
                "The step must commit on top of {base}."
            )));
        }
        Ok(())
    }

    pub fn brief(
        &self,
        index: usize,
        head: &str,
        state: &str,
        previous: Option<&StepReport>,
    ) -> String {
        let step = &self.steps[index];
        let previous =
            previous.map_or_else(|| "None".into(), |r| format!("{}\n{}", r.sha, r.summary));
        let docs = Docs::read(Path::new(&self.repo))
            .may_need(&step.paths)
            .iter()
            .map(|d| format!("{} ({})", d.doc, d.section))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "Item\n{}\n\nCheck\n{}\n\nCheckout HEAD {head}\n\nSTATE\n{}\n\n\
             Previous report\n{previous}\n\nDocs that may need an update\n{}\n\n\
             Work in this checkout and commit the step on the stage branch. Keep the worktree clean. \
             Keep all other refs unchanged and leave pushing to the owner. \
             Run every command in the foreground and wait for it; give a long command a long \
             timeout instead of sending it to the background. Ending your turn ends the step and \
             kills what still runs, so never end it to wait for something. \
             Call report_step with the full commit SHA and a summary, then end your turn. \
             Detached runs the repository check before advancing.",
            step.item,
            step.check,
            state.trim_end(),
            if docs.is_empty() {
                "None identified"
            } else {
                &docs
            },
        )
    }
}

fn dirty_stage() -> Error {
    Error::Other("The stage worktree must be clean and have no Git operation in progress.".into())
}

impl StepReport {
    pub fn check(&self) -> std::result::Result<(), String> {
        if !matches!(self.sha.len(), 40 | 64)
            || !self.sha.bytes().all(|b| b.is_ascii_hexdigit())
            || self.summary.trim().is_empty()
        {
            return Err("Give report_step a full commit SHA and a summary.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::CLAUDE;
    use crate::council::marks;
    use crate::git::testutil::Sandbox;
    use crate::sessions;
    use crate::state::Cancel;

    #[test]
    fn the_gate_and_report_are_bound_to_a_clean_stage_commit() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo").canonicalize().unwrap();
        let ws = sb.state.save_workspace("Work".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let tree = sb.path("stage");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "stage", tree.to_str().unwrap()],
        );
        let set = sessions::adopt(&sb.state, &ws, "Stage", &[tree.display().to_string()]).unwrap();
        let owner = (ws, set.id);
        let plan = Plan {
            agent: Default::default(),
            repo: set.members[0].path.clone(),
            branch: "stage".into(),
            steps: vec![Step {
                item: "Change the code".into(),
                check: "Read the result".into(),
                paths: vec![],
            }],
            request_id: None,
            budget: None,
            plugins: None,
        };
        let tree = Path::new(&plan.repo);
        let mut def = processes::Definition {
            name: gate::NAME.into(),
            command: "echo changed > gate-output".into(),
            agents: Agents::Start,
            ..Default::default()
        };
        processes::save(&sb.state, &repo, &def).unwrap();
        assert!(
            plan.prepare(&sb.state, &owner)
                .unwrap_err()
                .to_string()
                .contains("trusted")
        );
        marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        let base = plan.prepare(&sb.state, &owner).unwrap();
        sb.git(&repo, &["branch", "kept"]);
        let read_guard = || plan.guard(&sb.state, &owner, &CLAUDE);
        let guard = read_guard().unwrap();
        let mut report = StepReport {
            sha: base.clone(),
            summary: "Changed the code".into(),
        };
        assert!(plan.verify(&sb.state, &owner, &base, &report).is_err());
        sb.commit(tree, "result.md", "checked", "step");
        assert!(
            plan.verify(&sb.state, &owner, &base, &report)
                .unwrap_err()
                .to_string()
                .contains("differs")
        );
        assert!(gate::run_on(&sb.state, tree, &plan.branch, &base, &Cancel::default()).is_err());
        assert!(!tree.join("gate-output").exists());

        report.sha = sb.git(tree, &["rev-parse", "HEAD"]);
        assert!(plan.verify(&sb.state, &owner, &base, &report).is_ok());
        assert!(guard.check(&read_guard().unwrap()).is_ok());
        sb.git(tree, &["tag", "other"]);
        sb.git(
            tree,
            &["update-ref", "refs/remotes/origin/main", &report.sha],
        );
        sb.git(tree, &["branch", "new"]);
        sb.commit(
            &repo,
            "main.md",
            "elsewhere",
            "main moves in its own checkout",
        );
        assert!(guard.check(&read_guard().unwrap()).is_ok());
        sb.git(tree, &["branch", "-f", "kept", &report.sha]);
        let moved = read_guard().unwrap();
        assert!(
            guard
                .check(&moved)
                .unwrap_err()
                .to_string()
                .contains("Branch kept moved")
        );
        assert!(moved.check(&read_guard().unwrap()).is_ok());
        sb.git(tree, &["branch", "-f", "kept", &base]);
        assert!(matches!(
            plan.recover(&sb.state, &owner, &base, "dispatch", None).unwrap(),
            Recovery::Verify(recovered) if recovered.sha == report.sha && recovered.summary == "step"
        ));
        let gate = || {
            gate::run_on(
                &sb.state,
                tree,
                &plan.branch,
                &report.sha,
                &Cancel::default(),
            )
        };
        assert!(gate().unwrap_err().to_string().contains("stage worktree"));
        assert!(tree.join("gate-output").exists());
        assert!(plan.verify(&sb.state, &owner, &base, &report).is_err());
        let Recovery::Rerun {
            head,
            backup: Some(backup),
        } = plan
            .recover(&sb.state, &owner, &base, "dispatch", Some(report.clone()))
            .unwrap()
        else {
            panic!("recovery must back up dirty edits and rerun the step");
        };
        assert_eq!(head, report.sha);
        assert_eq!(
            sb.git(tree, &["show", &format!("{backup}tree:gate-output")]),
            "changed"
        );
        assert!(!tree.join("gate-output").exists());
        assert!(matches!(
            plan.recover(&sb.state, &owner, &base, "dispatch", None).unwrap(),
            Recovery::Rerun { backup: Some(refname), .. } if refname == backup
        ));
        def.command = "echo checked".into();
        processes::save(&sb.state, &repo, &def).unwrap();
        assert_eq!(gate().unwrap().exit_code, Some(0));
        assert!(plan.verify(&sb.state, &owner, &base, &report).is_ok());
        assert!(guard.check(&read_guard().unwrap()).is_ok());

        let settings = tree.join(".claude/settings.json");
        std::fs::create_dir(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, r#"{"permissions":{"allow":["Bash(*)"]}}"#).unwrap();
        assert!(read_guard().unwrap().require_trusted().is_err());
        let project = trust::project(&sb.state.env(), tree).unwrap();
        trust::trust(&sb.state.config_dir, &plan.repo, &project).unwrap();
        assert!(
            guard
                .check(&read_guard().unwrap())
                .unwrap_err()
                .to_string()
                .contains("agent settings changed")
        );

        let mut wrong_branch = plan.clone();
        wrong_branch.branch = "main".into();
        assert!(
            wrong_branch
                .verify(&sb.state, &owner, &base, &report)
                .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_plan_gate_cannot_push() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo").canonicalize().unwrap();
        marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        processes::save(
            &sb.state,
            &repo,
            &processes::Definition {
                name: gate::NAME.into(),
                command: "git push origin HEAD:refs/heads/leaked".into(),
                agents: Agents::Start,
                ..Default::default()
            },
        )
        .unwrap();
        let head = sb.git(&repo, &["rev-parse", "HEAD"]);
        let report =
            gate::run_once_on(&sb.state, &repo, "main", &head, "push", &Cancel::default()).unwrap();
        assert_ne!(report.exit_code, Some(0));
        assert!(
            std::fs::read_to_string(report.log_path)
                .unwrap()
                .contains("transport 'file' not allowed")
        );
        assert_eq!(
            sb.git(
                &sb.path("origin.git"),
                &["for-each-ref", "--format=%(refname)"]
            ),
            "refs/heads/main"
        );
    }

    #[test]
    fn the_brief_includes_stage_state_previous_report_and_covered_docs() {
        let sb = Sandbox::new();
        let path = sb.path("checkout");
        let docs = path.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(
            docs.join("INDEX.md"),
            "- docs/status.md — src/status.rs — read when changing status.\n",
        )
        .unwrap();
        std::fs::write(docs.join("status.md"), "## Purpose\nStatus documentation\n").unwrap();
        let plan = Plan {
            agent: Default::default(),
            repo: path.display().to_string(),
            branch: "stage".into(),
            steps: vec![
                Step {
                    item: "Update status".into(),
                    check: "Run the status checks".into(),
                    paths: vec!["src/status.rs".into()],
                };
                2
            ],
            request_id: None,
            budget: None,
            plugins: None,
        };
        let report = StepReport {
            sha: "44".repeat(20),
            summary: "Added the model".into(),
        };
        let state = "Stage branch stage\nCompleted 1 of 2 steps\n";
        let brief = plan.brief(1, &report.sha, state, Some(&report));
        for expected in [
            "Update status",
            "Run the status checks",
            state,
            &report.sha,
            &report.summary,
            "docs/status.md (Flow)",
            "report_step",
            "Run every command in the foreground",
            "never end it to wait",
        ] {
            assert!(brief.contains(expected), "{brief}");
        }
    }

    #[test]
    fn moved_settings_bytes_with_the_same_key_pass_the_checkpoint() {
        let guard = |trust: &str, key: &str, trusted| Guard {
            trust: trust.into(),
            key: key.into(),
            trusted,
            heads: BTreeMap::new(),
        };
        let base = guard("a", "hook x", true);
        assert!(base.check(&guard("b", "hook x", false)).is_ok());
        assert!(base.check(&guard("b", "hook y", true)).is_err());
        assert!(base.check(&guard("a", "hook x", false)).is_err());
        assert!(base.check(&guard("a", "hook x", true)).is_ok());
        let old = guard("a", "", true);
        assert!(old.check(&guard("b", "", false)).is_err());
        assert!(old.check(&guard("b", "hook x", true)).is_err());
        assert!(old.check(&guard("a", "hook x", true)).is_ok());
    }
}
