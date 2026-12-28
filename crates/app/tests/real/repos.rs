use std::path::{Path, PathBuf};
use std::process::Command;

use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, Job, Kind, Mr, MrState, Pipeline, Project, Seed, Status};

use super::{TITLES, branch, deep, words, write};

pub const NAMES: [&str; 30] = [
    "shop/api",
    "shop/web",
    "desk/api",
    "desk/web",
    "billing/api",
    "mobile/app",
    "backoffice/app",
    "platform/services/international-settlement-reconciliation-gateway",
    "platform/services/customer-notification-preferences-and-templates",
    "platform/services/customer-notification-preferences-and-delivery",
    "platform/services/api",
    "platform/libs/shared-observability-instrumentation-for-services",
    "platform/libs/typed-configuration-loader-with-hot-reloading",
    "infra/terraform-modules-for-the-shared-observability-stack",
    "infra/kubernetes-cluster-bootstrap-and-upgrade-playbooks",
    "infra/api",
    "legacy-storefront-monolith-being-split-into-services",
    "payments-orchestrator",
    "search-indexer",
    "brand-new-service-without-any-commits",
    "docs",
    "design-tokens",
    "e2e",
    "tools",
    "warehouse-inventory-forecasting-and-replenishment",
    "loyalty",
    "partner-onboarding-self-service-portal-frontend",
    "fraud-signals",
    "email-templates",
    "sandbox",
];

const CHANGED: usize = 16;
const CONFLICT: usize = 17;
const REBASE: usize = 18;
const EMPTY: usize = 19;

/// Whether a mission can take the repository.
pub fn usable(n: usize) -> bool {
    ![CONFLICT, REBASE, EMPTY].contains(&n)
}

pub const COMMITS: [&str; 5] = [
    "Say which of the bank's answers are final and which can be tried again later, and log both",
    "Fix a typo",
    "Reconciliation of the failed attempts with the settlement reports of the international providers",
    "Повторять платёж не чаще, чем раз в минуту",
    "Tests for the limits",
];

const RETRY: &str = "src/retry.rs";

fn commit(sb: &Sandbox, at: &Path, message: &str) {
    sb.git(at, &["add", "-A"]);
    sb.git(at, &["commit", "-qm", message]);
}

pub fn make(sb: &Sandbox, n: usize) -> PathBuf {
    let at = sb.path(&format!("repos/{}", NAMES[n]));
    std::fs::create_dir_all(&at).unwrap();
    sb.git(&at, &["init", "-qb", "main"]);
    if n == EMPTY {
        return at;
    }
    write(&at, "README.md", format!("# {}\n", NAMES[n]));
    write(
        &at,
        RETRY,
        "pub fn delay(n: u32) -> u32 {\n    100 * n\n}\n",
    );
    if n == CHANGED {
        (0..200).for_each(|i| write(&at, &deep(i), "export const n = 0\n".repeat(9)));
    }
    if n == 0 {
        docs(&at);
    }
    for message in COMMITS {
        write(&at, "CHANGES.md", format!("{message}\n"));
        commit(sb, &at, message);
    }
    let (branches, tags) = if n == 0 { (40, 12) } else { (n % 4, 0) };
    for b in 0..branches {
        sb.git(&at, &["branch", &branch(b + n)]);
    }
    for t in 0..tags {
        let tag = format!("release-2026.{t}.0-international-settlement");
        sb.git(&at, &["tag", &tag]);
    }
    match n {
        CHANGED => (0..200).for_each(|i| match i % 9 {
            0 => std::fs::remove_file(at.join(deep(i))).unwrap(),
            1 => write(&at, &deep(i + 1000), "export const added = 1\n"),
            _ => write(&at, &deep(i), format!("export const n = {i}\n").repeat(9)),
        }),
        CONFLICT | REBASE => stopped(sb, &at, n == REBASE),
        _ if n % 3 == 0 => {
            write(
                &at,
                RETRY,
                "pub fn delay(n: u32) -> u32 {\n    300 * n\n}\n",
            );
            let notes = "notes/what-the-bank-answered-and-what-it-means.md";
            write(&at, notes, "Notes.\n");
        }
        _ => {}
    }
    at
}

/// A merge or a rebase that stopped at a conflict.
fn stopped(sb: &Sandbox, at: &Path, rebase: bool) {
    let other = branch(7);
    sb.git(at, &["switch", "-qc", &other]);
    write(
        at,
        RETRY,
        "pub fn delay(n: u32) -> u32 {\n    100 << n\n}\n",
    );
    commit(sb, at, "Double the delay after each failure");
    sb.git(at, &["switch", "-q", "main"]);
    write(at, RETRY, "pub fn delay(n: u32) -> u32 {\n    250 * n\n}\n");
    commit(sb, at, "Wait longer");
    let stops = match rebase {
        true => ["rebase", "main", &other],
        false => ["merge", "-q", &other],
    };
    let mut git = Command::new("git");
    git.args(stops)
        .current_dir(at)
        .envs(sb.state.env().vars.iter().cloned());
    assert!(
        !git.output().unwrap().status.success(),
        "a conflict stops it"
    );
}

fn docs(at: &Path) {
    let names = [
        "how-the-reconciliation-of-failed-attempts-with-the-settlement-reports-works",
        "watcher",
        "how-the-reconciliation-of-final-attempts-with-the-settlement-reports-works",
    ];
    let mut index = String::new();
    for (i, title) in TITLES.iter().enumerate().take(15) {
        let name = names[i % 3];
        let text = format!(
            "---\ncovers:\n  - src\n---\n# {title}\n\n## Purpose\n{}\n",
            words(500)
        );
        write(at, &format!("docs/{name}-{i}.md"), text);
        index += &format!(
            "- docs/{name}-{i}.md — {title} — read when {}\n",
            words(200)
        );
        let decision = format!("docs/decisions/2026-11-{:02}-{name}.md", i + 1);
        write(at, &decision, format!("# {title}\n\n{}\n", words(400)));
        let plan = format!("docs/plans/{name}-{i}.md");
        write(at, &plan, format!("# {title}\n\n## Steps\nOne.\n"));
    }
    write(at, "docs/INDEX.md", index);
}

/// The first ten repositories have a project on a server, with requests and pipelines.
pub fn forge(sb: &Sandbox, repos: &[PathBuf]) -> Forge {
    let forge = Forge::start().expect("the fake forge starts");
    let project = |n: usize, (mrs, pipelines)| Project {
        forge: Kind::Gitlab,
        path: format!("acme/{}", NAMES[n]),
        default_branch: "main".into(),
        mrs,
        pipelines,
        issues: vec![],
        git: Some(sb.path(&format!("bare/{n}.git")).display().to_string()),
    };
    let seed = |projects| Seed {
        user: "tester".into(),
        projects,
    };
    // The repositories fetch from it before their requests are known.
    forge.reset(seed(
        (0..10).map(|n| project(n, (vec![], vec![]))).collect(),
    ));
    let asked = |n: usize| project(n, requests(sb, &forge, n, &repos[n]));
    let projects = (0..10).map(asked).collect();
    forge.reset(seed(projects));
    let input = AccountInput {
        id: None,
        provider: Provider::GitlabSelfHosted,
        base_url: forge.gitlab(),
        username: "tester".into(),
        label: "Fake GitLab".into(),
        token: Some("gitlab-token".into()),
    };
    api::save_account(&sb.state, input).unwrap();
    forge
}

fn requests(sb: &Sandbox, forge: &Forge, n: usize, at: &Path) -> (Vec<Mr>, Vec<Pipeline>) {
    let bare = sb.path(&format!("bare/{n}.git"));
    let head = branch(n + 100);
    let base_sha = sb.git(at, &["rev-parse", "main"]);
    let tree = sb.path(&format!("trees/mr-{n}"));
    let add = ["worktree", "add", "-qb", &head, &tree.display().to_string()];
    sb.git(at, &add);
    (0..30).for_each(|i| write(&tree, &deep(i), "export const n = 1\n".repeat(i + 1)));
    commit(sb, &tree, COMMITS[0]);
    let head_sha = sb.git(&tree, &["rev-parse", "HEAD"]);
    let ends = [at, &bare].map(|p| p.display().to_string());
    sb.git(at, &["clone", "-q", "--bare", &ends[0], &ends[1]]);
    sb.git(&bare, &["update-server-info"]);
    let url = format!("{}/acme/{}.git", forge.gitlab(), NAMES[n]);
    sb.git(at, &["remote", "add", "origin", &url]);
    sb.git(at, &["remote", "set-url", "--push", "origin", &ends[1]]);
    sb.git(at, &["fetch", "-q", "origin"]);
    sb.git(at, &["remote", "set-head", "origin", "main"]);
    let people = ["tester", "maria", "a-very-long-user-name-of-a-contractor"];
    let link = "a-long-path/".repeat(20);
    let mr = |i: usize| Mr {
        number: (n * 100 + i + 1) as u64,
        title: TITLES[(i + n) % TITLES.len()].into(),
        description: format!("{}\n\nhttps://example.com/{link}", words(700)),
        author: people[i % 3].into(),
        state: if i == 9 {
            MrState::Merged
        } else {
            MrState::Open
        },
        draft: i % 5 == 4,
        source_branch: if i == 0 { head.clone() } else { branch(i + n) },
        target_branch: "main".into(),
        base_sha: base_sha.clone(),
        head_sha: head_sha.clone(),
        source: None,
    };
    let pipeline = |p: usize| Pipeline {
        id: (n * 100 + p + 1) as u64,
        r#ref: if p < 3 { head.clone() } else { branch(p + n) },
        sha: head_sha.clone(),
        status: STATES[p % STATES.len()],
        jobs: (0..12)
            .map(|j| job(n * 10_000 + p * 100 + j, j, p))
            .collect(),
        source: (p % 3 == 1).then(|| "merge_request_event".into()),
    };
    ((0..12).map(mr).collect(), (0..12).map(pipeline).collect())
}

const STATES: [Status; 6] = [
    Status::Failed,
    Status::Success,
    Status::Running,
    Status::Pending,
    Status::Manual,
    Status::Cancelled,
];

fn job(id: usize, j: usize, pipeline: usize) -> Job {
    let names = [
        "build",
        "integration-tests: [postgres-17, redis-7, node-24, chromium-headless]",
        "lint",
        "integration-tests: [postgres-17, redis-7, node-24, firefox-headless]",
    ];
    let stages = [
        "build",
        "test",
        "deploy-to-the-staging-cluster-of-every-region",
    ];
    Job {
        id: id as u64,
        name: names[j % 4].into(),
        stage: stages[j / 4].into(),
        status: STATES[(j + pipeline) % STATES.len()],
        log: format!("$ make\n{}", format!("{}\n", words(400)).repeat(60)),
        downstream: false,
    }
}
