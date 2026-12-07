use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::state::AppState;
use crate::store;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerReport {
    pub brief: String,
    pub outcome: WorkerOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum WorkerOutcome {
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Inbox {
    pub messages: Vec<Message>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dispatch {
    pub conductor: String,
    pub checkout: String,
    pub brief: String,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub inboxes: HashMap<String, Arc<Inbox>>,
    pub groups: Vec<Group>,
    pub wake: HashSet<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub dispatches: HashMap<String, Dispatch>,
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
}
