use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;

use super::split_remote;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::arg;
use crate::git::runner::{Kind, Opts, out, run};
use crate::state::Cancel;
use crate::types::Branches;

use crate::git::compare::DEFAULT_BRANCHES as DEFAULT_NAMES;

const OWN_COMMIT_LIMIT: &str = "50";

type BranchRefs = Vec<(String, String)>;

fn check_cancel(cancel: Option<&Cancel>) -> Result<()> {
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

fn ref_exists(env: &Env, repo: &Path, r: &str, cancel: Option<&Cancel>) -> Result<bool> {
    let spec = format!("{r}^{{commit}}");
    match run(
        env,
        repo,
        &["rev-parse", "-q", "--verify", &spec],
        Kind::Read,
        Opts {
            cancel,
            ..Opts::default()
        },
    ) {
        Ok(o) => Ok(o.code == 0),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        Err(_) => Ok(false),
    }
}

fn remote_default(
    env: &Env,
    repo: &Path,
    remote: &str,
    cancel: Option<&Cancel>,
) -> Result<Option<(String, String)>> {
    let head = format!("refs/remotes/{remote}/HEAD");
    match run(
        env,
        repo,
        &["symbolic-ref", "-q", &head],
        Kind::Read,
        Opts {
            cancel,
            ..Opts::default()
        },
    ) {
        Ok(o) => {
            let target = o.text().trim().to_string();
            let prefix = format!("refs/remotes/{remote}/");
            if let Some(short) = target.strip_prefix(&prefix).map(str::to_owned)
                && ref_exists(env, repo, &target, cancel)?
            {
                return Ok(Some((target, short)));
            }
        }
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(_) => {}
    }
    for name in DEFAULT_NAMES {
        let full = format!("refs/remotes/{remote}/{name}");
        if ref_exists(env, repo, &full, cancel)? {
            return Ok(Some((full, name.to_string())));
        }
    }
    Ok(None)
}

fn default_bases(
    env: &Env,
    repo: &Path,
    remote: Option<&str>,
    cancel: Option<&Cancel>,
) -> Result<Vec<String>> {
    let mut resolved = match remote {
        Some(r) => remote_default(env, repo, r, cancel)?,
        None => None,
    };
    if resolved.is_none() && remote != Some("origin") {
        resolved = remote_default(env, repo, "origin", cancel)?;
    }
    if let Some((remote_ref, short)) = resolved {
        let mut bases = vec![remote_ref];
        let local = format!("refs/heads/{short}");
        if ref_exists(env, repo, &local, cancel)? {
            bases.push(local);
        }
        return Ok(bases);
    }
    for name in DEFAULT_NAMES {
        let r = format!("refs/heads/{name}");
        if ref_exists(env, repo, &r, cancel)? {
            return Ok(vec![r]);
        }
    }
    Ok(vec![])
}

fn own_subjects_against(
    env: &Env,
    repo: &Path,
    rev: &str,
    bases: &[String],
    cancel: Option<&Cancel>,
) -> Result<Vec<String>> {
    if bases.is_empty() {
        return Ok(vec![]);
    }
    check_cancel(cancel)?;
    let mut args = vec![
        "log",
        "--first-parent",
        "--no-merges",
        "-n",
        OWN_COMMIT_LIMIT,
        "--format=%s",
        arg(rev)?,
        "--not",
    ];
    args.extend(bases.iter().map(String::as_str));
    args.push("--");
    let o = run(
        env,
        repo,
        &args,
        Kind::Read,
        Opts {
            cancel,
            ..Opts::default()
        },
    )?;
    if o.code != 0 {
        return Ok(vec![]);
    }
    Ok(o.text()
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

/// Non-merge commit subjects unique to `rev` beyond its upstream's or repo's default branch.
pub fn own_commit_subjects(
    env: &Env,
    repo: &Path,
    rev: &str,
    upstream: Option<&str>,
) -> Result<Vec<String>> {
    let remote_text = match upstream {
        Some(_) => out(env, repo, &["remote"], Kind::Read).unwrap_or_default(),
        None => String::new(),
    };
    let remotes: Vec<&str> = remote_text.lines().collect();
    let remote = upstream.and_then(|u| split_remote(u, &remotes).map(|(r, _)| r));
    let bases = default_bases(env, repo, remote, None)?;
    own_subjects_against(env, repo, rev, &bases, None)
}

fn unmerged_refs(
    env: &Env,
    repo: &Path,
    bases: &[String],
    cancel: &Cancel,
) -> Result<HashSet<String>> {
    let mut iter = bases.iter();
    let Some(first) = iter.next() else {
        return Ok(HashSet::new());
    };
    let read = |base: &str| -> Result<HashSet<String>> {
        check_cancel(Some(cancel))?;
        let filter = format!("--no-merged={base}");
        let args = [
            "for-each-ref",
            &filter,
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
        ];
        match run(
            env,
            repo,
            &args,
            Kind::Read,
            Opts {
                cancel: Some(cancel),
                ..Opts::default()
            },
        ) {
            Ok(o) if o.code == 0 => Ok(o.text().lines().map(String::from).collect()),
            Ok(_) => Ok(HashSet::new()),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(_) => Ok(HashSet::new()),
        }
    };
    let mut set = read(first)?;
    for base in iter {
        let next = read(base)?;
        set.retain(|r| next.contains(r));
        if set.is_empty() {
            break;
        }
    }
    Ok(set)
}

/// Non-merge commit subjects unique to each branch not matched by `skip`, keyed by `local:<name>`
/// or `remote:<remote>/<name>`.
pub fn own_commit_subjects_for_branches(
    env: &Env,
    repo: &Path,
    branches: &Branches,
    skip: impl Fn(&str) -> bool,
    cancel: &Cancel,
) -> Result<HashMap<String, Vec<String>>> {
    check_cancel(Some(cancel))?;
    let remote_text = match run(
        env,
        repo,
        &["remote"],
        Kind::Read,
        Opts {
            cancel: Some(cancel),
            ..Opts::default()
        },
    ) {
        Ok(o) if o.code == 0 => o.text(),
        Ok(_) => String::new(),
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(_) => String::new(),
    };
    let remotes: Vec<&str> = remote_text.lines().collect();
    let mut bases_by_remote: HashMap<Option<String>, Vec<String>> = HashMap::new();
    let mut groups: HashMap<Vec<String>, BranchRefs> = HashMap::new();

    let mut pending: Vec<(String, String, Option<&str>)> = Vec::new();
    for l in &branches.local {
        if skip(&l.name) {
            continue;
        }
        let remote = l
            .upstream
            .as_deref()
            .and_then(|u| split_remote(u, &remotes).map(|(r, _)| r));
        pending.push((
            format!("local:{}", l.name),
            format!("refs/heads/{}", l.name),
            remote,
        ));
    }
    for r in &branches.remote {
        let full = format!("{}/{}", r.remote, r.name);
        if skip(&full) {
            continue;
        }
        pending.push((
            format!("remote:{full}"),
            format!("refs/remotes/{full}"),
            Some(r.remote.as_str()),
        ));
    }
    for (id, full_ref, remote) in pending {
        check_cancel(Some(cancel))?;
        let key = remote.map(String::from);
        let bases = if let Some(b) = bases_by_remote.get(&key) {
            b.clone()
        } else {
            let b = default_bases(env, repo, remote, Some(cancel))?;
            bases_by_remote.insert(key, b.clone());
            b
        };
        if !bases.is_empty() {
            groups.entry(bases).or_default().push((id, full_ref));
        }
    }

    let mut out_map = HashMap::new();
    for (bases, items) in groups {
        check_cancel(Some(cancel))?;
        let unmerged = unmerged_refs(env, repo, &bases, cancel)?;
        for (id, full_ref) in items {
            check_cancel(Some(cancel))?;
            if !unmerged.contains(&full_ref) {
                continue;
            }
            let subjects = own_subjects_against(env, repo, &full_ref, &bases, Some(cancel))?;
            if !subjects.is_empty() {
                out_map.insert(id, subjects);
            }
        }
    }
    Ok(out_map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::branches::list;
    use crate::git::testutil::Sandbox;

    #[test]
    fn own_commit_subjects_ignores_base_and_merge_commits_and_keeps_own() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let env = sb.state.env();

        // Make `dev` the default branch on origin with a merge commit naming DHP-3671 at its tip.
        sb.git(&work, &["switch", "-qc", "dev"]);
        sb.git(&work, &["push", "-qu", "origin", "dev"]);
        sb.git(
            &work,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/dev",
            ],
        );
        sb.git(&work, &["switch", "-qc", "feat/DHP-3671"]);
        sb.commit(&work, "a", "1\n", "DHP-3671 feature work");
        sb.git(&work, &["switch", "-q", "dev"]);
        sb.git(
            &work,
            &[
                "merge",
                "--no-ff",
                "-q",
                "feat/DHP-3671",
                "-m",
                "Merge branch 'feat/DHP-3671' into 'dev'",
            ],
        );
        sb.git(&work, &["branch", "-D", "feat/DHP-3671"]);
        sb.git(&work, &["push", "-q", "origin", "dev"]);

        // Branch cut from dev with no own commits gets nothing.
        sb.git(&work, &["branch", "feat/spec-rewrite", "dev"]);
        assert!(
            own_commit_subjects(&env, &work, "refs/heads/feat/spec-rewrite", None)
                .unwrap()
                .is_empty()
        );
        assert!(
            own_commit_subjects(&env, &work, "refs/heads/dev", None)
                .unwrap()
                .is_empty()
        );

        // Branch with its own commit keeps it even after merging dev into the branch.
        sb.git(&work, &["switch", "-qc", "feat/own-work", "dev"]);
        sb.commit(&work, "own", "1\n", "DHP-100 own commit");
        // Remote-only branch with its own commit beyond origin/dev.
        sb.git(&work, &["switch", "-qc", "feat/remote-own", "dev"]);
        sb.commit(&work, "rem", "1\n", "DHP-300 remote own commit");
        sb.git(&work, &["push", "-q", "origin", "feat/remote-own"]);
        sb.git(&work, &["switch", "-q", "dev"]);
        sb.git(&work, &["branch", "-D", "feat/remote-own"]);

        sb.commit(&work, "base", "1\n", "DHP-999 direct on dev");
        sb.git(&work, &["branch", "feat/from-local-dev", "dev"]);
        sb.git(&work, &["switch", "-q", "feat/own-work"]);
        sb.git(
            &work,
            &[
                "merge",
                "--no-ff",
                "-q",
                "dev",
                "-m",
                "Merge dev into feat/own-work",
            ],
        );
        assert_eq!(
            own_commit_subjects(&env, &work, "refs/heads/feat/own-work", None).unwrap(),
            vec!["DHP-100 own commit"]
        );
        // Branch cut from local dev ahead of origin/dev also has no own commits.
        assert!(
            own_commit_subjects(&env, &work, "refs/heads/feat/from-local-dev", None)
                .unwrap()
                .is_empty()
        );

        // Branch whose only commit beyond dev is a merge of another branch gets nothing.
        sb.git(&work, &["switch", "-qc", "feat/only-merge", "dev"]);
        sb.git(
            &work,
            &[
                "merge",
                "--no-ff",
                "-q",
                "feat/own-work",
                "-m",
                "Merge branch 'feat/own-work' into feat/only-merge",
            ],
        );
        assert!(
            own_commit_subjects(&env, &work, "refs/heads/feat/only-merge", None)
                .unwrap()
                .is_empty()
        );

        let listed = list(&sb.state, &work).unwrap();
        let cancel = Cancel::default();
        let map =
            own_commit_subjects_for_branches(&env, &work, &listed, |_| false, &cancel).unwrap();
        assert_eq!(
            map.get("local:feat/own-work"),
            Some(&vec!["DHP-100 own commit".to_string()])
        );
        assert_eq!(
            map.get("remote:origin/feat/remote-own"),
            Some(&vec!["DHP-300 remote own commit".to_string()])
        );
        assert!(!map.contains_key("local:feat/spec-rewrite"));
        assert!(!map.contains_key("local:feat/from-local-dev"));
        assert!(!map.contains_key("local:feat/only-merge"));
        assert!(!map.contains_key("local:dev"));
        assert!(!map.contains_key("remote:origin/dev"));

        // Branches matched by `skip` are omitted without running git log.
        let skipped = own_commit_subjects_for_branches(
            &env,
            &work,
            &listed,
            |name| name.contains("own-work") || name.contains("remote-own"),
            &cancel,
        )
        .unwrap();
        assert!(!skipped.contains_key("local:feat/own-work"));
        assert!(!skipped.contains_key("remote:origin/feat/remote-own"));

        // Cancellation aborts immediately.
        let cancelled = Cancel::default();
        cancelled.store(true, Ordering::SeqCst);
        assert!(matches!(
            own_commit_subjects_for_branches(&env, &work, &listed, |_| false, &cancelled),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn own_commit_subjects_uses_upstream_default_and_handles_no_default() {
        let sb = Sandbox::new();
        let env = sb.state.env();

        // Repo with no default branch name and no remote returns empty.
        let custom = sb.path("custom");
        std::fs::create_dir_all(&custom).unwrap();
        sb.git(&custom, &["init", "-q", "-b", "trunk"]);
        sb.commit(&custom, "a", "1\n", "DHP-1 on trunk");
        sb.git(&custom, &["switch", "-qc", "feat/x"]);
        assert!(
            own_commit_subjects(&env, &custom, "HEAD", None)
                .unwrap()
                .is_empty()
        );

        // Second remote's default branch is used when the branch's upstream is on that remote.
        let work = sb.clone_pair("work");
        let up_bare = sb.path("upstream.git");
        sb.git(
            sb.dir.path(),
            &[
                "clone",
                "-q",
                "--bare",
                work.to_str().unwrap(),
                up_bare.to_str().unwrap(),
            ],
        );
        sb.git(
            &work,
            &["remote", "add", "upstream", up_bare.to_str().unwrap()],
        );
        sb.git(&work, &["switch", "-qc", "trunk"]);
        sb.commit(&work, "t", "1\n", "DHP-200 on upstream trunk");
        sb.git(&work, &["push", "-qu", "upstream", "trunk"]);
        sb.git(
            &work,
            &[
                "symbolic-ref",
                "refs/remotes/upstream/HEAD",
                "refs/remotes/upstream/trunk",
            ],
        );
        sb.git(
            &work,
            &["switch", "-qc", "feat/up", "--track", "upstream/trunk"],
        );
        assert!(
            own_commit_subjects(&env, &work, "HEAD", Some("upstream/trunk"))
                .unwrap()
                .is_empty()
        );
        sb.commit(&work, "u", "1\n", "DHP-201 own on upstream");
        assert_eq!(
            own_commit_subjects(&env, &work, "HEAD", Some("upstream/trunk")).unwrap(),
            vec!["DHP-201 own on upstream"]
        );
    }
}
