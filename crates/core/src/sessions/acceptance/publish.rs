//! Sending the session's commits to their server.

use std::path::Path;

use super::{Commit, Outcome};
use crate::error::{Error, Result};
use crate::git::runner::{Kind, out};
use crate::git::{self, remotes, worktree};
use crate::sessions::Job;
use crate::state::AppState;
use crate::types::CreateMr;
use crate::{api, forge};

/// Sends `sha` to `branch` of `remote`, only forward.
fn send(
    core: &AppState,
    checkout: &Path,
    sha: &str,
    remote: &str,
    branch: &str,
    job: &Job<'_>,
) -> Result<()> {
    let env = core.env();
    let urls = out(
        &env,
        checkout,
        &["remote", "get-url", "--push", "--all", remote],
        Kind::Read,
    )?;
    if urls.lines().count() != 1 {
        return Err(Error::Other(
            "The source remote must have one push URL.".into(),
        ));
    }
    let hook = if remotes::lfs_in_play(&env, checkout, sha)? {
        crate::council::marks::require(core, checkout)?;
        "--verify"
    } else {
        "--no-verify"
    };
    let dest = format!("{sha}:refs/heads/{branch}");
    worktree::cancelled(job.cancel)?;
    let sync = crate::git::pull::sync_lock(core, checkout)?;
    let _sync = sync.lock().unwrap_or_else(|e| e.into_inner());
    remotes::network(
        core,
        checkout,
        &[
            "push",
            hook,
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            remote,
            &dest,
        ],
        Some(remote),
        job.cancel,
        job.progress,
    )?;
    Ok(())
}

/// Sends the local `target` of `repo` to its branch on the server.
pub(super) fn push(core: &AppState, repo: &Path, target: &str, job: &Job<'_>) -> Result<Outcome> {
    let env = core.env();
    let local = format!("refs/heads/{target}");
    let to = forge::pushes_to(&env, repo, &local)?
        .filter(|to| to.sha.is_some())
        .ok_or_else(|| Error::Other(format!("{target} has no branch of its own on a server.")))?;
    let sha = worktree::sha(&env, repo, &local)?;
    send(core, repo, &sha, git::arg(&to.remote)?, &to.branch, job)?;
    Ok(Outcome::Pushed)
}

pub(super) fn request(
    title: &str,
    text: &str,
    draft: bool,
    target: Option<&str>,
) -> Result<CreateMr> {
    Ok(CreateMr {
        title: title.into(),
        description: text.into(),
        target_branch: target
            .ok_or_else(|| Error::Other("No MR target.".into()))?
            .into(),
        draft,
    })
}

pub(super) fn publish(
    core: &AppState,
    path: &str,
    commit: &Commit,
    new: &CreateMr,
    job: &Job<'_>,
) -> Result<Outcome> {
    let env = core.env();
    let checkout = Path::new(path);
    let target = new.target_branch.as_str();
    let (remote, branch, track) = forge::push_source(core, checkout, &commit.branch, target)?;
    let remote = git::arg(&remote)?;
    send(core, checkout, &commit.sha, remote, &branch, job)?;
    let mr = || -> Result<_> {
        worktree::cancelled(job.cancel)?;
        if track {
            // `--set-upstream-to` refuses a branch that a narrow fetch does not bring.
            git::locked(core, checkout, || {
                for (key, value) in [
                    ("remote", remote),
                    ("merge", &format!("refs/heads/{branch}")),
                ] {
                    let key = format!("branch.{}.{key}", commit.branch);
                    let set = ["config", "--replace-all", &key, value];
                    out(&env, checkout, &set, Kind::Write)?;
                }
                Ok(())
            })?;
        }
        let (to, name, _) = forge::push_source(core, checkout, &commit.branch, target)?;
        let sha = worktree::sha(&env, checkout, "HEAD")?;
        if (&*to, &name, &sha) != (remote, &branch, &commit.sha) {
            return Err(Error::Other(
                "The checked-out commit or its push branch changed.".into(),
            ));
        }
        worktree::cancelled(job.cancel)?;
        if let Some(mr) = api::current_mr(core, path)? {
            if mr.target_branch != new.target_branch {
                return Err(Error::Other(format!(
                    "An MR for this branch already targets {}.",
                    mr.target_branch
                )));
            }
            // The same words again are the request whose answer was lost.
            let title = |of: &str| forge::bare_title(of.trim());
            let same = title(&mr.title) == title(&new.title)
                && mr.description.trim() == new.description.trim();
            return if same {
                Ok(mr)
            } else {
                Err(Error::Other(format!(
                    "{} is open already for this branch and was left as it is",
                    mr.label()
                )))
            };
        }
        worktree::cancelled(job.cancel)?;
        api::create_mr(core, path, new)
    };
    match mr() {
        Ok(mr) => Ok(Outcome::Published(Ok(Box::new(mr)))),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        Err(e) => Ok(Outcome::Published(Err(e.to_string()))),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use detached_forge_fake::{Forge, Kind, Project, Seed};

    use super::super::tests::fixture;
    use super::super::{Action, Outcome, Selection, apply, review};
    use crate::git::branches;
    use crate::git::testutil::Sandbox;
    use crate::sessions::{self, Job, Request};
    use crate::state::Cancel;
    use crate::types::{AccountInput, Provider};
    use crate::{api, forge};

    fn send(sb: &Sandbox, ws: &str, id: &str, row: &Selection, action: &Action) -> Outcome {
        let job = Job {
            ws,
            id,
            repo: &row.repo,
            cancel: &Cancel::default(),
            progress: &|_| {},
        };
        apply(&sb.state, job, row, action)
    }

    fn request() -> Action {
        Action::Publish {
            title: "Topic".into(),
            text: String::new(),
            draft: false,
        }
    }

    #[test]
    fn only_a_request_may_go_into_another_branch_than_the_reviewed_one() {
        let (sb, ws, set, _, _) = fixture();
        let mut row = review(&sb.state, &ws, &set)[0].selection().unwrap();
        row.target = Some("release".into());
        let changed = |action| {
            let went = send(&sb, &ws, &set.id, &row, &action);
            matches!(went, Outcome::Failed(e) if e.contains("reviewed checkout or base changed"))
        };
        assert!(changed(Action::Merge) && changed(Action::Rebase));
        assert!(!changed(request()));
    }

    /// A clone whose server also has `release`, and a fork of it.
    fn on_a_server() -> (Sandbox, String, PathBuf, Forge) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api").canonicalize().unwrap();
        let forge = Forge::start().unwrap();
        let project = |(path, bare): (&str, &str)| Project {
            forge: Kind::Gitlab,
            path: path.into(),
            default_branch: "main".into(),
            mrs: vec![],
            pipelines: vec![],
            issues: vec![],
            git: Some(sb.path(bare).display().to_string()),
        };
        let projects = [("group/api", "origin.git"), ("me/api", "fork.git")];
        forge.reset(Seed {
            user: "tester".into(),
            projects: projects.map(project).into(),
        });
        let account = AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: forge.gitlab(),
            username: "tester".into(),
            label: "Fake".into(),
            token: Some("gitlab-token".into()),
        };
        api::save_account(&sb.state, account).unwrap();
        sb.git(sb.dir.path(), &["init", "-q", "--bare", "fork.git"]);
        sb.git(&repo, &["push", "-q", "origin", "main:release"]);
        sb.git(&repo, &["remote", "add", "fork", "none"]);
        for (remote, (path, bare)) in ["origin", "fork"].into_iter().zip(projects) {
            let url = format!("{}/{path}.git", forge.gitlab());
            sb.git(&repo, &["remote", "set-url", remote, &url]);
            let bare = sb.path(bare).display().to_string();
            sb.git(&repo, &["remote", "set-url", "--push", remote, &bare]);
        }
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let folder = repo.display().to_string();
        sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        (sb, ws, repo, forge)
    }

    #[test]
    fn a_request_sends_the_branch_under_its_own_name_whatever_it_follows() {
        type Begin = fn(&Sandbox, &Path, &str);
        let terminal: Begin = |sb, repo, tree| {
            let add = ["worktree", "add", "-qb", "fix", tree, "origin/release"];
            sb.git(repo, &add);
        };
        let window: Begin = |sb, repo, tree| {
            branches::create(&sb.state, repo, "fix", "origin/release").unwrap();
            sb.git(repo, &["worktree", "add", "-q", tree, "fix"]);
        };
        let upstream: Begin = |sb, repo, tree| {
            sb.git(repo, &["config", "push.default", "upstream"]);
            let add = ["worktree", "add", "-qb", "fix", tree, "origin/release"];
            sb.git(repo, &add);
        };
        let main: Begin = |sb, repo, tree| {
            let add = ["worktree", "add", "-qb", "fix", tree, "origin/main"];
            sb.git(repo, &add);
        };
        let local: Begin = |sb, repo, tree| {
            sb.git(
                repo,
                &[
                    "worktree", "add", "-q", "--track", "-b", "fix", tree, "main",
                ],
            );
        };
        let nothing: Begin = |sb, repo, tree| {
            let add = ["worktree", "add", "-q", "--no-track", "-b", "fix", tree];
            sb.git(repo, &add);
        };
        let narrow: Begin = |sb, repo, tree| {
            let only = "+refs/heads/main:refs/remotes/origin/main";
            sb.git(repo, &["config", "remote.origin.fetch", only]);
            let add = ["worktree", "add", "-qb", "fix", tree, "origin/main"];
            sb.git(repo, &add);
        };
        let fork: Begin = |sb, repo, tree| {
            let add = ["worktree", "add", "-qb", "fix", tree, "origin/release"];
            sb.git(repo, &add);
            sb.git(repo, &["config", "branch.fix.pushRemote", "fork"]);
        };
        for (how, begin, bare, follows) in [
            (
                "in a terminal",
                terminal,
                "origin.git",
                "origin refs/heads/fix",
            ),
            (
                "in the window",
                window,
                "origin.git",
                "origin refs/heads/fix",
            ),
            (
                "push.default",
                upstream,
                "origin.git",
                "origin refs/heads/fix",
            ),
            (
                "from the target",
                main,
                "origin.git",
                "origin refs/heads/fix",
            ),
            (
                "from a local one",
                local,
                "origin.git",
                "origin refs/heads/fix",
            ),
            (
                "following none",
                nothing,
                "origin.git",
                "origin refs/heads/fix",
            ),
            (
                "a narrow fetch",
                narrow,
                "origin.git",
                "origin refs/heads/fix",
            ),
            ("to a fork", fork, "fork.git", "origin refs/heads/release"),
        ] {
            let (sb, ws, repo, _forge) = on_a_server();
            let at = |branch: &str| sb.git(&sb.path("origin.git"), &["rev-parse", branch]);
            let (main, release) = (at("main"), at("release"));
            let tree = sb.path("fix");
            let path = tree.display().to_string();
            begin(&sb, &repo, &path);
            let set = sessions::adopt(&sb.state, &ws, "Fix", &[path]).unwrap();
            let sha = sb.commit(&tree, "fix", "one", "Fix it");
            let early = forge::new_mr(&sb.state, &tree).map(|new| new.source_branch);
            assert!(
                matches!(&early, Err(e) if e.to_string().contains("not pushed")),
                "{how}: {early:?}"
            );
            let mut row = review(&sb.state, &ws, &set)[0].selection().unwrap();
            row.target = Some("main".into());
            let went = send(&sb, &ws, &set.id, &row, &request());
            assert_eq!((at("main"), at("release")), (main, release), "{how}");
            // The fake opens no request from one project into another.
            let sent = matches!(&went, Outcome::Published(mr) if mr.is_ok() || bare == "fork.git");
            assert!(sent, "{how}: {went:?}");
            let server = sb.path(bare);
            assert_eq!(sb.git(&server, &["rev-parse", "fix"]), sha, "{how}");
            let of = |key: &str| sb.git(&repo, &["config", &format!("branch.fix.{key}")]);
            assert_eq!(
                format!("{} {}", of("remote"), of("merge")),
                follows,
                "{how}"
            );
        }
    }

    #[test]
    fn a_request_that_is_open_already_is_not_told_as_the_one_that_was_written() {
        let (sb, ws, repo, forge) = on_a_server();
        let tree = sb.path("fix");
        let path = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "fix", &path]);
        let set = sessions::adopt(&sb.state, &ws, "Fix", &[path]).unwrap();
        sb.commit(&tree, "fix", "one", "Fix it");
        let send = |title: &str, text: &str| {
            let row = review(&sb.state, &ws, &set)[0].selection().unwrap();
            let action = Action::Publish {
                title: title.into(),
                text: text.into(),
                draft: true,
            };
            match send(&sb, &ws, &set.id, &row, &action) {
                Outcome::Published(went) => went.map(|mr| mr.number),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(send("Topic", "Why"), Ok(1));
        // The answer was lost, and the same is sent again.
        assert_eq!(send("Topic", "Why"), Ok(1));
        for (title, text) in [("Another", "Why"), ("Topic", "Because")] {
            let why = send(title, text).unwrap_err();
            assert!(why.contains("!1 is open already"), "{why}");
        }
        let opened = |w: &detached_forge_fake::Write| w.body["title"].is_string();
        assert_eq!(forge.writes().iter().filter(|w| opened(w)).count(), 1);
    }

    #[test]
    fn a_local_target_is_never_sent_into_another_branch_it_follows() {
        let (sb, ws, repo, _forge) = on_a_server();
        let begin = ["checkout", "-qb", "develop", "origin/main"];
        sb.git(&repo, &begin);
        let request = Request {
            repo: repo.display().to_string(),
            branch: "fix".into(),
            base: Some("develop".into()),
        };
        let set = sessions::begin(&sb.state, &ws, "Fix", "fix", &[request]).unwrap();
        let job = Job {
            ws: &ws,
            id: &set.id,
            repo: &set.members[0].repo,
            cancel: &Cancel::default(),
            progress: &|_| {},
        };
        let set = sessions::provision(&sb.state, job, None).unwrap();
        let tree = Path::new(&set.members[0].path);
        sb.commit(tree, "fix", "one", "Fix it");
        let row = || review(&sb.state, &ws, &set)[0].selection().unwrap();
        assert_eq!(row().target.as_deref(), Some("develop"));
        let merged = send(&sb, &ws, &set.id, &row(), &Action::Merge);
        assert_eq!(merged, Outcome::Merged);
        let server = sb.path("origin.git");
        let main = sb.git(&server, &["rev-parse", "main"]);
        let went = send(&sb, &ws, &set.id, &row(), &Action::Push);
        assert!(matches!(went, Outcome::Failed(_)), "{went:?}");
        assert_eq!(sb.git(&server, &["rev-parse", "main"]), main);
    }

    #[test]
    fn publishing_releases_git_locks_before_forge_requests() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let sb = Sandbox::new();
        let repo = sb.clone_pair("api").canonicalize().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let account = AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: base_url.clone(),
            username: "tester".into(),
            label: "Fake".into(),
            token: Some("gitlab-token".into()),
        };
        api::save_account(&sb.state, account).unwrap();
        let url = format!("{base_url}/group/api.git");
        sb.git(&repo, &["remote", "set-url", "origin", &url]);
        let bare = sb.path("origin.git").display().to_string();
        sb.git(&repo, &["remote", "set-url", "--push", "origin", &bare]);
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        let folder = repo.display().to_string();
        sb.state.add_folder(Some(ws.clone()), folder).unwrap();
        let tree = sb.path("fix");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "fix", tree.to_str().unwrap()],
        );
        let tree = tree.canonicalize().unwrap();
        let path = tree.display().to_string();
        let set = sessions::adopt(&sb.state, &ws, "Fix", &[path]).unwrap();
        sb.commit(&tree, "fix", "one", "Fix it");
        let mut row = review(&sb.state, &ws, &set)[0].selection().unwrap();
        row.target = Some("main".into());

        let repo_lock = sb.state.locks.get(&repo);
        let tree_lock = sb.state.locks.get(&tree);
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0; 1024];
            let _ = stream.read(&mut buf);
            let free = (repo_lock.try_lock().is_ok(), tree_lock.try_lock().is_ok());
            let reply = b"HTTP/1.1 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(reply);
            free
        });
        let went = send(&sb, &ws, &set.id, &row, &request());
        assert_eq!(server.join().unwrap(), (true, true));
        assert!(matches!(went, Outcome::Published(Err(_))), "{went:?}");
    }

    #[test]
    fn a_fork_branch_may_share_the_targets_name() {
        let (sb, _ws, repo, _forge) = on_a_server();
        assert!(forge::push_source(&sb.state, &repo, "main", "main").is_err());

        sb.git(&repo, &["config", "branch.main.pushRemote", "fork"]);
        let (remote, branch, _) = forge::push_source(&sb.state, &repo, "main", "main").unwrap();
        assert_eq!((remote.as_str(), branch.as_str()), ("fork", "main"));

        sb.git(
            &repo,
            &[
                "remote",
                "add",
                "elsewhere",
                "https://other.example/me/api.git",
            ],
        );
        sb.git(&repo, &["config", "branch.main.pushRemote", "elsewhere"]);
        assert!(forge::push_source(&sb.state, &repo, "main", "main").is_err());
    }

    #[test]
    fn a_running_check_does_not_hold_git_locks_or_block_other_missions() {
        use std::sync::mpsc;
        use std::time::Duration;

        struct Release(PathBuf);
        impl Drop for Release {
            fn drop(&mut self) {
                let _ = std::fs::write(&self.0, "");
            }
        }

        let (sb, ws, set1, repo, tree1) = fixture();
        let tree2 = sb.path("second");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "second", tree2.to_str().unwrap()],
        );
        let set2 =
            sessions::adopt(&sb.state, &ws, "Second", &[tree2.display().to_string()]).unwrap();
        sb.commit(&tree1, "one", "one", "first");
        sb.commit(&tree2, "two", "two", "second");
        crate::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        let started = sb.path("gate-started");
        let go = sb.path("gate-go");
        let command = if cfg!(windows) {
            format!(
                "echo x > \"{}\"\r\n:w\r\nif not exist \"{}\" (ping -n 2 127.0.0.1 >NUL & goto w)",
                started.display(),
                go.display()
            )
        } else {
            format!(
                "touch '{}'; while [ ! -f '{}' ]; do sleep 0.05; done",
                started.display(),
                go.display()
            )
        };
        crate::processes::save(
            &sb.state,
            &tree1,
            &crate::processes::Definition {
                name: crate::processes::gate::NAME.into(),
                command,
                ..Default::default()
            },
        )
        .unwrap();
        let sel1 = review(&sb.state, &ws, &set1)[0].selection().unwrap();
        let sel2 = review(&sb.state, &ws, &set2)[0].selection().unwrap();
        let limit = crate::testutil::scaled(Duration::from_secs(5));

        let (sb_ref, ws_ref, set1_ref, set2_ref, tree1_ref, sel1_ref, sel2_ref) =
            (&sb, &ws, &set1, &set2, &tree1, &sel1, &sel2);
        let (snap_res, other_res, check_res) = std::thread::scope(|s| {
            let release = Release(go.clone());
            let check =
                s.spawn(move || send(sb_ref, ws_ref, &set1_ref.id, sel1_ref, &Action::Check));
            crate::testutil::eventually("the check started", || started.exists());

            let (snap_tx, snap_rx) = mpsc::channel();
            s.spawn(move || {
                let _ = snap_tx.send(crate::git::snapshot::snapshot(&sb_ref.state, tree1_ref));
            });
            let snap_res = snap_rx.recv_timeout(limit);

            let (other_tx, other_rx) = mpsc::channel();
            s.spawn(move || {
                let _ = other_tx.send(send(sb_ref, ws_ref, &set2_ref.id, sel2_ref, &Action::Merge));
            });
            let other_res = other_rx.recv_timeout(limit);

            drop(release);
            (snap_res, other_res, check.join().unwrap())
        });
        assert!(
            matches!(snap_res, Ok(Ok(_))),
            "snapshot waited for running check: {snap_res:?}"
        );
        assert!(
            other_res.is_ok(),
            "second mission waited for running check: {other_res:?}"
        );
        assert!(
            matches!(check_res, Outcome::Checked { passed: true, .. }),
            "{check_res:?}"
        );
    }
}
