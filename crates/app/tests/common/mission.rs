//! A mission over repositories with merge requests, checks and tasks, for the panel's tools.

use std::fs;
use std::path::PathBuf;

use detached_core::git::testutil::Sandbox;
use detached_core::sessions::tasks::{Edit, State};
use detached_core::sessions::{self, Workset, tasks};
use detached_forge_fake::{Forge, Job, Kind, Mr, MrState, Pipeline, Project, Seed, Status};

pub struct Topic {
    pub forge: Forge,
    pub seed: Seed,
    pub ws: String,
    pub set: Workset,
    pub repos: Vec<PathBuf>,
    pub trees: Vec<PathBuf>,
    base: Vec<String>,
}

const RETRY: &str = "pub fn delay(attempt: u32) -> u64 {\n    100 * attempt as u64\n}\n\n\
                     pub fn limit() -> u32 {\n    3\n}\n";

/// The workspace the work is in.
pub fn workspace(sb: &Sandbox) -> String {
    sb.state
        .get_settings()
        .workspaces
        .last()
        .unwrap()
        .id
        .clone()
}

/// A mission named "Retry payments" on branch `retry` of each repository, one commit ahead of `main`.
pub fn topic(sb: &Sandbox, names: &[&str]) -> Topic {
    let root = sb.dir.path();
    let project = |name: &&str| Project {
        forge: Kind::Gitlab,
        path: format!("group/{name}"),
        default_branch: "main".into(),
        mrs: vec![],
        pipelines: vec![],
        issues: vec![],
        git: Some(sb.path(&format!("{name}.git")).display().to_string()),
    };
    let seed = Seed {
        user: "tester".into(),
        projects: names.iter().map(project).collect(),
    };
    let forge = super::forge(sb, seed.clone());
    let mut topic = (vec![], vec![], vec![]);
    for name in names {
        let bare = sb.path(&format!("{name}.git"));
        let repo = sb.path(&format!("repos/{name}"));
        let tree = sb.path(&format!("trees/{name}"));
        let at = |p: &PathBuf| p.display().to_string();
        sb.git(root, &["init", "-q", "--bare", &at(&bare)]);
        fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        let fetch = format!("{}/group/{name}.git", forge.gitlab());
        sb.git(&repo, &["remote", "add", "origin", &fetch]);
        sb.git(
            &repo,
            &["remote", "set-url", "--push", "origin", &at(&bare)],
        );
        fs::create_dir_all(repo.join("src")).unwrap();
        sb.commit(&repo, "src/retry.rs", RETRY, "Retry with a delay");
        sb.git(&repo, &["push", "-q", "-u", "origin", "main"]);
        sb.git(&repo, &["remote", "set-head", "origin", "main"]);
        topic.2.push(sb.git(&repo, &["rev-parse", "HEAD"]));
        sb.git(&repo, &["worktree", "add", "-qb", "retry", &at(&tree)]);
        let better = RETRY.replace("100 * attempt as u64", "100 << attempt.min(6)");
        sb.commit(&tree, "src/retry.rs", &better, "Back off twice as long");
        topic.0.push(repo);
        topic.1.push(tree);
    }
    let (repos, trees, base) = topic;
    let ws = workspace(sb);
    let paths: Vec<_> = trees.iter().map(|t| t.display().to_string()).collect();
    let set = sessions::adopt(&sb.state, &ws, "Retry payments", &paths).unwrap();
    Topic {
        forge,
        seed,
        ws,
        set,
        repos,
        trees,
        base,
    }
}

impl Topic {
    /// Sends the branch and opens merge request `number`, with a pipeline of `jobs`.
    pub fn open_mr(&mut self, sb: &Sandbox, at: usize, number: u64, jobs: &[(&str, Status)]) {
        let tree = &self.trees[at];
        sb.git(tree, &["push", "-q", "-u", "origin", "retry"]);
        let sha = sb.git(tree, &["rev-parse", "HEAD"]);
        let project = &mut self.seed.projects[at];
        project.mrs = vec![Mr {
            number,
            title: "Retry payments".into(),
            description: "Waits twice as long after each failure.".into(),
            author: "tester".into(),
            state: MrState::Open,
            draft: false,
            source_branch: "retry".into(),
            target_branch: "main".into(),
            base_sha: self.base[at].clone(),
            head_sha: sha.clone(),
            source: None,
        }];
        let worst = [Status::Failed, Status::Running, Status::Pending];
        let status = worst.into_iter().find(|s| jobs.iter().any(|j| j.1 == *s));
        let job = |(i, (name, status)): (usize, &(&str, Status))| Job {
            id: number * 100 + i as u64,
            name: (*name).into(),
            stage: "test".into(),
            status: *status,
            log: format!("$ {name}\ndone\n"),
            downstream: false,
        };
        project.pipelines = vec![Pipeline {
            id: number * 10,
            r#ref: "retry".into(),
            sha,
            status: status.unwrap_or(Status::Success),
            jobs: jobs.iter().enumerate().map(job).collect(),
            source: None,
        }];
        self.forge.reset(self.seed.clone());
    }

    /// Opens one more request for each of `titles`, from other people.
    pub fn more_mrs(&mut self, at: usize, titles: &[&str]) {
        let mrs = &mut self.seed.projects[at].mrs;
        let first = mrs[0].clone();
        mrs.extend(titles.iter().zip(1..).map(|(title, n)| Mr {
            number: first.number + n,
            title: (*title).into(),
            author: "maria".into(),
            draft: n % 5 == 0,
            source_branch: format!("work-{n}"),
            ..first.clone()
        }));
        self.forge.reset(self.seed.clone());
    }

    pub fn add_task(&self, sb: &Sandbox, title: &str, state: State) {
        let add = Edit::add(title.into(), state);
        tasks::edit(&sb.state, &self.ws, &self.set.id, &add).unwrap();
    }
}
