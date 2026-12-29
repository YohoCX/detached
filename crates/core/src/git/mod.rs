pub mod branches;
pub mod checkout;
pub mod clone;
pub mod compare;
#[cfg(test)]
mod cred_tests;
pub mod diff;
pub mod discovery;
pub mod files;
pub mod graph;
pub mod log;
pub mod merge_tree;
pub mod patch;
pub mod pull;
pub mod remotes;
pub mod runner;
pub mod snapshot;
pub mod status;
mod story;
#[cfg(any(test, feature = "testutil"))]
pub mod testutil;
pub mod worktree;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::said::Refusal;
use crate::state::{AppState, RepoLocks};

pub const ALLOW_PROTOCOL: &str = "GIT_ALLOW_PROTOCOL";

/// Rejects a leading `-`, which git would read as an option (`git branch -D`).
pub fn arg(s: &str) -> Result<&str> {
    if s.is_empty() || s.starts_with('-') {
        return Err(Error::Refused(Refusal::BadName(format!(
            "invalid name: {s:?}"
        ))));
    }
    Ok(s)
}

/// Runs `f` if `repo` exists as a directory, returning `Ok(None)` when it vanishes before or during `f`.
pub fn if_present<T>(repo: &Path, f: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    if !repo.is_dir() {
        return Ok(None);
    }
    match f() {
        Ok(value) => Ok(Some(value)),
        Err(_) if !repo.is_dir() => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn locked<T>(state: &AppState, repo: &Path, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let lock = state.locks.get(repo);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

pub(crate) fn locked_pair<T>(
    state: &AppState,
    a: &Path,
    b: &Path,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let ka = crate::os::canonical(a).unwrap_or_else(|_| a.to_path_buf());
    let kb = crate::os::canonical(b).unwrap_or_else(|_| b.to_path_buf());
    if ka == kb {
        return locked(state, a, f);
    }
    let (first, second) = if ka < kb { (&ka, &kb) } else { (&kb, &ka) };
    let first = state.locks.get(first);
    let second = state.locks.get(second);
    let _g1 = first.lock().unwrap_or_else(|e| e.into_inner());
    let _g2 =
        (!Arc::ptr_eq(&first, &second)).then(|| second.lock().unwrap_or_else(|e| e.into_inner()));
    f()
}

pub(crate) fn common_lock(locks: &RepoLocks, env: &Env, repo: &Path) -> Result<Arc<Mutex<()>>> {
    let dir = git_common_dir(env, repo)?;
    let dir = crate::os::canonical(&dir)?;
    Ok(locks.get(&dir))
}

/// Serializes worktree metadata writes on the shared common git dir after the checkout lock.
pub(crate) fn locked_common<T>(
    state: &AppState,
    repo: &Path,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let checkout = state.locks.get(repo);
    let _checkout = checkout.lock().unwrap_or_else(|e| e.into_inner());
    let common = common_lock(&state.locks, &state.env(), repo)?;
    let _common = (!Arc::ptr_eq(&checkout, &common))
        .then(|| common.lock().unwrap_or_else(|e| e.into_inner()));
    f()
}

fn overrides_git_dir(env: &Env) -> bool {
    env.vars
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("GIT_DIR") || k.eq_ignore_ascii_case("GIT_COMMON_DIR"))
}

/// The nearest folder of `path` that exists.
pub(crate) fn existing_dir(path: &Path) -> Option<PathBuf> {
    let dir = path.ancestors().find(|dir| dir.is_dir())?;
    crate::os::canonical(dir).ok()
}

/// The checkout that `path` is in, also inside its `.git`; the path itself may not exist.
pub(crate) fn checkout_of(path: &Path) -> Option<PathBuf> {
    let dir = existing_dir(path)?;
    let root = dir.ancestors().find(|dir| dir.join(".git").exists())?;
    Some(root.to_owned())
}

fn resolve_git_dir(env: &Env, repo: &Path) -> Option<PathBuf> {
    if overrides_git_dir(env) || !repo.is_absolute() {
        return None;
    }
    let dot = repo.join(".git");
    let git = if dot.is_dir() {
        dot
    } else if dot.is_file() {
        let text = std::fs::read_to_string(&dot).ok()?;
        let target = text.strip_prefix("gitdir:")?.trim();
        repo.join(target)
    } else {
        return None;
    };
    git.join("HEAD")
        .is_file()
        .then(|| crate::os::canonical(&git).ok())
        .flatten()
}

/// Copies the index of a repository. `fs::copy` makes a clone on macOS, and the system tells that
/// as a change of the index: whoever watches it would read, copy and be told again without end.
/// The time stays: git reads again only the files that are not older than their index.
pub(crate) fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    let time = std::fs::metadata(from)?.modified()?;
    std::fs::write(to, std::fs::read(from)?)?;
    let copy = std::fs::File::options().write(true).open(to)?;
    copy.set_modified(time)
}

/// Absolute git directory of `repo`, reading `.git` directly when possible.
pub fn git_dir(env: &Env, repo: &Path) -> Result<PathBuf> {
    if let Some(git) = resolve_git_dir(env, repo) {
        return Ok(git);
    }
    Ok(PathBuf::from(
        runner::out(
            env,
            repo,
            &["rev-parse", "--absolute-git-dir"],
            runner::Kind::Read,
        )?
        .trim(),
    ))
}

/// Absolute common git directory of `repo`, reading `.git` and `commondir` directly when possible.
pub fn git_common_dir(env: &Env, repo: &Path) -> Result<PathBuf> {
    if let Some(git) = resolve_git_dir(env, repo) {
        let common = match std::fs::read_to_string(git.join("commondir")) {
            Ok(text) => crate::os::canonical(&git.join(text.trim())).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(git),
            Err(_) => None,
        };
        if let Some(common) = common.filter(|p| p.is_dir()) {
            return Ok(common);
        }
    }
    Ok(PathBuf::from(
        runner::out(
            env,
            repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            runner::Kind::Read,
        )?
        .trim(),
    ))
}

/// `root`, its main checkout, and every existing linked worktree sharing its git common dir.
pub(crate) fn checkouts(env: &Env, root: &Path) -> Vec<PathBuf> {
    let mut roots = vec![root.to_path_buf()];
    let mut seen = std::collections::HashSet::from([crate::os::real(root)]);
    let Ok(common) = git_common_dir(env, root) else {
        return roots;
    };
    let mut extra = vec![];
    let mut add = |p: PathBuf| {
        if p.join(".git").exists() && seen.insert(crate::os::real(&p)) {
            extra.push(p);
        }
    };
    if common.ends_with(".git")
        && let Some(main) = common.parent()
    {
        add(main.to_path_buf());
    }
    for entry in std::fs::read_dir(common.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if let Some(wt) = std::fs::read_to_string(entry.path().join("gitdir"))
            .ok()
            .and_then(|t| match t.trim() {
                "" => None,
                t => entry.path().join(t).parent().map(crate::os::lexical),
            })
        {
            add(wt);
        }
    }
    extra.sort();
    roots.extend(extra);
    roots
}

/// What Git said besides the counters it draws for `--progress`.
fn without_counters(stderr: &str) -> String {
    const COUNTERS: [&str; 8] = [
        "Enumerating objects:",
        "Counting objects:",
        "Compressing objects:",
        "Writing objects:",
        "Receiving objects:",
        "Resolving deltas:",
        "Delta compression using",
        "Total ",
    ];
    let counts = |line: &str| {
        let line = line.strip_prefix("remote: ").unwrap_or(line);
        COUNTERS.iter().any(|counter| line.starts_with(counter))
    };
    let lines = stderr.split_inclusive(['\r', '\n']);
    lines.filter(|line| !counts(line)).collect()
}

fn is_abs_path(part: &str) -> bool {
    part.starts_with(['/', '\\'])
        || matches!(part.as_bytes(), [b, b':', b'/' | b'\\', ..] if b.is_ascii_alphabetic())
}

fn is_target(s: &str) -> bool {
    is_abs_path(s)
        || s.split_once("://")
            .is_some_and(|(p, _)| !p.is_empty() && !p.contains(char::is_whitespace))
}

fn is_remote_header(line: &str) -> bool {
    line.strip_prefix("To ")
        .or_else(|| line.strip_prefix("From "))
        .is_some_and(|r| is_target(r) || (!r.contains(' ') && r.contains([':', '/', '\\'])))
}

fn has_path_or_url(line: &str) -> bool {
    line.contains("://")
        || line
            .split(|c: char| c.is_whitespace() || "'\"(`[=<".contains(c))
            .any(is_abs_path)
}

fn shorten_target(s: &str) -> &str {
    fn tail(p: &str) -> Option<&str> {
        p.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .filter(|p| !p.is_empty())
    }
    if let Some((_, after)) = s.split_once("://") {
        let base = after.split(['?', '#']).next().unwrap_or("");
        let (authority, path) = base.split_once('/').unwrap_or((base, ""));
        let host = authority.rsplit('@').next().unwrap_or(authority);
        return tail(path).unwrap_or(host);
    }
    tail(s).unwrap_or(s)
}

fn shorten_token(token: &str) -> String {
    let rest = token.trim_start_matches(['\'', '"', '(', '`', '[', '=', '<']);
    let core = rest.trim_end_matches(['\'', '"', '`', ')', ']', ',', '.', ':', ';']);
    let lead = &token[..token.len() - rest.len()];
    let trail = &rest[core.len()..];
    if is_target(core) {
        format!("{lead}{}{trail}", shorten_target(core))
    } else if let Some((k, v)) = core.split_once('=')
        && is_target(v)
    {
        format!("{lead}{k}={}{trail}", shorten_target(v))
    } else {
        token.to_owned()
    }
}

fn push_tokens(out: &mut String, mut part: &str) {
    while !part.is_empty() {
        let ws = part.starts_with(char::is_whitespace);
        let at = if ws {
            part.find(|c: char| !c.is_whitespace())
        } else {
            part.find(char::is_whitespace)
        };
        let (head, rest) = part.split_at(at.unwrap_or(part.len()));
        if ws {
            out.push_str(head);
        } else {
            out.push_str(&shorten_token(head));
        }
        part = rest;
    }
}

/// Replaces absolute paths and URLs with their final segment without leaking secrets.
fn shorten_line(line: &str) -> String {
    let quote = |s: &str| {
        s.char_indices().find(|&(i, c)| {
            let prev = s[..i].chars().next_back();
            matches!(c, '\'' | '"') && !prev.is_some_and(char::is_alphanumeric)
        })
    };
    let (mut out, mut rest) = (String::with_capacity(line.len()), line);
    while let Some((start, q)) = quote(rest) {
        let after = &rest[start + 1..];
        let Some(end) = after.find(q) else {
            break;
        };
        push_tokens(&mut out, &rest[..start]);
        out.push(q);
        let inside = &after[..end];
        if is_target(inside) {
            out.push_str(shorten_target(inside));
        } else {
            push_tokens(&mut out, inside);
        }
        out.push(q);
        rest = &after[end + 1..];
    }
    push_tokens(&mut out, rest);
    out
}

pub fn error_summary(stderr: &str) -> String {
    let mut fallback = None;
    for line in stderr.lines().map(str::trim) {
        let line = ["fatal: ", "error: "]
            .into_iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .unwrap_or(line);
        let lower = line.to_ascii_lowercase();
        if lower.contains("authentication failed") {
            return "authentication failed".into();
        }
        if lower.starts_with("not a git repository") {
            return "not a git repository".into();
        }
        if lower.contains("does not appear to be a git repository")
            || lower.contains("could not read from remote repository")
            || lower.starts_with("unable to access ")
            || lower.contains("could not resolve host")
            || (lower.starts_with("repository ") && lower.ends_with(" not found"))
        {
            return "the remote is unreachable".into();
        }
        if line.is_empty() {
            if fallback.is_some() {
                break;
            }
            continue;
        }
        if line.starts_with("hint:") || line.starts_with("remote:") || is_remote_header(line) {
            continue;
        }
        if !has_path_or_url(line) {
            return line.chars().take(160).collect();
        }
        if fallback.is_none() {
            fallback = Some(shorten_line(line).chars().take(160).collect());
        }
    }
    fallback.unwrap_or_else(|| "Git gave no reason".into())
}

#[cfg(test)]
mod tests {
    use super::error_summary;
    use super::runner::{Kind, Opts, run};

    #[test]
    fn a_refused_push_says_why_and_not_how_far_it_counted() {
        let sb = super::testutil::Sandbox::new();
        let work = sb.clone_pair("work");
        let origin = sb.path("origin.git");
        sb.git(&origin, &["config", "receive.denyNonFastForwards", "true"]);
        sb.git(&work, &["commit", "-q", "--amend", "-m", "another"]);
        let push = ["push", "--force", "origin", "main"];
        let env = sb.state.env();
        let said = run(&env, &work, &push, Kind::Network, Opts::default()).unwrap();
        assert!(!said.stderr.contains("objects"), "{}", said.stderr);
        assert_eq!(
            error_summary(&said.stderr),
            "! [remote rejected] main -> main (non-fast-forward)"
        );
    }

    #[test]
    fn git_error_summaries_skip_paths_and_keep_the_reason() {
        assert_eq!(
            error_summary(
                "fatal: '/private/tmp/bare/repo.git' does not appear to be a git repository"
            ),
            "the remote is unreachable"
        );
        assert_eq!(
            error_summary("error: hook at /tmp/checkout hook failed\nfatal: permission denied"),
            "permission denied"
        );
        assert_eq!(
            error_summary("fatal: not a git repository (or any of the parent directories): .git"),
            "not a git repository"
        );
    }

    #[test]
    fn error_summary_keeps_path_and_ssh_reasons_without_leaking_secrets() {
        let wt_unix =
            error_summary("fatal: 'feat' is already used by worktree at '/Users/alice/dev/wt'");
        assert!(
            wt_unix.contains("already used by worktree")
                && wt_unix.contains("wt")
                && !wt_unix.contains("alice")
                && !wt_unix.contains("See Events"),
            "{wt_unix}"
        );

        let wt_win =
            error_summary("fatal: 'feat' is already checked out at 'C:\\Users\\alice\\dev\\wt'");
        assert!(
            wt_win.contains("already checked out")
                && wt_win.contains("wt")
                && !wt_win.contains("alice")
                && !wt_win.contains("See Events"),
            "{wt_win}"
        );

        let lock = error_summary(
            "fatal: Unable to create '/Users/alice/repo/.git/index.lock': File exists.",
        );
        assert!(
            lock.contains("index.lock")
                && lock.contains("File exists")
                && !lock.contains("alice")
                && !lock.contains("See Events"),
            "{lock}"
        );

        let url = error_summary(
            "fatal: unable to update url: https://secret-tok@git.example.com/org/repo.git",
        );
        assert!(
            url.contains("unable to update url")
                && url.contains("repo")
                && !url.contains("secret-tok")
                && !url.contains("https://")
                && !url.contains("See Events"),
            "{url}"
        );

        assert_eq!(
            error_summary(
                "To github.com:org/repo.git\n ! [remote rejected] main -> main (protected branch)"
            ),
            "! [remote rejected] main -> main (protected branch)"
        );
        assert_eq!(
            error_summary(
                "From github.com:org/repo.git\n ! [rejected] main -> origin/main (non-fast-forward)"
            ),
            "! [rejected] main -> origin/main (non-fast-forward)"
        );
        let quoted = error_summary("fatal: 'dir /Users/alice/wt' failed");
        assert!(
            quoted.contains("wt") && !quoted.contains("alice"),
            "{quoted}"
        );
        assert_eq!(
            error_summary("To fix branch feature/foo, rebase first"),
            "To fix branch feature/foo, rebase first"
        );
        assert_eq!(
            error_summary("hint: Updates were rejected\n"),
            "Git gave no reason"
        );
        assert_eq!(error_summary(""), "Git gave no reason");

        let sb = super::testutil::Sandbox::new();
        let main = sb.clone_pair("main");
        let wt = sb.path("wt");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "feat", wt.to_str().unwrap()],
        );
        let said = run(
            &sb.state.env(),
            &main,
            &["checkout", "feat"],
            Kind::Write,
            Opts::default(),
        )
        .unwrap();
        let summary = error_summary(&said.stderr);
        let root = sb.dir.path().to_str().unwrap();
        assert!(
            (summary.contains("worktree") || summary.contains("checked out"))
                && summary.contains("wt")
                && !summary.contains(root)
                && !summary.contains("See Events"),
            "{summary} (from {})",
            said.stderr
        );

        std::fs::write(main.join(".git/index.lock"), "").unwrap();
        std::fs::write(main.join("new.txt"), "x").unwrap();
        let locked = run(
            &sb.state.env(),
            &main,
            &["add", "new.txt"],
            Kind::Write,
            Opts::default(),
        )
        .unwrap();
        let summary = error_summary(&locked.stderr);
        assert!(
            summary.contains("index.lock")
                && summary.contains("File exists")
                && !summary.contains(root)
                && !summary.contains("See Events"),
            "{summary} (from {})",
            locked.stderr
        );
    }

    #[test]
    fn git_dir_and_common_dir_match_rev_parse_across_repo_layouts() {
        let sb = super::testutil::Sandbox::new();
        let main = sb.clone_pair("main");
        let sub = main.join("nested");
        std::fs::create_dir(&sub).unwrap();
        let wt = sb.path("wt");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "wt", wt.to_str().unwrap()],
        );
        let env = sb.state.env();
        for path in [
            main.as_path(),
            sub.as_path(),
            wt.as_path(),
            &sb.path("origin.git"),
        ] {
            let want_git = crate::os::canonical(std::path::Path::new(
                &sb.git(path, &["rev-parse", "--absolute-git-dir"]),
            ))
            .unwrap();
            let want_common = crate::os::canonical(std::path::Path::new(&sb.git(
                path,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )))
            .unwrap();
            assert_eq!(
                crate::os::canonical(&super::git_dir(&env, path).unwrap()).unwrap(),
                want_git
            );
            assert_eq!(
                crate::os::canonical(&super::git_common_dir(&env, path).unwrap()).unwrap(),
                want_common
            );
        }
        let mut overridden = env;
        overridden.vars.push((
            "git_dir".into(),
            sb.path("origin.git").display().to_string(),
        ));
        assert!(super::overrides_git_dir(&overridden));
        overridden.vars.pop();
        overridden.vars.push((
            "GIT_DIR".into(),
            sb.path("origin.git").display().to_string(),
        ));
        assert_eq!(
            crate::os::canonical(&super::git_dir(&overridden, &main).unwrap()).unwrap(),
            crate::os::canonical(&sb.path("origin.git")).unwrap()
        );
    }
}
