use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use detached_core::api;
use detached_core::backend::StopReason;
use detached_core::git::files::TreeSettings;
use detached_core::git::testutil::Sandbox;
use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_core::os::now_ms;
use detached_core::processes::{self, Agents, Definition};
use detached_core::run_record::{Metrics, Store, TurnKind, TurnOutcome, TurnRecord};
use detached_core::sessions;
use detached_core::sessions::tasks::{self, Edit, State};
use detached_core::types::{AccountInput, Provider};
use detached_forge_fake::{Forge, JiraSeed};

use super::repos::{COMMITS, NAMES, usable};
use super::{TITLES, branch, deep, words, write};

/// Missions over one to seven repositories; the later ones are archived.
pub fn missions(sb: &Sandbox, repos: &[PathBuf]) {
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let usable: Vec<usize> = (0..NAMES.len()).filter(|n| usable(*n)).collect();
    let of = |m: usize| {
        let count = if m % 5 == 0 { 7 } else { 1 + m % 2 };
        let all = usable.len();
        (0..count).map(move |r| (m * 3 + r) % all)
    };
    // Git takes one worktree of a repository at a time.
    std::thread::scope(|s| {
        for (at, &n) in usable.iter().enumerate() {
            let of = &of;
            s.spawn(move || {
                let missions = (0..TITLES.len()).filter(|m| of(*m).any(|r| r == at));
                missions.for_each(|m| checkout(sb, &repos[n], n, m));
            });
        }
    });
    for (m, title) in TITLES.iter().enumerate() {
        let path = |r: usize| tree(sb, usable[r], m).display().to_string();
        let checkouts: Vec<_> = of(m).map(path).collect();
        let set = sessions::adopt(&sb.state, &ws, title, &checkouts).unwrap();
        std::thread::scope(|s| {
            for (part, path) in (0..3).zip(checkouts.iter().cycle()) {
                let turn = turn(m, part, &set.id);
                s.spawn(move || {
                    let store = Store::open(&sb.state, path.as_ref()).unwrap();
                    store.save_turn(&turn).unwrap();
                });
            }
        });
        if m == 0 {
            list(sb, &ws, &set.id);
        }
        if m >= 14 {
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
        }
    }
}

fn tree(sb: &Sandbox, n: usize, m: usize) -> PathBuf {
    sb.path(&format!("trees/{m}/{}", NAMES[n]))
}

fn checkout(sb: &Sandbox, repo: &Path, n: usize, m: usize) {
    let tree = tree(sb, n, m);
    std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
    let (path, name) = (tree.display().to_string(), branch(m + 200));
    sb.git(repo, &["worktree", "add", "-qb", &name, &path, "main"]);
    let retry = "pub fn delay(n: u32) -> u32 {\n    100 << n\n}\n";
    write(&tree, "src/retry.rs", retry);
    sb.git(&tree, &["commit", "-qam", COMMITS[m % COMMITS.len()]]);
    if m % 4 == 0 {
        (0..15).for_each(|i| write(&tree, &deep(i), "export const n = 1\n".repeat(i * 7 + 1)));
    }
}

fn turn(m: usize, part: usize, mission: &str) -> TurnRecord {
    let (provider, model) = match m % 3 {
        0 => ("claude", "claude-opus-5"),
        1 => ("codex", "gpt-6.2-sol"),
        _ => ("claude", super::agent::LONG_MODEL),
    };
    TurnRecord {
        id: format!("{m}-{part}"),
        session: format!("chat-{m}"),
        provider: provider.into(),
        kind: TurnKind::Chat,
        finished_at_ms: now_ms() as i64 - (m + part) as i64 * 86_400_000,
        metrics: Metrics {
            model: Some(model.into()),
            tokens: Some((9_840_000 + m as u64, 184_000)),
            cache_read: Some(123_456_789),
            cache_write: None,
            duration_ms: 24_000_000,
            limit_share: vec![],
        },
        outcome: TurnOutcome::Stopped(StopReason::EndTurn),
        cost: Some(1234.56 + m as f64),
        cost_per_turn: true,
        scope: None,
        effort: None,
        mission: Some(mission.into()),
    }
}

/// A list of tasks in every state.
fn list(sb: &Sandbox, ws: &str, mission: &str) {
    let states = [
        State::Done,
        State::Waiting,
        State::Stuck,
        State::Next,
        State::Later,
    ];
    for (i, title) in TITLES.iter().take(14).enumerate() {
        let state = states[i % states.len()];
        let title: String = title.chars().take(80).collect();
        tasks::edit(
            &sb.state,
            ws,
            mission,
            &Edit::add(title.trim().into(), state),
        )
        .unwrap();
        tasks::change_task(&sb.state, (ws, mission), i as u32 + 1, |t| {
            t.brief = words(500);
            t.check = "cargo test -p payments --test integration -- --nocapture settlement::international::reconciles_failed_attempts".into();
            t.paths = (0..6).map(deep).collect();
            match state {
                State::Waiting | State::Stuck => t.why = Some(words(260).into()),
                State::Done => t.report = Some(words(600)),
                _ => {}
            }
        })
        .unwrap();
    }
}

pub fn issues(sb: &Sandbox, forge: &Forge) {
    let mut seed = JiraSeed::sample();
    let kinds = [
        ("To Do", "1", "new"),
        ("In Progress", "3", "indeterminate"),
        ("In Review", "4", "indeterminate"),
        ("Done", "5", "done"),
    ];
    for (i, title) in TITLES.iter().enumerate() {
        let (status, id, category) = kinds[i % 4];
        let mut issue = seed.issues[0].clone();
        issue.key = format!("DET-{}", 1200 + i);
        issue.summary = (*title).into();
        issue.status = status.into();
        issue.status_id = id.into();
        issue.status_category = category.into();
        issue.reporter = Some("Somebody From The Partner Integrations Team".into());
        seed.boards[0].issue_keys.push(issue.key.clone());
        seed.boards[0].sprints[0].issue_keys.push(issue.key.clone());
        seed.issues.push(issue);
    }
    forge.seed_jira(seed);
    let account = JiraAccountInput {
        id: None,
        flavor: JiraFlavor::Cloud,
        base_url: forge.jira_cloud(),
        email: "dev@example.com".into(),
        label: "The tracker of the platform and payments teams, read and write".into(),
        token: Some("jira-cloud-token".into()),
    };
    jira::save_account(&sb.state, account).unwrap();
}

/// Ten of each: accounts, processes, environments, hidden files and workspaces.
pub fn settings(sb: &Sandbox, repo: &Path) {
    for i in 0..10 {
        let input = AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            base_url: format!("https://gitlab-{i}.platform-services.example.com/source-control"),
            username: "a-very-long-user-name-of-a-contractor".into(),
            label: format!("GitLab of the platform and payments teams, region {i}"),
            token: Some("token".into()),
        };
        api::save_account(&sb.state, input).unwrap();
        let process = Definition {
            name: format!("reconciliation-worker-of-the-international-settlement-{i}"),
            command: format!(
                "cargo run --release -p payments --bin worker -- --region {i} --config {}",
                deep(i)
            ),
            agents: Agents::Read,
            ..Definition::default()
        };
        processes::save(&sb.state, repo, &process).unwrap();
        let name = [
            "The platform and payments teams with everything they own",
            "Open source",
        ][i % 2];
        api::save_workspace(&sb.state, format!("{name} {i}"), None).unwrap();
    }
    let names = |i: usize| {
        let name = |v| format!("INTERNATIONAL_SETTLEMENT_PROVIDER_{i}_SERVICE_ACCOUNT_TOKEN_{v}");
        (0..10).map(name).collect()
    };
    let env = |i| {
        (
            format!("staging-cluster-of-the-region-{i}-with-production-data"),
            names(i),
        )
    };
    let env: BTreeMap<String, Vec<String>> = (0..10).map(env).collect();
    sb.state
        .set_block(detached_core::secrets::BLOCK, env)
        .unwrap();
    let files = TreeSettings {
        hidden: (0..10)
            .map(|i| format!("**/generated/{}", deep(i)))
            .collect(),
        ..TreeSettings::default()
    };
    sb.state.set_block("files", files).unwrap();
}
