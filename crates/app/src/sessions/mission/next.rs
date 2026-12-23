//! What the mission's next step is, from how each of its repositories stands.

use gpui_kit::SharedString;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::sessions) enum Checks {
    #[default]
    None,
    /// Not read yet.
    Unread,
    Running {
        done: usize,
        total: usize,
    },
    /// The name of a check that failed.
    Failed(String),
    Passed,
}

/// How the work of one repository stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::sessions) enum At {
    Unchanged,
    /// Changed, without a merge request; `hosted` tells whether there can be one.
    Changed {
        files: usize,
        hosted: bool,
    },
    Open {
        checks: Checks,
        conflict: bool,
        /// Someone's approval is missing.
        review: bool,
        /// Why else it cannot be merged.
        blocked: Option<String>,
    },
    /// Its commits are in the local target branch and not on the server.
    Unpushed {
        target: String,
        commits: u32,
    },
    Merged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::sessions) struct Stand {
    pub name: String,
    pub at: At,
}

/// The most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::sessions) enum Act {
    Resolve,
    Fix,
    Open,
    /// Into the local target branch, where there is no server for merge requests.
    Join,
    Push,
    Run,
    Review,
    Blocked,
    Merge,
    Finish,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::sessions) struct Next {
    pub words: SharedString,
    pub act: Act,
    /// The repositories the act is for, by their place.
    pub of: Vec<usize>,
}

fn act(at: &At) -> Option<Act> {
    Some(match at {
        At::Unchanged => return None,
        At::Changed { hosted: true, .. } => Act::Open,
        At::Changed { .. } => Act::Join,
        At::Open { conflict: true, .. } => Act::Resolve,
        At::Open {
            checks: Checks::Failed(_),
            ..
        } => Act::Fix,
        At::Open {
            checks: Checks::Unread | Checks::Running { .. },
            ..
        } => Act::Run,
        At::Open { review: true, .. } => Act::Review,
        At::Open {
            blocked: Some(_), ..
        } => Act::Blocked,
        At::Open { .. } => Act::Merge,
        At::Unpushed { .. } => Act::Push,
        At::Merged => Act::Finish,
    })
}

fn names<'a>(of: impl IntoIterator<Item = &'a Stand>) -> String {
    let names: Vec<_> = of.into_iter().map(|s| s.name.as_str()).collect();
    names.join(", ")
}

pub(in crate::sessions) fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

pub(in crate::sessions) fn next(stands: &[Stand]) -> Option<Next> {
    let acts: Vec<_> = stands.iter().map(|s| act(&s.at)).collect();
    let first = acts.iter().flatten().min().copied()?;
    let of: Vec<_> = (0..stands.len())
        .filter(|&i| acts[i] == Some(first))
        .collect();
    let on = || of.iter().map(|&i| &stands[i]);
    let alone = acts.iter().flatten().count() == 1;
    let place = |words: String| match alone {
        true => words,
        false => format!("{words} in {}", names(on().take(1))),
    };
    let merged: Vec<_> = stands.iter().filter(|s| s.at == At::Merged).collect();
    let words = match (first, &stands[of[0]].at) {
        (Act::Resolve, _) => format!("Conflict in {}", names(on())),
        (
            Act::Fix,
            At::Open {
                checks: Checks::Failed(job),
                ..
            },
        ) => place(format!("{job} failed")),
        (Act::Open | Act::Join | Act::Merge, _) if !merged.is_empty() => {
            let wait = if of.len() == 1 { "waits" } else { "wait" };
            format!("Merged in {}, {} {wait}", names(merged), names(on()))
        }
        (Act::Open | Act::Join, _) => {
            let files = on().map(|s| match s.at {
                At::Changed { files, .. } => files,
                _ => 0,
            });
            let files = plural(files.sum(), "file");
            match (alone, of.len()) {
                (true, _) => format!("{files} changed"),
                (false, 1..=3) => format!("{files} in {}", names(on())),
                (false, n) => format!(
                    "{}, {files}",
                    kit::fmt::count(n, "repository", "repositories")
                ),
            }
        }
        (Act::Push, At::Unpushed { target, commits }) => {
            let commits = plural(*commits as usize, "commit");
            place(format!("In {target}, {commits} not pushed"))
        }
        (
            Act::Run,
            At::Open {
                checks: Checks::Unread,
                ..
            },
        ) => "Reading the checks".into(),
        (Act::Run, _) => {
            let (mut ended, mut all) = (0, 0);
            for s in on() {
                if let At::Open {
                    checks: Checks::Running { done, total },
                    ..
                } = s.at
                {
                    ended += done;
                    all += total;
                }
            }
            match all {
                0 => "Checks are running".into(),
                _ => format!("Checks are running, {ended} of {all}"),
            }
        }
        (Act::Review, _) => "Waits for a review".into(),
        (
            Act::Blocked,
            At::Open {
                blocked: Some(why), ..
            },
        ) => place(sentence(why)),
        (
            Act::Merge,
            At::Open {
                checks: Checks::Passed,
                ..
            },
        ) if alone => "Checks passed".into(),
        (Act::Finish, _) => "Merged".into(),
        _ => "Ready to merge".into(),
    };
    Some(Next {
        words: words.into(),
        act: first,
        of,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(checks: Checks) -> At {
        At::Open {
            checks,
            conflict: false,
            review: false,
            blocked: None,
        }
    }

    fn changed(files: usize) -> At {
        At::Changed {
            files,
            hosted: true,
        }
    }

    fn step(stands: &[(&str, At)]) -> Option<(String, Act)> {
        let stands: Vec<_> = stands
            .iter()
            .map(|(name, at)| Stand {
                name: (*name).into(),
                at: at.clone(),
            })
            .collect();
        next(&stands).map(|n| (n.words.to_string(), n.act))
    }

    fn is(words: &str, act: Act) -> Option<(String, Act)> {
        Some((words.into(), act))
    }

    #[test]
    fn one_repository_goes_through_every_state() {
        let one = |at: At| step(&[("api", at)]);
        assert_eq!(one(At::Unchanged), None);
        assert_eq!(one(changed(1)), is("1 file changed", Act::Open));
        let running = Checks::Running { done: 3, total: 8 };
        assert_eq!(
            one(open(running)),
            is("Checks are running, 3 of 8", Act::Run)
        );
        assert_eq!(
            one(open(Checks::Failed("lint".into()))),
            is("lint failed", Act::Fix)
        );
        let waits = At::Open {
            checks: Checks::Passed,
            conflict: false,
            review: true,
            blocked: Some("not approved".into()),
        };
        assert_eq!(one(waits), is("Waits for a review", Act::Review));
        let blocked = At::Open {
            checks: Checks::Passed,
            conflict: false,
            review: false,
            blocked: Some("discussions not resolved".into()),
        };
        assert_eq!(one(blocked), is("Discussions not resolved", Act::Blocked));
        let conflict = At::Open {
            checks: Checks::Failed("lint".into()),
            conflict: true,
            review: true,
            blocked: None,
        };
        assert_eq!(one(conflict), is("Conflict in api", Act::Resolve));
        assert_eq!(one(open(Checks::Passed)), is("Checks passed", Act::Merge));
        assert_eq!(one(open(Checks::None)), is("Ready to merge", Act::Merge));
        assert_eq!(
            one(open(Checks::Unread)),
            is("Reading the checks", Act::Run)
        );
        assert_eq!(one(At::Merged), is("Merged", Act::Finish));
        let unpushed = At::Unpushed {
            target: "main".into(),
            commits: 3,
        };
        assert_eq!(
            one(unpushed),
            is("In main, 3 commits not pushed", Act::Push)
        );
    }

    #[test]
    fn several_repositories_have_one_step_together() {
        assert_eq!(
            step(&[("api", changed(2)), ("web", changed(3))]),
            is("5 files in api, web", Act::Open)
        );
        assert_eq!(
            step(&[
                ("api", open(Checks::Running { done: 3, total: 4 })),
                ("web", open(Checks::Running { done: 0, total: 4 })),
            ]),
            is("Checks are running, 3 of 8", Act::Run)
        );
        assert_eq!(
            step(&[
                ("api", open(Checks::Passed)),
                ("web", open(Checks::Failed("lint".into()))),
            ]),
            is("lint failed in web", Act::Fix)
        );
        assert_eq!(
            step(&[("api", open(Checks::Passed)), ("web", open(Checks::Passed))]),
            is("Ready to merge", Act::Merge)
        );
        assert_eq!(
            step(&[("api", At::Merged), ("web", open(Checks::Passed))]),
            is("Merged in api, web waits", Act::Merge)
        );
        assert_eq!(
            step(&[("api", At::Merged), ("web", At::Unchanged)]),
            is("Merged", Act::Finish)
        );
        let eight = [
            ("r1", changed(200)),
            ("r2", changed(200)),
            ("r3", changed(200)),
            ("r4", changed(200)),
            ("r5", changed(200)),
            ("r6", changed(150)),
            ("r7", changed(103)),
            ("r8", changed(100)),
        ];
        assert_eq!(step(&eight), is("8 repositories, 1353 files", Act::Open));
    }

    #[test]
    fn work_without_a_server_joins_the_local_branch() {
        let local = At::Changed {
            files: 2,
            hosted: false,
        };
        assert_eq!(step(&[("api", local)]), is("2 files changed", Act::Join));
    }
}
