//! The Agents page in Settings, and the scans that keep the UI's provider name and the login's
//! Keychain entry out of the sources.

use std::fs;
use std::path::Path;

use crate::common::*;
use detached_app::settings;
use detached_app::terminal::Terminals;
use detached_core::adapters::testutil::{self, Fixture};
use detached_core::adapters::{self, CLAUDE, CODEX, Config};
use gpui_kit::{TestAppContext, VisualTestContext};
use kernel::agents::Agents;

fn label(cx: &mut VisualTestContext, id: &str) -> Option<String> {
    cx.find(id.to_string())
        .and_then(|e| e.label().map(String::from))
}

fn wait_for(cx: &mut VisualTestContext, id: &str, text: &str) {
    wait_until(cx, |cx| label(cx, id).as_deref() == Some(text));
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
    wait_for(cx, "agents.codex.state", "Nothing at /nowhere/codex");
    wait_for(cx, "agents.claude.state", "Nothing at /nowhere/claude");
    let name = |id: &str, cx: &mut VisualTestContext| label(cx, &format!("agents.{id}.row"));
    assert_eq!(name("claude", cx).as_deref(), Some("Claude Agent"));
    assert_eq!(name("codex", cx).as_deref(), Some("Codex"));
    assert_eq!(name("antigravity", cx).as_deref(), Some("Antigravity"));
    assert!(
        cx.find("agents.claude.installer").is_none(),
        "a path of one's own is wrong, not missing"
    );
    assert!(cx.find("agents.claude.login").is_none());
    assert!(cx.find("agents.codex.login").is_none());
    cx.click("agents.codex.more");
    wait_for(cx, "agents.codex.adapter", "Not installed");
    cx.click("agents.check");
    wait_until(cx, |cx| cx.find("agents.codex.install").is_some());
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
    cx.click("agents.codex.install");
    wait_for(cx, "agents.codex.adapter", "Version 0.1.0");

    let mut fresh = f.entry(adapter, "0.2.0");
    fresh.published = adapters::today();
    f.publish(2, &[f.entry(adapter, "0.1.0"), fresh]);
    cx.click("agents.check");
    wait_for(cx, "agents.codex.install", "Update");
    assert_eq!(
        label(cx, "agents.codex.adapter").as_deref(),
        Some("Version 0.1.0"),
        "inside its cool-down"
    );
    cx.click("agents.codex.install");
    wait_for(cx, "agents.codex.adapter", "Version 0.2.0");
    wait_for(cx, "agents.codex.rollback", "Back to 0.1.0");
    cx.click("agents.codex.rollback");
    wait_for(cx, "agents.codex.adapter", "Version 0.1.0");
    let data = cx.sb.state.data_dir.clone();
    assert!(adapters::exe(&data, adapter, &"0.1.0".parse().unwrap()).is_file());
}

#[gpui_kit::test]
fn an_agent_that_is_not_there_says_how_to_install_it(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let on = Config {
            codex: true,
            antigravity: true,
            ..Config::default()
        };
        sb.state.set_block(adapters::BLOCK, on).unwrap();
        sb.state.env.write().unwrap().path.clear();
    });
    cx.update(|_, cx| settings::open(cx, "agents"));
    for id in ["claude", "codex", "antigravity"] {
        wait_for(cx, &format!("agents.{id}.state"), "Not installed");
        assert_eq!(
            label(cx, &format!("agents.{id}.installer")).as_deref(),
            Some("Install")
        );
    }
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
        "crates/kit/src",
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
fn a_login_runs_on_the_page_and_goes_once_it_worked(cx: &mut TestAppContext) {
    let cli = detached_core::testutil::claude::fake();
    let mut config_dir = None;
    let cx = &mut open_app_with(cx, |sb| config_dir = Some(claude(sb, &cli)));
    let out = config_dir.unwrap().join("fake-logged-out");
    let state = |cx: &mut VisualTestContext, end: &str| {
        wait_until(cx, |cx| {
            label(cx, "agents.claude.state").is_some_and(|l| l.ends_with(end))
        });
    };
    cx.update(|_, cx| settings::open(cx, "agents"));
    state(cx, "Logged in");
    assert!(cx.find("agents.claude.login").is_none());

    fs::write(&out, "").unwrap();
    cx.click("agents.claude.more");
    cx.click("agents.claude.rescan");
    state(cx, "Not logged in");
    cx.click("agents.claude.login");
    wait_until(cx, |cx| cx.find("console").is_some());
    let shells = cx.update(|_, cx| Terminals::global(cx).read(cx).docked.len());
    assert_eq!(shells, 0, "no tab of its own");
    assert!(cx.find("agents.claude.login").is_none());

    fs::remove_file(&out).unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    state(cx, "Logged in");
    assert!(cx.find("console").is_none());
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
    wait_for(cx, "agents.codex.state", "Nothing at /nowhere/codex");
    cx.click("agents.antigravity.enabled");
    wait_for(cx, "agents.antigravity.state", "Nothing at /nowhere/agy");
    assert!(cx.find("agents.antigravity.adapter").is_none());
    cx.click("agents.claude.enabled");
    wait_for(cx, "agents.claude.state", "Off");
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
    app.click("agents.claude.more");
    wait_for(app, "agents.claude.found", "Your own path");

    app.click("agents.claude.enabled");
    wait_for(app, "agents.claude.state", "Installed, turned off");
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
