//! The Agents page in Settings, and the scans that keep the UI's provider name and the login's
//! Keychain entry out of the sources.

use std::fs;
use std::path::Path;

use crate::common::*;
use detached_app::settings;
use detached_app::terminal::Terminals;
use detached_core::adapters::testutil::{self, Fixture};
use detached_core::adapters::{self, CLAUDE, CODEX, Config};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ScrollDelta, TestAppContext, VisualTestContext, point, px};
use kernel::agents::Agents;

fn label(cx: &mut VisualTestContext, id: &str) -> Option<String> {
    cx.find(id.to_string())
        .and_then(|e| e.label().map(String::from))
}

fn wait_for(cx: &mut VisualTestContext, id: &str, text: &str) {
    wait_until(cx, |cx| label(cx, id).as_deref() == Some(text));
}

fn scroll(cx: &mut VisualTestContext, dy: f32) {
    let delta = ScrollDelta::Pixels(point(px(0.), px(dy)));
    cx.update(|w, cx| w.scroll("settings.body", delta, cx));
}

#[gpui_kit::test]
fn the_agents_page_installs_updates_and_rolls_back_codexs_adapter(cx: &mut TestAppContext) {
    let missing = Config {
        cli: [
            (CLAUDE.id.into(), "/nowhere/claude".into()),
            (CODEX.id.into(), "/nowhere/codex".into()),
        ]
        .into(),
        codex: true,
        codex_acp: true,
        ..Config::default()
    };
    let cx = &mut open_app_with(cx, |sb| {
        sb.state.set_block(adapters::BLOCK, missing).unwrap();
    });
    let f = Fixture::new();
    let (url, key) = (f.url(), f.key.clone());
    cx.update(|_, cx| Agents::global(cx).update(cx, |a, _| (a.url, a.key) = (url, key)));
    let adapter = CODEX.adapter().unwrap();
    f.publish(1, &[f.entry(adapter, "0.1.0")]);
    cx.update(|_, cx| settings::open(cx, "agents"));
    wait_for(cx, "agents.codex.cli", "codex was not found.");
    wait_for(cx, "agents.claude.cli", "claude was not found.");
    let name = |id: &str, cx: &mut VisualTestContext| label(cx, &format!("agents.{id}.name"));
    assert_eq!(name("claude", cx).as_deref(), Some("Claude Agent"));
    assert_eq!(name("codex", cx).as_deref(), Some("Codex"));
    assert_eq!(name("antigravity", cx).as_deref(), Some("Antigravity"));
    assert!(cx.find("agents.claude.installer").is_some());
    assert!(cx.find("agents.claude.login").is_none());
    assert!(cx.find("agents.codex.login").is_none());
    wait_for(cx, "agents.codex.adapter", "codex-acp is not installed.");

    scroll(cx, -600.);
    cx.click("agents.check");
    wait_for(cx, "agents.catalog", "Adapters catalog 1.");
    assert_eq!(
        label(cx, "agents.codex.adapter").as_deref(),
        Some("codex-acp is not installed.")
    );
    assert_eq!(
        label(cx, "agents.codex.install").as_deref(),
        Some("Install")
    );
    assert!(cx.find("agents.claude.adapter").is_none());
    assert!(cx.find("agents.antigravity.adapter").is_none());
    assert!(
        cx.find("agents.claude.install").is_none(),
        "Claude has no adapter"
    );
    scroll(cx, 600.);
    cx.click("agents.codex.install");
    wait_for(cx, "agents.codex.adapter", "codex-acp 0.1.0");

    let mut fresh = f.entry(adapter, "0.2.0");
    fresh.published = adapters::today();
    f.publish(2, &[f.entry(adapter, "0.1.0"), fresh]);
    scroll(cx, -600.);
    cx.click("agents.check");
    wait_for(cx, "agents.catalog", "Adapters catalog 2.");
    wait_for(cx, "agents.codex.offer", "codex-acp 0.2.0 is available.");
    assert_eq!(
        label(cx, "agents.codex.adapter").as_deref(),
        Some("codex-acp 0.1.0"),
        "inside its cool-down"
    );
    scroll(cx, 600.);
    cx.click("agents.codex.install");
    let both = "codex-acp 0.2.0 · 0.1.0 kept for rollback";
    wait_for(cx, "agents.codex.adapter", both);
    cx.click("agents.codex.rollback");
    let back = "codex-acp 0.1.0 · 0.2.0 kept for rollback";
    wait_for(cx, "agents.codex.adapter", back);
    let data = cx.sb.state.data_dir.clone();
    assert!(adapters::exe(&data, adapter, &"0.1.0".parse().unwrap()).is_file());
}

/// Every Rust file under `dir`, but the test folders.
fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if path.is_dir() && name != "tests" {
            sources(&path, out);
        } else if name.ends_with(".rs") {
            let text = fs::read_to_string(&path).unwrap_or_default();
            out.push((path.display().to_string(), text));
        }
    }
}

fn repo() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn found(dirs: &[&str], needle: &str) -> Vec<String> {
    let mut files = vec![];
    for d in dirs {
        sources(&repo().join(d), &mut files);
    }
    assert!(!files.is_empty());
    files
        .into_iter()
        .filter(|(_, t)| t.contains(needle))
        .map(|(p, _)| p)
        .collect()
}

/// The SDK's branding guidelines: "Claude Agent", never the CLI's product name.
#[test]
fn the_ui_never_says_claude_code() {
    let name = ["Claude", " Code"].concat();
    let dirs = [
        "crates/app/src",
        "crates/render/src",
        "crates/ui/src",
        "crates/kernel/src",
        "crates/core/src",
    ];
    assert_eq!(found(&dirs, &name), Vec::<String>::new());
}

/// macOS keeps the login in this Keychain service; the host never reads it.
#[test]
fn the_keychain_login_is_named_only_in_tests() {
    let service = ["Claude Code", "-credentials"].concat();
    assert_eq!(found(&["crates"], &service), Vec::<String>::new());
}

#[gpui_kit::test]
fn the_agents_page_offers_login_after_the_cli_logs_out(cx: &mut TestAppContext) {
    let cli = detached_core::testutil::claude::fake();
    let mut config_dir = None;
    let cx = &mut open_app_with(cx, |sb| config_dir = Some(claude(sb, &cli)));
    cx.update(|_, cx| settings::open(cx, "agents"));
    wait_for(cx, "agents.claude.login-status", "Logged in");
    assert!(cx.find("agents.claude.login").is_none());

    fs::write(config_dir.unwrap().join("fake-logged-out"), "").unwrap();
    cx.click("agents.claude.rescan");
    wait_for(cx, "agents.claude.login-status", "Not logged in");
    assert_eq!(label(cx, "agents.claude.login").as_deref(), Some("Log in"));
}

#[gpui_kit::test]
fn the_login_runs_the_found_cli_in_a_terminal_tab(cx: &mut TestAppContext) {
    let bin = tempfile::tempdir().unwrap();
    let cli = testutil::fake_cli(bin.path(), "2.1.400");
    let config = Config {
        cli: [(CLAUDE.id.into(), cli.display().to_string())].into(),
        codex: false,
        ..Config::default()
    };
    let cx = &mut open_app_with(cx, |sb| {
        sb.state.set_block(adapters::BLOCK, config).unwrap();
    });
    cx.update(|_, cx| settings::open(cx, "agents"));
    let text = format!("claude 2.1.400 at {}", cli.display());
    wait_for(cx, "agents.claude.cli", &text);
    let off = label(cx, "agents.codex.login-status");
    assert_eq!(off.as_deref(), Some("Off"), "Codex stays listed, off");
    assert!(cx.find("agents.codex.login").is_none());
    assert!(cx.find("agents.claude.installer").is_none());
    cx.click("agents.claude.login");
    wait_until(cx, |cx| {
        let shells = cx.update(|_, cx| Terminals::global(cx).read(cx).docked.len());
        cx.find("settings").is_none() && shells == 1
    });
}

#[gpui_kit::test]
fn the_provider_switches_update_the_chat_picker_in_the_open_settings_dialog(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        sb.state
            .set_block(
                adapters::BLOCK,
                serde_json::json!({
                    "cli": {
                        "claude": "/nowhere/claude",
                        "codex": "/nowhere/codex",
                        "antigravity": "/nowhere/agy"
                    },
                    "future": 7
                }),
            )
            .unwrap();
    });
    cx.update(|_, cx| settings::open(cx, "agents"));
    cx.click("agents.codex.enabled");
    wait_for(cx, "agents.codex.cli", "codex was not found.");
    cx.click("agents.antigravity.enabled");
    wait_for(cx, "agents.antigravity.cli", "agy was not found.");
    assert!(cx.find("agents.antigravity.adapter").is_none());
    cx.click("agents.claude.enabled");
    wait_for(cx, "agents.claude.login-status", "Off");
    assert!(cx.find("agents.claude.cli").is_none());
    cx.click("settings.nav.chat");
    assert!(cx.find("chat.defaults.codex.model").is_some());
    assert!(cx.find("chat.defaults.antigravity.model").is_some());
    assert!(cx.find("chat.defaults.claude.model").is_none());
    assert_eq!(
        cx.settings(|s| s.other[adapters::BLOCK]["future"].clone()),
        7
    );
}

#[gpui_kit::test]
fn the_agents_page_scans_and_edits_the_selected_host(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use kernel::remote::{LinkState, Remote};
    use kernel::workspace::Workspace;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let bin = sb.path("bin");
    std::fs::create_dir(&bin).unwrap();
    let binary = testutil::fake_cli(&bin, "2.1.400");
    claude(&sb, &binary);
    let Sandbox { dir: _dir, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());

    let app = &mut open_app(cx);
    let remote =
        host.read(|host| app.update(|_, cx| Remote::loopback("home".into(), workspace, host, cx)));
    wait_until(app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));
    app.update(|_, cx| settings::open(cx, "agents"));
    wait_for(app, "agents.claude.found", binary.to_str().unwrap());

    app.click("agents.claude.enabled");
    wait_for(app, "agents.claude.login-status", "Off");
    assert!(app.find("agents.claude.cli").is_none());
    assert!(!host.read(|cx| {
        kernel::core(cx)
            .get_settings()
            .block::<Config>(adapters::BLOCK)
            .unwrap()
            .claude
    }));
    assert!(app.settings(|s| {
        s.block::<Config>(adapters::BLOCK)
            .unwrap_or_default()
            .claude
    }));
}

#[gpui_kit::test]
fn agent_host_tools_work_across_two_repos_without_moving_ui_current(cx: &mut TestAppContext) {
    use detached_core::adapters::CouncilStart;
    use detached_core::backend::{Kind, Spec};
    use detached_core::council::marks;
    use detached_core::processes::{self, Agents as ProcAgents, Definition, gate};
    use detached_core::sessions;
    use kernel::repo::Repo;
    use kernel::session::{Item, Session, State};
    use kernel::workspace::Workspace;
    use serde_json::{Value, json};

    let cli = detached_core::testutil::claude::fake();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &cli);
        sb.state
            .change_block(adapters::BLOCK, |c: &mut Config| {
                c.council = CouncilStart::Free
            })
            .unwrap();
        for name in ["api", "web"] {
            let r = crate::common::repo(sb, name);
            processes::save(
                &sb.state,
                &r,
                &Definition {
                    name: gate::NAME.into(),
                    command: format!("echo ok-{name}"),
                    agents: ProcAgents::Start,
                    ..Default::default()
                },
            )
            .unwrap();
            let path = r.canonicalize().unwrap().display().to_string();
            marks::mark_repo(&sb.state, &path).unwrap();
        }
    });
    wait_until(app, |cx| {
        cx.update(|_, cx| Workspace::get(cx).repos().len() == 2)
    });
    let repo_path = |name: &str, app: &mut VisualTestContext| {
        app.update(|_, cx| {
            Workspace::get(cx)
                .repos()
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .path
                .clone()
        })
    };
    let (api, web) = (repo_path("api", app), repo_path("web", app));

    // Unload web's status and write an untracked file to prove detached_read refreshes it on demand.
    std::fs::write(Path::new(&web).join("fresh.txt"), "hello\n").unwrap();
    app.update(|_, cx| Repo::update(cx, &web, |r, _| r.status = None));
    assert!(app.update(|_, cx| Repo::get(cx, &web).unwrap().status.is_none()));

    let chat = app.update(|_, cx| Session::open(Spec::new(&CLAUDE, &api, Kind::Chat), None, cx));
    wait_until(app, |cx| {
        cx.update(|_, cx| chat.read(cx).state == State::Idle)
    });
    let turn = |session: &gpui_kit::Entity<Session>, prompt: &str, app: &mut VisualTestContext| {
        let from = app.update(|_, cx| session.read(cx).items.len());
        app.update(|_, cx| session.update(cx, |s, cx| s.prompt(prompt.into(), cx)));
        wait_until(app, |cx| {
            cx.update(|_, cx| {
                let s = session.read(cx);
                s.state == State::Idle && s.items.len() > from + 1
            })
        });
        app.update(|_, cx| {
            session.read(cx).items[from..]
                .iter()
                .filter_map(|i| match i {
                    Item::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<String>()
        })
    };

    // 1. Unloaded `web` status loads on demand via detached_read without changing UI current (`api`).
    let status_read: Value = serde_json::from_str(&turn(
        &chat,
        &format!("query {{ repo(path: {web:?}) {{ branch status {{ changed }} }} }}"),
        app,
    ))
    .unwrap();
    assert!(status_read.get("errors").is_none(), "{status_read}");
    assert_eq!(status_read["data"]["repo"]["branch"], "main");
    assert_eq!(status_read["data"]["repo"]["status"]["changed"], 1);
    assert_eq!(
        app.update(|_, cx| Workspace::get(cx).current().map(String::from)),
        Some(api.clone())
    );

    // 2. Switching UI current to `web` does not change `workspace.current` for the `api` chat.
    app.workspace(|w, cx| w.set_current(Some(web.clone()), cx));
    assert_eq!(
        app.update(|_, cx| Workspace::get(cx).current().map(String::from)),
        Some(web.clone())
    );
    let current_read: Value = serde_json::from_str(&turn(
        &chat,
        "query { workspace { current { path } } }",
        app,
    ))
    .unwrap();
    assert_eq!(current_read["data"]["workspace"]["current"]["path"], api);

    // 3. detached_act defaults to `api` when repo is omitted and accepts explicit `web`.
    let default_gate: Value = serde_json::from_str(&turn(
        &chat,
        &format!("act {}", json!({"action": "gate", "args": {}})),
        app,
    ))
    .unwrap();
    assert_eq!(default_gate["passed"], true);
    assert!(
        default_gate["logQuery"]
            .as_str()
            .unwrap()
            .contains(&json!(api).to_string())
    );

    let web_gate: Value = serde_json::from_str(&turn(
        &chat,
        &format!("act {}", json!({"action": "gate", "args": {"repo": web}})),
        app,
    ))
    .unwrap();
    assert_eq!(web_gate["passed"], true);
    assert!(
        web_gate["logQuery"]
            .as_str()
            .unwrap()
            .contains(&json!(web).to_string())
    );

    // 4. Council started on `web` is returned by `councils(repo: web)` with its `repo` field.
    let council_act = json!({
        "action": "council",
        "args": {
            "mode": "dialectic",
            "repo": web,
            "over": {"question": "Cache?"},
            "intent": "choose",
            "focus": "latency"
        }
    });
    let started: Value =
        serde_json::from_str(&turn(&chat, &format!("act {council_act}"), app)).unwrap();
    let run_id = started["run"].as_str().unwrap().to_string();
    let web_councils: Value = serde_json::from_str(&turn(
        &chat,
        &format!("query {{ councils(repo: {web:?}) {{ run repo }} }}"),
        app,
    ))
    .unwrap();
    assert_eq!(
        web_councils["data"]["councils"],
        json!([{"run": run_id, "repo": web}])
    );
    let api_councils: Value = serde_json::from_str(&turn(
        &chat,
        &format!("query {{ councils(repo: {api:?}) {{ run repo }} }}"),
        app,
    ))
    .unwrap();
    assert_eq!(api_councils["data"]["councils"], json!([]));

    // 5. Multi-repo session chat has null `workspace.current` and rejects omitted `repo`.
    let ws = app.update(|_, cx| Workspace::get(cx).local_id().workspace.clone());
    let mut wts = vec![];
    for (name, main) in [("api", &api), ("web", &web)] {
        let wt = app.sb.path(&format!("{name}-session-wt"));
        app.sb.git(
            Path::new(main),
            &["worktree", "add", "-qb", "s-topic", wt.to_str().unwrap()],
        );
        wts.push(
            detached_core::os::canonical(&wt)
                .unwrap()
                .display()
                .to_string(),
        );
    }
    let set = app.update(|_, cx| sessions::adopt(kernel::core(cx), &ws, "Multi", &wts).unwrap());
    let scratch = app.update(|_, cx| {
        sessions::chat_root(kernel::core(cx), &ws, &set.id)
            .unwrap()
            .join("chat-0")
    });
    fs::create_dir_all(&scratch).unwrap();
    let spec = Spec::new(&CLAUDE, scratch.to_str().unwrap(), Kind::Chat);
    let multi = app.update(|_, cx| {
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    wait_until(app, |cx| {
        cx.update(|_, cx| multi.read(cx).state == State::Idle)
    });
    let multi_cur: Value = serde_json::from_str(&turn(
        &multi,
        "query { workspace { current { path } } }",
        app,
    ))
    .unwrap();
    assert_eq!(multi_cur["data"]["workspace"]["current"], Value::Null);
    let rejected = turn(
        &multi,
        &format!("act {}", json!({"action": "gate", "args": {}})),
        app,
    );
    assert!(
        rejected.contains("Specify repo")
            && rejected.contains(&wts[0])
            && rejected.contains(&wts[1]),
        "{rejected}"
    );
    assert_eq!(
        app.update(|_, cx| Workspace::get(cx).current().map(String::from)),
        Some(web)
    );
}
