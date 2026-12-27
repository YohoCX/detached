use std::sync::Mutex;

use detached_core::api;
use detached_core::error::{Error, Result};
use detached_core::git::patch::FilePatch;
use detached_core::state::AppState;
use detached_core::types::{
    CommitDetails, FileChange, FileMatch, FindEvent, FindQuery, LogEvent, LogQuery, Side,
};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, StreamOutput, invalid};
use crate::blocking::QueryId;
use crate::doc::Location;

pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum CommitComparison {
    Range,
    Between,
    Worktree,
    Preview,
}

#[derive(Serialize, Deserialize)]
pub struct CommitView {
    pub commit: CommitDetails,
    pub left: Side,
    pub right: Side,
    pub files: Vec<FileChange>,
    pub patch: Option<String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct FindMatch {
    pub repo: String,
    pub path: String,
    pub line: u64,
    pub text: String,
    pub ranges: Vec<(u32, u32)>,
}

impl Scope {
    pub fn commit_details(
        &self,
        cx: &App,
        repo: String,
        shas: Vec<String>,
        comparison: CommitComparison,
    ) -> Task<Result<Box<CommitView>>> {
        self.query(
            cx,
            Call::CommitDetails {
                repo,
                shas,
                comparison,
            },
            |reply| match reply {
                Reply::CommitDetails(details) => Ok(details),
                _ => Err(invalid()),
            },
        )
    }

    pub fn commit_subjects(
        &self,
        cx: &App,
        repo: String,
        shas: Vec<String>,
    ) -> Task<Result<Vec<(String, String)>>> {
        self.query(
            cx,
            Call::CommitSubjects { repo, shas },
            |reply| match reply {
                Reply::CommitSubjects(subjects) => Ok(subjects),
                _ => Err(invalid()),
            },
        )
    }

    pub fn branches_containing(
        &self,
        cx: &App,
        repo: String,
        sha: String,
    ) -> Task<Result<Vec<String>>> {
        self.query(
            cx,
            Call::BranchesContaining { repo, sha },
            |reply| match reply {
                Reply::BranchesContaining(branches) => Ok(branches),
                _ => Err(invalid()),
            },
        )
    }

    pub fn commit_url(&self, cx: &App, repo: String, sha: String) -> Task<Result<Option<String>>> {
        self.query(cx, Call::CommitUrl { repo, sha }, |reply| match reply {
            Reply::CommitUrl(url) => Ok(url),
            _ => Err(invalid()),
        })
    }

    pub fn find(
        &self,
        cx: &App,
        repos: Vec<String>,
        rev: Option<String>,
        query: FindQuery,
        on_batch: impl FnMut(Vec<FindMatch>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<bool>>) {
        self.stream(
            cx,
            Call::Find { repos, rev, query },
            |reply| match reply {
                Reply::Matches(matches) => Some(std::mem::take(matches)),
                _ => None,
            },
            on_batch,
        )
    }

    pub fn quick_open(
        &self,
        cx: &App,
        repos: Vec<String>,
        rev: Option<String>,
        query: String,
        limit: u32,
    ) -> Task<Result<Vec<FileMatch>>> {
        self.query(
            cx,
            Call::QuickOpen {
                repos,
                rev,
                query,
                limit,
            },
            |reply| match reply {
                Reply::QuickOpen(files) => Ok(files),
                _ => Err(invalid()),
            },
        )
    }

    pub fn available_files(&self, cx: &App, files: Vec<Location>) -> Task<Result<Vec<Location>>> {
        self.query(cx, Call::AvailableFiles(files), |reply| match reply {
            Reply::AvailableFiles(files) => Ok(files),
            _ => Err(invalid()),
        })
    }

    pub fn sessions_for_mr(&self, cx: &App, number: u64) -> Task<Result<Vec<String>>> {
        self.query(cx, Call::SessionsForMr { number }, |reply| match reply {
            Reply::SessionsForMr(sessions) => Ok(sessions),
            _ => Err(invalid()),
        })
    }
}

pub(super) fn details(
    core: &AppState,
    repo: &str,
    shas: &[String],
    comparison: CommitComparison,
) -> Result<Reply> {
    let (Some(oldest), Some(newest)) = (shas.last(), shas.first()) else {
        return Err(Error::Other("No commits selected".into()));
    };
    if comparison == CommitComparison::Between && shas.len() != 2 {
        return Err(Error::Other("Select two revisions to compare".into()));
    }
    let commit = api::commit_details(core, repo, oldest)?;
    let rev = |rev: &str| Side::Rev { rev: rev.into() };
    let parent = || rev(commit.parents.first().map_or(EMPTY_TREE, String::as_str));
    let (left, right) = match comparison {
        CommitComparison::Worktree => (rev(&commit.sha), Side::Worktree),
        CommitComparison::Range => (parent(), rev(newest)),
        CommitComparison::Between => (rev(&commit.sha), rev(newest)),
        CommitComparison::Preview => (parent(), rev(&commit.sha)),
    };
    let files = api::list_changes(core, repo, &left, &right);
    let (files, patch) = if comparison == CommitComparison::Preview {
        let files = files.unwrap_or_default();
        let patch = files.first().and_then(|f| {
            match api::file_patch(core, repo, &f.path, f.orig_path.as_deref(), &left, &right) {
                Ok(FilePatch::Patch(patch)) => {
                    Some(patch.lines().take(36).collect::<Vec<_>>().join("\n"))
                }
                _ => None,
            }
        });
        (files, patch)
    } else {
        let mut files = files?;
        files.sort_by_cached_key(|file| collate(&file.path));
        (files, None)
    };
    Ok(Reply::CommitDetails(Box::new(CommitView {
        commit,
        left,
        right,
        files,
        patch,
    })))
}

fn collate(path: &str) -> (Vec<u32>, Vec<bool>) {
    const PUNCT: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    let primary = path.chars().map(|c| match PUNCT.find(c) {
        Some(i) => i as u32,
        None => PUNCT.len() as u32 + c.to_ascii_lowercase() as u32,
    });
    (
        primary.collect(),
        path.chars().map(char::is_uppercase).collect(),
    )
}

pub(super) fn log(repo: &str, query: &LogQuery, output: StreamOutput<'_>) -> Result<Reply> {
    let (core, id) = (output.core, output.id);
    let output = Mutex::new(output);
    api::log(core, repo, query, id, &|event| {
        let mut output = output.lock().unwrap();
        match event {
            LogEvent::Rows { rows, .. } => output.send(Reply::Rows(rows)),
            LogEvent::Done { truncated, .. } => output.result = Ok(Reply::StreamDone { truncated }),
            LogEvent::Error { error, .. } => output.result = Err(Error::Other(error)),
        }
    });
    output.into_inner().unwrap().result
}

pub(super) fn find(
    repos: &[String],
    rev: Option<&str>,
    query: &FindQuery,
    output: StreamOutput<'_>,
) -> Result<Reply> {
    let (core, id) = (output.core, output.id);
    let output = Mutex::new(output);
    api::find_in_files(core, repos, rev, query, id, &|event| {
        let mut output = output.lock().unwrap();
        match event {
            FindEvent::Match {
                repo,
                path,
                line,
                text,
                ranges,
                ..
            } => output.send(Reply::Matches(vec![FindMatch {
                repo,
                path,
                line,
                text,
                ranges,
            }])),
            FindEvent::Done { truncated, .. } => {
                output.result = Ok(Reply::StreamDone { truncated })
            }
            FindEvent::Error { error, .. } => output.result = Err(Error::Other(error)),
        }
    });
    output.into_inner().unwrap().result
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use detached_core::search::find::HOLD;
    use gpui::TestAppContext;

    use super::*;
    use crate::calls::{BranchEdit, BranchResult};
    use crate::remote::{LinkState, Remote};

    #[test]
    fn sorts_paths_as_locale_compare() {
        let mut paths = [
            "src/a.ts",
            "src_test/b.ts",
            "a-b.txt",
            "a_b.txt",
            "A.txt",
            "a.txt",
        ];
        paths.sort_by_cached_key(|p| collate(p));
        let want = [
            "a_b.txt",
            "a-b.txt",
            "a.txt",
            "A.txt",
            "src_test/b.ts",
            "src/a.ts",
        ];
        assert_eq!(paths, want);
    }

    #[gpui::test]
    fn history_and_search_use_the_host_when_git_at_the_same_path_differs(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let path = sb.clone_pair("project").canonicalize().unwrap();
        let sha = sb.commit(
            &path,
            "host-needle.txt",
            "RM7 host needle\nRM7 host needle\n",
            "host",
        );
        let repo = path.display().to_string();
        let (workspace, _) = api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
        let Sandbox { dir: _host, state } = sb;
        let core = Arc::new(state);
        host.update(|cx| crate::init(core.clone(), cx));
        crate::wait_until(&mut host, |cx| !crate::invalidate::rescanning(cx));

        let client = Sandbox::new();
        let path = client.clone_pair("project");
        client.commit(&path, "client-needle.txt", "client content\n", "client");
        client.state.env.write().unwrap().vars.extend([
            ("GIT_DIR".into(), path.join(".git").display().to_string()),
            ("GIT_WORK_TREE".into(), path.display().to_string()),
        ]);
        let Sandbox {
            dir: _client,
            state,
        } = client;
        let client = Arc::new(state);
        cx.update(|cx| crate::init(client.clone(), cx));
        let remote = host
            .read(|server| cx.update(|cx| Remote::loopback("host".into(), workspace, server, cx)));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let foreground = cx.foreground_executor().clone();

        for (route, expected) in [
            (&scope, "host-needle.txt"),
            (&Scope::local(String::new()), "client-needle.txt"),
        ] {
            let task = cx.read(|cx| {
                route.quick_open(
                    cx,
                    vec![repo.clone()],
                    Some("HEAD".into()),
                    "needle".into(),
                    5,
                )
            });
            let matches = foreground.block_test(task).unwrap();
            assert_eq!(matches.len(), 1);
            assert_eq!(
                (&matches[0].repo, matches[0].path.as_str()),
                (&repo, expected)
            );
        }
        let task = cx.read(|cx| {
            scope.commit_details(cx, repo.clone(), vec![sha.clone()], CommitComparison::Range)
        });
        let details = foreground.block_test(task).unwrap();
        assert_eq!(details.commit.sha, sha);
        assert_eq!(details.files[0].path, "host-needle.txt");
        let task = cx.read(|cx| {
            scope.commit_details(
                cx,
                repo.clone(),
                vec![sha.clone()],
                CommitComparison::Preview,
            )
        });
        let preview = foreground.block_test(task).unwrap();
        assert!(
            preview
                .patch
                .is_some_and(|patch| patch.contains("+RM7 host needle"))
        );
        let task = cx.read(|cx| scope.branches_containing(cx, repo.clone(), sha.clone()));
        assert_eq!(foreground.block_test(task).unwrap(), ["main"]);

        let query = FindQuery {
            text: "RM7 host needle".into(),
            case_sensitive: true,
            whole_word: false,
            regex: false,
            glob: None,
        };
        let lines = Rc::new(RefCell::new(vec![]));
        let start = |cx: &App| {
            let lines = lines.clone();
            let repo = repo.clone();
            scope.find(
                cx,
                vec![repo.clone()],
                Some("HEAD".into()),
                query.clone(),
                move |batch, _| {
                    for hit in batch {
                        assert_eq!(hit.repo, repo);
                        assert_eq!(hit.path, "host-needle.txt");
                        lines.borrow_mut().push(hit.line);
                    }
                },
            )
        };
        let (_query, done) = cx.read(start);
        assert!(!foreground.block_test(done).unwrap());
        assert_eq!(*lines.borrow(), [1, 2]);
        lines.borrow_mut().clear();

        struct Hold(String);
        impl Drop for Hold {
            fn drop(&mut self) {
                HOLD.lock().unwrap().retain(|text| text != &self.0);
            }
        }
        let hold = Hold(query.text.clone());
        HOLD.lock().unwrap().push(hold.0.clone());
        let (query, done) = cx.read(start);
        crate::wait_until(cx, |_| !lines.borrow().is_empty());
        drop(query);
        assert!(matches!(foreground.block_test(done), Err(Error::Cancelled)));
        assert_eq!(*lines.borrow(), [1]);
        drop(hold);

        let task = cx.read(|cx| {
            scope.edit_branch(
                cx,
                repo.clone(),
                BranchEdit::Create {
                    name: "from-history".into(),
                    start: sha,
                    checkout: false,
                },
            )
        });
        assert!(matches!(
            foreground.block_test(task).unwrap(),
            BranchResult::Created(None)
        ));
        for (state, expected) in [(&core, true), (&client, false)] {
            let branches = api::list_branches(state, &repo).unwrap();
            assert_eq!(
                branches.local.iter().any(|b| b.name == "from-history"),
                expected
            );
        }
    }
}
