use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::state::AppState;
use crate::store;

/// Maximum read messages retained per chat inbox; unread messages are never pruned.
pub const READ_CAP: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub from: String,
    pub text: String,
    pub reply_to: Option<String>,
    pub read: bool,
    #[serde(default)]
    pub read_bytes: usize,
    #[serde(default)]
    pub report: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<WorkerReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

impl Message {
    pub fn new(id: String, from: String, text: String) -> Self {
        Self {
            id,
            from,
            text,
            reply_to: None,
            read: false,
            read_bytes: 0,
            report: false,
            worker: None,
            at: Some(crate::os::now_ms() as i64),
        }
    }

    /// What its sender said, without the facts `Dispatch::report` puts around the words of a worker.
    pub fn said(&self) -> &str {
        let said = self.worker.as_ref().and_then(|worker| {
            let head = format!("\nBrief: {}\n\n", worker.brief);
            let (_, said) = self.text.split_once(&head)?;
            Some(said.rsplit_once("\n\nStarted: ")?.0)
        });
        said.unwrap_or(&self.text).trim()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerReport {
    pub brief: String,
    pub outcome: WorkerOutcome,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wake_suppressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkerOutcome {
    Completed,
    Failed,
    Cancelled,
}

// `Eq` is what lets the `Arc`s of one inbox compare by address.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inbox {
    pub messages: Vec<Message>,
}

impl Inbox {
    /// Drops the oldest read messages past `READ_CAP`, preserving all unread messages and order.
    pub fn prune_read(&mut self) -> bool {
        let read = self.messages.iter().filter(|m| m.read).count();
        let mut drop = read.saturating_sub(READ_CAP);
        if drop == 0 {
            return false;
        }
        self.messages.retain(|m| {
            if m.read && drop > 0 {
                drop -= 1;
                false
            } else {
                true
            }
        });
        true
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dispatch {
    pub conductor: String,
    pub checkout: String,
    pub brief: String,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub baseline: Option<GitSnapshot>,
    #[serde(default)]
    pub activity: Option<ObservedActivity>,
    #[serde(default)]
    pub stop: Option<ObservedStop>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObservedActivity {
    pub title: String,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObservedStop {
    pub initiator: String,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GitSnapshot {
    pub head: Option<String>,
    pub changes: Vec<(String, char, char, Option<String>)>,
    pub error: Option<String>,
}

impl GitSnapshot {
    pub fn capture(core: &AppState, checkout: &Path) -> Self {
        match crate::git::status::status(&core.env(), checkout) {
            Ok(status) => Self {
                head: status.head,
                error: None,
                changes: status
                    .changes
                    .into_iter()
                    .map(|file| {
                        let fingerprint = Self::fingerprint(checkout, &file.path);
                        (file.path, file.index, file.worktree, fingerprint)
                    })
                    .collect(),
            },
            Err(error) => Self {
                head: None,
                changes: vec![],
                error: Some(error.to_string()),
            },
        }
    }

    fn fingerprint(checkout: &Path, path: &str) -> Option<String> {
        use std::io::Read;
        if !crate::git::files::working_file(checkout, path) {
            return None;
        }
        let file = checkout.join(path);
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Some("missing".into()),
            _ => return None,
        };
        let bytes = if metadata.is_symlink() {
            fs::read_link(file)
                .ok()?
                .as_os_str()
                .as_encoded_bytes()
                .to_vec()
        } else {
            if !metadata.is_file() || metadata.len() > 1024 * 1024 {
                return None;
            }
            let mut bytes = Vec::new();
            fs::File::open(file)
                .ok()?
                .take(1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() > 1024 * 1024 {
                return None;
            }
            bytes
        };
        Some(crate::hash::sha256_hex(bytes))
    }
}

impl Dispatch {
    pub fn report(
        &self,
        core: &AppState,
        worker: &str,
        result: &str,
        ended: i64,
        recovered: bool,
    ) -> String {
        use std::fmt::Write;
        let checkout = Path::new(&self.checkout);
        let after = GitSnapshot::capture(core, checkout);
        let before = self.baseline.as_ref();
        let initial = before.and_then(|before| before.head.as_deref());
        let final_head = after.head.as_deref();
        let mut out = format!(
            "Worker {worker}\nCheckout: {}\nBrief: {}\n\n{result}\n",
            self.checkout, self.brief
        );
        let _ = writeln!(
            out,
            "\nStarted: {}",
            self.started_at
                .map_or_else(|| "unknown".into(), |time| time.to_string())
        );
        let label = if recovered {
            "Observed after restart"
        } else {
            "Ended"
        };
        let _ = writeln!(out, "{label}: {ended} (Unix seconds)");
        if let Some(stop) = &self.stop {
            let _ = writeln!(
                out,
                "Stop requested by the owner from {} at {}.",
                stop.initiator, stop.at
            );
        } else if recovered {
            let _ = writeln!(out, "Stop initiator: unknown.");
        }
        if let Some(activity) = &self.activity {
            let _ = writeln!(
                out,
                "Last recorded action at {}: {}",
                activity.at, activity.title
            );
        } else {
            let _ = writeln!(out, "Last recorded action: unknown.");
        }
        let _ = writeln!(
            out,
            "Initial HEAD: {}\nFinal observed HEAD: {}",
            initial.unwrap_or("unknown"),
            final_head.unwrap_or("unknown")
        );
        if let Some((initial, end)) = initial.zip(final_head) {
            let commits =
                crate::council::tree::log(&core.env(), checkout, &format!("{initial}..{end}"), 50);
            match commits {
                Ok(commits) if commits.is_empty() => {
                    let _ = writeln!(out, "No commits between the recorded revisions.");
                }
                Ok(commits) => {
                    for [sha, _, subject] in commits {
                        let _ = writeln!(out, "- {sha} {subject}");
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "Commits unknown: {e}");
                }
            }
        }
        match before {
            Some(before) if before.error.is_none() => {
                let _ = writeln!(
                    out,
                    "Local changes before dispatch: {}",
                    if before.changes.is_empty() {
                        "none".into()
                    } else {
                        before
                            .changes
                            .iter()
                            .map(|change| change.0.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                );
            }
            _ => {
                let _ = writeln!(out, "Local changes before dispatch: unknown.");
            }
        }
        if let Some(error) = &after.error {
            let _ = writeln!(out, "Remaining local changes: unknown ({error}).");
        } else if after.changes.is_empty() {
            let _ = writeln!(out, "Remaining local changes: none.");
        } else {
            let _ = writeln!(out, "Remaining local changes:");
            for change in &after.changes {
                let old =
                    before.and_then(|before| before.changes.iter().find(|old| old.0 == change.0));
                let detail = match old {
                    Some(old) if old == change && old.3.is_some() => "pre-existing, unchanged",
                    Some(old) if old.3.is_some() && change.3.is_some() => {
                        "pre-existing, metadata or content changed"
                    }
                    Some(_) => "pre-existing, content comparison unavailable",
                    None if before.is_some_and(|before| before.error.is_none()) => {
                        "new since dispatch"
                    }
                    None => "initial state unknown",
                };
                let _ = writeln!(out, "- {} ({}{}, {detail})", change.0, change.1, change.2);
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActiveCouncil {
    pub workspace: String,
    pub repo: String,
    pub task: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub askers: Vec<String>,
}

/// An agent's `watch` that has not said its word yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watched {
    pub watcher: String,
    pub workspace: String,
    pub repo: String,
    /// What the repo is called.
    pub name: String,
    /// The process; without one it waits for a pipeline: this one, or the next.
    pub process: Option<String>,
    pub pipeline: Option<String>,
    /// When it began, in ms since the epoch.
    pub since: u64,
    /// The lowest ID the next pipeline can have.
    pub from: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active: Vec<u64>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub inboxes: HashMap<String, Arc<Inbox>>,
    pub groups: Vec<Group>,
    pub wake: HashSet<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub dispatches: HashMap<String, Dispatch>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub councils: HashMap<String, ActiveCouncil>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub watches: HashMap<u64, Watched>,
}

impl Saved {
    pub fn prune_read(&mut self) -> bool {
        let mut pruned = false;
        for inbox in self.inboxes.values_mut() {
            if inbox.messages.iter().filter(|m| m.read).count() > READ_CAP {
                pruned |= Arc::make_mut(inbox).prune_read();
            }
        }
        pruned
    }
}

#[derive(Clone)]
pub struct Store(PathBuf);

impl Store {
    pub fn open(core: &AppState) -> Result<Self> {
        Ok(Self(
            store::real_root(&core.data_dir)?.join("messages.json"),
        ))
    }

    pub fn load(&self) -> Result<Saved> {
        store::no_links(&self.0)?;
        match fs::read(&self.0) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Saved::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, saved: &Saved) -> Result<()> {
        store::no_links(&self.0)?;
        if let Some(dir) = self.0.parent() {
            fs::create_dir_all(dir)?;
        }
        store::atomic(&self.0, &serde_json::to_vec(saved)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn a_report_says_what_its_worker_said() {
        let core = Sandbox::new();
        let dispatch = Dispatch {
            brief: "Parse\n\nthe dates".into(),
            checkout: core.path("gone").display().to_string(),
            ..Dispatch::default()
        };
        let result = "Parsed.\n\nStarted: with the tests";
        let mut message = Message {
            id: String::new(),
            from: "w".into(),
            text: dispatch.report(&core.state, "w", result, 7, false),
            reply_to: None,
            read: false,
            read_bytes: 0,
            report: true,
            worker: Some(WorkerReport {
                brief: dispatch.brief.clone(),
                outcome: WorkerOutcome::Completed,
                wake_suppressed: false,
            }),
            at: None,
        };
        assert_eq!(message.said(), result);
        message.worker = None;
        assert!(message.said().starts_with("Worker w"));
    }

    #[test]
    fn older_messages_start_without_partial_progress() {
        let inbox: Inbox = serde_json::from_str(
            r#"{"messages":[
            {"id":"old","from":"worker","text":"done","reply_to":null,"read":true}
        ]}"#,
        )
        .unwrap();
        let message = &inbox.messages[0];
        assert!(message.read);
        assert_eq!(message.read_bytes, 0);
        assert_eq!(message.at, None);
    }

    #[test]
    fn the_store_round_trips_groups_wake_and_reports() {
        let sb = Sandbox::new();
        let store = Store::open(&sb.state).unwrap();
        let mut saved = store.load().unwrap();
        assert!(saved.inboxes.is_empty());
        saved.groups.push(Group {
            name: "Group 1".into(),
            members: vec!["worker".into(), "conductor".into()],
        });
        saved.wake.insert("conductor".into());
        Arc::make_mut(saved.inboxes.entry("conductor".into()).or_default())
            .messages
            .push(Message {
                id: "report:worker".into(),
                from: "worker".into(),
                text: "the complete report".into(),
                reply_to: None,
                read: true,
                read_bytes: 0,
                report: true,
                worker: None,
                at: Some(1_700_000_000_000),
            });
        store.save(&saved).unwrap();

        let loaded = Store::open(&sb.state).unwrap().load().unwrap();
        assert_eq!(loaded.groups, saved.groups);
        assert_eq!(loaded.wake, saved.wake);
        assert_eq!(
            loaded.inboxes["conductor"].messages,
            saved.inboxes["conductor"].messages
        );
    }

    #[test]
    fn prune_read_keeps_newest_100_read_and_all_unread() {
        let mut inbox = Inbox::default();
        for i in 0..(READ_CAP + 20) {
            inbox.messages.push(Message {
                id: format!("r-{i}"),
                from: "worker".into(),
                text: "done".into(),
                reply_to: None,
                read: true,
                read_bytes: 4,
                report: false,
                worker: None,
                at: None,
            });
            if i % 10 == 0 {
                inbox.messages.push(Message {
                    id: format!("u-{i}"),
                    from: "worker".into(),
                    text: "pending".into(),
                    reply_to: None,
                    read: false,
                    read_bytes: 0,
                    report: false,
                    worker: None,
                    at: None,
                });
            }
        }
        let unread_before: Vec<String> = inbox
            .messages
            .iter()
            .filter(|m| !m.read)
            .map(|m| m.id.clone())
            .collect();
        assert!(inbox.prune_read());
        assert!(!inbox.prune_read());
        let read_after: Vec<String> = inbox
            .messages
            .iter()
            .filter(|m| m.read)
            .map(|m| m.id.clone())
            .collect();
        let unread_after: Vec<String> = inbox
            .messages
            .iter()
            .filter(|m| !m.read)
            .map(|m| m.id.clone())
            .collect();
        assert_eq!(read_after.len(), READ_CAP);
        assert_eq!(read_after.first().map(String::as_str), Some("r-20"));
        assert_eq!(read_after.last(), Some(&format!("r-{}", READ_CAP + 19)));
        assert_eq!(unread_after, unread_before);
    }
}
