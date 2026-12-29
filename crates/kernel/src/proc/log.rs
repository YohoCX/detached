use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Entity};
use serde::{Deserialize, Serialize};

use super::{LOG, get, paths};
use crate::calls::{Scope, ScopeId};
use crate::resource::{self, Policy, Resource};
use crate::workspace::Workspace;

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub enum LogReply {
    Full(Vec<String>),
    Delta {
        revision: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reset: bool,
        lines: Vec<String>,
    },
}

#[derive(Default)]
struct LogCursor {
    boot: Option<String>,
    revision: u64,
    lines: Vec<String>,
}

fn log_key(repo: &str, name: &str) -> String {
    format!("process-log:{repo}:{name}")
}

pub(super) fn refresh_log(scope: &ScopeId, repo: &str, name: &str, cx: &mut App) {
    if let Some(resource) = resource::find_named::<Vec<String>>(cx, scope, &log_key(repo, name)) {
        resource.update(cx, |log, cx| log.refresh(cx));
    }
}

pub fn log_in(cx: &mut App, scope: Scope, repo: &str, name: &str) -> Entity<Resource<Vec<String>>> {
    let key = log_key(repo, name);
    let (repo, name) = (repo.to_owned(), name.to_owned());
    let cursor = Rc::new(RefCell::new(LogCursor::default()));
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![],
        move |scope, cx| {
            let boot = scope.stamp().flatten().map(|t| t.boot);
            let since = {
                let mut c = cursor.borrow_mut();
                if c.boot != boot {
                    c.boot = boot.clone();
                    c.revision = 0;
                    c.lines.clear();
                }
                Some(c.revision)
            };
            let fetch = scope.process_log(cx, repo.clone(), name.clone(), since);
            let cursor = cursor.clone();
            cx.spawn(async move |_| {
                let reply = fetch.await?;
                let mut c = cursor.borrow_mut();
                match reply {
                    LogReply::Full(lines) => {
                        c.lines = lines;
                        c.revision = 0;
                    }
                    LogReply::Delta {
                        revision,
                        reset,
                        lines,
                    } => {
                        if reset {
                            c.lines = lines;
                        } else {
                            c.lines.extend(lines);
                            if let Some(excess) = c.lines.len().checked_sub(LOG) {
                                c.lines.drain(..excess);
                            }
                        }
                        c.revision = revision;
                        c.boot = boot;
                    }
                }
                Ok(c.lines.clone())
            })
        },
    )
}

fn capped_tail<'a>(lines: impl DoubleEndedIterator<Item = &'a String>) -> (Vec<String>, bool) {
    // JSON escaping can expand each byte sixfold.
    let mut left: usize = 4 * 1024 * 1024;
    let mut tail = Vec::new();
    let mut truncated = false;
    for line in lines.rev() {
        match left.checked_sub(line.len() + 1) {
            Some(rem) => {
                left = rem;
                tail.push(line.clone());
            }
            None => {
                truncated = true;
                break;
            }
        }
    }
    tail.reverse();
    (tail, truncated)
}

pub(crate) fn log_tail(
    cx: &App,
    scope: &ScopeId,
    repo: &str,
    name: &str,
    since: Option<u64>,
) -> LogReply {
    let w = Workspace::get(cx);
    let path = w.path_key_in(scope, repo);
    let Some(run) = get(cx, repo, name).filter(|_| paths(scope, w).any(|p| p == path)) else {
        return match since {
            Some(_) => LogReply::Delta {
                revision: 0,
                reset: true,
                lines: vec![],
            },
            None => LogReply::Full(vec![]),
        };
    };
    let run = run.read(cx);
    let Some(since) = since else {
        return LogReply::Full(capped_tail(run.log.iter()).0);
    };
    let revision = run.log_revision;
    if since > 0
        && since >= run.log_reset
        && let Some(added) = revision.checked_sub(since)
        && (added as usize) <= run.log.len()
    {
        let skip = run.log.len() - added as usize;
        let (lines, reset) = capped_tail(run.log.iter().skip(skip));
        LogReply::Delta {
            revision,
            reset,
            lines,
        }
    } else {
        let (lines, _) = capped_tail(run.log.iter());
        LogReply::Delta {
            revision,
            reset: true,
            lines,
        }
    }
}
