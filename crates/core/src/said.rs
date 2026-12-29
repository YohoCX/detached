//! What the core says in words and other code tells apart. On the link and on disk these are the
//! words alone, as 0.11.2 writes and reads them; only here do words become a type.

use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Serialize};

use crate::error::Error;

macro_rules! said {
    ($($(#[$doc:meta])* $name:ident { $($kind:ident: [$($start:expr),+],)+ })+) => {$(
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(from = "String", into = "String")]
        pub enum $name {
            $($kind(String),)+
            Other(String),
        }

        impl From<String> for $name {
            fn from(words: String) -> Self {
                let starts = |with: &[&str]| with.iter().any(|with| words.starts_with(with));
                $(if starts(&[$($start),+]) {
                    return Self::$kind(words);
                })+
                Self::Other(words)
            }
        }

        impl From<&str> for $name {
            fn from(words: &str) -> Self {
                words.to_owned().into()
            }
        }

        impl From<$name> for String {
            fn from(said: $name) -> Self {
                said.to_string()
            }
        }

        impl Deref for $name {
            type Target = str;

            fn deref(&self) -> &str {
                match self {
                    $(Self::$kind(words) => words,)+
                    Self::Other(words) => words,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self)
            }
        }
    )+};
}

pub const NO_REMOTE: &str = "This repository has no remote on GitLab or GitHub";
pub const NO_TOKEN: &str = "no token stored";
pub const RECREATE: &str = "Confirm recreating the missing worktrees";
/// How the words of a task that waits for a limit begin.
pub const LIMIT: &str = "Waits for the usage limit";
pub const FETCH_FAILED: &str = "Fetch failed";
pub const PAUSED: &str = "Paused: ";

said! {
    /// Why the merge requests and pipelines of a repository cannot be read.
    Setup {
        NoRemote: [NO_REMOTE],
        NoAccount: ["No account for "],
    }

    /// Why a merge request cannot be merged now, as its server names it.
    Hold {
        Conflicts: ["conflict"],
        Unapproved: ["not approved"],
        Protected: ["blocked by branch protection"],
        PipelineFailed: ["ci must pass"],
        PipelineRuns: ["ci still running"],
        Threads: ["discussions not resolved"],
        Draft: ["draft"],
        Behind: ["need rebase"],
        ChangesAsked: ["requested changes"],
        Checking: ["checking", "unchecked", "preparing"],
    }

    /// Why an account could not be checked.
    Denied {
        NoToken: [NO_TOKEN],
    }

    /// Why something is not done until a person mends it.
    Refusal {
        NotAccepted: ["Accept the worktree recipe "],
        Recreate: [RECREATE],
        Login: ["401"],
        // Git knows nothing by it.
        BadName: ["fatal: Not a valid ", "invalid name: "],
    }

    /// Why a pairing knock did not go through.
    Knock {
        Denied: ["Pairing denied"],
        Differ: ["The words on the other computer differ"],
        AccessOff: ["Remote access is off"],
        Expired: [
            "Invitation expired",
            "Invitation was already resolved",
            "Invitation is invalid, expired or already used",
            "Invitation cancelled",
            "Pairing request expired"
        ],
        Version: ["This computer has version ", "Version "],
        NoAnswer: [
            "The other machine did not answer in time",
            "The link to the other machine broke off",
            "deadline has elapsed"
        ],
    }

    /// A step of making a worktree.
    Step {
        FetchFailed: [FETCH_FAILED],
    }

    /// Why a task waits or is stuck.
    Why {
        Limit: [LIMIT],
    }

    /// What `Always allow` allows.
    Rule {
        Exact: ["this exact "],
    }

    /// What a round of a Council says beside its findings.
    Warning {
        Paused: [PAUSED],
        // How its agents work, which warns of nothing; the last two are of 0.11.2 and older.
        Note: [
            "Agents may work here (",
            "The discussion is given to the agents as a quote",
            "Trusted (",
            "Line 5 is a mitigation: "
        ],
    }
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        match error {
            Error::Refused(why) => why,
            error => Self::Other(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_of_an_older_version_become_the_type_and_go_out_as_they_came() {
        let words = r#"["No account for git.example; add one in Settings.","Something new"]"#;
        let read: Vec<Setup> = serde_json::from_str(words).unwrap();
        assert!(matches!(read[..], [Setup::NoAccount(_), Setup::Other(_)]));
        assert_eq!(serde_json::to_string(&read).unwrap(), words);

        let old = "Trusted (your branch): participants run unsandboxed in orchestrator mode";
        assert!(matches!(old.into(), Warning::Note(_)));
        for held in ["conflict", "conflicts"] {
            assert!(matches!(held.into(), Hold::Conflicts(_)));
        }
    }
}
