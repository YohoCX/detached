//! The host's ownership and archive flags, beside the agents' own transcripts, and the session
//! each chat belongs to.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    with_mission: bool,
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
    /// The tokens in its context after its last answer, and how many there can be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<(u64, u64)>,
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
    /// The conversation its chat had before this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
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
        _ = edit(core, |all| {
            archive_missing(all);
        });
    }
    let mut all = {
        let pending = core.pending_chat_owners.lock().unwrap();
        let mut all = read(core).unwrap_or_default();
        for (id, owner) in pending.iter() {
            set_owner(&mut all, id, owner);
        }
        all
    };
    if has_missing(&all) {
        if let Ok(saved) = edit_when(core, archive_missing) {
            return saved;
        }
        archive_missing(&mut all);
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
        let e = all.entry(id.into()).or_default();
        e.archived = archived;
        e.with_mission = false;
    })
    .map(drop)
}

pub fn archive_session(
    core: &AppState,
    workspace: &str,
    session: &str,
    folders: &[PathBuf],
) -> Result<()> {
    let roots = roots(folders);
    archive_where(core, true, |e| {
        e.home
            .as_ref()
            .is_some_and(|h| h.workspace == workspace && h.session == session)
            || e.cwd.as_deref().is_some_and(|cwd| matches_any(cwd, &roots))
    })
}

pub fn archive_paths(core: &AppState, folders: &[PathBuf]) -> Result<()> {
    let roots = roots(folders);
    if roots.is_empty() {
        return Ok(());
    }
    archive_where(core, false, |e| {
        e.cwd.as_deref().is_some_and(|cwd| matches_any(cwd, &roots))
    })
}

pub fn archive_workspace(core: &AppState, workspace: &str, folders: &[PathBuf]) -> Result<()> {
    let roots = roots(folders);
    archive_where(core, false, |e| {
        e.home.as_ref().is_some_and(|h| h.workspace == workspace)
            || e.cwd.as_deref().is_some_and(|cwd| matches_any(cwd, &roots))
    })
}

pub fn unarchive_session(core: &AppState, workspace: &str, session: &str) -> Result<()> {
    edit_when(core, |all| {
        let in_session = |e: &Entry| {
            e.archived
                && e.home
                    .as_ref()
                    .is_some_and(|h| h.workspace == workspace && h.session == session)
        };
        let marked = all.values().any(|e| in_session(e) && e.with_mission);
        let mut changed = false;
        for e in all.values_mut() {
            if in_session(e)
                && (!marked || e.with_mission)
                && e.cwd.as_deref().is_none_or(|cwd| !cwd_gone(cwd))
            {
                e.archived = false;
                e.with_mission = false;
                changed = true;
            }
        }
        changed
    })
    .map(drop)
}

fn cwd_gone(cwd: &str) -> bool {
    let p = Path::new(cwd);
    p.is_absolute() && !p.is_dir()
}

fn has_missing(all: &BTreeMap<String, Entry>) -> bool {
    all.values()
        .any(|e| !e.archived && e.cwd.as_deref().is_some_and(cwd_gone))
}

fn archive_missing(all: &mut BTreeMap<String, Entry>) -> bool {
    let mut changed = false;
    for e in all.values_mut() {
        if !e.archived && e.cwd.as_deref().is_some_and(cwd_gone) {
            e.archived = true;
            changed = true;
        }
    }
    changed
}

fn roots(folders: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    folders
        .iter()
        .filter(|f| !f.as_os_str().is_empty())
        .map(|f| (f.clone(), crate::os::real(f)))
        .collect()
}

fn matches_any(cwd: &str, roots: &[(PathBuf, PathBuf)]) -> bool {
    let raw = Path::new(cwd);
    let real = crate::os::real(raw);
    roots
        .iter()
        .any(|(r, real_r)| raw.starts_with(r) || real.starts_with(real_r))
}

fn archive_where(core: &AppState, with_mission: bool, pred: impl Fn(&Entry) -> bool) -> Result<()> {
    edit_when(core, |all| {
        let mut changed = false;
        for e in all.values_mut() {
            if !e.archived && pred(e) {
                e.archived = true;
                e.with_mission = with_mission;
                changed = true;
            }
        }
        changed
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

pub fn set_context(
    core: &AppState,
    id: &str,
    context: (u64, u64),
) -> Result<BTreeMap<String, Entry>> {
    edit(core, |all| {
        if let Some(entry) = all.get_mut(id) {
            entry.context = Some(context);
        }
    })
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
            entry.with_mission = false;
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
    edit_when(core, |all| {
        f(all);
        true
    })
}

fn edit_when(
    core: &AppState,
    f: impl FnOnce(&mut BTreeMap<String, Entry>) -> bool,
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
    let changed = f(&mut all);
    if changed || !pending.is_empty() || (unhomed && !all.is_empty()) {
        crate::store::atomic(&core.data_dir.join(FILE), &serde_json::to_vec(&all)?)?;
        pending.clear();
    }
    if unhomed && (changed || !all.is_empty()) {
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

    #[test]
    fn on_load_archives_entries_whose_cwd_is_gone_and_persists_them() {
        let sb = Sandbox::new();
        let live = sb.path("live");
        let gone = sb.path("gone");
        std::fs::create_dir_all(&live).unwrap();
        std::fs::create_dir_all(&sb.state.data_dir).unwrap();
        // Existing install: HOMED already present before orphans accumulated.
        std::fs::write(sb.state.data_dir.join(super::HOMED), b"").unwrap();
        let seeded = serde_json::json!({
            "ag": {"owner": "antigravity", "cwd": gone.display().to_string()},
            "cl": {"owner": "claude", "cwd": gone.display().to_string()},
            "cx": {"owner": "codex", "cwd": gone.display().to_string()},
            "live": {"owner": "antigravity", "cwd": live.display().to_string()},
            "nocwd": {"owner": "claude"},
        });
        std::fs::write(sb.state.data_dir.join(super::FILE), seeded.to_string()).unwrap();

        let all = super::index(&sb.state);
        assert!(all["ag"].archived);
        assert!(all["cl"].archived);
        assert!(all["cx"].archived);
        assert!(!all["live"].archived);
        assert!(!all["nocwd"].archived);

        let disk: std::collections::BTreeMap<String, super::Entry> =
            serde_json::from_slice(&std::fs::read(sb.state.data_dir.join(super::FILE)).unwrap())
                .unwrap();
        assert!(disk["ag"].archived && disk["cl"].archived && disk["cx"].archived);
        assert!(!disk["live"].archived && !disk["nocwd"].archived);
    }

    #[test]
    fn archive_session_paths_and_workspace_match_homing_and_subfolders_component_wise() {
        let sb = Sandbox::new();
        let wt = sb.path("wt");
        let sub = wt.join("sub");
        let sibling = sb.path("wt-other");
        let shared = sb.path("shared");
        for p in [&wt, &sub, &sibling, &shared] {
            std::fs::create_dir_all(p).unwrap();
        }
        let home = |ws: &str, s: &str, p: &str| Home {
            workspace: ws.into(),
            session: s.into(),
            provider: Some(p.into()),
            ..Home::default()
        };
        super::created_in(&sb.state, "s-ag", "antigravity", wt.to_str()).unwrap();
        super::place(
            &sb.state,
            "s-ag",
            wt.to_str().unwrap(),
            home("w1", "s1", "antigravity"),
        )
        .unwrap();
        super::created_in(&sb.state, "s-cl", "claude", sub.to_str()).unwrap();
        super::created_in(&sb.state, "s-cx", "codex", shared.to_str()).unwrap();
        super::place(
            &sb.state,
            "s-cx",
            shared.to_str().unwrap(),
            home("w1", "s1", "codex"),
        )
        .unwrap();
        super::created_in(&sb.state, "sib", "antigravity", sibling.to_str()).unwrap();
        super::created_in(&sb.state, "w2", "claude", shared.to_str()).unwrap();
        super::place(
            &sb.state,
            "w2",
            shared.to_str().unwrap(),
            home("w2", "main", "claude"),
        )
        .unwrap();

        super::archive_session(&sb.state, "w1", "s1", std::slice::from_ref(&wt)).unwrap();
        let all = super::index(&sb.state);
        assert!(all["s-ag"].archived && all["s-cl"].archived && all["s-cx"].archived);
        assert!(!all["sib"].archived && !all["w2"].archived);

        std::fs::remove_dir_all(&wt).unwrap();
        super::unarchive_session(&sb.state, "w1", "s1").unwrap();
        let all = super::index(&sb.state);
        // Only the chat whose cwd still exists unarchives on session resume.
        assert!(all["s-ag"].archived && !all["s-cx"].archived);

        super::archive_workspace(&sb.state, "w1", &[]).unwrap();
        let all = super::index(&sb.state);
        assert!(all["s-cx"].archived);
        assert!(!all["w2"].archived);

        super::archive_paths(&sb.state, &[std::path::PathBuf::new()]).unwrap();
        assert!(!super::index(&sb.state)["w2"].archived);
    }

    #[test]
    fn unarchive_session_keeps_chats_the_person_archived_earlier() {
        let sb = Sandbox::new();
        let wt = sb.path("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let cwd = wt.to_str().unwrap();
        let home = |session: &str| Home {
            workspace: "w1".into(),
            session: session.into(),
            provider: Some("claude".into()),
            ..Home::default()
        };
        for id in ["own", "live", "rearchived"] {
            super::place(&sb.state, id, cwd, home("s1")).unwrap();
        }
        super::archive(&sb.state, "own", true).unwrap();

        super::archive_session(&sb.state, "w1", "s1", std::slice::from_ref(&wt)).unwrap();
        super::archive(&sb.state, "rearchived", false).unwrap();
        super::archive(&sb.state, "rearchived", true).unwrap();

        super::unarchive_session(&sb.state, "w1", "s1").unwrap();
        let all = super::index(&sb.state);
        assert!(!all["live"].archived);
        assert!(all["own"].archived);
        assert!(all["rearchived"].archived);

        // Old data without a mission marker still brings all archived chats back.
        super::place(&sb.state, "legacy", cwd, home("s-old")).unwrap();
        super::archive(&sb.state, "legacy", true).unwrap();
        super::unarchive_session(&sb.state, "w1", "s-old").unwrap();
        assert!(!super::index(&sb.state)["legacy"].archived);
    }
}
