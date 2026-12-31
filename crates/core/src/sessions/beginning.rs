//! The worktrees of a mission that starts with its repositories chosen.

use std::collections::BTreeMap;

use super::*;
use crate::git::runner::{Kind, out};
use crate::host::{AssembleAct, AssembleRepo};
use crate::state::Cancel;

const BRANCH_WORDS: usize = 6;
const UNNAMED: &str = "feature/mission";

/// The branch of a mission until its agent names it; the worktree's folder keeps this name.
fn unnamed(id: &str) -> String {
    format!("{UNNAMED}-{}", id.get(..6).unwrap_or(id))
}

impl Workset {
    /// Its branch, while that waits for a name.
    pub fn unnamed_branch(&self) -> Option<&str> {
        let waits = unnamed(&self.id).replace("feature/", "");
        self.branch.as_deref().filter(|b| b.contains(&waits))
    }
}

/// What a mission starts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Beginning {
    pub repos: Vec<String>,
    /// None makes one that the agent names.
    pub branch: Option<String>,
    /// The mission's own.
    pub name: String,
    /// What the branch goes from in a repository, where that is not the usual place.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bases: BTreeMap<String, String>,
}

/// What a mission would start with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Planned {
    /// Its branch, or what is wrong with the chosen name.
    pub branch: std::result::Result<String, String>,
    /// By repository: what the branch goes from, none where it is there already, or why it cannot.
    pub from: Vec<std::result::Result<Option<String>, String>>,
}

/// What `start` would make.
pub fn plan_beginning(core: &AppState, ws: &str, start: &Beginning) -> Result<Planned> {
    let branch = match (&start.branch, start.repos.first()) {
        (Some(branch), Some(repo)) => {
            let good = worktree::check_branch(core, Path::new(repo), branch);
            good.map(|()| branch.clone()).map_err(|e| e.to_string())
        }
        _ => Ok(free_branch(core, &start.repos, UNNAMED)?),
    };
    let named = match &branch {
        Ok(branch) if start.branch.is_some() => branch.clone(),
        _ => unnamed(&crate::backend::random()),
    };
    let from = |repo: &String| {
        let from = goes_from(core, ws, repo, &named, start.bases.get(repo));
        from.map_err(|e| e.to_string())
    };
    Ok(Planned {
        from: start.repos.iter().map(from).collect(),
        branch,
    })
}

fn goes_from(
    core: &AppState,
    ws: &str,
    repo: &str,
    branch: &str,
    base: Option<&String>,
) -> Result<Option<String>> {
    let (env, at) = (core.env(), Path::new(repo));
    let request = Request {
        repo: repo.into(),
        branch: branch.into(),
        base: base.cloned(),
    };
    let made = preview(core, ws, &request).map_err(|e| match base {
        Some(base) if worktree::sha(&env, at, base).is_err() => {
            let base = base.trim_start_matches("refs/remotes/");
            Error::Other(format!("There is no {base} here"))
        }
        _ => e,
    })?;
    let from = match made.from() {
        Some("HEAD") => {
            let read = |args: &[&str]| out(&env, at, args, Kind::Read);
            read(&["symbolic-ref", "-q", "--short", "HEAD"])
                .or_else(|_| read(&["rev-parse", "--short", "HEAD"]))?
        }
        Some(from) => from.into(),
        None => return Ok(None),
    };
    Ok(Some(from.trim().into()))
}

/// Makes the worktrees, or goes on with those the last try left unready.
pub fn begin_worktrees(
    core: &AppState,
    ws: &str,
    id: &str,
    start: &Beginning,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<Workset> {
    worktree::cancelled(cancel)?;
    let mut set = get(core, ws, id)?;
    provision::active(&set)?;
    let has = |set: &Workset, repo: &String| set.members.iter().any(|m| m.repo == *repo);
    let dropped = |set: &Workset, repo: &String| set.dropped.iter().any(|r| r == repo);
    let wanted: Vec<_> = start
        .repos
        .iter()
        .filter(|r| !dropped(&set, r))
        .cloned()
        .collect();
    let new: Vec<_> = wanted.iter().filter(|r| !has(&set, r)).cloned().collect();
    if !new.is_empty() {
        let branch = match start.branch.clone().or_else(|| set.branch.clone()) {
            Some(branch) => branch,
            None => free_branch(core, &wanted, &unnamed(id))?,
        };
        let env = core.env();
        // A base chosen for a new branch says nothing of one that is there.
        let is_new = |repo: &str| !worktree::has_branch(&env, Path::new(repo), &branch);
        let repos = new
            .iter()
            .map(|repo| AssembleRepo {
                repo: repo.clone(),
                branch: None,
                base: start.bases.get(repo).filter(|_| is_new(repo)).cloned(),
            })
            .collect();
        let act = AssembleAct {
            branch: Some(branch),
            repos,
            scope: None,
        };
        let plan = preview_assembly(core, ws, id, &act)?;
        set = assemble(core, ws, id, &act, &plan, cancel, progress)?;
        worktree::cancelled(cancel)?;
    }
    for repo in &wanted {
        if new.contains(repo) {
            continue;
        }
        worktree::cancelled(cancel)?;
        if set
            .members
            .iter()
            .any(|m| m.repo == *repo && m.stage != Stage::Ready)
        {
            let job = Job {
                ws,
                id,
                repo,
                cancel,
                progress,
            };
            set = provision(core, job, None)?;
        }
    }
    worktree::cancelled(cancel)?;
    let names = ledger::repo_names(set.members.iter().map(|m| &m.repo));
    let failed = set.members.iter().find_map(|m| {
        let error = m.error.as_deref()?;
        Some(Error::Other(format!("{}: {error}", names[&m.repo])))
    });
    failed.map_or(Ok(set), Err)
}

/// One line per ready member in `repos` whose latest fetch failed before its worktree was made.
pub fn fetch_warnings(core: &AppState, set: &Workset, repos: &[String]) -> Vec<String> {
    let env = core.env();
    let names = ledger::repo_names(set.members.iter().map(|m| &m.repo));
    set.members
        .iter()
        .filter(|m| {
            m.state == MemberState::Ready
                && m.stage == Stage::Ready
                && repos.iter().any(|r| r == &m.repo)
        })
        .filter_map(|m| {
            let step = m.steps.iter().rev().find_map(|s| match s {
                Step::FetchFailed(text) => Some(Some(text.as_str())),
                Step::Other(text) if text == "Fetched" => Some(None),
                Step::Other(_) => None,
            })??;
            let repo = Path::new(&m.repo);
            let base = super::base::target_branch(&env, repo, &m.base_here(&env))
                .ok()
                .or_else(|| m.base.clone())
                .unwrap_or_else(|| m.base_sha.chars().take(7).collect());
            let args = ["show", "-s", "--format=%ct", &m.base_sha];
            let at = out(&env, repo, &args, Kind::Read)
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .map(crate::utc::when);
            let from = match at {
                Some(date) => format!("{base} as of {date}"),
                None => base,
            };
            let reason = step
                .split_once(": ")
                .map(|(_, why)| crate::git::error_summary(why))
                .filter(|why| !why.is_empty());
            let name = &names[&m.repo];
            Some(match reason {
                Some(why) => format!("{name}: could not fetch, started from {from} ({why})"),
                None => format!("{name}: could not fetch, started from {from}"),
            })
        })
        .collect()
}

/// `name`, or with a number behind it, such as none of `repos` has yet.
pub(super) fn free_branch(core: &AppState, repos: &[String], name: &str) -> Result<String> {
    let env = core.env();
    // The branch `branch` and those under `branch/`.
    let found = |branch: &str| -> Result<Vec<String>> {
        let refs = [
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/heads/{branch}"),
            &format!("refs/remotes/*/{branch}"),
            &format!("refs/remotes/*/{branch}/**"),
        ];
        let read = |repo: &String| out(&env, Path::new(repo), &refs, Kind::Read);
        repos.iter().map(read).collect()
    };
    // Git keeps no `fix/…` beside a branch `fix`.
    let mut name = name.to_owned();
    for (at, _) in name.clone().match_indices('/') {
        let (end, under) = (format!("/{}", &name[..at]), format!("/{}/", &name[..at]));
        let alone = |r: &str| r.ends_with(&end) && !r.contains(&under);
        if found(&name[..at])?
            .iter()
            .flat_map(|refs| refs.lines())
            .any(alone)
        {
            name.replace_range(at..=at, "-");
        }
    }
    let mut branch = name.clone();
    let mut n = 2;
    while !found(&branch)?.concat().is_empty() {
        branch = format!("{name}-{n}");
        n += 1;
    }
    Ok(branch)
}

/// `feature/` and the first words of a title, or of the first line of a longer text.
pub(super) fn branch_for(title: &str) -> String {
    let lower = title
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '_' | '.'))
        .map(|part| part.trim_matches(['-', '.']))
        .filter(|part| !part.is_empty())
        .take(BRANCH_WORDS)
        .collect();
    let slug = words.join("-");
    let slug: Vec<_> = slug.split('.').filter(|part| !part.is_empty()).collect();
    let slug = slug.join(".");
    match slug.strip_suffix(".lock") {
        _ if slug.is_empty() => slug,
        Some(base) => format!("feature/{base}-lock"),
        None => format!("feature/{slug}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn a_title_makes_a_short_branch() {
        for (title, branch) in [
            ("", ""),
            (" ? ... ", ""),
            ("Speed up search", "feature/speed-up-search"),
            ("\nFix login\nIt fails for guests", "feature/fix-login"),
            (
                "APP-123: Показать статус?",
                "feature/app-123-показать-статус",
            ),
            ("Release 0.6.1", "feature/release-0.6.1"),
            ("..Ship..0.6.lock...", "feature/ship.0.6-lock"),
            (
                "Find out why the search is slow on big projects",
                "feature/find-out-why-the-search-is",
            ),
        ] {
            assert_eq!(branch_for(title), branch, "{title}");
        }
    }

    #[test]
    fn worktrees_get_a_free_branch_and_a_failed_try_goes_on() {
        let sb = Sandbox::new();
        let (api, web) = (sb.clone_pair("api"), sb.clone_pair("web"));
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        for repo in [&api, &web] {
            let folder = repo.display().to_string();
            sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        }
        let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
        let repos = assembly_repositories(&sb.state, &ws).unwrap();
        let start = Beginning {
            repos: repos.into_iter().map(|r| r.path).collect(),
            branch: None,
            name: "Faster search".into(),
            bases: BTreeMap::new(),
        };
        let begin =
            || begin_worktrees(&sb.state, &ws, &set.id, &start, &Cancel::default(), &|_| {});
        let blocked = web.join(".git/worktrees");
        fs::write(&blocked, "").unwrap();
        let error = begin().unwrap_err().to_string();
        assert!(error.starts_with("web: "), "{error}");
        fs::remove_file(&blocked).unwrap();
        let set = begin().unwrap();
        assert_eq!(set.members.len(), 2);
        for m in &set.members {
            assert_eq!(m.branch.as_deref(), set.unnamed_branch());
            assert_eq!((m.stage, m.error.as_deref()), (Stage::Ready, None));
            assert!(Path::new(&m.path).is_dir());
        }
    }

    #[test]
    fn a_plan_says_the_branch_and_where_it_goes_from_and_the_mission_starts_so() {
        let sb = Sandbox::new();
        let repos = ["api", "web"].map(|name| sb.clone_pair(name));
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        for repo in &repos {
            let folder = repo.display().to_string();
            sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        }
        let [api, web] = &repos;
        sb.git(api, &["push", "-q", "origin", "main:develop"]);
        sb.git(api, &["fetch", "-q"]);
        sb.git(web, &["switch", "-qc", "try"]);
        let paths = repos.each_ref().map(|r| r.display().to_string());
        let mut start = Beginning {
            repos: paths.to_vec(),
            branch: None,
            name: "Faster search".into(),
            bases: BTreeMap::new(),
        };
        let plan = |start: &Beginning| plan_beginning(&sb.state, &ws, start).unwrap();
        let from = |name: &str| Ok(Some(name.to_owned()));
        let first = plan(&start);
        assert_eq!(first.branch.as_deref(), Ok("feature/mission"));
        assert_eq!(first.from, [from("main"), from("try")]);

        let develop = "refs/remotes/origin/develop";
        start.bases.insert(paths[0].clone(), develop.into());
        assert_eq!(plan(&start).from, [from("origin/develop"), from("try")]);
        start.bases.insert(paths[1].clone(), "nowhere".into());
        assert_eq!(plan(&start).from[1], Err("There is no nowhere here".into()));
        start.bases.remove(&paths[1]);

        start.branch = Some("two words".into());
        let wrong = plan(&start);
        let why = wrong.branch.unwrap_err();
        assert!(why.starts_with("Invalid branch name: two words. "), "{why}");
        assert_eq!(wrong.from, [from("origin/develop"), from("try")]);
        start.branch = Some("try".into());
        assert_eq!(plan(&start).from[0], from("origin/develop"));
        assert!(
            plan(&start).from[1]
                .as_ref()
                .unwrap_err()
                .contains("already")
        );

        start.branch = None;
        let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
        let cancel = Cancel::default();
        let made = begin_worktrees(&sb.state, &ws, &set.id, &start, &cancel, &|_| {}).unwrap();
        let of = |n: usize| match made.members[n].base_ref() {
            ComparisonBase::Selected { reference, .. } => reference,
            ComparisonBase::Unavailable(why) => why,
        };
        assert_eq!([of(0), of(1)], ["origin/develop", "origin/HEAD"]);
    }

    #[test]
    fn a_base_chosen_for_a_new_branch_is_nothing_to_one_that_is_there() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let folder = repo.display().to_string();
        sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        sb.git(&repo, &["branch", "try"]);
        sb.git(&repo, &["tag", "v1"]);
        let path = repo.display().to_string();
        let mut start = Beginning {
            repos: vec![path.clone()],
            branch: Some("try".into()),
            name: "Faster search".into(),
            bases: [(path.clone(), "nowhere".into())].into(),
        };
        let plan = |start: &Beginning| plan_beginning(&sb.state, &ws, start).unwrap();
        assert_eq!(plan(&start).from, [Ok(None)]);

        start.bases.insert(path, "v1".into());
        let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
        let cancel = Cancel::default();
        let made = begin_worktrees(&sb.state, &ws, &set.id, &start, &cancel, &|_| {}).unwrap();
        let base = made.members[0].base_ref();
        assert!(
            matches!(&base, ComparisonBase::Selected { reference, .. } if reference == "origin/HEAD"),
            "{base:?}"
        );
    }

    #[test]
    fn a_folder_with_the_stand_in_name_blocks_no_mission() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let folder = repo.display().to_string();
        sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        let start = Beginning {
            repos: vec![repo.display().to_string()],
            branch: None,
            name: "Faster search".into(),
            bases: BTreeMap::new(),
        };
        let request = Request {
            repo: start.repos[0].clone(),
            branch: UNNAMED.into(),
            base: None,
        };
        let path = preview(&sb.state, &ws, &request).unwrap().path;
        fs::create_dir_all(path).unwrap();
        let plan = plan_beginning(&sb.state, &ws, &start).unwrap();
        assert_eq!(plan.from, [Ok(Some("main".into()))]);
    }

    #[test]
    fn an_agent_names_a_branch_that_neither_the_owner_nor_a_server_has() {
        let sb = Sandbox::new();
        let (api, web) = (sb.clone_pair("api"), sb.clone_pair("web"));
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        for repo in [&api, &web] {
            let folder = repo.display().to_string();
            sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        }
        sb.git(&web, &["branch", "feature/faster-search"]);
        let repos = assembly_repositories(&sb.state, &ws).unwrap();
        let starts = |branch: Option<&str>| {
            let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
            let start = Beginning {
                repos: repos.iter().map(|r| r.path.clone()).collect(),
                branch: branch.map(Into::into),
                name: String::new(),
                bases: BTreeMap::new(),
            };
            begin_worktrees(&sb.state, &ws, &set.id, &start, &Cancel::default(), &|_| {}).unwrap()
        };
        let named = |set: &Workset, name: &str, branch: Option<&str>| {
            name_mission(&sb.state, &ws, &set.id, name, branch)
        };
        let checked_out = |set: &Workset| {
            let set = get(&sb.state, &ws, &set.id).unwrap();
            let on = set.members.iter().map(|m| {
                let on = sb.git(Path::new(&m.path), &["branch", "--show-current"]);
                assert_eq!(m.branch.as_deref(), Some(&*on));
                on
            });
            on.collect::<Vec<_>>()
        };

        let waits = |set: &Workset| waits_for_name(&sb.state, &ws, &set.id);

        let set = starts(None);
        assert!(waits(&set));
        assert!(named(&set, "Поиск", Some("быстрый поиск")).is_err());
        let first = named(&set, "Поиск", Some("faster search")).unwrap();
        assert_eq!(first.branch.as_deref(), Some("feature/faster-search-2"));
        assert_eq!(checked_out(&set), ["feature/faster-search-2"; 2]);
        assert!(!waits(&set));
        let renamed = named(&set, "Again", Some("again")).unwrap();
        assert_eq!(renamed.name, "Again");
        assert_eq!(renamed.branch.as_deref(), Some("feature/faster-search-2"));
        assert_eq!(checked_out(&set), ["feature/faster-search-2"; 2]);

        let set = starts(None);
        rename(&sb.state, &ws, &set.id, "Mine").unwrap();
        let kept = named(&set, "Fix login", Some("fix/login")).unwrap();
        assert_eq!(kept.name, "Mine");
        assert_eq!(checked_out(&set), ["fix/login"; 2]);

        let own = starts(Some("mine"));
        named(&own, "Named in English", None).unwrap();
        assert_eq!(checked_out(&own), ["mine"; 2]);

        let pushed = starts(None);
        let tree = Path::new(&pushed.members[1].path);
        sb.git(tree, &["push", "-qu", "origin", "HEAD"]);
        let was = checked_out(&pushed);
        assert!(!waits(&pushed));
        named(&pushed, "Named in English", None).unwrap();
        assert_eq!(checked_out(&pushed), was);

        let by_hand = starts(None);
        for m in &by_hand.members {
            sb.git(Path::new(&m.path), &["branch", "-m", "own"]);
            assert!(!waits(&by_hand));
        }
        // As a repair reads them again.
        let mut read = by_hand.clone();
        read.members
            .iter_mut()
            .for_each(|m| m.branch = Some("own".into()));
        provision::save(&provision::path(&sb.state, &ws, &read.id).unwrap(), &read).unwrap();
        assert!(!waits(&by_hand));
        named(&by_hand, "Named in English", None).unwrap();
        assert_eq!(checked_out(&by_hand), ["own"; 2]);
    }

    #[test]
    fn a_branch_without_work_of_its_own_starts_again_from_another_base() {
        let sb = Sandbox::new();
        let api = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let folder = api.display().to_string();
        sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        let main = sb.git(&api, &["rev-parse", "HEAD"]);
        sb.git(&api, &["switch", "-qc", "someone-elses"]);
        let other = sb.commit(&api, "other.txt", "other\n", "Another feature");

        let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
        let repo = assembly_repositories(&sb.state, &ws).unwrap()[0]
            .path
            .clone();
        let start = Beginning {
            repos: vec![repo.clone()],
            branch: None,
            name: "Faster search".into(),
            bases: BTreeMap::new(),
        };
        let quiet = |_: &str| {};
        let cancel = Cancel::default();
        let made = begin_worktrees(&sb.state, &ws, &set.id, &start, &cancel, &quiet).unwrap();
        assert_eq!(made.members[0].base_sha, other);
        let tree = PathBuf::from(&made.members[0].path);

        let again = |base: &str| {
            let act = AssembleAct {
                branch: None,
                repos: vec![AssembleRepo {
                    repo: repo.clone(),
                    branch: None,
                    base: Some(base.into()),
                }],
                scope: None,
            };
            let plan = preview_assembly(&sb.state, &ws, &set.id, &act)?;
            assert_eq!(
                plan.worktrees[0].decision,
                format!("Starts again from {base}")
            );
            assemble(&sb.state, &ws, &set.id, &act, &plan, &cancel, &quiet)
        };
        assert!(again("nowhere").is_err());
        let moved = again("origin/main").unwrap();
        let member = &moved.members[0];
        assert_eq!(
            (member.stage, member.error.as_deref()),
            (Stage::Ready, None)
        );
        assert_eq!(member.base_sha, main);
        assert_eq!(
            member.base_ref(),
            ComparisonBase::Selected {
                reference: "origin/main".into(),
                sha: Ok(main.clone()),
            }
        );
        assert_eq!(
            Some(&*sb.git(&tree, &["branch", "--show-current"])),
            made.unnamed_branch()
        );
        assert!(!tree.join("other.txt").exists());

        fs::write(tree.join("f"), "changed\n").unwrap();
        let changed = again("someone-elses").unwrap_err().to_string();
        assert!(changed.contains("commit its changes"), "{changed}");
        let own = sb.commit(&tree, "f", "changed\n", "Work");
        let refused = again("someone-elses").unwrap_err().to_string();
        assert!(refused.contains("commits of its own"), "{refused}");
        assert_eq!(sb.git(&tree, &["rev-parse", "HEAD"]), own);
    }

    #[test]
    fn a_branch_named_feature_leaves_the_folder_out() {
        let sb = Sandbox::new();
        let repos = ["api", "web"].map(|name| sb.clone_pair(name));
        let paths = repos.each_ref().map(|r| r.display().to_string());
        let free = || free_branch(&sb.state, &paths, "feature/login").unwrap();
        sb.git(&repos[0], &["branch", "feature/x"]);
        assert_eq!(free(), "feature/login");
        sb.git(&repos[1], &["branch", "feature"]);
        assert_eq!(free(), "feature-login");
        sb.git(&repos[0], &["branch", "feature-login"]);
        assert_eq!(free(), "feature-login-2");
    }

    #[test]
    fn fetch_warnings_report_offline_starts_and_drop_after_clean_fetch() {
        let sb = Sandbox::new();
        let (api, web) = (sb.clone_pair("api"), sb.clone_pair("web"));
        let real_web = sb.git(&web, &["remote", "get-url", "origin"]);
        let gone = sb.path("gone.git").display().to_string();
        sb.git(&api, &["remote", "set-url", "origin", &gone]);
        sb.git(&web, &["remote", "set-url", "origin", &gone]);
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        for repo in [&api, &web] {
            let folder = repo.display().to_string();
            sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        }
        let repos = assembly_repositories(&sb.state, &ws).unwrap();
        let paths: Vec<_> = repos.into_iter().map(|r| r.path).collect();
        let (_, set) = new_mission(&sb.state, Some(&ws)).unwrap();
        let start = Beginning {
            repos: paths.clone(),
            branch: None,
            name: "Offline".into(),
            bases: BTreeMap::new(),
        };
        let blocked = web.join(".git/worktrees");
        fs::write(&blocked, "").unwrap();
        let begin =
            || begin_worktrees(&sb.state, &ws, &set.id, &start, &Cancel::default(), &|_| {});
        assert!(begin().is_err());

        fs::remove_file(&blocked).unwrap();
        sb.git(&web, &["remote", "set-url", "origin", &real_web]);
        let set = begin().unwrap();
        let notes = fetch_warnings(&sb.state, &set, &paths);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("api: could not fetch, started from main as of ")
                && notes[0].ends_with(')'),
            "{notes:?}"
        );
        assert!(fetch_warnings(&sb.state, &set, &[]).is_empty());
    }

    #[test]
    fn free_branch_avoids_any_remote_and_any_prefix_conflict() {
        let sb = Sandbox::new();
        let repos = ["api", "web"].map(|name| sb.clone_pair(name));
        let paths = repos.each_ref().map(|r| r.display().to_string());
        sb.git(&repos[1], &["branch", "fix"]);
        sb.git(&repos[0], &["branch", "topic/a"]);
        sb.git(
            &repos[1],
            &["update-ref", "refs/remotes/upstream/chore/login", "HEAD"],
        );
        for (ask, want) in [
            ("chore/login", "chore/login-2"),
            ("fix/login", "fix-login"),
            ("topic/a/b", "topic/a-b"),
            ("topic", "topic-2"),
        ] {
            assert_eq!(free_branch(&sb.state, &paths, ask).unwrap(), want, "{ask}");
        }
        sb.git(&repos[0], &["branch", "feature"]);
        assert_eq!(
            free_branch(&sb.state, &paths, "chore/other").unwrap(),
            "chore/other"
        );
    }
}
