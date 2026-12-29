//! What a checkout is compared with, and the commit where they part.

use std::path::Path;

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::arg;
use crate::git::branches::split_remote;
use crate::git::runner::{Kind, Opts, out, run};
use crate::said::Refusal;
use crate::types::CompareBase;

pub const DEFAULT_BRANCHES: [&str; 3] = ["dev", "main", "master"];

pub(crate) fn default_base(env: &Env, repo: &Path) -> Result<String> {
    const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";
    let candidates: Vec<String> = DEFAULT_BRANCHES
        .into_iter()
        .map(|b| format!("refs/remotes/origin/{b}"))
        .chain(
            DEFAULT_BRANCHES
                .into_iter()
                .map(|b| format!("refs/heads/{b}")),
        )
        .collect();
    let mut args = vec![
        "for-each-ref",
        "--format=%(refname) %(objectname) %(symref)",
        ORIGIN_HEAD,
    ];
    args.extend(candidates.iter().map(String::as_str));
    let text = out(env, repo, &args, Kind::Read)?;
    let mut found = Vec::new();
    for line in text.lines() {
        let mut parts = line.split(' ');
        let (Some(name), Some(oid)) = (parts.next(), parts.next()) else {
            continue;
        };
        let symref = parts.next().unwrap_or("");
        if oid.is_empty() {
            continue;
        }
        if name == ORIGIN_HEAD && !symref.is_empty() {
            return Ok(symref.to_owned());
        }
        found.push(name);
    }
    candidates
        .into_iter()
        .find(|c| found.contains(&c.as_str()))
        .ok_or_else(|| Error::Other("no default branch found; type one to compare with".into()))
}

/// The name of the default branch, without its server.
pub(crate) fn default_branch(env: &Env, repo: &Path) -> Result<String> {
    let full = default_base(env, repo)?;
    Ok(branch_in(env, repo, &full).unwrap_or(full))
}

fn branch_in(env: &Env, repo: &Path, full: &str) -> Option<String> {
    if let Some(here) = full.strip_prefix("refs/heads/") {
        return Some(here.into());
    }
    let there = full.strip_prefix("refs/remotes/")?;
    let remotes = out(env, repo, &["remote"], Kind::Read).ok()?;
    let remotes: Vec<_> = remotes.lines().collect();
    let named = split_remote(there, &remotes).or_else(|| there.split_once('/'));
    Some(named?.1.into())
}

/// The branch that `reference` names here or on a server, without the server; none for a tag or a commit.
pub(crate) fn branch_of(env: &Env, repo: &Path, reference: &str) -> Result<Option<String>> {
    let resolve = |name: &str| {
        let full = ["rev-parse", "--symbolic-full-name", "--verify"];
        let args = [&full[..], &["--end-of-options", name]].concat();
        out(env, repo, &args, Kind::Read)
    };
    let full = resolve(&format!("refs/remotes/{reference}"))
        .or_else(|_| resolve(&format!("refs/heads/{reference}")))
        .or_else(|_| resolve(reference))?;
    Ok(branch_in(env, repo, full.trim()))
}

/// `base`, or the remote's default branch, with its merge base against HEAD.
pub fn with_base(env: &Env, repo: &Path, base: Option<&str>) -> Result<CompareBase> {
    let reference = match base {
        Some(b) => arg(b)?.to_string(),
        None => default_base(env, repo)?,
    };
    let name = base.unwrap_or_else(|| {
        reference
            .strip_prefix("refs/remotes/")
            .or_else(|| reference.strip_prefix("refs/heads/"))
            .unwrap_or(&reference)
    });
    with(env, repo, name, &[&reference])
}

/// The refs to watch for `target`, as far as its name alone tells: on the server and here.
pub(crate) fn target_refs(target: &str) -> [String; 2] {
    let here = target.strip_prefix("origin/").unwrap_or(target);
    [
        format!("refs/remotes/{target}"),
        format!("refs/heads/{here}"),
    ]
}

/// What `target`, on the server or here, does not have of the work that began at `began`.
pub fn with_target(env: &Env, repo: &Path, target: &str, began: &str) -> Result<CompareBase> {
    let there = format!("refs/remotes/{target}");
    let mut args = vec!["for-each-ref", "--format=%(refname)", &there];
    // An old mission may go to `HEAD`, which in its worktree is the work itself.
    let here = (target != "HEAD").then(|| branch_of(env, repo, target).ok()?);
    let here = here.flatten().map(|branch| format!("refs/heads/{branch}"));
    args.extend(here.as_deref());
    let found = out(env, repo, &args, Kind::Read)?;
    // They come by name; the server's leads.
    let bases: Vec<_> = found.lines().rev().chain([arg(began)?]).collect();
    with(env, repo, target, &bases)
}

fn merge_base(env: &Env, repo: &Path, name: &str, bases: &[&str]) -> Result<String> {
    let args = [&["merge-base", "HEAD"], bases].concat();
    let found = run(env, repo, &args, Kind::Read, Opts::default())?;
    if found.code == 1 {
        let words = format!("{name} has no commit in common with the work");
        return Err(Error::Other(words));
    }
    if found.stderr.contains("Not a valid") {
        return Err(Error::Refused(Refusal::BadName(found.stderr)));
    }
    Ok(found.ok()?.text().trim().to_string())
}

/// Checks whether `base` resolves and shares a commit with HEAD.
pub fn check_base(env: &Env, repo: &Path, base: &str) -> Result<()> {
    let reference = arg(base)?;
    merge_base(env, repo, base, &[reference]).map(drop)
}

/// HEAD against the nearest commit it shares with any of `bases`; the counts are by the first.
fn with(env: &Env, repo: &Path, name: &str, bases: &[&str]) -> Result<CompareBase> {
    let merge_base = merge_base(env, repo, name, bases)?;
    let range = format!("{}...HEAD", bases[0]);
    let counts = out(
        env,
        repo,
        &["rev-list", "--left-right", "--count", &range],
        Kind::Read,
    )?;
    let mut n = counts.split_whitespace().map(|n| n.parse().unwrap_or(0));
    let (behind, ahead) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
    Ok(CompareBase {
        base: name.to_owned(),
        merge_base,
        ahead,
        behind,
    })
}

/// How many commits the branch `target`, on its server or here, has that `checkout` does not.
/// `reference` is what the work began from, which names the server.
#[cfg(test)]
fn behind(env: &Env, checkout: &Path, reference: &str, target: &str) -> Result<u32> {
    Ok(behind_with_refs(env, checkout, reference, target)?.0)
}

/// Like `behind`, also returning the resolved SHAs of `refs/heads/{target}` and `refs/remotes/{reference}`.
pub(crate) fn behind_with_refs(
    env: &Env,
    checkout: &Path,
    reference: &str,
    target: &str,
) -> Result<(u32, Option<String>, Option<String>)> {
    let read = |args: &[&str]| out(env, checkout, args, Kind::Read);
    let places = [
        format!("refs/remotes/{reference}"),
        format!("refs/remotes/origin/{target}"),
        format!("refs/heads/{target}"),
    ];
    let [there, origin, here] = places.each_ref().map(String::as_str);
    let found = read(&[
        "for-each-ref",
        "--format=%(refname) %(objectname)",
        there,
        origin,
        here,
    ])?;
    let mut refs = vec![];
    let (mut target_head, mut server_head) = (None, None);
    for line in found.lines() {
        let Some((name, sha)) = line.split_once(' ') else {
            continue;
        };
        if !places.iter().any(|place| place == name) {
            continue;
        }
        if !sha.is_empty() {
            if name == here {
                target_head = Some(sha.to_owned());
            } else if name == there {
                server_head = Some(sha.to_owned());
            }
        }
        refs.push(name);
    }
    let on_server = refs.iter().any(|name| *name != here);
    if !on_server
        && !read(&["remote"])?.is_empty()
        && read(&["for-each-ref", "--count=1", "refs/remotes"])?.is_empty()
    {
        return Err(Error::Other(format!("{target} was never fetched")));
    }
    if refs.is_empty() {
        return Err(Error::Other(format!("there is no {target} any more")));
    }
    let args = [&["rev-list", "--count"], &refs[..], &["--not", "HEAD"]].concat();
    let count = read(&args)?;
    let count = count.trim().parse().map_err(|_| Error::Other(count))?;
    Ok((count, target_head, server_head))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::diff::list_changes;
    use crate::git::testutil::Sandbox;
    use crate::types::Side;

    #[test]
    fn work_is_what_neither_the_server_nor_the_local_target_has() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let began = sb.git(&repo, &["rev-parse", "HEAD"]);
        sb.git(&repo, &["checkout", "-qb", "topic"]);
        let mine = sb.commit(&repo, "mine", "one", "mine");
        let left = |target: &str| {
            let base = with_target(&sb.state.env(), &repo, target, &began).unwrap();
            assert_eq!(base.base, target);
            (base.merge_base, base.ahead)
        };
        assert_eq!(left("origin/main"), (began.clone(), 1));
        assert_eq!(left("gone"), (began.clone(), 1));
        sb.git(&repo, &["branch", "-f", "main", &mine]);
        assert_eq!(left("origin/main"), (mine.clone(), 1));
        assert_eq!(left("main"), (mine.clone(), 0));
        sb.git(&repo, &["push", "-q", "origin", "main"]);
        assert_eq!(left("origin/main"), (mine, 0));
    }

    #[test]
    fn work_in_the_local_target_is_counted_however_the_target_is_named() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let began = sb.git(&repo, &["rev-parse", "HEAD"]);
        sb.git(&repo, &["remote", "rename", "origin", "team/up"]);
        sb.git(&repo, &["remote", "set-head", "team/up", "main"]);
        sb.git(&repo, &["checkout", "-qb", "topic"]);
        sb.commit(&repo, "mine", "one", "mine");
        let left = |target: &str| {
            let base = with_target(&sb.state.env(), &repo, target, &began).unwrap();
            base.merge_base
        };
        let targets = ["team/up/HEAD", "team/up/main", "main"];
        assert_eq!(targets.map(left), [&began; 3].map(String::clone));
        let mine = sb.git(&repo, &["rev-parse", "HEAD"]);
        sb.git(&repo, &["branch", "-f", "main", "topic"]);
        assert_eq!(targets.map(left), [&mine; 3].map(String::clone));
        assert_eq!(left("HEAD"), began, "that names no target");
    }

    #[test]
    fn a_default_branch_gone_from_the_server_is_not_compared_with() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let head = "refs/remotes/origin/HEAD";
        sb.git(&repo, &["symbolic-ref", head, "refs/remotes/origin/old"]);
        let trace = sb.path("git.trace");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("GIT_TRACE".into(), trace.display().to_string()));
        let got = default_base(&sb.state.env(), &repo).unwrap();
        assert_eq!(got, "refs/remotes/origin/main");
        let ran = std::fs::read_to_string(&trace).unwrap_or_default();
        let count = ran.lines().filter(|l| l.contains("built-in: git ")).count();
        assert_eq!(count, 1, "{ran}");
        let base = with_base(&sb.state.env(), &repo, None).unwrap();
        assert_eq!(base.base, "origin/main");
    }

    #[test]
    fn a_branch_is_behind_what_its_target_has_now_or_it_is_said_why_that_is_not_known() {
        let sb = Sandbox::new();
        let (repo, other) = (sb.clone_pair("api"), sb.clone_pair("other"));
        sb.git(&repo, &["checkout", "-qb", "topic"]);
        let late = |reference: &str| {
            behind(&sb.state.env(), &repo, reference, "main").map_err(|e| e.to_string())
        };
        assert_eq!(late("origin/HEAD"), Ok(0));
        for n in ["one", "two"] {
            sb.commit(&other, n, n, n);
        }
        sb.git(&other, &["push", "-q", "origin", "main"]);
        assert_eq!(late("origin/main"), Ok(0), "not fetched yet");
        sb.git(&repo, &["fetch", "-q"]);
        assert_eq!(late("origin/main"), Ok(2));
        let tree = sb.git(&repo, &["rev-parse", "main^{tree}"]);
        let local = sb.git(&repo, &["commit-tree", "-p", "main", "-m", "mine", &tree]);
        sb.git(&repo, &["branch", "-f", "main", &local]);
        assert_eq!(late("main"), Ok(3), "one more is only in the local main");

        for name in ["HEAD", "main"] {
            let name = format!("refs/remotes/origin/{name}");
            sb.git(&repo, &["update-ref", "--no-deref", "-d", &name]);
        }
        assert_eq!(late("main"), Err("main was never fetched".into()));
        sb.git(&repo, &["remote", "remove", "origin"]);
        assert_eq!(late("main"), Ok(1), "without a server the local one is it");
        sb.git(&repo, &["branch", "-D", "main"]);
        assert_eq!(late("main"), Err("there is no main any more".into()));
    }

    #[test]
    fn compare_base_finds_the_default_branch_and_lists_only_this_branchs_changes() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.git(&work, &["switch", "-qc", "feature"]);
        sb.commit(&work, "a", "1\n", "a");
        sb.commit(&work, "b", "1\n", "b");
        sb.commit(&other, "on-main", "1\n", "main moves on");
        sb.git(&other, &["push", "-q", "origin", "main"]);
        sb.git(&work, &["fetch", "-q"]);
        std::fs::write(work.join("a"), "2\n").unwrap();

        let env = sb.state.env();
        sb.git(&work, &["branch", "origin/dev"]);
        sb.git(&work, &["tag", "origin/main"]);
        sb.git(
            &work,
            &[
                "update-ref",
                "refs/remotes/origin/release",
                "refs/heads/main",
            ],
        );
        sb.git(
            &work,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/release",
            ],
        );
        let c = with_base(&env, &work, None).unwrap();
        assert_eq!(
            (c.base.as_str(), c.ahead, c.behind),
            ("origin/release", 2, 0)
        );
        let rev = Side::Rev { rev: c.merge_base };
        let mut paths: Vec<String> = list_changes(&env, &work, &rev, &Side::Worktree)
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect();
        paths.sort();
        assert_eq!(paths, ["a", "b"]);
        sb.git(
            &work,
            &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
        );
        let c = with_base(&env, &work, None).unwrap();
        assert_eq!((c.base.as_str(), c.ahead, c.behind), ("origin/main", 2, 1));
        assert!(with_base(&env, &work, Some("-x")).is_err());
        assert!(with_base(&env, &work, Some("nope")).is_err());
    }

    #[test]
    fn check_base_runs_only_merge_base_and_reports_invalid_or_unrelated_refs() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.git(&work, &["tag", "v1"]);
        sb.git(&work, &["switch", "-qc", "feature"]);
        sb.commit(&work, "a", "1\n", "a");
        let tree = sb.git(&work, &["rev-parse", "HEAD^{tree}"]);
        let alone = sb.git(&work, &["commit-tree", &tree, "-m", "Alone"]);
        sb.git(&work, &["tag", "alone", &alone]);

        let trace = sb.path("git.trace");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("GIT_TRACE".into(), trace.display().to_string()));
        let env = sb.state.env();

        check_base(&env, &work, "v1").unwrap();
        let ran: Vec<String> = std::fs::read_to_string(&trace)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
            .collect();
        assert_eq!(ran, ["git merge-base HEAD v1"]);

        assert!(matches!(
            check_base(&env, &work, "-x"),
            Err(Error::Refused(Refusal::BadName(_)))
        ));
        assert!(matches!(
            check_base(&env, &work, "nowhere"),
            Err(Error::Refused(Refusal::BadName(_)))
        ));
        let err = check_base(&env, &work, "alone").unwrap_err().to_string();
        assert!(
            err.contains("alone has no commit in common with the work"),
            "{err}"
        );
    }
}
