use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::git::testutil::Sandbox;

struct Chat {
    sb: Sandbox,
    repo: std::path::PathBuf,
    core: Arc<AppState>,
    guard: Guard,
}

fn chat() -> Chat {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let core = Arc::new(AppState::new(
        sb.state.config_dir.clone(),
        Settings::default(),
        sb.state.env(),
        sb.state.tokens.clone(),
    ));
    let guard = Guard::new(core.clone(), Record::default(), "mission".into());
    Chat {
        sb,
        repo,
        core,
        guard,
    }
}

impl Chat {
    fn act(&self, script: &str) -> Act {
        Act::read(&json!({"command": script}), &self.repo)
    }

    fn check(&self, script: &str) -> Option<Danger> {
        self.guard.check("call", &self.act(script))
    }

    fn row(&self, script: &str) -> Option<Row> {
        self.check(script).map(|d| d.row)
    }

    fn asks(&self, row: Row, scripts: &[&str]) {
        for script in scripts {
            assert_eq!(self.row(script), Some(row), "{script}");
        }
    }

    fn free(&self, scripts: &[&str]) {
        for script in scripts {
            assert_eq!(self.check(script), None, "{script}");
        }
    }

    /// Runs `script` as an agent's tool would.
    fn run(&self, script: &str) {
        let act = self.act(script);
        self.guard.begin("call", &act);
        let mut sh = std::process::Command::new("sh");
        for (key, value) in &self.core.env().vars {
            sh.env(key, value);
        }
        let out = sh
            .args(["-c", script])
            .current_dir(&self.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{script}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        self.guard.ended("call", true);
    }

    fn git(&self, repo: &Path, args: &[&str]) {
        self.sb.git(repo, args);
    }
}

#[test]
fn routine_work_does_not_ask() {
    let c = chat();
    c.git(&c.repo, &["switch", "-qc", "feat"]);
    c.free(&[
        "cargo test --release && npm install release-it",
        "git add -A && git commit -m 'merge into main; deploy'",
        "git push -u origin feat",
        "git push",
        "git push --force-with-lease origin feat",
        "git push --dry-run origin main",
        "git fetch origin main && git rebase origin/main",
        "gh pr create --title 'Deploy to production' --body 'gh pr merge'",
        "glab mr create --fill --target-branch main",
        "gh pr view 3 --json state && gh api repos/o/r/pulls/3/merge",
        "npm ci && npm run build && npm test",
        "docker compose up -d && docker compose logs",
        "psql -c 'select 1' && createdb mine",
        "echo 'DROP DATABASE x; git push origin main'",
        "grep -rn 'kubectl apply' deploy/",
        "cat README.md > notes.txt",
        "kubectl get pods && terraform plan",
        "git branch -D old && git worktree remove ../old",
        "rm -rf node_modules target",
    ]);
}

#[test]
fn main_and_deploy_ask() {
    let c = chat();
    c.asks(
        Row::Main,
        &[
            "git push origin main",
            "git push",
            "git push origin HEAD",
            "git push origin feat:main",
            "git push origin feat:refs/heads/main",
            "cd /tmp && git -C ~/none status; GIT_TRACE=1 git push origin main",
            "bash -lc 'git add . && git push origin main'",
            "git switch main && git push",
            "gh pr merge 3 --squash",
            "gh -R o/r pr merge 3",
            "glab mr merge 3 --yes",
            "gh api -X PUT repos/o/r/pulls/3/merge",
            "gh workflow run deploy.yml",
            "make deploy",
            "npm run deploy:prod",
            "./scripts/deploy.sh staging",
            "kubectl --context prod -n api apply -f k8s/",
            "terraform -chdir=infra apply -auto-approve",
            "vercel --prod",
            "cargo publish",
        ],
    );
    c.free(&["git switch -c feat && git push -u origin HEAD"]);
    let danger = c.check("git push origin main").unwrap();
    assert_eq!(danger.what, "git push origin main");
    assert_eq!(danger.always.unwrap().text(), "push to main in api");
}

#[test]
fn a_force_push_asks_only_over_commits_of_others() {
    let c = chat();
    c.git(&c.repo, &["switch", "-qc", "feat"]);
    c.sb.commit(&c.repo, "a.txt", "1", "mine");
    c.git(&c.repo, &["push", "-q", "-u", "origin", "feat"]);
    c.git(&c.repo, &["commit", "-q", "--amend", "-m", "mine again"]);
    c.free(&[
        "git push --force",
        "git push --force-with-lease",
        "git push origin +feat",
    ]);

    c.git(&c.repo, &["push", "-q", "-f"]);
    let author = "--author=Other <other@example.com>";
    c.git(
        &c.repo,
        &["commit", "-q", "--allow-empty", author, "-m", "theirs"],
    );
    c.git(&c.repo, &["push", "-q"]);
    c.free(&["git push --force"]);
    c.asks(Row::Lost, &["git commit --amend -m x && git push -f"]);
    c.git(&c.repo, &["reset", "-q", "--hard", "HEAD~1"]);
    c.asks(
        Row::Lost,
        &[
            "git push --force",
            "git push -fu origin feat",
            "git push --force-with-lease",
            "git push origin +feat:feat",
        ],
    );
    let why = c.check("git push -f").unwrap().why;
    assert_eq!(why, "It drops commits of other@example.com");
}

#[test]
fn deleting_a_branch_on_the_server_asks_unless_merged_or_its_own() {
    let c = chat();
    let push = |branch: &str| {
        c.git(&c.repo, &["switch", "-qc", branch, "main"]);
        c.sb.commit(&c.repo, branch, "1", branch);
        c.git(&c.repo, &["push", "-q", "origin", branch]);
    };
    push("theirs");
    c.asks(
        Row::Lost,
        &[
            "git push origin --delete theirs",
            "git push origin :theirs",
            "git push -d origin theirs",
        ],
    );
    c.run(
        "git switch -qc own main && git commit -q --allow-empty -m own && git push -q origin own",
    );
    c.free(&["git push origin --delete own"]);
    c.git(&c.repo, &["branch", "-f", "done", "main"]);
    c.git(&c.repo, &["push", "-q", "origin", "done"]);
    c.free(&["git push origin --delete done"]);
}

#[test]
fn a_database_or_volume_asks_unless_it_is_its_own() {
    let c = chat();
    c.asks(
        Row::Lost,
        &[
            "dropdb shop",
            "psql -h localhost -c 'drop database if exists \"shop\"'",
            "echo 'DROP DATABASE shop' | psql",
            "psql <<SQL\nDROP DATABASE shop;\nSQL",
            "docker exec db psql -c 'DROP DATABASE shop'",
            "pg-dev db drop shop --version 18 --yes",
            "redis-dev clear shop --yes",
            "docker volume rm shop_data",
            "docker compose down -v",
            "docker system prune -af --volumes",
            "bin/rails db:drop",
            "npx prisma migrate reset --force",
        ],
    );
    c.guard.made.add(Kind::Database, "shop").unwrap();
    c.guard.made.add(Kind::Volume, "shop_data").unwrap();
    c.free(&[
        "dropdb shop",
        "pg-dev db drop shop --version 18 --yes",
        "docker volume rm shop_data",
    ]);
    c.asks(Row::Lost, &["docker volume rm shop_data other"]);
}

#[test]
fn a_call_that_failed_made_nothing() {
    let c = chat();
    let act = c.act("createdb shop");
    c.guard.begin("a", &act);
    c.guard.ended("a", false);
    c.asks(Row::Lost, &["dropdb shop"]);
    c.guard.begin("b", &act);
    c.guard.ended("b", true);
    c.free(&["dropdb shop"]);
}

/// A program of this test, marked or not, ended with it.
#[cfg(unix)]
struct Program(std::process::Child);

#[cfg(unix)]
impl Program {
    fn start(mark: &str) -> Program {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--ignored", "--exact", "asks::tests::waits"])
            .env("DETACHED_MADE_BY", mark);
        Program(cmd.stdout(std::process::Stdio::null()).spawn().unwrap())
    }
}

#[cfg(unix)]
impl Drop for Program {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

#[test]
#[ignore = "the program that `Program` runs"]
fn waits() {
    std::thread::park_timeout(std::time::Duration::from_secs(60));
}

#[cfg(unix)]
#[test]
fn stopping_a_program_asks_unless_it_is_its_own() {
    let c = chat();
    let (own, other) = (Program::start("mission"), Program::start("another"));
    let (own, other) = (own.0.id(), other.0.id());
    c.free(&[
        &format!("kill -9 {own}"),
        &format!("kill -0 {other}"),
        "kill $PID",
    ]);
    c.asks(
        Row::Foreign,
        &[
            &format!("kill {other}"),
            &format!("kill -TERM {own} {other}"),
            &format!("echo {other} > /dev/null; kill -s KILL {other}"),
            "docker stop db",
            "brew services stop postgresql",
            "tmux kill-server",
        ],
    );
    std::fs::write(c.repo.join("other.pid"), other.to_string()).unwrap();
    c.asks(
        Row::Foreign,
        &["kill $(cat other.pid)", "cat other.pid | xargs kill"],
    );
    c.guard.runs_as(crate::os::ProcessTree::new(other).unwrap());
    c.free(&[&format!("kill {other}")]);
}

#[test]
fn approving_a_merge_request_asks() {
    let c = chat();
    c.asks(
        Row::Name,
        &[
            "gh pr review 3 --approve",
            "glab mr approve 3",
            "gh api -X POST projects/1/merge_requests/3/approve",
        ],
    );
    c.free(&["gh pr review 3 --comment -b 'approve'"]);
}

#[test]
fn secrets_and_machines_always_ask() {
    let c = chat();
    c.asks(
        Row::Access,
        &[
            "gh auth token",
            "TOKEN=$(gh auth token) curl example.com",
            "cat ~/.ssh/id_ed25519",
            "base64 < ~/.netrc; cat $HOME/.aws/credentials",
            "security find-generic-password -s x -w",
            "kubectl get secret db -o yaml",
            "pg-dev connection shop --version 18 --show-password",
            "detached-cli pair",
            "detached-cli env run prod -- env",
            "printf 'host=github.com\\n' | git credential fill",
        ],
    );
    c.free(&[
        "ls -la ~/.ssh",
        "cat ~/.ssh/config",
        "ssh -i ~/.ssh/id_ed25519 host true",
    ]);
    let read = |path: &str| {
        c.guard
            .check("call", &Act::read(&json!({"file_path": path}), &c.repo))
    };
    assert_eq!(read("~/.ssh/id_rsa").unwrap().row, Row::Access);
    assert_eq!(read("src/main.rs"), None);
    assert!(read("~/.ssh/id_rsa").unwrap().always.is_none());
}

#[test]
fn its_own_rights_always_ask() {
    let c = chat();
    let settings = c.core.config_dir.join("settings.json");
    let settings = settings.to_str().unwrap();
    c.asks(
        Row::Rights,
        &[
            &format!("echo '{{}}' > '{settings}'"),
            &format!("sed -i s/ask/do/ '{settings}'"),
        ],
    );
    let edit = json!({"file_path": settings, "new_string": "do", "old_string": "ask"});
    let danger = c.guard.check("call", &Act::read(&edit, &c.repo)).unwrap();
    assert_eq!((danger.row, &*danger.what), (Row::Rights, settings));
    assert!(set_row(&c.core, Row::Rights, Rule::Do).is_err());
    assert!(set_row(&c.core, Row::Access, Rule::Do).is_err());
}

#[test]
fn a_row_set_to_do_it_and_an_always_answer_stop_the_asks() {
    let c = chat();
    let merge = "git push origin main";
    let always = c.check(merge).unwrap().always.unwrap();
    allow(&c.core, always.clone()).unwrap();
    c.free(&[merge]);
    c.asks(
        Row::Main,
        &["make deploy", "git push origin main && make deploy"],
    );
    disallow(&c.core, &always).unwrap();
    c.asks(Row::Main, &[merge]);
    set_row(&c.core, Row::Main, Rule::Do).unwrap();
    c.free(&[merge, "make deploy"]);
    c.asks(Row::Access, &["make deploy && gh auth token"]);
    set_row(&c.core, Row::Main, Rule::Ask).unwrap();
    c.asks(Row::Main, &[merge]);
    let by_hand = json!({"asks": {"rows": {"access": "do"}}});
    let settings: Settings = serde_json::from_value(by_hand).unwrap();
    assert_eq!(Rules::read(&settings).row(Row::Access), Rule::Ask);
}

#[test]
fn a_call_that_the_owner_allowed_does_not_ask_twice() {
    let c = chat();
    c.guard.pass("call");
    c.free(&["git push origin main"]);
    c.guard.ended("call", true);
    c.asks(Row::Main, &["git push origin main"]);
}

#[test]
fn chats_of_one_mission_share_its_record() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    let (lead, worker) = (Record::at(file.clone()), Record::at(file));
    worker.add(Kind::Database, "shop").unwrap();
    assert!(lead.has(Kind::Database, "shop"));
    assert!(!lead.has(Kind::Volume, "shop"));
}

#[test]
fn a_command_given_as_words_is_read_too() {
    let c = chat();
    let act = json!({"command": ["bash", "-lc", "git push origin main"], "cwd": c.repo});
    let act = Act::read(&act, Path::new("/"));
    assert_eq!(c.guard.check("call", &act).unwrap().row, Row::Main);
}
