//! The host's ownership and archive flags, beside the agents' own transcripts, and the session
//! each chat belongs to.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::sessions;
use crate::state::AppState;

const FILE: &str = "sessions.json";
/// Present once the chats made before homes were recorded have been given theirs.
const HOMED: &str = ".chat-homes";

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Entry {
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Home>,
    /// The owner's or the agent's title, over the one its first message gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(flatten)]
    other: BTreeMap<String, serde_json::Value>,
}

/// The session a chat belongs to, and what reopens it there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Home {
    pub workspace: String,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The number of its tab on the entry's `cwd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_repos: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_plugins: BTreeSet<String>,
    /// Milliseconds since the epoch.
    #[serde(default)]
    pub at: u64,
}

fn read(core: &AppState) -> Result<BTreeMap<String, Entry>> {
    match std::fs::read(core.data_dir.join(FILE)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error.into()),
    }
}

pub fn index(core: &AppState) -> BTreeMap<String, Entry> {
    if !core.data_dir.join(HOMED).exists() {
        _ = edit(core, |_| {});
    }
    let pending = core.pending_chat_owners.lock().unwrap();
    let mut all = read(core).unwrap_or_default();
    for (id, owner) in pending.iter() {
        set_owner(&mut all, id, owner);
    }
    all
}

pub fn retry_pending(core: &AppState) {
    let has_pending = !core.pending_chat_owners.lock().unwrap().is_empty();
    if has_pending {
        _ = edit(core, |_| {});
    }
}

pub fn archive(core: &AppState, id: &str, archived: bool) -> Result<()> {
    edit(core, |all| {
        all.entry(id.into()).or_default().archived = archived
    })
    .map(drop)
}

/// Titles chat `id` with the first line of `title`.
pub fn retitle(core: &AppState, id: &str, title: &str) -> Result<String> {
    let Some(line) = title.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return Err(Error::Other("Give the conversation a title".into()));
    };
    let title: String = line.chars().take(200).collect();
    edit(core, |all| {
        all.entry(id.into()).or_default().title = Some(title.clone())
    })?;
    Ok(title)
}

pub fn created(core: &AppState, id: &str, provider: &str) -> Result<()> {
    created_in(core, id, provider, None)
}

pub fn created_in(core: &AppState, id: &str, provider: &str, cwd: Option<&str>) -> Result<()> {
    core.pending_chat_owners.lock().unwrap().insert(
        id.into(),
        Entry {
            owner: Some(provider.into()),
            cwd: cwd.map(String::from),
            ..Entry::default()
        },
    );
    edit(core, |_| {}).map(drop)
}

/// Records chat `id`'s home on `cwd`; another chat on the same tab there loses the tab.
pub fn place(core: &AppState, id: &str, cwd: &str, home: Home) -> Result<BTreeMap<String, Entry>> {
    edit(core, |all| place_in(all, id, cwd, home))
}

pub fn place_in(all: &mut BTreeMap<String, Entry>, id: &str, cwd: &str, home: Home) {
    for (other, e) in all.iter_mut() {
        if let Some(h) = e.home.as_mut()
            && other != id
            && e.cwd.as_deref() == Some(cwd)
            && (&h.workspace, &h.session, h.tab) == (&home.workspace, &home.session, home.tab)
        {
            h.tab = None;
        }
    }
    let e = all.entry(id.into()).or_default();
    let title = home.title.or_else(|| e.home.take()?.title);
    e.cwd = Some(cwd.into());
    e.home = Some(Home { title, ..home });
}

/// Gives chats Detached made before homes were recorded the session whose folder holds them.
fn find_homes(core: &AppState, all: &mut BTreeMap<String, Entry>) {
    let mut members = None;
    for e in all
        .values_mut()
        .filter(|e| e.home.is_none() && e.owner.is_some())
    {
        let Some(cwd) = e.cwd.as_deref() else {
            continue;
        };
        let owner = sessions::chat_owner(core, cwd)
            .map(|(w, s)| (w.to_owned(), s.to_owned()))
            .or_else(|| {
                let members = members.get_or_insert_with(|| sessions::member_paths(core));
                let (_, w, s) = members
                    .iter()
                    .find(|(p, ..)| Path::new(cwd).starts_with(p))?;
                Some((w.clone(), s.clone()))
            });
        e.home = owner.map(|(workspace, session)| Home {
            workspace,
            session,
            provider: e.owner.clone(),
            ..Home::default()
        });
    }
}

fn set_owner(all: &mut BTreeMap<String, Entry>, id: &str, owner: &Entry) {
    let entry = all.entry(id.into()).or_default();
    entry.owner.clone_from(&owner.owner);
    entry.deleted_by.retain(|p| owner.owner.as_ref() != Some(p));
    if owner.cwd.is_some() {
        entry.cwd.clone_from(&owner.cwd);
    }
}

pub fn owned(core: &AppState, id: &str, provider: &str) -> bool {
    retry_pending(core);
    index(core).get(id).and_then(|e| e.owner.as_deref()) == Some(provider)
}

pub fn deleted(core: &AppState, id: &str, provider: &str) -> Result<()> {
    edit(core, |all| {
        let entry = all.entry(id.into()).or_default();
        if entry.owner.as_deref() == Some(provider) {
            entry.owner = None;
            entry.archived = false;
        }
        if !entry.deleted_by.iter().any(|p| p == provider) {
            entry.deleted_by.push(provider.into());
        }
    })
    .map(drop)
}

fn edit(
    core: &AppState,
    f: impl FnOnce(&mut BTreeMap<String, Entry>),
) -> Result<BTreeMap<String, Entry>> {
    std::fs::create_dir_all(&core.data_dir)?;
    let held = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(core.data_dir.join(".chat-index.lock"))?;
    held.lock()?;
    let mut pending = core.pending_chat_owners.lock().unwrap();
    let mut all = read(core)?;
    for (id, owner) in pending.iter() {
        set_owner(&mut all, id, owner);
    }
    let homed = core.data_dir.join(HOMED);
    let unhomed = !homed.exists();
    if unhomed {
        find_homes(core, &mut all);
    }
    f(&mut all);
    crate::store::atomic(&core.data_dir.join(FILE), &serde_json::to_vec(&all)?)?;
    pending.clear();
    if unhomed {
        _ = std::fs::write(homed, b"");
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::Home;
    use crate::git::testutil::Sandbox;

    #[test]
    fn old_chats_find_their_session_once_and_a_place_takes_its_tab() {
        let sb = Sandbox::new();
        let chats = sb.state.data_dir.join("workspaces/w1/sessions/s1/chats");
        let scratch = chats.join("c1").display().to_string();
        std::fs::create_dir_all(&sb.state.data_dir).unwrap();
        let old = serde_json::json!({
            "old": {"owner": "claude", "cwd": scratch},
            "cli": {"cwd": "/elsewhere"},
        });
        std::fs::write(sb.state.data_dir.join(super::FILE), old.to_string()).unwrap();
        let all = super::index(&sb.state);
        let home = all["old"].home.as_ref().unwrap();
        assert_eq!(
            (home.workspace.as_str(), home.session.as_str()),
            ("w1", "s1")
        );
        assert_eq!(home.provider.as_deref(), Some("claude"));
        assert_eq!(all["cli"].home, None);

        let main = |tab| Home {
            workspace: "w1".into(),
            session: "main".into(),
            tab,
            ..Home::default()
        };
        super::place(&sb.state, "a", "/repo", main(Some(0))).unwrap();
        super::place(&sb.state, "b", "/repo", main(Some(0))).unwrap();
        super::place(
            &sb.state,
            "c",
            "/other",
            Home {
                all_repos: true,
                ..main(Some(0))
            },
        )
        .unwrap();
        let all = super::index(&sb.state);
        let tab = |id: &str| all[id].home.as_ref().unwrap().tab;
        assert_eq!((tab("a"), tab("b"), tab("c")), (None, Some(0), Some(0)));
        assert_eq!(all["b"].cwd.as_deref(), Some("/repo"));
        assert!(!all["b"].home.as_ref().unwrap().all_repos);
        assert!(all["c"].home.as_ref().unwrap().all_repos);
    }

    #[test]
    fn deletion_releases_ownership_and_leaves_a_provider_marker() {
        let sb = Sandbox::new();
        super::created(&sb.state, "a", "codex").unwrap();
        super::archive(&sb.state, "a", true).unwrap();
        super::archive(&sb.state, "b", true).unwrap();
        super::archive(&sb.state, "b", false).unwrap();
        let all = super::index(&sb.state);
        assert!(all["a"].archived && !all["b"].archived);
        super::deleted(&sb.state, "a", "codex").unwrap();
        let all = super::index(&sb.state);
        assert!(!all["a"].archived);
        assert_eq!(all["a"].owner, None);
        assert_eq!(all["a"].deleted_by, ["codex"]);
    }

    #[test]
    fn a_title_keeps_its_first_line_and_outlives_a_new_place() {
        let sb = Sandbox::new();
        super::created(&sb.state, "a", "claude").unwrap();
        assert!(super::retitle(&sb.state, "a", " \n ").is_err());
        let said = super::retitle(&sb.state, "a", "\n  Release notes \nmore").unwrap();
        assert_eq!(said, "Release notes");
        super::place(&sb.state, "a", "/repo", Home::default()).unwrap();
        let all = super::index(&sb.state);
        assert_eq!(all["a"].title.as_deref(), Some("Release notes"));
        assert_eq!(all["a"].owner.as_deref(), Some("claude"));
    }

    #[test]
    fn an_ownership_write_failure_is_retried_on_read() {
        let sb = Sandbox::new();
        let file = sb.state.data_dir.join(super::FILE);
        std::fs::create_dir_all(&file).unwrap();
        assert!(super::created_in(&sb.state, "a", "codex", Some("/scratch")).is_err());
        assert!(super::owned(&sb.state, "a", "codex"));
        std::fs::remove_dir(&file).unwrap();
        assert!(super::owned(&sb.state, "a", "codex"));
        assert!(sb.state.pending_chat_owners.lock().unwrap().is_empty());
        assert!(file.is_file());
        assert_eq!(
            super::index(&sb.state)["a"].cwd.as_deref(),
            Some("/scratch")
        );
    }
}
