//! Why a task does not go on, told apart for its agents and for a person.

use crate::error::Error;

#[derive(Debug)]
pub enum Stuck {
    /// Its worker said neither that it is done nor what it needs.
    Silent,
    /// Its agent did not start, or broke off.
    Failed(String),
    /// Its conversation did not open again.
    Lost(String),
    Uncommitted {
        branch: String,
    },
    /// The commit it reported is somewhere else.
    Elsewhere {
        sha: String,
        branch: String,
    },
    Conflict {
        with: String,
        files: Vec<String>,
    },
    Check {
        summary: String,
        log: String,
    },
    /// The agent settings of this repository wait for a person.
    Untrusted(String),
    SettingsChanged,
    /// The person lets agents start no workers.
    Forbidden,
    /// It belonged to a plan of 0.11.2 or older.
    Updated,
    Error(Error),
}

impl From<Error> for Stuck {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

impl Stuck {
    /// For its worker, who may put it right, and for the lead.
    pub fn to_agent(&self) -> String {
        match self {
            Self::Silent => "You ended your turn without report_step or ask_lead.".into(),
            Self::Failed(why) => why.clone(),
            Self::Lost(why) => format!("The last worker could not go on: {why}"),
            Self::Uncommitted { branch } => {
                format!("Commit everything on {branch} and leave the worktree clean.")
            }
            Self::Elsewhere { sha, branch } => {
                format!("The reported commit {sha} is not on {branch}.")
            }
            Self::Conflict { with, files } => format!(
                "Others changed the same lines in {}. Merge {with} into your branch, resolve the \
                 conflicts so that both changes hold, check, commit and report again.",
                files.join(", ")
            ),
            Self::Check { summary, log } => format!(
                "The check failed on your work joined with the mission's branch.\n{summary}\n\
                 The full log: {log}"
            ),
            Self::SettingsChanged => "Its worker changed the agent settings of the repository, \
                                      and a person has to accept them."
                .into(),
            Self::Forbidden => "The user does not let agents start workers.".into(),
            Self::Untrusted(_) | Self::Updated | Self::Error(_) => self.to_person(),
        }
    }

    pub fn to_person(&self) -> String {
        match self {
            Self::Silent => "Its agent stopped without saying whether it is done".into(),
            Self::Failed(why) => format!("Its agent failed. {why}"),
            Self::Lost(why) => format!("Its agent could not go on. {why}"),
            Self::Uncommitted { .. } => "Its agent did not commit all of its work".into(),
            Self::Elsewhere { .. } => "Its agent named a commit that is not on its branch".into(),
            Self::Conflict { files, .. } => format!(
                "Others changed the same lines in {}, and its agent did not join both changes",
                files.join(", ")
            ),
            Self::Check { summary, .. } => match summary.lines().next() {
                Some(first) => format!("The check failed on its work: {}", first.trim()),
                None => "The check failed on its work".into(),
            },
            Self::Untrusted(repo) => format!(
                "The agent settings of {repo} are not trusted yet: open a chat there and accept them."
            ),
            Self::SettingsChanged => {
                "Its agent changed the agent settings of the repository, and you have to accept them"
                    .into()
            }
            Self::Forbidden => "You do not let agents start workers".into(),
            Self::Updated => "The plan stopped with an update of Detached".into(),
            Self::Error(error) => error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_is_not_spoken_to_as_a_worker() {
        let text = String::from;
        let all = [
            Stuck::Silent,
            Stuck::Failed(text("Overloaded")),
            Stuck::Lost(text("No conversation found")),
            Stuck::Uncommitted {
                branch: text("detached-task/s1/2"),
            },
            Stuck::Elsewhere {
                sha: text("0a1b"),
                branch: text("detached-task/s1/2"),
            },
            Stuck::Conflict {
                with: text("0a1b"),
                files: vec![text("a.rs"), text("b.rs")],
            },
            Stuck::Check {
                summary: text("error: no such field\n at a.rs:3"),
                log: text("/logs/1"),
            },
            Stuck::Untrusted(text("api")),
            Stuck::SettingsChanged,
            Stuck::Forbidden,
            Stuck::Updated,
            Stuck::Error(Error::Other(text("Codex is off in Settings"))),
        ];
        let said = all.map(|why| why.to_person());
        let agents = [
            "report_step",
            "ask_lead",
            "You ended",
            "your branch",
            "The user",
            "detached-task/",
            "0a1b",
            "/logs/",
            "\n",
        ];
        for words in &said {
            let of_agents = agents.iter().find(|with| words.contains(**with));
            assert_eq!(of_agents, None, "{words}");
        }
        assert_eq!(
            said[6],
            "The check failed on its work: error: no such field"
        );
    }
}
