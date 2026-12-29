//! What stays of a mission: name, dates, repositories and spending, never the text of a conversation.

use std::collections::BTreeSet;

use super::*;
use crate::git::discovery;
use crate::store;
use crate::types::RepoInfo;
use crate::usage::{Period, Report, Totals, report};

/// Dates are in milliseconds since the epoch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub id: String,
    pub workspace: String,
    pub name: String,
    pub repos: Vec<String>,
    pub created: i64,
    pub archived: Option<i64>,
    pub deleted: Option<i64>,
    pub spent: Totals,
}

impl Line {
    /// `names` has those of its repositories by their paths.
    fn of(workspace: &str, set: &Workset, names: &HashMap<String, String>) -> Self {
        Self {
            id: set.id.clone(),
            workspace: workspace.into(),
            name: set.name.clone(),
            repos: set.members.iter().map(|m| names[&m.repo].clone()).collect(),
            created: set.created,
            archived: set.archived.map(|at| at * 1000),
            deleted: None,
            spent: Totals::default(),
        }
    }

    /// When it was last deleted, archived or, still open, created.
    pub fn at(&self) -> i64 {
        self.deleted.or(self.archived).unwrap_or(self.created)
    }
}

/// The missions of a machine as it gave them at `at`, in seconds; the last of each paired one is
/// kept for when it is off.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub at: i64,
    pub lines: Vec<Line>,
    /// Loaded from the local cache after a remote ask failed.
    #[serde(skip)]
    pub kept: bool,
}

impl Record {
    pub fn now(lines: Vec<Line>) -> Self {
        let at = crate::os::now();
        Self {
            at,
            lines,
            kept: false,
        }
    }

    pub fn keep(&self, core: &AppState, host: &str) -> Result<()> {
        let path = record(core, host)?;
        store::no_links(&path)?;
        fs::create_dir_all(record_dir(core)?)?;
        store::atomic(&path, &serde_json::to_vec(self)?)
    }

    pub fn kept(core: &AppState, host: &str) -> Option<Self> {
        let path = record(core, host).ok()?;
        store::no_links(&path).ok()?;
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }
}

/// Drops what is kept of a machine that is not paired any more.
pub fn forget(core: &AppState, host: &str) -> Result<()> {
    remove(&record(core, host)?)
}

fn record_dir(core: &AppState) -> Result<PathBuf> {
    Ok(store::real_root(&core.data_dir)?.join("machines"))
}

fn record(core: &AppState, host: &str) -> Result<PathBuf> {
    if !segment(host) {
        return Err(Error::Other("Invalid machine id".into()));
    }
    Ok(record_dir(core)?.join(format!("{host}.json")))
}

fn remove(path: &Path) -> Result<()> {
    store::no_links(path)?;
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// The names of the main checkouts at `paths`, told apart among them all.
pub(super) fn repo_names<'a>(
    paths: impl IntoIterator<Item = &'a String>,
) -> HashMap<String, String> {
    let at = |path: &String| (path.clone(), real(Path::new(path)).display().to_string());
    let paths: HashMap<_, _> = paths.into_iter().map(at).collect();
    let once: BTreeSet<_> = paths.values().collect();
    let mut repos: Vec<_> = once.into_iter().map(|path| RepoInfo::at(path)).collect();
    discovery::tell_apart(&mut repos);
    let names: HashMap<_, _> = repos.into_iter().map(|r| (r.path, r.name)).collect();
    let named = |(path, real)| (path, names[&real].clone());
    paths.into_iter().map(named).collect()
}

/// The names of all repositories: those of the missions and those that the workspaces list.
fn all_names(core: &AppState, missions: &[(PathBuf, Workset)]) -> HashMap<String, String> {
    let listed = core.get_settings().workspaces;
    let listed = listed
        .iter()
        .flat_map(|w| discovery::discover(&w.folders, &w.excluded_repos))
        .filter(|r| r.worktree_of.is_none());
    let listed: Vec<_> = listed.map(|r| r.path).collect();
    let members = missions.iter().flat_map(|(_, set)| &set.members);
    repo_names(members.map(|m| &m.repo).chain(&listed))
}

fn folder(repo: &str) -> String {
    Path::new(repo)
        .file_name()
        .map_or_else(|| repo.into(), |n| n.to_string_lossy().into_owned())
}

fn dir(core: &AppState) -> Result<PathBuf> {
    Ok(store::real_root(&core.data_dir)?.join("missions"))
}

fn deleted(core: &AppState) -> Result<Vec<Line>> {
    let dir = dir(core)?;
    store::no_links(&dir)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    Ok(entries
        .flatten()
        .filter_map(|e| serde_json::from_slice(&fs::read(e.path()).ok()?).ok())
        .collect())
}

fn standing(core: &AppState) -> Result<Vec<Line>> {
    let all = collect_manifests(core, &mut vec![])?;
    let names = all_names(core, &all);
    let shown = all.iter().filter(|(_, set)| !set.draft);
    let lines = shown.map(|(ws, set)| Line::of(&folder(&ws.to_string_lossy()), set, &names));
    Ok(lines.collect())
}

/// The names and workspaces of all missions, deleted ones included, by id.
pub(crate) fn missions(core: &AppState) -> Result<HashMap<String, (String, String)>> {
    let deleted = deleted(core)?
        .into_iter()
        .map(|line| (line.id, (line.name, line.workspace)));
    let standing = collect_manifests(core, &mut vec![])?.into_iter();
    let standing = standing.filter(|(_, set)| !set.draft);
    let live = standing.map(|(ws, set)| (set.id, (set.name, folder(&ws.to_string_lossy()))));
    Ok(deleted.chain(live).collect())
}

/// Every mission of every workspace with what it spent, the latest first.
pub fn lines(core: &AppState) -> Result<Vec<Line>> {
    let mut lines = deleted(core)?;
    let report = report(core, Period::All)?;
    for mut line in standing(core)? {
        // A deletion that stopped between its line and its folder counts once.
        if lines.iter().all(|l| l.id != line.id) {
            line.spent = spent(&report, &line.id);
            lines.push(line);
        }
    }
    lines.sort_by(|a, b| (b.at(), &b.id).cmp(&(a.at(), &a.id)));
    Ok(lines)
}

fn spent(report: &Report, id: &str) -> Totals {
    let row = report.by_mission.iter().find(|r| r.key == id);
    row.map(|r| r.totals.clone()).unwrap_or_default()
}

/// Leaves the line of a mission that is being deleted.
pub(super) fn leave(core: &AppState, workspace: &str, set: &Workset) -> Result<()> {
    let mut all = collect_manifests(core, &mut vec![])?;
    all.push((PathBuf::new(), set.clone()));
    let names = all_names(core, &all);
    let line = Line {
        deleted: Some(crate::os::now_ms() as i64),
        spent: spent(&report(core, Period::All)?, &set.id),
        ..Line::of(workspace, set, &names)
    };
    let path = dir(core)?.join(format!("{}.json", set.id));
    store::no_links(&path)?;
    fs::create_dir_all(dir(core)?)?;
    store::atomic(&path, &serde_json::to_vec(&line)?)
}

/// Erases the line of a deleted mission; its turns stay in Usage without a name.
pub fn erase(core: &AppState, id: &str) -> Result<()> {
    if !segment(id) {
        return Err(Error::Other("Invalid session id".into()));
    }
    remove(&dir(core)?.join(format!("{id}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_index::{self, Home};
    use crate::git::testutil::Sandbox;
    use crate::run_record::{Metrics, Store, TurnKind, TurnOutcome, TurnRecord};

    fn spend(core: &AppState, id: &str, session: &str, mission: Option<&str>) {
        let turn = TurnRecord {
            id: id.into(),
            session: session.into(),
            provider: "claude".into(),
            kind: TurnKind::Mission,
            finished_at_ms: 1,
            metrics: Metrics {
                tokens: Some((100, 20)),
                ..Metrics::default()
            },
            outcome: TurnOutcome::Interrupted,
            cost: Some(0.5),
            cost_per_turn: true,
            scope: None,
            effort: None,
            mission: mission.map(String::from),
        };
        Store::open_global(core).unwrap().save_turn(&turn).unwrap();
    }

    #[test]
    fn a_deleted_mission_leaves_a_line_with_what_it_spent() {
        let sb = Sandbox::new();
        let (ws, set) = new_mission(&sb.state, None).unwrap();
        rename(&sb.state, &ws, &set.id, "Billing").unwrap();
        spend(&sb.state, "worker", "s-worker", Some(&set.id));
        // A turn from before missions were recorded is found through its chat's home.
        spend(&sb.state, "older", "s-chat", None);
        let home = Home {
            workspace: ws.clone(),
            session: set.id.clone(),
            ..Home::default()
        };
        chat_index::place(&sb.state, "s-chat", "/gone", home).unwrap();
        spend(&sb.state, "other", "s-other", None);

        let live = lines(&sb.state).unwrap();
        assert_eq!((live.len(), live[0].name.as_str()), (1, "Billing"));
        assert_eq!((live[0].archived, live[0].deleted), (None, None));
        assert_eq!(live[0].spent.total_tokens(), 240);

        archive(&sb.state, &ws, &set.id).unwrap();
        assert!(lines(&sb.state).unwrap()[0].archived.is_some());

        delete_record(&sb.state, &ws, &set.id).unwrap();
        assert!(get(&sb.state, &ws, &set.id).is_err());
        let left = lines(&sb.state).unwrap();
        assert_eq!((left.len(), left[0].name.as_str()), (1, "Billing"));
        assert!(left[0].deleted.is_some());
        assert_eq!(left[0].spent.reported_cost, Some(1.0));
        let report = report(&sb.state, Period::All).unwrap();
        let rows: Vec<_> = report.by_mission.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(rows, ["Billing", "No mission"]);

        erase(&sb.state, &set.id).unwrap();
        assert!(lines(&sb.state).unwrap().is_empty());
        assert!(erase(&sb.state, "../x").is_err());
    }

    #[test]
    fn the_record_of_a_machine_is_kept_until_it_is_forgotten() {
        let sb = Sandbox::new();
        new_mission(&sb.state, None).unwrap();
        let record = Record::now(lines(&sb.state).unwrap());
        assert!(record.at > 0 && record.lines.len() == 1);
        record.keep(&sb.state, "home").unwrap();
        assert_eq!(Record::kept(&sb.state, "home"), Some(record.clone()));
        assert_eq!(Record::kept(&sb.state, "office"), None);
        forget(&sb.state, "home").unwrap();
        forget(&sb.state, "home").unwrap();
        assert_eq!(Record::kept(&sb.state, "home"), None);
        assert!(record.keep(&sb.state, "../home").is_err());
        assert!(forget(&sb.state, "../home").is_err());
    }

    #[test]
    fn a_repository_of_a_mission_has_a_name_no_other_one_has() {
        let sb = Sandbox::new();
        let ws = sb.state.save_workspace("Work".into(), None).unwrap();
        for path in ["billing/api", "shop/api"] {
            let repo = sb.path(path);
            fs::create_dir_all(&repo).unwrap();
            sb.git(&repo, &["init", "-q", "-b", "main"]);
            sb.commit(&repo, "f", "text", "Begin");
            let path = repo.display().to_string();
            sb.state.add_folder(Some(ws.clone()), path).unwrap();
        }
        let tree = sb.path("tree").display().to_string();
        sb.git(
            &sb.path("billing/api"),
            &["worktree", "add", "-qb", "fix", &tree],
        );
        let set = adopt(&sb.state, &ws, "Fix", std::slice::from_ref(&tree)).unwrap();
        assert_eq!(lines(&sb.state).unwrap()[0].repos, ["billing/api"]);
        sb.git(&sb.path("billing/api"), &["worktree", "remove", &tree]);
        archive(&sb.state, &ws, &set.id).unwrap();
        delete_record(&sb.state, &ws, &set.id).unwrap();
        assert_eq!(lines(&sb.state).unwrap()[0].repos, ["billing/api"]);
    }

    #[test]
    fn a_mission_kept_with_a_date_in_seconds_shows_the_same_day() {
        let sb = Sandbox::new();
        let (ws, set) = new_mission(&sb.state, None).unwrap();
        assert!(set.created > 1_000_000_000_000);
        let file = root(&sb.state).join(&ws).join("sessions").join(&set.id);
        let file = file.join(MANIFEST);
        let saved = fs::read_to_string(&file).unwrap();
        let seconds = (set.created / 1000).to_string();
        fs::write(&file, saved.replace(&set.created.to_string(), &seconds)).unwrap();
        let line = &lines(&sb.state).unwrap()[0];
        assert_eq!(line.created, set.created / 1000 * 1000);
    }

    #[test]
    fn a_mission_whose_line_cannot_be_written_is_not_deleted() {
        let sb = Sandbox::new();
        let (ws, set) = new_mission(&sb.state, None).unwrap();
        archive(&sb.state, &ws, &set.id).unwrap();
        fs::write(sb.state.data_dir.join("missions"), "").unwrap();
        assert!(delete_record(&sb.state, &ws, &set.id).is_err());
        assert!(get(&sb.state, &ws, &set.id).is_ok());
    }
}
