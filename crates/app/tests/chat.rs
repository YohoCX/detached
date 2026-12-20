#[path = "chat/delivery.rs"]
mod delivery;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::common::*;
use detached_app::chat;
use detached_core::adapters::{BLOCK, CLAUDE, CODEX, Config, CouncilStart};
use detached_core::backend::{Model, Tool};
use detached_core::chat_settings::{self, Preset};
use gpui_kit::base::dock::{DockAreaState, PanelInfo, PanelState};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AppContext, ClipboardEntry, ClipboardItem, ExternalPaths, Image, ImageFormat, Role,
    ScrollDelta, SharedString, SystemNotificationResponse, TestAppContext, VisualTestContext,
    point, px, size,
};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::session::{Answer, Item, State as Run};
use serde_json::json;
use ui::menu;
use ui::theme::chat::{CONVERSATION, PROSE};

/// A turn that runs until it is stopped.
const HANG: &str = "say Working; wait never";
const ASK: &str = r#"ask Bash {"command":"rm -rf build"}"#;

#[gpui_kit::test]
fn a_host_chat_shows_the_full_permission_card_and_opens_host_files(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use kernel::chat as model;
    use kernel::remote::{LinkState, Remote};
    use kernel::workspace::Workspace;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let path = repo(&sb, "api")
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    sb.state.add_folder(None, path.clone()).unwrap();
    claude(&sb, &detached_core::testutil::claude::fake());
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let app = &mut open_app(cx);
    let remote = host
        .read(|server| app.update(|_, cx| Remote::loopback("Home".into(), ws.clone(), server, cx)));
    wait_until(app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let chat = host.update(|cx| {
        let chat = model::local(
            ws,
            detached_core::sessions::MAIN.into(),
            path.clone(),
            0,
            vec![],
            cx,
        );
        chat.update(cx, |c, cx| {
            assert!(c.send("say [Open the host readme](README.md#L1)", cx));
        });
        chat
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    let mirrored_state = |app: &mut VisualTestContext, state| {
        app.update(|_, cx| {
            model::find(&scope, detached_core::sessions::MAIN, &path, 0, cx)
                .is_some_and(|chat| chat.read(cx).state(cx) == state)
        })
    };
    let show_chat = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            Workspace::global(cx).update(cx, |w, cx| {
                w.show_in_scope(
                    scope.clone(),
                    detached_core::sessions::MAIN.into(),
                    Doc::Chat {
                        repo: path.clone(),
                        n: 0,
                    },
                    false,
                    cx,
                )
            })
        });
    };
    wait_until(app, |app| mirrored_state(app, model::State::Done));
    show_chat(app);
    click_agent_link(app, "Open the host readme");
    wait_until(app, |app| {
        app.update(|_, cx| {
            let w = Workspace::get(cx);
            w.scope().id() == &scope
                && matches!(w.shown(), Some(Doc::File(loc))
                    if loc.repo == path && loc.path == "README.md" && loc.line == Some(1))
        })
    });

    let command = format!("echo {}", "full command ".repeat(30).trim_end());
    let input = json!({"command": command, "description": "Run on the host"});
    host.update(|cx| {
        chat.update(cx, |c, cx| assert!(c.send(format!("ask Bash {input}"), cx)));
    });
    wait_until(app, |app| mirrored_state(app, model::State::Waiting));
    show_chat(app);

    wait_for_item(app, "waiting");
    let i = index_of(app, "waiting");
    assert_eq!(
        label(app, "chat.working").as_deref(),
        Some("Waiting for your response")
    );
    assert_eq!(
        label(app, ("chat.ask.input", i)),
        Some(format!("{command}\ndescription: Run on the host"))
    );
    assert!(label(app, ("chat.ask.place", i)).unwrap().contains("api"));
    assert_eq!(
        label(app, ("chat.ask.always", i)).as_deref(),
        Some("Always allows this exact command in this session.")
    );
    assert_eq!(label(app, ("chat.deny", i)).as_deref(), Some("Deny"));
    assert_eq!(
        label(app, ("chat.always", i)).as_deref(),
        Some("Always allow")
    );
    assert_eq!(label(app, ("chat.allow", i)).as_deref(), Some("Allow once"));
    assert!(app.find("chat.composer").is_some());
    app.press("secondary-w");
    wait_until(app, |app| app.find("doc.chat").is_none());
    host.read(|cx| assert_eq!(chat.read(cx).state(cx), model::State::Waiting));
    show_chat(app);
    wait_for_item(app, "waiting");
    let i = index_of(app, "waiting");
    app.click(("chat.allow", i));
    wait_until(app, |app| mirrored_state(app, model::State::Done));
    drop(remote);
    app.click("chat.composer");
    app.input("say from the remote composer");
    app.press("enter");
    assert_eq!(composer(app).value(), Some("say from the remote composer"));
    let remote = host.read(|server| {
        app.update(|_, cx| Remote::loopback("Home".into(), scope.workspace.clone(), server, cx))
    });
    wait_until(app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    assert_eq!(composer(app).value(), Some("say from the remote composer"));
    app.press("enter");
    wait_for_item(app, "from the remote composer");
    wait_until(app, |app| mirrored_state(app, model::State::Done));
    wait_until(app, |app| {
        try_composer(app).is_some_and(|c| c.value().is_none_or(str::is_empty))
    });

    let conductor = host.read(|cx| chat.read(cx).conversation(cx).unwrap().to_owned());
    pick(app, "chat.more", "New group: Group 1");
    wait_until(app, |app| {
        app.update(|_, cx| {
            kernel::inbox::Messages::in_scope(&scope, cx)
                .and_then(|view| view.group(&conductor))
                .is_some_and(|group| group.name == "Group 1")
        })
    });
    pick(app, "chat.more", "Wake on messages");
    wait_until(app, |app| {
        app.update(|_, cx| {
            kernel::inbox::Messages::in_scope(&scope, cx)
                .is_some_and(|view| view.saved.wake.contains(&conductor))
        })
    });
    app.update(|_, cx| assert!(kernel::inbox::Messages::get(cx).group(&conductor).is_none()));
    host.read(|cx| {
        assert!(
            kernel::inbox::Messages::get(cx)
                .saved
                .wake
                .contains(&conductor)
        )
    });
    host.update(|cx| model::close(&chat, cx));
}

fn open_bare(cx: &mut TestAppContext) -> TestApp {
    let mut app = open_app_with(cx, |sb| {
        solo_layout(sb);
        claude(sb, Path::new("/nowhere/claude"));
    });
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
    new_chat(&mut app);
    app
}

fn open(cx: &mut TestAppContext) -> TestApp {
    open_seeded(cx, |_| {})
}

/// The app on `fake_claude` once `seed` has filled the sandbox, with the solo repo's chat shown.
fn open_seeded(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox)) -> TestApp {
    let mut app = open_app_with(cx, |sb| {
        solo_layout(sb);
        claude(sb, &detached_core::testutil::claude::fake());
        seed(sb);
    });
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
    new_chat(&mut app);
    app
}

fn open_layout(cx: &mut TestAppContext) -> TestApp {
    open_seeded_layout(cx, |_| {})
}

fn open_seeded_layout(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox)) -> TestApp {
    let mut app = open_app_with(cx, |sb| {
        layout(sb);
        claude(sb, &detached_core::testutil::claude::fake());
        seed(sb);
    });
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
    new_chat(&mut app);
    app
}

fn warm(sb: &Sandbox) {
    Preset::save(&sb.state, |preset| {
        preset.choices("claude").models = ["default", "haiku", "sonnet", "opus", "old"]
            .map(|id| Model {
                value: id.into(),
                resolved: Some(format!("claude-{id}-9")),
                label: id.into(),
                auto: id != "old",
                efforts: if id == "old" {
                    vec![]
                } else {
                    vec!["low".into(), "high".into()]
                },
            })
            .into();
        let codex = preset.choices("codex");
        codex.models = [
            ("gpt-5.5", "GPT-5.5"),
            ("gpt-5.5-mini", "GPT-5.5 mini"),
            ("die", "Die"),
        ]
        .map(|(id, name)| Model {
            value: id.into(),
            label: name.into(),
            ..Model::default()
        })
        .into();
        codex.efforts = ["low", "medium", "high"].map(String::from).into();
    })
    .unwrap();
}

/// `fake_claude`'s settings: its account, limits, context and what it lacks.
fn fake(sb: &Sandbox, v: serde_json::Value) {
    std::fs::write(sb.path("claude/fake.json"), v.to_string()).unwrap();
}

/// The CLI's project folder of `cwd`, where its transcripts are.
fn project(sb: &Sandbox, cwd: &Path) -> PathBuf {
    let cwd = std::fs::canonicalize(cwd).unwrap().display().to_string();
    let cwd = cwd.trim_start_matches(r"\\?\");
    let name: String = (cwd.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    sb.path("claude/projects").join(name)
}

/// A past conversation `id` in `cwd`, titled `title`, in which "fix it" was answered "fixed", last
/// written `age` seconds ago.
fn past(sb: &Sandbox, cwd: &Path, id: &str, title: &str, age: u64) -> PathBuf {
    detached_core::chat_index::created(&sb.state, id, "claude").unwrap();
    let dir = project(sb, cwd);
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [
        json!({"type": "user", "uuid": format!("{id}-1"), "parentUuid": null, "sessionId": id,
            "message": {"role": "user", "content": "fix it"}}),
        json!({"type": "assistant", "uuid": format!("{id}-2"), "parentUuid": format!("{id}-1"),
            "sessionId": id, "message": {"role": "assistant",
                "content": [{"type": "text", "text": "fixed"}]}}),
        json!({"type": "custom-title", "customTitle": title, "sessionId": id}),
    ];
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let file = dir.join(format!("{id}.jsonl"));
    std::fs::write(&file, text).unwrap();
    let at = SystemTime::now() - Duration::from_secs(age);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(at)
        .unwrap();
    file
}

/// The id of chat `n`'s session on the solo repo.
fn id(cx: &mut TestApp, n: u32) -> String {
    let solo = cx.sb.solo().display().to_string();
    let id = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let chat = chat::find(&solo, n, cx)?;
            chat.read(cx).current()?.read(cx).id.clone()
        })
    };
    wait_until(cx, |cx| id(cx).is_some());
    id(cx).unwrap()
}

/// The drawn items' labels by their place in the feed; the list leaves rows off screen out, as "".
fn items(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        let mut max = None;
        let mut found = Vec::new();
        for e in w.elements() {
            if let Some(gpui_kit::ElementId::NamedInteger(name, i)) = e.path().last()
                && name.as_ref() == "chat.item"
            {
                let i = *i as usize;
                max = Some(max.map_or(i, |m: usize| m.max(i)));
                found.push((i, e.label().unwrap_or_default().to_string()));
            }
        }
        let Some(max) = max else {
            return vec![];
        };
        let mut all = vec![None; max + 1];
        for (i, label) in found {
            all[i].get_or_insert(label);
        }
        all.into_iter().map(Option::unwrap_or_default).collect()
    })
}

fn say(cx: &mut VisualTestContext, text: &str) {
    cx.input(text);
    cx.press("enter");
}

/// Sends a large fake-agent script without simulating thousands of keystrokes.
fn send_script(cx: &mut VisualTestContext, text: &str) {
    cx.update(|_, cx| {
        let Some(Doc::Chat { repo, n }) = kernel::workspace::Workspace::get(cx).shown() else {
            panic!("no chat shown");
        };
        let chat = chat::find(repo, *n, cx).expect("shown chat");
        chat.update(cx, |c, cx| assert!(c.send(text, cx)));
    });
    settle(cx);
}

fn try_composer(cx: &mut VisualTestContext) -> Option<ElementSnapshot> {
    let scope = gpui_kit::ElementId::from("chat.composer");
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .rfind(|e| e.path().contains(&scope))
    })
}

fn composer(cx: &mut VisualTestContext) -> ElementSnapshot {
    try_composer(cx).expect("chat.composer")
}

#[track_caller]
fn wait_for_item(cx: &mut VisualTestContext, wanted: &str) {
    wait_until(cx, |cx| items(cx).iter().any(|i| i.contains(wanted)));
}

/// Waits for `HANG`'s turn to say it works.
fn working(cx: &mut VisualTestContext) {
    wait_until(cx, |cx| items(cx).iter().any(|i| i == "Working"));
}

fn idle(cx: &mut VisualTestContext) {
    wait_until(cx, |cx| cx.find("chat.stop").is_none());
}

#[track_caller]
fn conductor_idle(cx: &mut VisualTestContext) {
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let Some(Doc::Chat { repo, n }) = kernel::workspace::Workspace::get(cx).shown() else {
                return false;
            };
            chat::find(repo, *n, cx).is_some_and(|chat| !chat.read(cx).busy(cx))
        })
    });
    assert!(cx.find("chat.stop").is_some());
}

#[track_caller]
fn index_of(cx: &mut VisualTestContext, wanted: &str) -> usize {
    let mut found = None;
    wait_until(cx, |cx| {
        found = items(cx).iter().position(|i| i.contains(wanted));
        found.is_some()
    });
    found.unwrap()
}

/// The open drawn menu's item `label`, by its place among the menu's rows.
fn menu_item(cx: &mut VisualTestContext, label: &str) -> Option<usize> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        let item = |n: usize| w.try_find(("menu.item", n));
        (0..64).find(|&n| item(n).is_some_and(|e| e.label() == Some(label)))
    })
}

/// Opens `trigger`'s drawn menu and picks `label` in it.
fn pick(cx: &mut VisualTestContext, trigger: &'static str, label: &str) {
    if trigger == "pane.new" && cx.find("pane.new").is_none() {
        cx.click("sessions.row.main");
    }
    cx.click(trigger);
    let n = menu_item(cx, label).unwrap_or_else(|| panic!("{label} in {trigger}"));
    cx.click(("menu.item", n));
}

fn new_chat(cx: &mut VisualTestContext) {
    if cx.workspace(|w, _| w.session_id() == detached_core::sessions::MAIN) {
        let name = cx.workspace(|w, _| w.name_of(w.session_current().unwrap()).to_string());
        pick(cx, "pane.new", "New chat in a repo…");
        if cx.find("palette").is_some() {
            cx.input(&name);
            cx.press("enter");
        }
    } else {
        pick(cx, "pane.new", "New chat");
    }
}

fn with_saved_chats(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox)) -> TestApp {
    open_seeded_layout(cx, |sb| {
        seed(sb);
        let mut layouts = json!({});
        for ws in sb.state.get_settings().workspaces {
            let sets = detached_core::sessions::list(&sb.state, &ws.id)
                .unwrap()
                .sets;
            for session in std::iter::once("main").chain(sets.iter().map(|s| s.id.as_str())) {
                let doc = Doc::Tool {
                    name: "chats".into(),
                    tab: "tab.chats".into(),
                };
                let panel = PanelState {
                    info: PanelInfo::panel(
                        json!({"doc": doc, "keep": true, "workspace": ws.id, "session": session}),
                    ),
                    ..PanelState::new("doc")
                };
                let dock = DockAreaState {
                    version: Some(2),
                    center: PanelState {
                        info: PanelInfo::tabs(0),
                        children: vec![panel],
                        ..PanelState::new("TabPanel")
                    },
                    ..Default::default()
                };
                layouts[format!("session.{}.{session}.layout", ws.id)] =
                    json!({"dock": dock, "focus": 0});
            }
        }
        write(&sb.state.config_dir, [("ui.json", layouts.to_string())]);
    })
}

fn label(cx: &mut VisualTestContext, id: impl Into<gpui_kit::ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn description(cx: &mut VisualTestContext, id: impl Into<gpui_kit::ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.description().map(String::from))
}

fn set_cli(cx: &mut VisualTestContext, cli: &Path) {
    let cli = [(CLAUDE.id.into(), cli.display().to_string())].into();
    let config = Config {
        cli,
        ..Config::default()
    };
    cx.update(|_, cx| kernel::core(cx).set_block(BLOCK, config).unwrap());
}

#[gpui_kit::test]
fn turning_off_a_provider_keeps_its_open_chat_and_blocks_new_ones(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "say Before disabling");
    wait_for_item(cx, "Before disabling");
    idle(cx);
    let original = cx.workspace(|w, _| w.shown().cloned());
    cx.update(|_, cx| detached_app::settings::open(cx, "agents"));
    cx.click("agents.claude.enabled");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.block::<Config>(BLOCK)
                .is_some_and(|config| !config.shows(&CLAUDE))
        })
    });
    cx.update(|_, cx| detached_app::settings::close(cx));
    new_chat(cx);
    assert_eq!(cx.workspace(|w, _| w.shown().cloned()), original);
    cx.click("chat.input");
    say(cx, "say After disabling");
    wait_for_item(cx, "After disabling");
}

#[gpui_kit::test]
fn disabling_the_selected_provider_keeps_the_first_message_in_the_composer(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, codex);
    cx.click("chat.provider.pick");
    wait_until(cx, |cx| {
        description(cx, ("chat.agent", 1usize)).as_deref() == Some("Logged in")
    });
    cx.click(("chat.agent", 1usize));
    cx.input("hello");

    cx.update(|_, cx| detached_app::settings::open(cx, "agents"));
    cx.click("agents.codex.enabled");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            s.block::<Config>(BLOCK)
                .is_some_and(|config| !config.shows(&CODEX))
        })
    });
    cx.update(|_, cx| detached_app::settings::close(cx));
    assert_eq!(label(cx, "chat.name").as_deref(), Some("Codex"));
    cx.click("chat.input");
    cx.press("enter");
    assert_eq!(composer(cx).value(), Some("hello"));
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
    assert!(cx.activity(|a, _| {
        a.message
            .as_ref()
            .is_some_and(|m| m.text.contains("Select an enabled provider"))
    }));

    cx.click("chat.provider.pick");
    cx.click(("chat.agent", 0usize));
    assert_eq!(label(cx, "chat.name").as_deref(), Some(CLAUDE.name));
    cx.click("chat.send");
    wait_for_item(cx, "said hello");
}

/// A catalog whose floor for `claude` is `min`, as the last fetch stored it.
fn floor(sb: &Sandbox, min: &str) {
    let catalog = json!({"serial": 1, "adapters": [], "cli": [{"name": "claude", "min_cli": min}]});
    let file = sb.state.data_dir.join("adapters/catalog.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, catalog.to_string()).unwrap();
}

#[gpui_kit::test]
fn without_a_cli_it_says_how_to_get_one(cx: &mut TestAppContext) {
    let cx = &mut open_bare(cx);
    say(cx, "hello");
    wait_for_item(cx, "has no CLI: see the Agents page");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello"))
    });
    assert_eq!(label(cx, "doc.chat").as_deref(), Some("New chat"));
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));
    // One below the floor runs, with a warning that points to the same page.
    floor(&cx.sb, "2.1.500");
    set_cli(cx, &detached_core::testutil::claude::fake());
    cx.press("enter");
    wait_for_item(cx, "needs claude 2.1.500 or newer; this one is 2.1.400");
    wait_for_item(cx, "said hello");
    assert!(
        items(cx)
            .iter()
            .any(|i| i.contains("2.1.400. Update it: see the Agents page."))
    );
}

#[gpui_kit::test]
fn a_message_is_answered_and_the_turn_ends(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let context = json!({"totalTokens": 50000, "maxTokens": 200000,
            "categories": [{"name": "Messages", "tokens": 50000}]});
        fake(sb, json!({"context": context}));
    });
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let got = items(cx);
    assert_eq!(
        got[..2],
        ["You: hello", "said hello"],
        "the deltas became the text"
    );
    assert!(
        got[2].starts_with("sonnet · Done in "),
        "and the turn says how long it took: {got:?}"
    );
    assert_eq!(got.len(), 3);
    // Usage comes after the turn's end.
    cx.click("chat.more");
    wait_until(cx, |cx| {
        cx.find("chat.usage")
            .and_then(|e| e.label().map(String::from))
            == Some("Context 25%".into())
    });
}

#[gpui_kit::test]
fn enter_does_not_send_an_empty_message_or_during_a_turn(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.press("enter");
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));
    say(cx, HANG);
    working(cx);
    say(cx, "second");
    assert_eq!(items(cx).len(), 2, "the second message waits in the box");
}

#[gpui_kit::test]
fn an_opened_chat_starts_nothing_until_the_first_message(cx: &mut TestAppContext) {
    let mut app = open_seeded(cx, |sb| {
        codex(sb);
        warm(sb);
    });
    let no_session = |cx: &mut VisualTestContext| {
        settle(cx);
        cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
    };
    no_session(&mut app);
    pick(&mut app, "chat.model", "haiku");
    assert_eq!(
        description(&mut app, "chat.model").as_deref(),
        Some("haiku")
    );
    no_session(&mut app);

    app.update(|_, cx| detached_app::settings::open(cx, "chat"));
    app.click("chat.defaults.claude.model");
    app.click("option:opus");
    app.click("chat.defaults.save");
    wait_until(&mut app, |cx| {
        cx.settings(|s| Preset::read(s).providers["claude"].model.as_deref() == Some("opus"))
    });
    app.update(|_, cx| detached_app::settings::close(cx));
    assert_eq!(
        description(&mut app, "chat.model").as_deref(),
        Some("haiku")
    );
    no_session(&mut app);

    app.click("chat.provider.pick");
    wait_until(&mut app, |cx| {
        description(cx, ("chat.agent", 1usize)).as_deref() == Some("Logged in")
    });
    app.click(("chat.agent", 1usize));
    assert_eq!(label(&mut app, "chat.name").as_deref(), Some("Codex"));
    no_session(&mut app);

    let repo = app.sb.solo().display().to_string();
    app.update(|_, cx| {
        chat::find(&repo, 0, cx)
            .unwrap()
            .update(cx, |s, cx| s.reset(cx));
    });
    assert_eq!(description(&mut app, "chat.model").as_deref(), Some("opus"));
    no_session(&mut app);

    app.workspace(|w, cx| w.show(Doc::Mr { repo, number: 1 }, cx));
    assert!(app.find("chat").is_none());
    no_session(&mut app);
    back_to_chat(&mut app);
    assert!(app.find("chat").is_some());
    no_session(&mut app);

    // A quit flushes ui.json; removing the window does not.
    app.update(|w, cx| {
        kernel::ui_state::flush(cx);
        w.remove_window();
    });
    settle(&app);
    let mut restarted = TestAppContext::single();
    let cx = &mut boot_app(&mut restarted, &app.sb);
    cx.click(SharedString::from(format!(
        "sessions.chat.main.{}.0",
        app.sb.solo().display()
    )));
    wait_until(cx, |cx| cx.find("chat").is_some());
    assert_eq!(label(cx, "doc.chat").as_deref(), Some("New chat"));
    no_session(cx);
    cx.click("chat.input");
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 1));
}

#[gpui_kit::test]
fn the_bar_shows_the_cached_plan_and_live_limits_after_send(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let limits = json!({
            "five_hour": {"utilization": 34, "resets_at": "2099-01-01T00:00:00Z"},
            "seven_day": {"utilization": 17, "resets_at": "2099-01-03T00:00:00Z"},
        });
        let account = json!({"apiProvider": "firstParty", "subscriptionType": "max"});
        fake(
            sb,
            json!({"account": account, "rate_limits": limits, "init_wait": "go"}),
        );
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"claude": {"account": {"plan": "Claude Pro"}}}}),
            )
            .unwrap();
    });
    wait_until(cx, |cx| {
        label(cx, "chat.provider").as_deref() == Some("Claude Pro")
    });
    assert!(cx.find("chat.limit.Week").is_none());
    say(cx, "hello");
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let preset = Preset::read(s);
            preset.providers["claude"]
                .account
                .as_ref()
                .is_some_and(|a| a.plan == "Claude Max")
        })
    });
    wait_for_item(cx, "said hello");
    idle(cx);
    // Locked provider leaves the bar; healthy limits stay in More and the left rail.
    assert!(cx.find("chat.provider").is_none());
    assert!(cx.find("chat.limit.Week").is_none());
    assert!(cx.find("chat.limit.5h").is_none());
    cx.click("chat.more");
    wait_until(cx, |cx| label(cx, "chat.limit.Week").is_some());
    assert_eq!(
        label(cx, "chat.more.provider").as_deref(),
        Some("Claude Max")
    );
    assert_eq!(label(cx, "chat.limit.5h").as_deref(), Some("5h 66% left"));
    assert!(description(cx, "chat.limit.5h").is_some_and(|tip| tip.contains("Resets in")));
    assert_eq!(
        label(cx, "chat.limit.Week").as_deref(),
        Some("Week 83% left")
    );
    assert!(description(cx, "chat.limit.Week").is_some_and(|tip| tip.contains("Resets in")));
    let fill = cx.update(|w, _| {
        w.within("chat.limit.Week")
            .find("chat.meter.fill")
            .bounds()
            .size
            .width
    });
    assert!(
        (fill - px(48. * 0.83)).abs() < px(1.),
        "fill width: {fill:?}"
    );
    cx.press("escape");
    cx.click("chat.send");

    // Low limits (<= 10% left) surface inline in the bar and move into More when narrow.
    let low_limits = json!({
        "five_hour": {"utilization": 92, "resets_at": "2099-01-01T00:00:00Z"},
        "seven_day": {"utilization": 94, "resets_at": "2099-01-03T00:00:00Z"},
    });
    fake(
        &cx.sb,
        json!({"account": {"subscriptionType": "max"}, "rate_limits": low_limits}),
    );
    new_chat(cx);
    say(cx, "low");
    wait_for_item(cx, "said low");
    idle(cx);
    wait_until(cx, |cx| label(cx, "chat.limit.Week").is_some());
    let track = cx.update(|w, _| w.within("chat.limit.Week").try_find("chat.meter.fill"));
    assert!(track.is_none(), "the bar's Week is text alone");
    assert_eq!(label(cx, "chat.limit.5h").as_deref(), Some("5h 8% left"));
    cx.click("chat.more");
    assert!(description(cx, "chat.more.limit.5h").is_some_and(|tip| tip.contains("Resets in")));
    assert!(description(cx, "chat.more.limit.Week").is_some_and(|tip| tip.contains("Resets in")));
    cx.press("escape");

    cx.simulate_resize(size(px(580.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.limit.Week").is_none());
    assert!(cx.find("chat.limit.5h").is_none());
    assert!(cx.find("chat.model").is_some());
    cx.click("chat.more");
    assert_eq!(label(cx, "chat.limit.5h").as_deref(), Some("5h 8% left"));
    assert_eq!(
        label(cx, "chat.limit.Week").as_deref(),
        Some("Week 6% left")
    );
    cx.press("escape");
    cx.click("chat.send");

    // A different account has no windows until it reports them.
    for fake_json in [
        json!({"account": {"subscriptionType": "pro"}, "rate_limits": null}),
        json!({"account": {"subscriptionType": "team"}, "lacks": ["get_usage"]}),
    ] {
        fake(&cx.sb, fake_json);
        new_chat(cx);
        say(cx, "hello");
        wait_for_item(cx, "said hello");
        idle(cx);
        cx.click("chat.more");
        assert!(cx.find("chat.limit.5h").is_none());
        assert!(cx.find("chat.limit.Week").is_none());
        assert!(cx.find("chat.more.limit.Week").is_none());
        cx.press("escape");
        cx.click("chat.send");
    }
}

#[gpui_kit::test]
fn the_provider_menu_is_anchored_lists_disabled_agents_and_locks_after_send(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    cx.click("chat.provider.pick");
    wait_until(cx, |cx| {
        description(cx, ("chat.agent", 0usize)).as_deref() == Some("Logged in")
    });
    let menu = cx.find("chat.provider.options").unwrap().bounds();
    let trigger = cx.find("chat.provider.pick").unwrap().bounds();
    assert!(menu.bottom() <= trigger.top());
    assert_eq!(
        cx.find(("chat.agent", 0usize)).unwrap().selected(),
        Some(true)
    );
    assert_eq!(
        description(cx, ("chat.agent", 1usize)).as_deref(),
        Some("Off")
    );
    assert_eq!(
        cx.find(("chat.agent", 1usize)).unwrap().disabled(),
        Some(true)
    );
    cx.press("escape");
    assert!(cx.find("chat.provider.options").is_none());
    cx.press("enter");
    cx.press("down");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("settings.agents").is_some());
    cx.update(|_, cx| detached_app::settings::close(cx));
    cx.click("chat.provider.pick");
    cx.press("enter");
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    assert!(cx.find("chat.provider.pick").is_none());
    assert!(cx.find("chat.name").is_none());
    cx.update(|w, cx| w.hover("chat.model", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains(CLAUDE.name)),
            "locked provider stays in model tooltip"
        );
    });
}

#[gpui_kit::test]
fn the_pickers_are_titled_and_send_stays_in_the_card_at_any_width(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        let limits = json!({"seven_day": {"utilization": 92}});
        fake(sb, json!({"rate_limits": limits}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    for (id, title, value) in [
        ("chat.model", "Model", "Default"),
        ("chat.effort", "Effort", "Default"),
        ("chat.mode", "Permissions", "Auto"),
    ] {
        assert_eq!(label(cx, id).as_deref(), Some(title));
        assert_eq!(description(cx, id).as_deref(), Some(value), "{id}");
    }
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    for (width, week, model) in [
        (1400., true, true),
        (580., false, true),
        (480., false, false),
    ] {
        cx.simulate_resize(size(px(width), px(900.)));
        wait_until(cx, |cx| {
            cx.find("chat.limit.Week").is_some() == week && cx.find("chat.model").is_some() == model
        });
        let bounds = |cx: &mut VisualTestContext, id| cx.find(id).unwrap().bounds();
        let (more, send) = (bounds(cx, "chat.more"), bounds(cx, "chat.send"));
        assert!(more.right() <= send.left(), "{width}");
        assert!(
            send.right() <= bounds(cx, "chat.composer").right(),
            "{width}"
        );
    }
}

#[gpui_kit::test]
fn the_composer_stays_with_its_content_in_empty_and_active_chats(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(2000.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat")
            .is_some_and(|e| e.bounds().size.width > px(1400.))
    });
    let pane = cx.find("chat").unwrap().bounds();
    let new_input = cx.find("chat.composer").unwrap().bounds();
    let hint = cx.find("chat.empty").unwrap().bounds();
    assert!(pane.bottom() - new_input.bottom() < px(20.));
    assert!(hint.bottom() <= new_input.top() && new_input.top() - hint.bottom() < px(64.));
    assert_eq!(label(cx, "chat.checkout").as_deref(), Some("solo"));
    let prose = "The checkout is ready to review. ".repeat(8);
    let prose = prose.trim_end();
    let headings = "Checkout | Branch | Change | Scope | Status | Notes | Owner | Reviewed";
    let table = format!("| {headings} |\n|{}\n| {headings} |", " --- |".repeat(8));
    let reply = format!("{prose}\n\n{table}");
    say(cx, &format!("say {reply}"));
    wait_until(cx, |cx| items(cx).iter().any(|item| item == &reply));
    idle(cx);
    let row = items(cx).iter().position(|item| item == &reply).unwrap();

    let check_widths = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            let composer = w.find("chat.composer").bounds();
            let row = ("chat.item", row).into();
            let drawn = texts(w);
            let mut reply = drawn.iter().filter(|t| t.path().contains(&row));
            let paragraph = reply.find(|t| t.text() == prose).unwrap().bounds();
            assert_eq!(paragraph.left(), composer.left());
            assert!(paragraph.right() <= (composer.left() + PROSE).min(composer.right()));

            let heading = reply.find(|t| t.text() == "Checkout").unwrap().bounds();
            let scale = w.scale_factor();
            let heading = heading.scale(scale);
            let composer = composer.scale(scale);
            let table = w
                .painted_quads()
                .into_iter()
                .find(|q| {
                    q.border_color == ui::theme(cx).line
                        && q.border_widths.left.as_f32() > 0.
                        && q.border_widths.right.as_f32() > 0.
                        && q.bounds.top() <= heading.top()
                        && q.bounds.bottom() >= heading.bottom()
                        && q.bounds.left() == composer.left()
                })
                .unwrap();
            assert_eq!(table.bounds.right(), composer.right());
        })
    };
    let composer = cx.find("chat.composer").unwrap().bounds();
    let pane = cx.find("chat").unwrap().bounds();
    assert_eq!(
        composer.left() - pane.left(),
        pane.right() - composer.right()
    );
    assert_eq!(composer.size.width, CONVERSATION);
    assert_eq!(new_input.size.width, CONVERSATION);
    assert_eq!(composer.bottom(), new_input.bottom());
    let last_ix = items(cx).len() - 1;
    let last = cx.find(("chat.item", last_ix)).unwrap().bounds();
    assert!(last.bottom() <= composer.top() && composer.top() - last.bottom() < px(96.));
    assert!(pane.bottom() - composer.bottom() < px(20.));
    let outgoing = cx.find(("chat.item", 0usize)).unwrap().bounds();
    assert_eq!(outgoing.right(), composer.right());
    check_widths(cx);

    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitRight"));
    cx.simulate_resize(size(px(740.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat")
            .is_some_and(|e| e.bounds().size.width < px(380.))
    });
    let composer = cx.find("chat.composer").unwrap().bounds();
    wait_until(cx, |cx| {
        cx.find(("chat.item", last_ix))
            .is_some_and(|e| e.bounds().bottom() <= composer.top())
    });
    check_widths(cx);
    for id in ["chat.mode", "chat.more", "chat.send"] {
        let button = cx.find(id).unwrap();
        assert!(button.visible(), "{id}");
        assert!(button.bounds().right() <= composer.right(), "{id}");
    }
}

#[gpui_kit::test]
fn the_scrolled_transcript_stays_below_the_tab_strip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    send_script(cx, &format!("say {}last line", "line\n".repeat(60)));
    wait_for_item(cx, "last line");
    idle(cx);

    let scroll = |cx: &mut VisualTestContext, dy| {
        cx.update(|w, cx| {
            w.scroll("chat.items", ScrollDelta::Pixels(point(px(0.), px(dy))), cx);
        });
    };
    let first = ("chat.item", 0usize);
    scroll(cx, 4000.);
    assert!(cx.find(first).unwrap().visible());
    scroll(cx, -60.);
    // The list may leave a row off screen undrawn; drawn, it stays hidden above the transcript.
    let top = cx.find("chat.items").unwrap().bounds().top();
    let item = cx.find(first);
    assert!(item.is_none_or(|i| i.bounds().bottom() <= top && !i.visible()));
}

#[gpui_kit::test]
fn a_narrow_composer_moves_model_and_effort_into_more(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, warm);
    cx.simulate_resize(size(px(1400.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.model").is_some());
    cx.simulate_resize(size(px(700.), px(800.)));
    settle(cx);
    assert!(
        cx.find("chat.model").is_some(),
        "compact composer keeps Model inline at 700px"
    );
    cx.simulate_resize(size(px(560.), px(800.)));
    wait_until(cx, |cx| cx.find("chat.model").is_none());
    for id in ["chat.provider.pick", "chat.mode", "chat.send"] {
        assert!(cx.find(id).unwrap().visible(), "{id}");
    }
    cx.click("chat.more");
    wait_until(cx, |cx| {
        menu_item(cx, "sonnet").is_some() && menu_item(cx, "High").is_some()
    });
    assert!(cx.find("chat.model").is_none());
    assert!(cx.find("chat.effort").is_none());
    cx.press("escape");
    cx.simulate_resize(size(px(1400.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat.model").is_some() && cx.find("chat.effort").is_some()
    });
}

#[gpui_kit::test]
fn a_turn_s_tools_fold_into_one_line_and_a_command_s_output_opens_on_a_click(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    say(cx, "tools");
    wait_for_item(cx, "Edit README.md ok");
    let group = ("chat.group", 1usize);
    assert_eq!(
        label(cx, group).as_deref(),
        Some("3 actions · Run ×2, Edit")
    );
    assert!(
        items(cx).iter().any(|i| i == "Edit README.md ok"),
        "open, as one failed"
    );
    let echo = index_of(cx, "Run echo a ok");
    cx.click(("chat.item", echo));
    assert_eq!(label(cx, ("chat.output", echo)).as_deref(), Some("a"));
    cx.click(group);
    assert!(cx.find(("chat.item", echo)).is_none(), "folded");
    idle(cx);
    let end = label(cx, ("chat.item", 4usize)).unwrap();
    assert!(
        end.contains("Done in ") && !end.contains("actions"),
        "{end}"
    );
}

#[gpui_kit::test]
fn the_answer_copies_from_under_the_turn(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "Done in");
    let end = index_of(cx, "Done in");
    // The copy button shows on hover.
    cx.update(|w, cx| w.hover(("chat.item", end), cx));
    cx.click(("chat.copy", end));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("said hello"));
}

#[gpui_kit::test]
fn tools_and_blocks_show_in_the_feed(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "tools");
    wait_for_item(cx, "false failed");
    assert!(items(cx).iter().any(|i| i == "Run echo a ok"));
    idle(cx);
    say(cx, "deny");
    wait_for_item(cx, "Blocked Run: needs approval");
}

#[gpui_kit::test]
fn a_blocked_tool_shows_the_first_nonempty_line(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                kind: Some("Bash".into()),
                status: Some("denied".into()),
                output: Some(json!("\n \t\nneeds approval\nCheck the active policy")),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    let row = index_of(cx, "Blocked Run: needs approval");
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.path().contains(&("chat.item", row).into()) && t.text() == "needs approval"
        }));
    });
}

#[gpui_kit::test]
fn stop_ends_the_turn_and_its_text_keeps_its_lines(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    assert_eq!(cx.find("chat.send").unwrap().disabled(), Some(true));
    cx.input(HANG);
    assert_eq!(cx.find("chat.send").unwrap().disabled(), None);
    cx.click("chat.send");
    working(cx);
    let at = items(cx).iter().position(|i| i == "Working").unwrap();
    let height =
        |cx: &mut VisualTestContext| cx.find(("chat.item", at)).unwrap().bounds().size.height;
    assert!(cx.find("markdown").is_some());
    let line = px(14. * 1.6);
    assert!((height(cx) - line).abs() < px(0.5), "{:?}", height(cx));
    cx.click("chat.stop");
    idle(cx);
    wait_until(cx, |cx| (height(cx) - line).abs() < px(0.5));
}

#[gpui_kit::test]
fn a_streamed_fence_keeps_its_final_paragraph_when_the_turn_ends(cx: &mut TestAppContext) {
    let app = &mut open(cx);
    say(app, "say ``; wait finish");
    wait_until(app, |cx| cx.find("markdown").is_some());
    let solo = app.sb.solo().display().to_string();
    app.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            let Some(Item::Text(text)) = s.items.last_mut() else {
                panic!("missing reply")
            };
            assert_eq!(text, "``");
            text.push_str("`rust\nfn main() {}\n```\n\n");
            text.push_str(&"A long paragraph. ".repeat(300));
            text.push_str("\n\n[Last words](README.md)");
            cx.notify();
        });
    });
    let tail = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w).iter().any(|t| t.text() == "Last words")
        })
    };
    wait_until(app, tail);
    assert!(app.find("chat.stop").is_some());
    std::fs::write(app.sb.path("claude/finish"), "").unwrap();
    idle(app);
    assert!(tail(app));
}

#[gpui_kit::test]
fn a_crash_says_why_and_the_next_message_resumes(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let id = id(cx, 0);
    say(cx, "die");
    wait_for_item(cx, "exited with code 3");
    assert!(items(cx).iter().any(|i| i.contains("died mid-turn")));
    idle(cx);
    say(cx, "session; after");
    wait_for_item(cx, &format!("resumed {id}"));
    wait_for_item(cx, "said after");
}

#[gpui_kit::test]
fn restart_reopens_an_exited_agent_without_sending_a_prompt(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, manual);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let conversation = id(cx, 0);
    say(cx, "die");
    wait_until(cx, |cx| cx.find("chat.restart").is_some());
    let log = cx.sb.path("claude/fake.log");
    let prompts = || {
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter(|&line| line == "user")
            .count()
    };
    let before = prompts();
    cx.click("chat.restart");
    let cwd = cx.sb.solo().display().to_string();
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let Some(chat) = chat::find(&cwd, 0, cx) else {
                return false;
            };
            let Some(s) = chat.read(cx).current() else {
                return false;
            };
            let s = s.read(cx);
            s.state == Run::Idle && s.id.as_deref() == Some(conversation.as_str())
        })
    });
    assert!(cx.find("chat.restart").is_none());
    assert_eq!(prompts(), before);
    say(cx, "session; after");
    wait_for_item(cx, &format!("resumed {conversation}"));
    wait_for_item(cx, "said after");
}

#[gpui_kit::test]
fn the_hidden_idle_chat_hibernates_and_resumes_when_its_tab_is_shown(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let conversation = id(cx, 0);
    let cwd = cx.sb.solo().display().to_string();
    cx.click("doc.session-overview");
    assert!(cx.find("chat").is_none());
    cx.executor().advance_clock(Duration::from_secs(30 * 60));
    let state = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let chat = chat::find(&cwd, 0, cx).unwrap();
            chat.read(cx).current().unwrap().read(cx).state.clone()
        })
    };
    assert_eq!(state(cx), Run::Ended(kernel::session::End::Hibernated));
    cx.click("doc.chat");
    wait_until(cx, |cx| state(cx) == Run::Idle);
    say(cx, "session; again");
    wait_for_item(cx, &format!("resumed {conversation}"));
    wait_for_item(cx, "said again");
}

#[gpui_kit::test]
fn continuing_in_a_terminal_uses_the_chat_folder_and_imports_new_turns(cx: &mut TestAppContext) {
    use std::io::Write;

    use detached_app::terminal::Terminals;

    let conversation = "8b4f99d2-e4dc-4632-be03-2368d7643272";
    let cx = &mut open_seeded(cx, |sb| {
        past(sb, &sb.solo(), conversation, "In the terminal", 0);
    });
    let cwd = cx.sb.solo();
    cx.update(|_, cx| chat::resume(cwd.display().to_string(), &CLAUDE, conversation.into(), cx));
    wait_for_item(cx, "fixed");
    pick(cx, "chat.more", "Continue in terminal");
    wait_until(cx, |cx| cx.find("terminal").is_some());
    cx.update(|_, cx| {
        let terminals = Terminals::global(cx);
        assert_eq!(terminals.read(cx).docked[0].read(cx).cwd, cwd);
    });
    let path = project(&cx.sb, &cwd).join(format!("{conversation}.jsonl"));
    let mut transcript = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    let row = json!({
        "type": "user", "uuid": format!("{conversation}-3"),
        "parentUuid": format!("{conversation}-2"), "sessionId": conversation,
        "message": {"role": "user", "content": "Typed in the terminal"}
    });
    writeln!(transcript, "{row}").unwrap();
    drop(transcript);
    cx.update(|window, cx| {
        let terminals = Terminals::global(cx);
        let terminal = terminals.read(cx).docked[0].clone();
        terminals.update(cx, |t, cx| t.close(&terminal, window, cx));
    });
    cx.click("doc.chat");
    wait_for_item(cx, "Typed in the terminal");
    assert_eq!(items(cx).iter().filter(|i| i.contains("fix it")).count(), 1);
}

#[gpui_kit::test]
fn a_model_without_auto_is_marked_and_the_mode_drop_reported(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"claude": {"effort": "high"}}}),
            )
            .unwrap();
    });
    say(cx, "effort");
    wait_for_item(cx, "sonnet · High · Done in ");
    idle(cx);
    pick(cx, "chat.model", "old (no auto)");
    wait_for_item(cx, "Asked for Auto, the session runs in Manual.");
    wait_until(cx, |cx| cx.find("chat.effort").is_none());
    say(cx, "say switched");
    wait_for_item(cx, "old · Done in ");
    idle(cx);
    pick(cx, "chat.more", "Save as default");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let preset = Preset::read(s);
            preset.providers["claude"].model.as_deref() == Some("old")
                && preset.providers["claude"].effort.is_none()
        })
    });
}

#[gpui_kit::test]
fn auto_is_armed_again_after_a_model_switch(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "model");
    wait_for_item(cx, "default auto");
    idle(cx);
    pick(cx, "chat.model", "old (no auto)");
    wait_for_item(cx, "Asked for Auto, the session runs in Manual.");
    pick(cx, "chat.model", "haiku");
    let model = |cx: &mut VisualTestContext| {
        cx.find("chat.model")
            .and_then(|e| e.description().map(String::from))
    };
    wait_until(cx, |cx| model(cx).as_deref() == Some("haiku"));
    say(cx, "model");
    wait_for_item(cx, "haiku auto");
}

#[gpui_kit::test]
fn a_mode_picked_while_the_session_starts_is_the_one_it_runs_in(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"init_wait": "go"})));
    say(cx, "model");
    pick(cx, "chat.mode", "Plan");
    let mode = cx
        .find("chat.mode")
        .and_then(|e| e.description().map(String::from));
    assert_eq!(mode.as_deref(), Some("Plan"));
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_for_item(cx, "default ");
    idle(cx);
    assert!(
        items(cx).contains(&"default plan".into()),
        "{:?}",
        items(cx)
    );
}

#[gpui_kit::test]
fn the_session_outlives_its_page(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let solo = cx.sb.solo().display().to_string();
    cx.workspace(|w, cx| {
        w.show(
            Doc::Mr {
                repo: solo,
                number: 1,
            },
            cx,
        )
    });
    settle(cx);
    assert!(cx.find("chat").is_none());
    back_to_chat(cx);
    wait_for_item(cx, "said hello");
    say(cx, "again");
    wait_for_item(cx, "said again");
}

#[gpui_kit::test]
fn the_end_of_a_turn_refreshes_the_repo(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo();
    std::fs::write(solo.join("by-the-agent.txt"), "x").unwrap();
    let repo = solo.display().to_string();
    let has = |cx: &mut VisualTestContext, repo: &str| {
        cx.update(|_, cx| {
            let st = Repo::get(cx, repo).and_then(Repo::status);
            st.is_some_and(|st| st.changes.iter().any(|c| c.path == "by-the-agent.txt"))
        })
    };
    assert!(!has(cx, &repo));
    say(cx, "hello");
    wait_until(cx, |cx| has(cx, &repo));
}

#[gpui_kit::test]
fn a_clipped_tab_title_shows_whole_in_its_tooltip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let line = "hello there, this first line runs long";
    say(cx, line);
    wait_for_item(cx, &format!("said {line}"));
    assert_eq!(
        label(cx, "doc.chat").as_deref(),
        Some("hello there, this first…")
    );
    let tip = format!("{line}\n{} · solo", CLAUDE.name);
    assert_eq!(description(cx, "doc.chat"), Some(tip));
}

#[gpui_kit::test]
fn the_sidebar_opens_another_chat_beside_and_ending_one_stops_its_session(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let first = id(cx, 0);
    cx.click("sessions.fold");
    cx.update(|w, cx| w.hover("sessions.row.main", cx));
    cx.click("sessions.newChat.main");
    settle(cx);
    assert!(cx.find("palette").is_none());
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));
    assert!(cx.find("doc.chat.1").is_some() && cx.find("doc.chat").is_some());
    assert_eq!(
        label(cx, "doc.chat").as_deref(),
        Some("hello"),
        "named by what was said"
    );
    let tip = format!("{} · solo", CLAUDE.name);
    assert_eq!(description(cx, "doc.chat"), Some(tip));
    say(cx, "again");
    wait_for_item(cx, "said again");
    idle(cx);
    let second = id(cx, 1);
    let dir = cx.sb.path("claude");
    let live = |id: &str| dir.join(format!("{id}.live"));
    let (first, second) = (live(&first), live(&second));
    wait_until(cx, |_| second.exists());
    let row = |n| SharedString::from(format!("sessions.chat.main.{}.{n}", cx.sb.solo().display()));
    let (first_row, second_row) = (row(0), row(1));
    assert!(cx.find(second_row.clone()).is_some());
    cx.update(|w, cx| w.right_click(first_row.clone(), cx));
    cx.update(|w, cx| assert!(menu::pick("End chat", w, cx)));
    settle(cx);
    assert!(cx.find("doc.chat").is_none() && cx.find(first_row).is_none());
    assert!(cx.find(second_row).is_some());
    // Its own CLI ends, and the other's runs on.
    wait_until(cx, |_| !first.exists());
    assert!(second.exists());
    let solo = cx.sb.solo().display().to_string();
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat::find(&solo, 1, cx)
                .and_then(|chat| chat.read(cx).current().cloned())
                .is_some_and(|s| s.read(cx).state == Run::Idle)
        })
    });
}

#[gpui_kit::test]
fn the_chats_plus_offers_the_current_repo_then_each_folder_above_it(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |_| {});
    let api = cx.sb.repo("group/api").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(api), cx));
    cx.click("tab.chats");
    cx.click("chats.new");
    let labels: Vec<_> = (0..12usize)
        .filter_map(|n| label(cx, ("menu.item", n)))
        .collect();
    assert_eq!(labels.first().map(String::as_str), Some("group/api"));
    assert!(labels.iter().any(|l| l == "group/web"), "{labels:?}");
    assert!(labels.iter().any(|l| l == "solo"), "{labels:?}");
    assert_eq!(
        &labels[labels.len() - 3..],
        ["group/", "ws/", "Refresh"],
        "{labels:?}"
    );
    cx.press("escape");
    pick(cx, "chats.new", "group/");
    let repo = cx.sb.ws().join("group").display().to_string();
    let shown = cx.workspace(|w, _| w.shown().cloned());
    assert_eq!(shown, Some(Doc::Chat { repo, n: 0 }));
}

#[gpui_kit::test]
fn an_active_chat_archives_or_deletes_its_conversation_and_ends(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.click("sessions.fold");
    let index = cx.sb.state.data_dir.join("sessions.json");
    let read = |f: &Path| std::fs::read_to_string(f).unwrap_or_default();
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let first = id(cx, 0);
    let row = SharedString::from(format!("sessions.chat.main.{}.0", cx.sb.solo().display()));
    cx.update(|w, cx| w.right_click(row.clone(), cx));
    cx.update(|w, cx| assert!(menu::pick("Archive conversation", w, cx)));
    wait_until(cx, |_| {
        let index: serde_json::Value = serde_json::from_str(&read(&index)).unwrap_or_default();
        index[&first]["archived"] == true
    });
    wait_until(cx, |cx| {
        cx.find(row.clone()).is_none() && cx.find("doc.chat").is_none()
    });

    new_chat(cx);
    say(cx, "again");
    wait_for_item(cx, "said again");
    idle(cx);
    let second = id(cx, 0);
    let transcript = project(&cx.sb, &cx.sb.solo()).join(format!("{second}.jsonl"));
    assert!(transcript.exists());
    cx.update(|w, cx| w.right_click(row.clone(), cx));
    cx.update(|w, cx| assert!(menu::pick("Delete conversation…", w, cx)));
    assert!(cx.cx.has_pending_prompt() && transcript.exists());
    cx.cx.simulate_prompt_answer("Delete");
    wait_until(cx, |_| !transcript.exists());
    assert!(cx.find(row).is_none());
}

#[gpui_kit::test]
fn the_new_chat_command_requires_a_selected_checkout(cx: &mut TestAppContext) {
    let mut app = open_app(cx);
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    assert!(!app.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { .. }))));
    assert!(app.activity(|s, _| s.message.is_some()));
}

#[gpui_kit::test]
fn a_permission_prompt_is_answered_or_goes_with_a_stop(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let asks = "Allow Run: rm -rf build";
    let picked = |cx: &mut VisualTestContext| {
        let all = items(cx);
        all.iter().filter(|i| i.starts_with("picked allow")).count()
    };
    say(cx, ASK);
    let i = index_of(cx, &format!("{asks} waiting"));
    cx.click(("chat.always", i));
    wait_until(cx, |cx| picked(cx) == 1);
    assert!(items(cx)[i].ends_with("allowed"));
    assert!(
        !items(cx).iter().any(|i| i.contains("with rules")),
        "the agent hears an allow with no rule"
    );
    idle(cx);
    // The same call again is the host's to answer.
    say(cx, ASK);
    wait_until(cx, |cx| picked(cx) == 2);
    assert!(!items(cx).iter().any(|i| i.ends_with("waiting")));
    idle(cx);
    // Another body under the same first line asks again.
    say(cx, r#"ask Bash {"command":"rm -rf build\necho other"}"#);
    let i = index_of(cx, &format!("{asks} waiting"));
    cx.click("chat.stop");
    wait_until(cx, |cx| items(cx)[i].ends_with("no answer"));
    assert!(cx.find(("chat.allow", i)).is_none());
}

#[gpui_kit::test]
fn always_allow_hands_the_agent_no_rule_and_writes_no_settings(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "ask");
    let i = index_of(cx, "Allow Write: notes.txt waiting");
    cx.click(("chat.always", i));
    wait_for_item(cx, "picked allow");
    idle(cx);
    assert!(!items(cx).iter().any(|i| i.contains("with rules")));
    assert!(!cx.sb.solo().join(".claude/settings.local.json").exists());
}

#[gpui_kit::test]
fn an_ask_card_shows_the_full_input_place_and_what_always_allows(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let ws = cx.settings(|s| s.workspaces[0].name.clone());
    let place = format!("{ws} · solo (main)");
    let cmd = format!("{}\nrm -rf /tmp/hidden", "x".repeat(250));
    say(cx, &format!("ask Bash {}", json!({"command": cmd})));
    let i = index_of(cx, "Allow Run:");
    wait_until(cx, |cx| {
        label(cx, ("chat.ask.place", i)).as_deref() == Some(&place)
    });
    assert_eq!(
        label(cx, ("chat.ask.input", i)).as_deref(),
        Some(cmd.as_str())
    );
    assert!(
        cx.find(("chat.ask.more", i)).is_none(),
        "Bash is never folded"
    );
    assert_eq!(
        label(cx, ("chat.ask.always", i)).as_deref(),
        Some("Always allows this exact command in this session.")
    );
    cx.click(("chat.deny", i));
    idle(cx);

    let content = (1..=8)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    say(
        cx,
        &format!(
            "ask Write {}",
            json!({"file_path": "notes.txt", "content": content})
        ),
    );
    let i = index_of(cx, "Allow Write: notes.txt waiting");
    assert_eq!(
        label(cx, ("chat.ask.place", i)).as_deref(),
        Some(place.as_str())
    );
    let folded = label(cx, ("chat.ask.input", i)).unwrap();
    assert!(!folded.contains("line 8"), "folded at first: {folded}");
    assert_eq!(
        label(cx, ("chat.ask.always", i)).as_deref(),
        Some("Always allows this exact Write call with the same input in this session.")
    );
    assert!(cx.find(("chat.ask.more", i)).is_some());
    cx.click(("chat.ask.more", i));
    settle(cx);
    let expanded = label(cx, ("chat.ask.input", i)).unwrap();
    assert!(expanded.contains("line 8"), "expanded: {expanded}");
    assert_eq!(
        label(cx, ("chat.ask.more", i)).as_deref(),
        Some("Show less")
    );
    cx.click(("chat.ask.more", i));
    settle(cx);
    assert!(!label(cx, ("chat.ask.input", i)).unwrap().contains("line 8"));
    cx.click(("chat.deny", i));
    idle(cx);
}

#[gpui_kit::test]
fn an_ask_without_an_always_rule_hides_always_allow(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        sb.state
            .set_block(chat_settings::BLOCK, json!({"provider": "codex"}))
            .unwrap();
    });
    say(cx, "ask -");
    let i = index_of(cx, "waiting");
    assert!(cx.find(("chat.allow", i)).is_some());
    assert!(cx.find(("chat.always", i)).is_none());
    assert!(cx.find(("chat.ask.always", i)).is_none());
    cx.click(("chat.deny", i));
    idle(cx);
}

#[gpui_kit::test]
fn claude_s_questions_take_a_pick_each(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "question");
    let i = index_of(cx, "Question:");
    assert_eq!(cx.find(("chat.allow", i)).unwrap().disabled(), Some(true));
    cx.click(SharedString::from(format!("chat.option.{i}.0.1")));
    cx.click(("chat.allow", i));
    wait_for_item(cx, r#"answered {"Which one?":"Right"}"#);
}

#[gpui_kit::test]
fn question_chips_enable_send_answer_and_the_card_reports_answered(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "question");
    let i = index_of(cx, "Question:");
    let left = cx
        .find(SharedString::from(format!("chat.option.{i}.0.0")))
        .unwrap();
    let right_id = SharedString::from(format!("chat.option.{i}.0.1"));
    let right = cx.find(right_id.clone()).unwrap();
    assert_eq!(right.label(), Some("Right"));
    assert_eq!(right.description(), Some("r"));
    assert!(left.bounds().bottom() <= right.bounds().top());
    assert_eq!(left.bounds().left(), right.bounds().left());
    assert_eq!(label(cx, ("chat.deny", i)).as_deref(), Some("Skip"));
    let send = ("chat.allow", i);
    assert_eq!(label(cx, send).as_deref(), Some("Send answer"));
    assert_eq!(cx.find(send).unwrap().disabled(), Some(true));

    cx.click(right_id.clone());
    assert_eq!(cx.find(right_id).unwrap().selected(), Some(true));
    assert_eq!(cx.find(send).unwrap().disabled(), None);
    cx.click(send);
    wait_for_item(cx, r#"answered {"Which one?":"Right"}"#);
    assert!(items(cx)[i].ends_with("answered"));
    assert!(cx.find(send).is_none());
}

#[gpui_kit::test]
fn several_questions_show_one_at_a_time_and_a_pick_turns_to_the_next(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "question two");
    let i = index_of(cx, "Questions:");
    let id = |q: usize, o: usize| SharedString::from(format!("chat.option.{i}.{q}.{o}"));
    let page = |q: usize| SharedString::from(format!("chat.page.{i}.{q}"));
    assert_eq!(label(cx, page(1)).as_deref(), Some("Then"));
    assert!(cx.find(id(1, 0)).is_none(), "only the first question shows");
    assert_eq!(label(cx, ("chat.next", i)).as_deref(), Some("Next"));

    cx.click(id(0, 1));
    assert!(cx.find(id(0, 1)).is_none() && cx.find(id(1, 0)).is_some());
    assert_eq!(cx.find(page(1)).unwrap().checked(), Some(true));
    cx.click(page(0));
    assert_eq!(
        cx.find(id(0, 1)).unwrap().selected(),
        Some(true),
        "the pick stays"
    );
    cx.click(page(1));
    cx.click(id(1, 1));
    cx.click(("chat.allow", i));
    wait_for_item(cx, r#"answered {"And then?":"Down","Which one?":"Right"}"#);
}

#[gpui_kit::test]
fn next_and_enter_go_to_the_next_unanswered_question_and_a_complete_card_stays(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    say(cx, "question two");
    let i = index_of(cx, "Questions:");
    let id = |q: usize, o: usize| SharedString::from(format!("chat.option.{i}.{q}.{o}"));
    let page = |q: usize| SharedString::from(format!("chat.page.{i}.{q}"));
    let on =
        |cx: &mut VisualTestContext, q: usize| cx.find(page(q)).unwrap().checked() == Some(true);
    assert_eq!(label(cx, ("chat.deny", i)).as_deref(), Some("Skip all"));

    cx.click(page(1));
    assert!(cx.find(("chat.allow", i)).is_none());
    cx.click(("chat.next", i));
    assert!(on(cx, 0), "Next wraps to the unanswered first question");
    cx.click(page(1));
    cx.click(SharedString::from(format!("chat.other.{i}.1")));
    cx.input("Sideways");
    cx.press("enter");
    assert!(on(cx, 0) && items(cx)[i].ends_with("waiting"));

    cx.click(id(0, 1));
    assert!(on(cx, 0), "the last answer completes the card in place");
    cx.click(id(0, 0));
    assert!(on(cx, 0));
    cx.click(("chat.allow", i));
    wait_for_item(
        cx,
        r#"answered {"And then?":"Sideways","Which one?":"Left"}"#,
    );
}

#[gpui_kit::test]
fn an_own_answer_replaces_a_single_pick_and_joins_multiple_picks(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    for (prompt, answer) in [
        ("question", "In the middle"),
        ("question multi", "Right, Left, In the middle"),
    ] {
        let from = items(cx).len();
        say(cx, prompt);
        wait_until(cx, |cx| {
            items(cx)[from..]
                .iter()
                .any(|item| item.ends_with("waiting"))
        });
        let i = from
            + items(cx)[from..]
                .iter()
                .position(|item| item.ends_with("waiting"))
                .unwrap();
        cx.click(SharedString::from(format!("chat.option.{i}.0.1")));
        if prompt == "question multi" {
            cx.click(SharedString::from(format!("chat.option.{i}.0.0")));
        }
        cx.click(SharedString::from(format!("chat.other.{i}.0")));
        assert!(
            cx.find(SharedString::from(format!("chat.other.input.{i}.0")))
                .is_some()
        );
        cx.press("enter");
        assert!(
            items(cx)[i].ends_with("waiting"),
            "blank Other stayed unsent"
        );
        cx.input("In the middle");
        cx.press("enter");
        wait_for_item(cx, &format!(r#"answered {{"Which one?":"{answer}"}}"#));
        idle(cx);
    }
}

#[gpui_kit::test]
fn a_question_skipped_goes_back_unanswered(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "question");
    let i = index_of(cx, "Question:");
    cx.click(("chat.deny", i));
    wait_for_item(cx, "answered null");
    assert!(items(cx)[i].ends_with("denied"));
}

#[gpui_kit::test]
fn an_ask_id_from_before_chat_end_is_refused_and_leaves_a_new_ask_waiting(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo().display().to_string();
    let waiting_id = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let chat = chat::find(&solo, 0, cx)?;
            let session = chat.read(cx).current()?;
            session.read(cx).items.iter().find_map(|i| match i {
                Item::Ask {
                    id,
                    answer: Answer::Waiting,
                    ..
                } => Some(id.clone()),
                _ => None,
            })
        })
    };
    say(cx, "ask");
    wait_until(cx, |cx| waiting_id(cx).is_some());
    let first = waiting_id(cx).unwrap();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        chat.update(cx, |c, cx| c.end(cx));
    });
    say(cx, "ask");
    wait_until(cx, |cx| waiting_id(cx).is_some());
    let second = waiting_id(cx).unwrap();
    assert_ne!(first, second);
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        assert!(
            chat.update(cx, |c, cx| c.answer(&first, Answer::Once, cx))
                .is_err()
        );
    });
    assert_eq!(waiting_id(cx).as_deref(), Some(second.as_str()));
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        assert!(
            chat.update(cx, |c, cx| c.answer(&second, Answer::Once, cx))
                .is_ok()
        );
        assert!(
            chat.update(cx, |c, cx| c.answer(&second, Answer::Rejected, cx))
                .is_err()
        );
    });
    wait_for_item(cx, "picked allow");
}

#[gpui_kit::test]
fn a_background_task_shows_until_it_is_stopped(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "background npm run dev");
    wait_until(cx, |cx| cx.find(("chat.task", 0usize)).is_some());
    assert_eq!(
        label(cx, ("chat.task", 0usize)).as_deref(),
        Some("Background: npm run dev")
    );
    idle(cx);
    assert_eq!(label(cx, "doc.chat.state").as_deref(), Some("Working"));
    cx.click(("chat.task.stop", 0usize));
    wait_until(cx, |cx| cx.find(("chat.task", 0usize)).is_none());
    wait_until(cx, |cx| cx.find("doc.chat.state").is_none());
}

#[gpui_kit::test]
fn stop_ends_the_turn_and_the_command_it_sent_to_the_background(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, &format!("background npm run dev; {HANG}"));
    wait_until(cx, |cx| cx.find(("chat.task", 0usize)).is_some());
    working(cx);
    cx.click("chat.stop");
    idle(cx);
    wait_until(cx, |cx| cx.find(("chat.task", 0usize)).is_none());
}

#[gpui_kit::test]
fn saving_the_current_chat_as_default_persists_its_choices(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    pick(cx, "chat.effort", "Low");
    wait_until(cx, |cx| {
        cx.find("chat.effort")
            .and_then(|e| e.description().map(String::from))
            == Some("Low".into())
    });
    say(cx, "effort");
    wait_for_item(cx, "effort low");
    wait_for_item(cx, "sonnet · Low · Done in ");
    idle(cx);
    pick(cx, "chat.model", "opus");
    wait_until(cx, |cx| {
        description(cx, "chat.model").as_deref() == Some("opus")
    });
    pick(cx, "chat.mode", "Plan");
    wait_until(cx, |cx| {
        description(cx, "chat.mode").as_deref() == Some("Plan")
    });
    pick(cx, "chat.more", "Save as default");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let preset = Preset::read(s);
            preset.provider == "claude"
                && preset.providers.get("claude").is_some_and(|c| {
                    (c.model.as_deref(), c.effort.as_deref(), c.mode.as_deref())
                        == (Some("opus"), Some("low"), Some("plan"))
                })
        })
    });
    assert_eq!(
        Preset::read(&detached_core::settings::Settings::load(
            &cx.sb.state.config_dir
        ))
        .providers["claude"]
            .model
            .as_deref(),
        Some("opus"),
    );
    assert!(
        items(cx)
            .iter()
            .any(|i| i.starts_with("sonnet · Low · Done in "))
    );
    new_chat(cx);
    say(cx, "model; effort");
    wait_for_item(cx, "opus plan");
    wait_for_item(cx, "effort low");
}

#[gpui_kit::test]
fn saving_a_blank_chat_as_default_drops_effort_the_model_does_not_support(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).effort = Some("high".into());
        })
        .unwrap();
    });
    assert_eq!(description(cx, "chat.effort").as_deref(), Some("High"));
    pick(cx, "chat.model", "old (no auto)");
    assert!(cx.find("chat.effort").is_none());
    pick(cx, "chat.more", "Save as default");
    wait_until(cx, |cx| {
        cx.settings(|s| Preset::read(s).providers[CLAUDE.id].model.as_deref() == Some("old"))
    });
    assert!(cx.settings(|s| Preset::read(s).providers[CLAUDE.id].effort.is_none()));
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
}

#[gpui_kit::test]
fn new_chat_entries_use_the_preset_without_copying_the_current_chat(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {
                    "claude": {"model": "opus", "effort": "high", "mode": "plan"}
                }}),
            )
            .unwrap();
    });
    let repo = cx.sb.solo().display().to_string();
    let new = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    };
    let check = |cx: &mut VisualTestContext| {
        wait_for_item(cx, "opus plan");
        wait_for_item(cx, "effort high");
        wait_for_item(cx, "opus · High · Done in ");
        idle(cx);
    };
    new_chat(cx);
    assert!(cx.find("doc.chat").is_some());
    assert!(cx.find("doc.chat.1").is_none());
    say(cx, "model; effort");
    check(cx);
    pick(cx, "chat.model", "sonnet");
    wait_until(cx, |cx| {
        description(cx, "chat.model").as_deref() == Some("sonnet")
    });
    new_chat(cx);
    say(cx, "model; effort");
    check(cx);
    new(cx);
    say(cx, "model; effort");
    check(cx);
    cx.update(|_, cx| chat::ask(repo.clone(), "model; effort".into(), cx));
    check(cx);
    assert_eq!(
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat { repo, n: 3 })
    );
}

#[gpui_kit::test]
fn settings_chat_applies_to_an_untouched_blank_tab(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, warm);
    cx.update(|_, cx| detached_app::settings::open(cx, "chat"));
    for (field, option) in [
        ("chat.defaults.claude.model", "option:opus"),
        ("chat.defaults.claude.effort", "option:High"),
        ("chat.defaults.claude.mode", "option:Plan"),
    ] {
        cx.click(field);
        cx.click(option);
    }
    cx.click("chat.defaults.save");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            Preset::read(s)
                .providers
                .get("claude")
                .is_some_and(|c| c.mode.as_deref() == Some("plan"))
        })
    });
    cx.update(|_, cx| detached_app::settings::close(cx));
    wait_until(cx, |cx| {
        description(cx, "chat.model").as_deref() == Some("opus")
    });
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
    assert!(cx.find("doc.chat.1").is_none());
    cx.click("chat.input");
    say(cx, "model; effort");
    wait_for_item(cx, "opus plan");
    wait_for_item(cx, "effort high");
}

#[gpui_kit::test]
fn settings_chat_reports_an_empty_model_cache_and_keeps_the_saved_model(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let saved = json!({"providers": {"claude": {"model": "mine"}}});
        sb.state.set_block(chat_settings::BLOCK, saved).unwrap();
    });
    cx.update(|_, cx| detached_app::settings::open(cx, "chat"));
    settle(cx);
    assert!(cx.find("chat.defaults.save").is_some());
    assert_eq!(
        description(cx, "chat.defaults.claude.model.row").as_deref(),
        Some("No models reported yet.")
    );
    cx.click("chat.defaults.claude.model");
    assert!(cx.find("option:Provider default").is_some());
    assert!(cx.find("option:mine").is_some(), "the saved model stays");
    assert!(cx.find("option:opus").is_none());
}

#[gpui_kit::test]
fn settings_chat_only_saves_the_fields_edited_on_the_page(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.update(|_, cx| detached_app::settings::open(cx, "chat"));
    Preset::save(&cx.sb.state, |preset| {
        let choices = preset.choices("claude");
        choices.model = Some("opus".into());
        choices.effort = Some("high".into());
        choices.mode = Some("auto".into());
    })
    .unwrap();
    cx.click("chat.defaults.claude.mode");
    cx.click("option:Plan");
    cx.click("chat.defaults.save");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            Preset::read(s)
                .providers
                .get("claude")
                .is_some_and(|choices| choices.mode.as_deref() == Some("plan"))
        })
    });
    let preset = Preset::read(&cx.sb.state.get_settings());
    let choices = &preset.providers["claude"];
    assert_eq!(choices.model.as_deref(), Some("opus"));
    assert_eq!(choices.effort.as_deref(), Some("high"));
}

#[gpui_kit::test]
fn a_preset_model_that_drops_auto_shows_and_saves_the_current_mode(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"claude": {"model": "old"}}}),
            )
            .unwrap();
    });
    say(cx, "model");
    wait_for_item(cx, "old default");
    idle(cx);
    assert_eq!(description(cx, "chat.mode").as_deref(), Some("Manual"));
    pick(cx, "chat.more", "Save as default");
    wait_until(cx, |cx| {
        cx.settings(|s| Preset::read(s).providers["claude"].mode.as_deref() == Some("ask"))
    });
}

#[gpui_kit::test]
fn a_new_chat_falls_back_silently_when_the_preset_is_unavailable(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {
                    "claude": {"model": "not-offered", "effort": "not-supported"}
                }}),
            )
            .unwrap();
    });
    say(cx, "model; effort");
    wait_for_item(cx, "default auto");
    wait_for_item(cx, "sonnet · Done in ");
    assert!(
        items(cx)
            .iter()
            .all(|i| !i.contains("not-offered") && !i.contains("not-supported"))
    );
    assert_eq!(description(cx, "chat.effort").as_deref(), Some("Default"));
}

#[gpui_kit::test]
fn a_past_conversation_shows_and_the_next_message_resumes_it(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        _ = past(sb, &sb.solo(), "old1", "Fix the build", 60)
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo.clone(), &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "fixed");
    assert_eq!(items(cx), ["You: fix it", "fixed"]);
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
    say(cx, "session; more");
    wait_for_item(cx, "resumed old1");
    wait_for_item(cx, "said more");
    idle(cx);
    cx.update(|_, cx| {
        assert_eq!(kernel::session::all(cx).count(), 1);
        assert_eq!(chat::find(&repo, 0, cx).unwrap().read(cx).sessions.len(), 1);
    });
    let shown = items(cx);
    for text in ["You: fix it", "fixed", "resumed old1"] {
        assert_eq!(shown.iter().filter(|item| item.as_str() == text).count(), 1);
    }
}

#[gpui_kit::test]
fn a_failed_resume_keeps_history_visible_through_a_retry(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        past(sb, &sb.solo(), "old1", "Fix the build", 60);
        fake(sb, json!({"init_wait": "go"}));
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo, &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "fixed");
    set_cli(cx, Path::new("/nowhere/claude"));
    say(cx, "session; more");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("session; more"))
    });
    wait_for_item(cx, "has no CLI");
    assert_eq!(items(cx)[..2], ["You: fix it", "fixed"]);

    set_cli(cx, &detached_core::testutil::claude::fake());
    cx.press("enter");
    assert_eq!(items(cx)[..2], ["You: fix it", "fixed"]);
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_for_item(cx, "said more");
    idle(cx);
    let shown = items(cx);
    for text in ["You: fix it", "fixed", "resumed old1"] {
        assert_eq!(shown.iter().filter(|item| item.as_str() == text).count(), 1);
    }
}

#[gpui_kit::test]
fn a_resume_without_replay_keeps_the_history_already_shown(cx: &mut TestAppContext) {
    let mut file = None;
    let cx = &mut open_seeded(cx, |sb| {
        file = Some(past(sb, &sb.solo(), "old1", "Fix the build", 60));
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo, &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "fixed");
    std::fs::remove_file(file.unwrap()).unwrap();
    say(cx, "session; more");
    wait_for_item(cx, "said more");
    idle(cx);
    assert_eq!(items(cx)[..2], ["You: fix it", "fixed"]);
}

#[gpui_kit::test]
fn a_missing_transcript_shows_an_error_without_starting_the_agent(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo, &CLAUDE, "missing".into(), cx));
    wait_for_item(cx, "The transcript is unavailable.");
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
}

#[gpui_kit::test]
fn message_group_and_wake_survive_closing_and_reopening_a_chat(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        past(sb, &sb.solo(), "old1", "Fix the build", 60);
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo.clone(), &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "fixed");
    pick(cx, "chat.more", "New group: Group 1");
    pick(cx, "chat.more", "Wake on messages");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let messages = kernel::inbox::Messages::get(cx);
            messages.group("old1").is_some_and(|g| g.name == "Group 1")
        })
    });
    cx.update(|_, cx| {
        assert!(!kernel::inbox::Messages::get(cx).saved.wake.contains("old1"));
    });
    cx.press("escape");
    cx.click("chat.input");
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    pick(cx, "chat.more", "Wake on messages");
    wait_until(cx, |cx| {
        cx.update(|_, cx| kernel::inbox::Messages::get(cx).saved.wake.contains("old1"))
    });
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "tab.close"));
    let open = cx.update(|_, cx| chat::find(&repo, 0, cx).unwrap());
    assert!(
        cx.update(|_, cx| open.read(cx).shows("old1", cx)),
        "the closed tab's chat goes on"
    );
    cx.update(|_, cx| kernel::chat::close(&open, cx));
    cx.update(|_, cx| chat::resume(repo, &CLAUDE, "old1".into(), cx));
    wait_for_item(cx, "said hello");
    cx.click("chat.more");
    assert!(menu_item(cx, "Leave Group 1").is_some());
    let wake = menu_item(cx, "Wake on messages").unwrap();
    assert_eq!(
        cx.find(("menu.item", wake)).and_then(|e| e.checked()),
        Some(true)
    );
}

#[gpui_kit::test]
fn past_tools_with_unknown_outcomes_show_a_neutral_status(cx: &mut TestAppContext) {
    use detached_core::adapters::CODEX;
    let id = "38d60b10-15d8-4def-a954-2ffb285421d1";
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        let dir = sb.path("codex-home/sessions/2026/11/23");
        std::fs::create_dir_all(&dir).unwrap();
        let rows = [
            json!({"type":"session_meta", "payload":{"id":id, "cwd":sb.solo()}}),
            json!({"type":"response_item", "payload":{"type":"function_call", "name":"lookup", "call_id":"a"}}),
            json!({"type":"response_item", "payload":{"type":"function_call_output", "call_id":"a", "output":"recorded output"}}),
            json!({"type":"response_item", "payload":{"type":"message", "role":"assistant", "content":[{"text":"Found it"}]}}),
            json!({"type":"response_item", "payload":{"type":"function_call", "name":"check", "call_id":"b"}}),
            json!({"type":"response_item", "payload":{"type":"function_call", "name":"verify", "call_id":"c"}}),
        ];
        std::fs::write(
            dir.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl")),
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
    });
    let repo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| chat::resume(repo, &CODEX, id.into(), cx));
    wait_for_item(cx, "Found it");
    assert!(items(cx)[0].contains("lookup outcome unknown"));
    cx.click(("chat.item", 0usize));
    assert_eq!(
        label(cx, ("chat.output", 0usize)).as_deref(),
        Some("recorded output")
    );
    let group = ("chat.group", 2usize);
    assert_eq!(description(cx, group).as_deref(), Some("outcome unknown"));
    assert!(cx.find(("chat.item", 2usize)).is_none());
    cx.click(group);
    assert!(items(cx)[2].contains("check outcome unknown"));
}

#[gpui_kit::test]
fn replay_uses_the_model_from_each_turn_and_leaves_unknown_fields_blank(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let file = past(sb, &sb.solo(), "old1", "Fix the build", 60);
        let mut lines: Vec<serde_json::Value> = std::fs::read_to_string(&file)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        lines[1]["message"]["model"] = json!("claude-opus-4-5-20251101");
        lines.extend([
            json!({"type": "user", "uuid": "old1-3", "parentUuid": "old1-2",
                "message": {"role": "user", "content": "check it"}}),
            json!({"type": "assistant", "uuid": "old1-4", "parentUuid": "old1-3",
                "message": {"role": "assistant", "model": "vendor-model-x", "content": "checked"}}),
            json!({"type": "user", "uuid": "old1-5", "parentUuid": "old1-4",
                "message": {"role": "user", "content": "finish it"}}),
            json!({"type": "assistant", "uuid": "old1-6", "parentUuid": "old1-5",
                "message": {"role": "assistant", "content": "finished"}}),
        ]);
        std::fs::write(
            file,
            lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
        )
        .unwrap();
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {
                    "claude": {"model": "haiku", "effort": "high", "mode": "plan"}
                }}),
            )
            .unwrap();
    });
    wait_until(cx, |cx| cx.find(("chat.past", 0usize)).is_some());
    cx.click(("chat.past", 0usize));
    wait_for_item(cx, "finished");
    assert_eq!(
        items(cx),
        [
            "You: fix it",
            "fixed",
            "Opus 4.5",
            "You: check it",
            "checked",
            "vendor-model-x",
            "You: finish it",
            "finished",
        ]
    );
    say(cx, "model");
    wait_for_item(cx, "fallback-opus auto");
}

#[gpui_kit::test]
fn an_empty_chat_brings_forward_the_chat_that_already_shows_a_past_conversation(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        _ = past(sb, &sb.solo(), "old1", "Fix the build", 60)
    });
    assert!(cx.find("chat.empty").is_some());
    assert_eq!(label(cx, "chat.checkout").as_deref(), Some("solo"));
    wait_until(cx, |cx| cx.find(("chat.past", 0usize)).is_some());
    cx.click(("chat.past", 0usize));
    wait_for_item(cx, "fixed");
    assert!(cx.find("chat.empty").is_none());
    assert_eq!(label(cx, "chat.checkout").as_deref(), Some("solo"));

    new_chat(cx);
    wait_until(cx, |cx| cx.find(("chat.past", 0usize)).is_some());
    cx.click(("chat.past", 0usize));
    let repo = cx.sb.solo().display().to_string();
    assert_eq!(
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat { repo, n: 0 })
    );
    assert_eq!(items(cx), ["You: fix it", "fixed"]);
}

#[gpui_kit::test]
fn a_chat_s_tab_shows_while_it_works_or_waits_for_you(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    assert!(cx.find("doc.chat.state").is_none());
    say(cx, HANG);
    working(cx);
    assert_eq!(label(cx, "doc.chat.state").as_deref(), Some("Working"));
    cx.click("chat.stop");
    idle(cx);
    assert!(cx.find("doc.chat.state").is_none(), "stopped");
    say(cx, ASK);
    wait_for_item(cx, "waiting");
    assert_eq!(label(cx, "doc.chat.state").as_deref(), Some("Waiting"));
}

#[gpui_kit::test]
fn a_chat_that_needs_you_while_the_window_is_away_notifies_and_the_notice_shows_it(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    cx.update(|w, cx| {
        detached_app::shell::start_waiting_alerts(cx);
        w.activate_window();
    });
    settle(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    assert!(
        cx.shown_system_notifications().is_empty(),
        "the window has focus"
    );
    cx.deactivate_window();
    say(cx, ASK);
    wait_until(cx, |cx| !cx.shown_system_notifications().is_empty());
    let notice = cx.shown_system_notifications().remove(0);
    assert_eq!(notice.title, format!("{} is waiting for you", CLAUDE.name));
    assert_eq!(notice.body, "solo · hello");

    let solo = cx.sb.solo().display().to_string();
    cx.workspace(|w, cx| {
        w.show(
            Doc::Mr {
                repo: solo,
                number: 1,
            },
            cx,
        )
    });
    settle(cx);
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag: notice.tag,
        action_id: None,
    });
    settle(cx);
    assert!(cx.find("chat").is_some());
}

#[gpui_kit::test]
fn a_chat_that_needs_you_while_the_window_is_away_opens_a_hud_with_the_ask(
    cx: &mut TestAppContext,
) {
    let app = &mut open(cx);
    let main = app.update(|w, cx| {
        detached_app::shell::start_waiting_alerts(cx);
        w.activate_window();
        w.window_handle()
    });
    let hud = |app: &mut VisualTestContext| {
        app.update(|_, cx| cx.windows().into_iter().find(|w| *w != main))
    };
    say(app, ASK);
    wait_for_item(app, "waiting");
    assert!(hud(app).is_none(), "the window has focus");
    app.press("secondary-j");
    app.click("ask.sheet.deny");
    idle(app);
    if app.find("ask.sheet").is_some() {
        app.press("escape");
    }

    app.click("chat.composer");
    say(app, &format!("wait hud-go; {ASK}"));
    wait_until(app, |app| app.find("chat.stop").is_some());
    app.deactivate_window();
    std::fs::write(app.sb.path("claude/hud-go"), "").unwrap();
    wait_until(app, |app| hud(app).is_some());
    let mut popup = VisualTestContext::from_window(hud(app).unwrap(), cx);
    assert_eq!(
        label(&mut popup, "ask.sheet.command").as_deref(),
        Some("rm -rf build")
    );
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| {
        w.show(
            Doc::Mr {
                repo: solo,
                number: 1,
            },
            cx,
        )
    });
    popup.click("waiting.hud.open");
    wait_until(app, |app| {
        label(app, "ask.sheet.command").as_deref() == Some("rm -rf build")
    });
    app.click("ask.sheet.open");
    assert!(app.find("chat").is_some());
    assert!(hud(app).is_none());
}

#[gpui_kit::test]
fn the_chats_search_keeps_the_rows_that_match_and_escape_clears_it(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "a", "Fix the build", 60);
        past(sb, &sb.solo(), "b", "Add tests", 120);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 1usize)).is_some());
    cx.click("chats.search");
    cx.input("TESTS");
    assert_eq!(
        label(cx, ("chats.past", 0usize)).as_deref(),
        Some("Add tests")
    );
    assert!(cx.find(("chats.past", 1usize)).is_none());
    assert!(
        cx.find(("chats.open", 0usize)).is_none(),
        "solo says nothing of tests"
    );
    cx.press("escape");
    assert!(cx.find(("chats.past", 1usize)).is_some() && cx.find(("chats.open", 0usize)).is_some());
}

#[gpui_kit::test]
fn slash_lists_the_last_session_s_commands_before_the_first_message(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go"}));
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), sb.path("codex").display().to_string()));
        sb.state
            .change_block::<Config>(BLOCK, |c| c.codex = true)
            .unwrap();
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"codex": {"commands": [
                    {"name": "help", "description": "Show help", "hint": ""}
                ]}}}),
            )
            .unwrap();
    });
    cx.input("/");
    assert!(
        cx.find("chat.unlisted").is_some(),
        "no session has listed any"
    );
    cx.press("backspace");
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        kernel::ui_state::set(
            "chat.commands",
            json!({
                (solo.clone()): [{"name": "old", "description": "Legacy", "hint": ""}],
                "unrelated repo": false
            }),
            cx,
        );
        let chat = chat::find(&solo, 0, cx).unwrap();
        assert_eq!(chat.read(cx).commands(cx).unwrap()[0].name, "old");
        let mut saved: serde_json::Value = kernel::ui_state::get("chat.commands", cx).unwrap();
        saved[format!("claude\0{solo}")] = json!([]);
        kernel::ui_state::set("chat.commands", saved, cx);
        assert_eq!(chat.read(cx).commands(cx), Some(vec![]));
    });
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    cx.update(|_, cx| {
        let saved: serde_json::Value = kernel::ui_state::get("chat.commands", cx).unwrap();
        assert_eq!(saved[format!("claude\0{solo}")][0]["name"], "review");
        assert_eq!(saved["unrelated repo"], false);
    });
    std::fs::remove_file(cx.sb.path("claude/go")).unwrap();
    new_chat(cx);
    cx.input("/rev");
    assert_eq!(
        label(cx, ("chat.suggest", 0usize)).as_deref(),
        Some("/review <pr> Reviews a change")
    );
    let home = cx.sb.path("codex");
    let codex = &detached_core::adapters::CODEX;
    cx.update(|_, cx| {
        let env = kernel::core(cx).env();
        assert_eq!(
            detached_core::proc::parent(&env)("CODEX_HOME"),
            Some(home.into_os_string())
        );
        let chat = chat::find(&solo, 1, cx).unwrap();
        chat.update(cx, |c, cx| c.set_provider(codex, cx));
        assert_eq!(chat.read(cx).provider.id, codex.id);
        assert_eq!(chat.read(cx).commands(cx).unwrap()[0].name, "help");
    });
    assert!(cx.find(("chat.suggest", 0usize)).is_none());
    assert_eq!(composer(cx).value(), Some("/rev"));
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
}

#[gpui_kit::test]
fn slash_hides_the_loading_hint_for_an_empty_provider_command_cache(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go"}));
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"providers": {"claude": {"commands": []}}}),
            )
            .unwrap();
    });
    cx.input("/");
    assert!(cx.find("chat.unlisted").is_none());
    assert!(cx.find(("chat.suggest", 0usize)).is_none());
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
}

#[gpui_kit::test]
fn slash_suggests_commands_and_at_suggests_files(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    cx.input("/rev");
    assert_eq!(
        label(cx, ("chat.suggest", 0usize)).as_deref(),
        Some("/review <pr> Reviews a change")
    );
    cx.press("enter");
    assert!(cx.find(("chat.suggest", 0usize)).is_none());
    cx.input("see @READ");
    wait_until(cx, |cx| cx.find(("chat.suggest", 0usize)).is_some());
    assert_eq!(
        label(cx, ("chat.suggest", 0usize)).as_deref(),
        Some("README.md")
    );
    cx.press("tab");
    cx.press("enter");
    wait_for_item(cx, "said /review see @README.md");
}

const EDIT: &str = "write README.md agent; write made-by-agent.txt x";

#[gpui_kit::test]
fn a_clear_folds_what_came_before_and_its_restore_stays_reachable(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"commands": ["clear"]})));
    let made = cx.sb.solo().join("made-by-agent.txt");
    say(cx, EDIT);
    let i = index_of(cx, "2 files changed");
    idle(cx);
    // Enter takes the suggested command first, then sends it.
    say(cx, "/clear");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.earlier").is_some());
    idle(cx);
    assert!(cx.find(("chat.back", i)).is_none(), "folded");
    assert_eq!(label(cx, "chat.earlier").as_deref(), Some("Show earlier"));
    cx.click("chat.earlier");
    assert_eq!(label(cx, "chat.earlier").as_deref(), Some("Hide earlier"));
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    cx.click(("chat.back.confirm", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("restored"));
    assert!(!made.exists());
}

#[gpui_kit::test]
fn blank_text_and_thoughts_leave_no_row(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let before = items(cx);
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Text(" \n".into()));
            s.items.push(Item::Thought(String::new()));
            cx.notify();
        });
    });
    assert_eq!(items(cx), before);
}

#[gpui_kit::test]
fn a_turn_s_changes_open_their_diff_and_the_files_go_back_and_forth(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo();
    let read = |p: &str| std::fs::read_to_string(solo.join(p)).ok();
    let before = read("README.md");
    say(cx, EDIT);
    let i = index_of(cx, "2 files changed");
    let end = index_of(cx, "Done in");
    let summary = cx.find(("chat.item", i)).unwrap().bounds();
    let timing = cx.find(("chat.item", end)).unwrap().bounds();
    assert!((summary.center().y - timing.center().y).abs() < px(1.));
    let file = SharedString::from(format!("chat.file.{i}.0"));
    assert!(cx.find(file.clone()).is_none());
    cx.click(("chat.files", i));
    assert!(cx.find(file.clone()).is_some());
    cx.click(("chat.files", i));
    assert!(cx.find(file.clone()).is_none());
    cx.click(("chat.files", i));
    cx.click(file);
    let shown = cx.workspace(|w, _| w.shown().cloned());
    assert!(
        matches!(shown, Some(Doc::Diff(d)) if d.path == "README.md" && matches!(d.right, detached_core::types::Side::Rev { .. }))
    );
    back_to_chat(cx);
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    cx.click(("chat.back.cancel", i));
    wait_until(cx, |cx| cx.find(("chat.back.plan", i)).is_none());
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    cx.click(("chat.back.confirm", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("restored"));
    assert_eq!(read("README.md"), before);
    assert_eq!(read("made-by-agent.txt"), None);
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    cx.click(("chat.back.confirm", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("restored"));
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    assert_eq!(read("made-by-agent.txt").as_deref(), Some("x"));
}

#[gpui_kit::test]
fn a_restore_the_files_moved_on_from_restores_nothing_and_plans_again(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo();
    let read = |p: &str| std::fs::read_to_string(solo.join(p)).ok();
    let before = read("README.md");
    say(cx, EDIT);
    let i = index_of(cx, "2 files changed");
    idle(cx);
    cx.click(("chat.back", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("planned"));
    std::fs::write(solo.join("made-by-agent.txt"), "mine\n").unwrap();
    cx.click(("chat.back.confirm", i));
    wait_for_item(cx, "nothing was restored");
    assert!(items(cx)[i].ends_with("planned"));
    assert_eq!(read("README.md").as_deref(), Some("agent"));
    cx.click(("chat.back.confirm", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("restored"));
    assert_eq!(read("README.md"), before);
    assert_eq!(read("made-by-agent.txt").as_deref(), Some("mine\n"));
}

const HOOK: &str = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo hi"}]}]}}"#;

#[gpui_kit::test]
fn a_trust_save_failure_before_send_reports_a_status_error(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let settings = sb.solo().join(".claude");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("settings.json"), HOOK).unwrap();
        std::fs::create_dir_all(sb.state.config_dir.join("agent-trust.json")).unwrap();
    });
    wait_until(cx, |cx| cx.find("chat.trust.accept").is_some());
    cx.click("chat.trust.accept");
    wait_until(cx, |cx| {
        cx.activity(|a, _| {
            a.message
                .as_ref()
                .is_some_and(|m| m.error && m.text.starts_with("Cannot save the trust"))
        })
    });
    wait_until(cx, |cx| cx.find("chat.trust.accept").is_some());
    cx.update(|_, cx| assert_eq!(kernel::session::all(cx).count(), 0));
}

#[gpui_kit::test]
fn the_repo_s_settings_load_once_trusted_and_a_change_asks_again(cx: &mut TestAppContext) {
    let settings = |sb: &Sandbox| sb.solo().join(".claude/settings.json");
    let cx = &mut open_seeded(cx, |sb| {
        std::fs::create_dir_all(sb.solo().join(".claude")).unwrap();
        std::fs::write(settings(sb), HOOK).unwrap();
    });
    wait_until(cx, |cx| cx.find("chat.trust").is_some());
    let review = label(cx, "chat.trust").unwrap();
    assert_eq!(review, "Review: Hook Stop: echo hi");
    say(cx, "settings");
    wait_for_item(cx, "project settings off");
    idle(cx);
    cx.click("chat.trust.accept");
    wait_for_item(cx, "load from the next message");
    assert!(cx.find("chat.trust").is_none());
    say(cx, "settings");
    wait_for_item(cx, "project settings on");
    idle(cx);

    // A change between turns ends the session at the next message, which goes on in a new one.
    std::fs::write(settings(&cx.sb), HOOK.replace("echo hi", "echo bye")).unwrap();
    say(cx, "settings");
    wait_for_item(cx, "settings changed, so the session ended");
    wait_until(cx, |cx| {
        let got = items(cx);
        let mut answers = got
            .iter()
            .rev()
            .skip_while(|i| i.split(" · ").any(|part| part.starts_with("Done ")));
        answers.next().is_some_and(|i| i == "project settings off")
    });
    assert_eq!(
        label(cx, "chat.trust").as_deref(),
        Some("Review: Hook Stop: echo bye")
    );
    cx.click("chat.trust.later");
    assert!(cx.find("chat.trust").is_none());
}

#[gpui_kit::test]
fn accepting_a_review_after_the_bytes_moved_with_the_same_items_trusts_the_new_bytes(
    cx: &mut TestAppContext,
) {
    let settings = |sb: &Sandbox| sb.solo().join(".claude/settings.json");
    let cx = &mut open_seeded(cx, |sb| {
        std::fs::create_dir_all(sb.solo().join(".claude")).unwrap();
        std::fs::write(settings(sb), HOOK).unwrap();
    });
    wait_until(cx, |cx| cx.find("chat.trust").is_some());
    std::fs::write(settings(&cx.sb), format!("{HOOK}\n")).unwrap();
    cx.click("chat.trust.accept");
    wait_until(cx, |cx| cx.find("chat.trust").is_none());
    say(cx, "settings");
    wait_for_item(cx, "project settings on");
}

#[gpui_kit::test]
fn a_settings_or_command_change_mid_turn_keeps_the_turn_and_ends_the_session_after_it(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    let hook = HOOK.replace("Stop", "PreToolUse");
    let ended = "settings changed, so the session ended";
    for (n, write) in [
        format!(".claude/settings.json {hook}"),
        format!(".claude/settings.local.json {hook}"),
    ]
    .into_iter()
    .enumerate()
    {
        let from = items(cx).len();
        say(cx, &format!("config {write}; wait go; say still going"));
        wait_until(cx, |cx| {
            items(cx)[from..]
                .iter()
                .any(|i| i.contains("changed mid-turn"))
        });
        std::fs::write(cx.sb.path("claude/go"), "").unwrap();
        wait_until(cx, |cx| {
            items(cx).iter().filter(|i| i.contains(ended)).count() == n + 1
        });
        let all = items(cx);
        let (said, got): (Vec<_>, Vec<_>) =
            all[from..].iter().partition(|i| i.starts_with("You: "));
        assert_eq!(said.len(), 1, "said once: {all:?}");
        let at = |s: &str| {
            (got.iter().position(|i| i.contains(s)))
                .unwrap_or_else(|| panic!("no {s} after {from}: {all:?}"))
        };
        // The watcher may beat the CLI's callback, so the note can precede "config block".
        let order = ["still going", "Done in ", "so the session ended"];
        assert!(
            at("config block") <= at("still going")
                && at("changed mid-turn") < at("still going")
                && order.windows(2).all(|w| at(w[0]) < at(w[1])),
            "the turn went on: {got:?}"
        );
        idle(cx);
        std::fs::remove_file(cx.sb.path("claude/go")).unwrap();
        wait_until(cx, |cx| cx.find("chat.trust").is_some());
        cx.click("chat.trust.accept");
    }
    assert!(!items(cx).iter().any(|i| i.starts_with("Stopped after ")));
}

#[gpui_kit::test]
fn trusting_during_a_turn_ends_it_and_keeps_its_changes(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        std::fs::create_dir_all(sb.solo().join(".claude")).unwrap();
        std::fs::write(sb.solo().join(".claude/settings.json"), HOOK).unwrap();
    });
    wait_until(cx, |cx| cx.find("chat.trust").is_some());
    say(cx, HANG);
    working(cx);
    std::fs::write(cx.sb.solo().join("during.txt"), "x\n").unwrap();
    cx.click("chat.trust.accept");
    wait_for_item(cx, "load from the next message");
    idle(cx);
    let i = index_of(cx, "1 file changed");
    say(cx, "settings");
    wait_for_item(cx, "project settings on");
    cx.click(("chat.files", i));
    assert_eq!(
        label(cx, SharedString::from(format!("chat.file.{i}.0"))).as_deref(),
        Some("during.txt")
    );
}

#[gpui_kit::test]
fn trusting_while_the_session_starts_sends_its_waiting_message_in_the_next(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go"}));
        std::fs::create_dir_all(sb.solo().join(".claude")).unwrap();
        std::fs::write(sb.solo().join(".claude/settings.json"), HOOK).unwrap();
    });
    wait_until(cx, |cx| cx.find("chat.trust").is_some());
    say(cx, "settings");
    cx.click("chat.trust.accept");
    wait_for_item(cx, "load from the next message");
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_for_item(cx, "project settings on");
    idle(cx);
}

#[gpui_kit::test]
fn stopping_a_chat_during_start_puts_its_message_before_new_text(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"init_wait": "go"})));
    say(cx, "hello");
    cx.input("morx");
    cx.press("shift-left");
    cx.click("chat.stop");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello\nmorx"))
    });
    cx.input("e");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello\nmore"))
    });
    assert_eq!(label(cx, "doc.chat").as_deref(), Some("New chat"));
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));

    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    cx.press("enter");
    wait_for_item(cx, "said hello\nmore");
    assert_eq!(
        items(cx).iter().filter(|i| i.starts_with("You:")).count(),
        1
    );
}

/// A turn held open with "zero" sent to it, and "two" and "three" queued behind.
fn queued_two(cx: &mut VisualTestContext) {
    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    say(cx, "zero");
    assert!(cx.find("chat.queue.steering").is_some());
    say(cx, "two");
    say(cx, "three");
    wait_until(cx, |cx| cx.find("chat.queue.1").is_some());
}

#[gpui_kit::test]
fn queued_messages_go_one_per_turn_in_order(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    queued_two(cx);
    assert_eq!(cx.find("chat.queue.0").unwrap().label(), Some("two"));
    assert_eq!(cx.find("chat.queue.1").unwrap().label(), Some("three"));
    assert_eq!(composer(cx).value(), Some(""));
    std::fs::write(cx.sb.path("claude/g1"), "").unwrap();
    wait_for_item(cx, "said three");
    let all = items(cx);
    let at = |t: &str| all.iter().position(|i| i.contains(t)).unwrap();
    assert!(at("said one") < at("said zero") && at("said zero") < at("said two"));
    assert!(at("said two") < at("said three"));
    assert!(cx.find("chat.queue.0").is_none());
}

#[gpui_kit::test]
fn queued_edits_and_removal_undo_preserve_the_composer(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    queued_two(cx);
    cx.click("chat.composer");
    cx.input("the next draft");
    cx.click("chat.queue.1");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    cx.input(" cancelled edit");
    assert_eq!(composer(cx).value(), Some("the next draft"));
    cx.click("chat.queue.cancel");
    assert_eq!(cx.find("chat.queue.0").unwrap().label(), Some("two"));
    assert_eq!(cx.find("chat.queue.1").unwrap().label(), Some("three"));
    cx.click("chat.queue.1");
    cx.press("secondary-a");
    cx.input("edited three");
    cx.click("chat.queue.save");
    assert_eq!(composer(cx).value(), Some("the next draft"));
    cx.click("chat.queue.0.remove");
    assert_eq!(
        cx.find("chat.queue.0").unwrap().label(),
        Some("edited three")
    );
    assert!(cx.find("chat.queue.1").is_none());
    let undo = cx.update(|w, cx| {
        use gpui_kit::test::TestQueryExt as _;
        w.render_frame(cx);
        let button = w.find_by_label("Undo");
        assert_eq!(button.role(), Some(Role::Button));
        button.path().last().unwrap().clone()
    });
    cx.click(undo);
    assert_eq!(cx.find("chat.queue.0").unwrap().label(), Some("two"));
    assert_eq!(
        cx.find("chat.queue.1").unwrap().label(),
        Some("edited three")
    );
    std::fs::write(cx.sb.path("claude/g1"), "").unwrap();
    let two = index_of(cx, "said two");
    assert!(two < index_of(cx, "said edited three"));
    assert_eq!(composer(cx).value(), Some("the next draft"));
}

#[gpui_kit::test]
fn stop_puts_the_queued_messages_back_into_the_input(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    queued_two(cx);
    cx.click("chat.stop");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("two\n\nthree"))
    });
    idle(cx);
    assert!(cx.find("chat.queue.0").is_none());
    assert!(!items(cx).iter().any(|i| i.contains("said two")));
}

#[gpui_kit::test]
fn a_failed_start_restores_the_prompt_without_taking_focus(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go", "init_exit": true}))
    });
    say(cx, "hello");
    cx.click("chat.more");
    let focus = cx.update(|w, cx| w.focused(cx)).unwrap();
    assert_eq!(composer(cx).focused(), Some(false));
    assert_eq!(composer(cx).value(), Some(""));

    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello"))
    });
    assert_eq!(cx.update(|w, cx| w.focused(cx)), Some(focus));
}

#[gpui_kit::test]
fn a_failed_start_keeps_file_completion_on_the_right_word(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go", "init_exit": true}))
    });
    say(cx, "hello");
    cx.input("@READ");
    let ready = |cx: &mut VisualTestContext| {
        label(cx, ("chat.suggest", 0usize)).as_deref() == Some("README.md")
    };
    wait_until(cx, ready);
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello\n@READ")) && ready(cx)
    });
    cx.press("tab");
    assert_eq!(composer(cx).value(), Some("hello\n@README.md "));
}

#[gpui_kit::test]
fn opening_past_conversations_keeps_the_recovered_draft_in_its_chat(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        fake(sb, json!({"init_wait": "go"}));
        past(sb, &sb.solo(), "recent", "Most recent", 60);
        past(sb, &sb.solo(), "older", "Older", 120);
    });
    let repo = cx.sb.solo().display().to_string();
    let original = Doc::Chat {
        repo: repo.clone(),
        n: 0,
    };
    say(cx, "hello");
    cx.click("chat.stop");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello"))
    });
    assert_eq!(label(cx, "doc.chat").as_deref(), Some("New chat"));
    assert!(cx.find("chat.provider.pick").is_some());
    std::fs::write(cx.sb.path("claude/go"), "").unwrap();

    wait_until(cx, |cx| {
        label(cx, ("chat.past", 0usize)).as_deref() == Some("Most recent")
    });
    cx.click(("chat.past", 0usize));
    wait_for_item(cx, "fixed");
    assert_eq!(composer(cx).value(), Some(""));
    cx.workspace(|w, cx| w.show(original.clone(), cx));
    assert_eq!(composer(cx).value(), Some("hello"));

    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "panel.chats"));
    cx.input("Older");
    wait_until(cx, |cx| {
        label(cx, ("palette.row", 0usize)).as_deref() == Some("Older")
    });
    cx.press("enter");
    wait_for_item(cx, "fixed");
    assert_eq!(composer(cx).value(), Some(""));
    cx.workspace(|w, cx| w.show(original.clone(), cx));
    assert_eq!(composer(cx).value(), Some("hello"));

    cx.click("chat.input");
    cx.press("secondary-a");
    cx.press("backspace");
    assert_eq!(composer(cx).value(), Some(""));
    new_chat(cx);
    assert_eq!(cx.workspace(|w, _| w.shown().cloned()), Some(original));
}

#[gpui_kit::test]
fn a_repo_whose_settings_run_nothing_loads_them_unasked(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        std::fs::create_dir_all(sb.solo().join(".claude")).unwrap();
        std::fs::write(
            sb.solo().join(".claude/settings.json"),
            r#"{"model":"opus"}"#,
        )
        .unwrap();
    });
    say(cx, "settings");
    wait_for_item(cx, "project settings on");
    assert!(cx.find("chat.trust").is_none());
}

#[gpui_kit::test]
fn the_env_file_is_denied_to_the_agent_s_reads(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        std::fs::write(sb.solo().join(".env"), "KEY=1\n").unwrap()
    });
    say(cx, "read .env");
    wait_for_item(cx, "Blocked Read: Read(//**/.env*)");
    idle(cx);
    say(cx, "read README.md");
    wait_for_item(cx, "Read README.md ok");
}

#[gpui_kit::test]
fn the_context_shows_by_part(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let context = json!({"totalTokens": 53000, "maxTokens": 200000, "categories": [
            {"name": "System prompt", "tokens": 3000}, {"name": "Messages", "tokens": 50000},
            {"name": "Free space", "tokens": 147000}]});
        fake(sb, json!({"context": context}));
    });
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    cx.click("chat.more");
    wait_until(cx, |cx| cx.find("chat.usage").is_some());
    let usage = cx.find("chat.usage").unwrap();
    assert_eq!(usage.label(), Some("Context 26%"));
    assert_eq!(
        usage.description(),
        Some("System prompt 3.0k, Messages 50.0k"),
        "free space is not a part"
    );
}

#[gpui_kit::test]
fn a_claude_the_client_cannot_talk_to_names_the_terminal_and_the_floor(cx: &mut TestAppContext) {
    let bin = tempfile::tempdir().unwrap();
    let cli = detached_core::adapters::testutil::fake_cli(bin.path(), "2.1.400");
    let cx = &mut open_seeded(cx, |sb| _ = claude(sb, &cli));
    say(cx, "hello");
    wait_for_item(cx, "claude 2.1.400 is not supported yet");
    let note = items(cx)
        .into_iter()
        .find(|i| i.contains("not supported"))
        .unwrap();
    for part in ["terminal tab", "2.1.322", "DISABLE_AUTOUPDATER"] {
        assert!(note.contains(part), "{part:?} in {note}");
    }
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello"))
    });
}

#[gpui_kit::test]
fn the_chat_names_what_runs_by_the_provider_s_label(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    assert_eq!(label(cx, "chat.name").as_deref(), Some(CLAUDE.name));
    assert_eq!(label(cx, "doc.chat").as_deref(), Some("New chat"));
    assert_eq!(
        description(cx, "doc.chat").as_deref(),
        Some(format!("{} · solo", CLAUDE.name).as_str())
    );
    say(cx, ASK);
    let i = index_of(cx, "Allow Run");
    assert_eq!(
        description(cx, ("chat.ask.title", i)).as_deref(),
        Some(format!("Requested by {}", CLAUDE.name).as_str())
    );
}

#[gpui_kit::test]
fn the_chats_app_lists_open_chats_and_past_ones_in_the_workspace(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "old1", "Fix the build", 60);
        let far = sb.path("far");
        std::fs::create_dir_all(&far).unwrap();
        past(sb, &far, "far", "Elsewhere", 30);
        let other = detached_core::api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let far = far.display().to_string();
        detached_core::api::add_folder(&sb.state, Some(other), far).unwrap();
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 0usize)).is_some());
    assert_eq!(
        label(cx, ("chats.past", 0usize)).as_deref(),
        Some("Fix the build")
    );
    assert!(
        cx.find(("chats.past", 1usize)).is_none(),
        "outside the current workspace"
    );
    assert_eq!(
        label(cx, ("chats.open", 0usize)).as_deref(),
        Some("New chat")
    );
    assert_eq!(
        description(cx, ("chats.open", 0usize)).as_deref(),
        Some("Idle · solo")
    );
    let at = gpui_kit::point(gpui_kit::px(12.), gpui_kit::px(9.));
    cx.update(|w, cx| w.click_at(("chats.past", 0usize), at, cx));
    settle(cx);
    wait_for_item(cx, "fixed");
    cx.click("tab.chats");
    pick(cx, "chats.new", "Refresh");
    wait_until(cx, |cx| {
        label(cx, ("chats.open", 0usize)).as_deref() == Some("Fix the build")
    });
    assert!(cx.find(("chats.past", 0usize)).is_none(), "shown once");

    let original = cx.workspace(|w, _| w.id().unwrap().to_string());
    let all = cx.settings(|s| s.workspaces.clone());
    let other = all.into_iter().find(|w| w.name == "Other").unwrap().id;
    cx.workspace(|w, cx| w.switch(other.clone(), cx));
    wait_until(cx, |cx| cx.workspace(|w, _| w.id() == Some(other.as_str())));
    cx.click("tab.chats");
    wait_until(cx, |cx| {
        label(cx, ("chats.past", 0usize)).as_deref() == Some("Elsewhere")
    });
    assert!(cx.find(("chats.past", 1usize)).is_none());
    assert!(
        cx.find(("chats.open", 0usize)).is_none(),
        "the other workspace's open chat"
    );
    cx.workspace(|w, cx| w.switch(original.clone(), cx));
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.id() == Some(original.as_str()))
    });
    cx.click("tab.chats");
    cx.update(|w, cx| w.click_at(("chats.open", 0usize), at, cx));
    let repo = cx.sb.solo().display().to_string();
    wait_until(cx, |cx| {
        cx.workspace(|w, _| {
            w.id() == Some(original.as_str())
                && w.shown()
                    == Some(&Doc::Chat {
                        repo: repo.clone(),
                        n: 0,
                    })
        })
    });
    wait_for_item(cx, "fixed");
}

#[gpui_kit::test]
fn a_session_chat_reads_its_checkout_s_playbook(cx: &mut TestAppContext) {
    use detached_core::store::{Kind, RepoStore};

    let mut session = String::new();
    let mut repo = String::new();
    let cx = &mut open_seeded(cx, |sb| {
        let checkout = sb.root().join("mission-playbook");
        let path = checkout.display().to_string();
        sb.git(&sb.solo(), &["worktree", "add", "-b", "topic", &path]);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        let adopted =
            detached_core::sessions::adopt(&sb.state, workspace, "Topic", &[path]).unwrap();
        session = adopted.id;
        repo = adopted.members[0].path.clone();
        let store = RepoStore::open(&sb.state, Path::new(&repo)).unwrap();
        let files = [(
            Default::default(),
            b"Check the API contract first.".to_vec(),
        )]
        .into();
        store
            .write(&sb.state, Kind::Playbooks, "work.md", &files)
            .unwrap();
    });
    cx.click(SharedString::from(format!("rail.session.{session}")));
    new_chat(cx);
    let q = format!(r#"query {{ playbook(name: "work", repo: {repo:?}) }}"#);
    say(cx, &q);
    wait_for_item(cx, "Check the API contract first.");
    wait_for_item(cx, "Never estimate time");
}

#[gpui_kit::test]
fn a_named_session_s_chat_keeps_its_worktree_scope_in_the_background(cx: &mut TestAppContext) {
    let mut session = String::new();
    let cx = &mut with_saved_chats(cx, |sb| {
        let linked = sb.root().join("adopted");
        let path = linked.display().to_string();
        sb.git(&sb.solo(), &["worktree", "add", "-b", "topic", &path]);
        past(sb, &sb.solo(), "main-past", "Main checkout history", 60);
        past(sb, &linked, "worktree-past", "Adopted worktree history", 30);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        session = detached_core::sessions::adopt(&sb.state, workspace, "Topic", &[path])
            .unwrap()
            .id;
    });
    cx.click("sessions.fold");
    let row = SharedString::from(format!("sessions.row.{session}"));
    cx.click(row.clone());
    new_chat(cx);
    let repo = detached_core::os::canonical(&cx.sb.root().join("adopted"))
        .unwrap()
        .display()
        .to_string();
    let Some(Doc::Chat { repo: cwd, n }) = cx.workspace(|w, _| w.shown().cloned()) else {
        panic!("Expected a session chat");
    };
    let owner = detached_core::sessions::chat_owner(&cx.sb.state, &cwd).unwrap();
    assert_eq!(owner.1, session);
    assert!(
        cx.find("chat.checkout").is_none(),
        "redundant checkout row hides when matching the active session name"
    );
    assert!(description(cx, "doc.chat").is_some_and(|tip| tip.contains("Topic")));
    cx.click("tab.chats");
    wait_until(cx, |cx| {
        label(cx, ("chats.past", 0usize)).as_deref() == Some("Adopted worktree history")
    });
    assert!(cx.find(("chats.past", 1usize)).is_none());
    cx.click("chats.new");
    let places: Vec<_> = (0..8usize)
        .filter_map(|n| label(cx, ("menu.item", n)))
        .collect();
    assert_eq!(places, ["This session", "solo", "Refresh"]);
    cx.press("escape");

    back_to_chat(cx);
    say(cx, "write brief.md Scratch; hello");
    wait_for_item(cx, "said hello");
    assert_eq!(
        std::fs::read_to_string(Path::new(&cwd).join("brief.md")).unwrap(),
        "Scratch"
    );
    assert!(!Path::new(&repo).join("brief.md").exists());
    idle(cx);
    say(cx, "die");
    wait_for_item(cx, "exited with code 3");
    idle(cx);
    cx.click("sessions.row.main");
    assert_eq!(
        cx.workspace(|w, _| w.session_id().to_owned()),
        detached_core::sessions::MAIN
    );
    let chat = cx.update(|_, cx| {
        let scope = kernel::calls::ScopeId::local(owner.0.into());
        let chat = kernel::chat::find(&scope, owner.1, &cwd, n, cx).unwrap();
        assert!(!chat.read(cx).visible());
        chat.update(cx, |chat, cx| {
            assert!(chat.send("query { workspace { repos { path } } }", cx));
        });
        chat
    });
    wait_until(cx, |cx| cx.update(|_, cx| !chat.read(cx).busy(cx)));
    let replies = cx.update(|_, cx| {
        chat.read(cx)
            .feed(cx)
            .filter_map(|(_, item)| match item {
                Item::Text(text) => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    let answer = json!({"workspace": {"repos": [{"path": repo}]}});
    assert!(
        replies.iter().any(|reply| {
            serde_json::from_str::<serde_json::Value>(reply)
                .is_ok_and(|got| got["data"] == answer && got.get("errors").is_none())
        }),
        "background chat replies: {replies:?}"
    );
    cx.click(row);
    cx.click(SharedString::from(format!(
        "sessions.chat.{session}.{cwd}.{n}"
    )));
    assert_eq!(
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Chat {
            repo: cwd.clone(),
            n
        })
    );
    wait_for_item(cx, &format!(r#""path":{}"#, json!(repo)));
    idle(cx);
    new_chat(cx);
    say(cx, "write second.md Other scratch; hi");
    wait_for_item(cx, "said hi");
    let Some(Doc::Chat { repo: next, .. }) = cx.workspace(|w, _| w.shown().cloned()) else {
        panic!("Expected another session chat");
    };
    assert_ne!(next, cwd);
    assert!(!Path::new(&next).join("brief.md").exists());
    assert_eq!(
        std::fs::read_to_string(Path::new(&cwd).join("brief.md")).unwrap(),
        "Scratch"
    );
}

#[gpui_kit::test]
fn a_folder_s_chat_snapshots_each_repo_in_it_and_goes_back_in_each(cx: &mut TestAppContext) {
    let cx = &mut open_layout(cx);
    let group = cx.sb.ws().join("group");
    let repo = group.display().to_string();
    cx.workspace(|w, cx| w.show(Doc::Chat { repo, n: 0 }, cx));
    settle(cx);
    assert!(description(cx, "doc.chat").is_some_and(|l| l.ends_with("group/")));
    say(cx, "write api/README.md agent; write web/by-agent.txt x");
    let api = index_of(cx, "changed in group/api");
    index_of(cx, "changed in group/web");
    cx.click(("chat.back", api));
    wait_until(cx, |cx| items(cx)[api].ends_with("planned"));
    cx.click(("chat.back.confirm", api));
    wait_until(cx, |cx| items(cx)[api].ends_with("restored"));
    let readme = std::fs::read_to_string(group.join("api/README.md")).unwrap();
    assert_ne!(readme, "agent", "back in api");
    assert!(group.join("web/by-agent.txt").exists(), "web stays");
}

#[gpui_kit::test]
fn earlier_chats_archive_and_return_to_search_without_a_saved_tab(cx: &mut TestAppContext) {
    let titles = [
        "Release notes for the desktop client A",
        "Release notes for the desktop client B",
    ];
    let mut files = vec![];
    let app = &mut open_seeded(cx, |sb| {
        for (id, title, age) in [
            ("a", titles[0], 60),
            ("b", titles[1], 120),
            ("other", "Unrelated", 180),
        ] {
            files.push(past(sb, &sb.solo(), id, title, age));
        }
    });
    app.click("sessions.fold");
    let earlier = "sessions.earlier.main";
    wait_until(app, |cx| {
        label(cx, earlier).as_deref() == Some("Chat history (3)")
    });
    app.click(earlier);
    let query = "Release notes";
    app.input(query);
    let row = |i: usize| ("palette.row", i);
    let action = |i: usize| ("palette.history.action", i);
    let first = label(app, row(0)).unwrap();
    let second = label(app, row(1)).unwrap();
    assert!(
        titles.contains(&first.as_str()) && titles.contains(&second.as_str()) && first != second
    );
    assert!(app.find(row(2)).is_none());
    let back_at = |cx: &mut VisualTestContext, i, title: &str| {
        let query_field = cx.find("palette.query").unwrap();
        assert_eq!(query_field.value(), Some(query));
        assert_eq!(query_field.focused(), Some(true));
        let selected = cx.find(row(i)).unwrap();
        assert_eq!(selected.label(), Some(title));
        assert_eq!(selected.selected(), Some(true));
        assert!(cx.find("palette.history").is_none());
    };

    app.press("down");
    app.press("shift-f10");
    assert!(app.find("palette.query").is_none());
    assert_eq!(
        label(app, "palette.history.title").as_deref(),
        Some(second.as_str())
    );
    app.press("escape");
    back_at(app, 1, &second);

    let more = ("palette.chat.actions", 1usize);
    app.press("tab");
    assert_eq!(app.find(more).unwrap().focused(), Some(true));
    app.press("enter");
    app.click(action(2));
    app.press("enter");
    assert_eq!(app.find(more).unwrap().focused(), Some(true));
    app.press("shift-tab");
    back_at(app, 1, &second);

    app.update(|w, cx| w.right_click(row(0), cx));
    assert_eq!(
        label(app, "palette.history.title").as_deref(),
        Some(first.as_str())
    );
    assert_eq!(
        label(app, action(1)).as_deref(),
        Some("Archive conversation")
    );
    app.click(action(1));
    wait_until(app, |cx| {
        cx.find(row(1)).is_none() && label(cx, row(0)) == Some(second.clone())
    });
    back_at(app, 0, &second);

    app.click(("palette.chat.actions", 0usize));
    assert_eq!(
        label(app, action(2)).as_deref(),
        Some("Delete conversation…")
    );
    app.click(action(2));
    assert_eq!(
        label(app, "palette.history.title").as_deref(),
        Some(second.as_str())
    );
    assert_eq!(label(app, action(0)).as_deref(), Some("Cancel"));
    assert_eq!(app.find(action(0)).unwrap().focused(), Some(true));
    app.press("enter");
    back_at(app, 0, &second);
    assert!(files.iter().all(|f| f.exists()));

    app.press("shift-f10");
    app.press("down");
    app.press("down");
    app.press("enter");
    app.press("tab");
    assert_eq!(label(app, action(1)).as_deref(), Some("Delete"));
    assert_eq!(app.find(action(1)).unwrap().focused(), Some(true));
    app.press("enter");
    let deleted = titles.iter().position(|s| *s == second).unwrap();
    wait_until(app, |cx| {
        !files[deleted].exists() && cx.find("palette.empty").is_some()
    });
    assert!(files[1 - deleted].exists() && files[2].exists());
    assert_eq!(app.find("palette.query").unwrap().value(), Some(query));
    assert_eq!(app.find("palette.query").unwrap().focused(), Some(true));

    app.press("escape");
    app.click("sessions.archive");
    let archived = ("archive.pastChat", 0usize);
    wait_until(app, |cx| {
        label(cx, archived).as_deref() == Some(first.as_str())
    });
    app.update(|w, cx| w.right_click(archived, cx));
    app.update(|w, cx| assert!(menu::pick("Unarchive conversation", w, cx)));
    wait_until(app, |cx| {
        label(cx, earlier).as_deref() == Some("Chat history (2)")
    });
    app.click(earlier);
    app.input(query);
    assert_eq!(label(app, row(0)), Some(first));
}

#[gpui_kit::test]
fn a_past_chat_archives_unarchives_and_deletes_after_a_confirm(cx: &mut TestAppContext) {
    let files = std::cell::RefCell::new(None);
    let cx = &mut with_saved_chats(cx, |sb| {
        let keep = past(sb, &sb.solo(), "a", "Keep me", 60);
        let drop = past(sb, &sb.solo(), "b", "Drop me", 120);
        *files.borrow_mut() = Some((keep, drop));
    });
    let (keep, drop) = files.into_inner().unwrap();
    let on_hover = |cx: &mut VisualTestContext, row: usize, button: &'static str| {
        cx.update(|w, cx| w.hover(("chats.past", row), cx));
        cx.click((button, row));
    };
    let title = |cx: &mut VisualTestContext, row: usize| label(cx, ("chats.past", row));
    cx.click("tab.chats");
    wait_until(cx, |cx| title(cx, 1).is_some());

    on_hover(cx, 0, "chats.archive");
    wait_until(cx, |cx| {
        label(cx, "chats.archived").as_deref() == Some("Archived (1)")
    });
    assert_eq!(title(cx, 0).as_deref(), Some("Drop me"));
    cx.click("chats.archived");
    assert_eq!(
        title(cx, 1).as_deref(),
        Some("Keep me"),
        "shown under Archived"
    );
    on_hover(cx, 1, "chats.archive");
    wait_until(cx, |cx| cx.find("chats.archived").is_none());
    assert_eq!(title(cx, 0).as_deref(), Some("Keep me"), "back in place");

    on_hover(cx, 1, "chats.delete");
    assert!(title(cx, 1).is_none(), "asks first");
    cx.click(("chats.delete.confirm", 1usize));
    assert!(title(cx, 1).is_none() && title(cx, 0).is_some());
    wait_until(cx, |_| keep.exists() && !drop.exists());
}

fn group(cx: &mut VisualTestContext, i: usize) -> (Option<String>, Option<bool>) {
    let e = cx.find(("chats.group", i));
    let label = e.as_ref().and_then(|e| e.label().map(String::from));
    (label, e.and_then(|e| e.expanded()))
}

/// Chats group `i`'s open state once the window is closed and another opened, as after a restart.
fn group_after_restart(cx: &mut VisualTestContext, i: usize) -> Option<bool> {
    cx.update(|w, _| w.remove_window());
    settle(cx);
    let w = cx.cx.update(detached_app::shell::open).unwrap();
    settle(cx);
    cx.update_window(w, |_, w, cx| w.click("sessions.row.main", cx))
        .unwrap();
    settle(cx);
    cx.update_window(w, |_, w, cx| w.click("tab.chats", cx))
        .unwrap();
    settle(cx);
    cx.update_window(w, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(("chats.group", i)).and_then(|e| e.expanded())
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_chats_group_by_place_open_ones_first_and_the_newest_groups_start_open(
    cx: &mut TestAppContext,
) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "s", "In solo", 30);
        past(sb, &sb.repo("app"), "a", "In app", 60);
        past(sb, &sb.ws(), "w", "In ws", 90);
        past(sb, &sb.repo("lib"), "l", "In lib", 120);
        past(sb, &sb.repo("group/api"), "g", "In api", 240);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| group(cx, 4).0.is_some());
    // Solo has the open chat; then newest first, a folder's own chats as a group of their own.
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(true)));
    assert_eq!(group(cx, 1), (Some("app".into()), Some(true)));
    assert_eq!(group(cx, 2), (Some("ws/".into()), Some(true)));
    assert_eq!(
        group(cx, 3),
        (Some("lib".into()), Some(false)),
        "not in the 3 newest"
    );
    assert_eq!(group(cx, 4).1, Some(false));
    let titles: Vec<_> = (0usize..3).map(|i| label(cx, ("chats.past", i))).collect();
    let want = ["In solo", "In app", "In ws"].map(|t| Some(t.to_string()));
    assert_eq!(titles, want);
    assert_eq!(
        description(cx, ("chats.group", 3usize)).as_deref(),
        Some("1 chat")
    );

    cx.click(("chats.group", 2usize));
    assert_eq!(
        group(cx, 2).1,
        Some(false),
        "the folder's chats close alone"
    );
    assert_eq!(group(cx, 1).1, Some(true));
    cx.click(("chats.group", 0usize));
    assert_eq!(
        description(cx, ("chats.group", 0usize)).as_deref(),
        Some("2 chats")
    );
    assert_eq!(label(cx, ("chats.past", 0usize)).as_deref(), Some("In app"));
}

#[gpui_kit::test]
fn places_of_the_same_name_are_told_apart_by_their_parent(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        let mut folders = vec![];
        for (side, age) in [("a", 30), ("b", 60)] {
            let dir = sb.path(side).join("shared");
            std::fs::create_dir_all(&dir).unwrap();
            past(sb, &dir, side, side, age);
            folders.push(dir.display().to_string());
        }
        let ws = detached_core::api::save_workspace(&sb.state, "Twins".into(), None).unwrap();
        for f in folders {
            detached_core::api::add_folder(&sb.state, Some(ws.clone()), f).unwrap();
        }
    });
    let all = cx.settings(|s| s.workspaces.clone());
    let twins = all.into_iter().find(|w| w.name == "Twins").unwrap().id;
    cx.workspace(|w, cx| w.switch(twins.clone(), cx));
    wait_until(cx, |cx| cx.workspace(|w, _| w.id() == Some(twins.as_str())));
    cx.click("tab.chats");
    let names = |cx: &mut VisualTestContext| -> Vec<String> {
        (0..3usize).filter_map(|i| group(cx, i).0).collect()
    };
    wait_until(cx, |cx| {
        let names = names(cx);
        names.contains(&"a/shared/".into()) && names.contains(&"b/shared/".into())
    });
    assert!(!names(cx).contains(&"shared/".into()));
}

#[gpui_kit::test]
fn a_chat_s_title_takes_the_row_s_width_and_keeps_it_on_hover(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        let long = "A title long enough to want the whole width of the row and more";
        past(sb, &sb.solo(), "a", long, 60);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 0usize)).is_some());
    let title =
        |cx: &mut VisualTestContext| cx.find(("chats.past.title", 0usize)).unwrap().bounds();
    let row = cx.find(("chats.past", 0usize)).unwrap().bounds();
    assert!(
        (row.size.height - ui::theme::control::height()).abs() <= px(1.),
        "past row is one line: {row:?}"
    );
    let rest = title(cx);
    let padding = ui::space::MD;
    assert_eq!(rest.left() - row.left(), padding);
    assert!(rest.right() <= row.right() - padding);
    cx.update(|w, cx| w.hover(("chats.past", 0usize), cx));
    assert_eq!(title(cx), rest);
}

#[gpui_kit::test]
fn chats_rows_are_one_line_and_carry_state_and_place_in_tooltips(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "old1", "Saved topic", 60);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 0usize)).is_some());
    let expected = ui::theme::control::height();
    let open = cx.find(("chats.open", 0usize)).unwrap().bounds();
    let past_row = cx.find(("chats.past", 0usize)).unwrap().bounds();
    assert!((open.size.height - expected).abs() <= px(1.), "{open:?}");
    assert!(
        (past_row.size.height - expected).abs() <= px(1.),
        "{past_row:?}"
    );
    assert_eq!(
        description(cx, ("chats.past", 0usize)).as_deref(),
        Some("solo")
    );

    cx.update(|w, cx| w.hover(("chats.open", 0usize), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains("Idle · solo")),
            "open row tooltip carries state and place"
        );
    });

    cx.update(|w, cx| w.hover(("chats.past", 0usize), cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| t.visible()
                && t.text().contains("Saved topic")
                && t.text().contains("solo")),
            "past row tooltip carries title and place"
        );
    });
}

#[gpui_kit::test]
fn chats_filter_hides_when_a_bucket_is_empty_and_resets_safely(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |_| {});
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.open", 0usize)).is_some());
    assert!(
        cx.find("chats.filter").is_none(),
        "filter hides when only open chats exist"
    );

    past(&cx.sb, &cx.sb.solo(), "p1", "Past one", 60);
    pick(cx, "chats.new", "Refresh");
    wait_until(cx, |cx| cx.find(("chats.past", 0usize)).is_some());
    assert!(
        cx.find("chats.filter").is_some(),
        "filter shows once both open and past chats exist"
    );

    cx.update(|w, cx| w.within("chats.filter").click(1usize, cx));
    settle(cx);
    assert!(cx.find(("chats.past", 0usize)).is_none());

    cx.update(|w, cx| w.hover(("chats.open", 0usize), cx));
    cx.click(("chats.open.end", 0usize));
    wait_until(cx, |cx| cx.find(("chats.open", 0usize)).is_none());
    assert!(
        cx.find("chats.filter").is_none(),
        "filter hides again once open bucket is empty"
    );
    assert!(
        cx.find(("chats.past", 0usize)).is_some(),
        "resetting filter leaves past chats reachable"
    );
}

#[gpui_kit::test]
fn a_group_starts_as_the_old_tree_left_its_place(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "s", "In solo", 30);
        past(sb, &sb.ws(), "w", "In ws", 60);
        past(sb, &sb.repo("app"), "a", "In app", 90);
    });
    let (solo, ws) = (cx.sb.solo(), cx.sb.ws());
    let (solo, ws) = (solo.display().to_string(), ws.display().to_string());
    cx.update(|_, cx| {
        kernel::ui_state::set(&format!("chats.tree.{solo}"), false, cx);
        // The folder's node held app: it says nothing of the folder's own chats.
        kernel::ui_state::set(&format!("chats.tree.{ws}"), false, cx);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| group(cx, 2).0.is_some());
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(false)));
    assert_eq!(group(cx, 1), (Some("ws/".into()), Some(true)));
    assert_eq!(group(cx, 2), (Some("app".into()), Some(true)));

    let here = format!("chats.tree.{ws}#here");
    cx.update(|_, cx| kernel::ui_state::set(&here, false, cx));
    settle(cx);
    assert_eq!(group(cx, 1).1, Some(false), "its own chats were under here");
    cx.click(("chats.group", 1usize));
    assert_eq!(group(cx, 1).1, Some(true), "a click outranks the old tree");
    assert_eq!(group_after_restart(cx, 1), Some(true));
}

#[gpui_kit::test]
fn a_group_closes_and_opens_by_click_and_arrows_and_stays_so_after_a_restart(
    cx: &mut TestAppContext,
) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "a", "First", 60);
        past(sb, &sb.solo(), "b", "Second", 120);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 1usize)).is_some());
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(true)));

    cx.click(("chats.group", 0usize));
    assert_eq!(group(cx, 0).1, Some(false));
    assert!(cx.find(("chats.past", 0usize)).is_none());
    cx.press("right");
    assert_eq!(group(cx, 0).1, Some(true));
    cx.press("down");
    cx.press("left");
    assert_eq!(
        group(cx, 0).1,
        Some(true),
        "left on a chat goes up to its group"
    );
    cx.press("left");
    assert_eq!(group(cx, 0).1, Some(false));
    assert_eq!(group_after_restart(cx, 0), Some(false));
}

#[gpui_kit::test]
fn the_chats_search_opens_the_groups_it_matches_in_and_hides_the_rest(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "s", "Fix the build", 60);
        past(sb, &sb.repo("app"), "a", "In app", 120);
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| group(cx, 1).0.is_some());
    cx.click(("chats.group", 0usize));
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(false)));
    cx.click("chats.search");
    cx.input("build");
    assert_eq!(group(cx, 0), (Some("solo".into()), Some(true)));
    assert!(group(cx, 1).0.is_none(), "app matches nothing");
    assert_eq!(
        label(cx, ("chats.past", 0usize)).as_deref(),
        Some("Fix the build")
    );
    cx.press("escape");
    assert_eq!(
        group(cx, 0),
        (Some("solo".into()), Some(false)),
        "closed again"
    );
}

#[gpui_kit::test]
fn a_group_s_chats_past_five_wait_behind_show_more(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |sb| {
        for i in 0..7u64 {
            past(
                sb,
                &sb.solo(),
                &format!("c{i}"),
                &format!("Chat {i}"),
                60 * (i + 1),
            );
        }
    });
    cx.click("tab.chats");
    wait_until(cx, |cx| cx.find(("chats.past", 4usize)).is_some());
    assert!(cx.find(("chats.past", 5usize)).is_none());
    assert_eq!(
        label(cx, ("chats.more", 0usize)).as_deref(),
        Some("Show 2 more")
    );
    cx.click(("chats.more", 0usize));
    assert_eq!(label(cx, ("chats.past", 6usize)).as_deref(), Some("Chat 6"));
    assert!(cx.find(("chats.more", 0usize)).is_none());
}

#[gpui_kit::test]
fn the_keys_walk_the_chats_archive_and_delete_and_the_filter_splits_active_from_past(
    cx: &mut TestAppContext,
) {
    let file = std::cell::RefCell::new(None);
    let cx = &mut with_saved_chats(cx, |sb| {
        past(sb, &sb.solo(), "a", "First", 60);
        *file.borrow_mut() = Some(past(sb, &sb.solo(), "b", "Second", 120));
    });
    let second = file.into_inner().unwrap();
    let title = |cx: &mut VisualTestContext, row: usize| label(cx, ("chats.past", row));
    cx.click("tab.chats");
    wait_until(cx, |cx| title(cx, 1).is_some());
    let open = cx.find(("chats.open", 0usize)).unwrap();
    assert_eq!(open.description(), Some("Idle · solo"), "no turn yet");

    cx.click("chats.list");
    for _ in 0..3 {
        cx.press("down");
    }
    cx.press("e");
    wait_until(cx, |cx| {
        label(cx, "chats.archived").as_deref() == Some("Archived (1)")
    });
    assert_eq!(title(cx, 0).as_deref(), Some("Second"));

    cx.press("backspace");
    assert!(
        cx.find(("chats.confirm", 0usize)).is_some(),
        "asks in the row's place"
    );
    cx.press("escape");
    assert_eq!(title(cx, 0).as_deref(), Some("Second"));
    cx.press("backspace");
    cx.press("enter");
    wait_until(cx, |_| !second.exists());

    let pick = |cx: &mut VisualTestContext, option: usize| {
        cx.update(|w, cx| w.within("chats.filter").click(option, cx));
        settle(cx);
    };
    pick(cx, 1);
    assert!(cx.find(("chats.open", 0usize)).is_some() && cx.find("chats.archived").is_none());
    pick(cx, 2);
    assert!(cx.find(("chats.open", 0usize)).is_none() && cx.find("chats.archived").is_some());

    pick(cx, 1);
    cx.click("chats.list");
    cx.press("down");
    cx.press("down");
    cx.press("enter");
    say(cx, "continue from the list");
    wait_for_item(cx, "said continue from the list");
}

#[gpui_kit::test]
fn an_open_chat_shows_whether_it_waits_for_you_or_is_done(cx: &mut TestAppContext) {
    let cx = &mut with_saved_chats(cx, |_| {});
    let state = |cx: &mut VisualTestContext| {
        cx.find(("chats.open", 0usize))
            .and_then(|e| e.description().map(String::from))
    };
    say(cx, ASK);
    wait_for_item(cx, "waiting");
    cx.click("tab.chats");
    assert_eq!(state(cx).as_deref(), Some("Waiting · solo"));
    cx.update(|w, cx| w.right_click(("chats.open", 0usize), cx));
    cx.update(|w, cx| assert!(!menu::pick("Archive", w, cx)));
    cx.press("escape");
    cx.click("chats.list");
    cx.press("down");
    cx.press("down");
    cx.press("e");
    assert_eq!(state(cx).as_deref(), Some("Waiting · solo"));
    back_to_chat(cx);
    let i = index_of(cx, "waiting");
    cx.click(("chat.allow", i));
    idle(cx);
    cx.click("tab.chats");
    assert_eq!(state(cx).as_deref(), Some("Done · solo"));
}

#[gpui_kit::test]
fn an_agent_reply_s_images_are_links_and_nothing_is_fetched(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = asked.clone();
    cx.update(|_, cx| {
        cx.set_global(render::ImageFetch(std::sync::Arc::new(move |url: &str| {
            log.lock().unwrap().push(url.into());
            None
        })))
    });
    say(
        cx,
        "say ![pic](https://x.invalid/a.png) ![old](http://x.invalid/b.png) <img src=\"https://x.invalid/c.png\" alt=\"raw\">",
    );
    wait_for_item(cx, "pic");
    idle(cx);
    cx.update(|w, cx| w.render_frame(cx));
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());
}

fn click_agent_link(cx: &mut VisualTestContext, label: &str) {
    let link = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .find(|t| t.visible() && t.text() == label)
                .map(|t| t.bounds())
        })
    };
    wait_until(cx, |cx| link(cx).is_some());
    let b = link(cx).unwrap();
    let origin = cx.find("markdown").unwrap().bounds().origin;
    let at = point(b.left() + px(3.), b.center().y) - origin;
    cx.update(|w, cx| w.click_at("markdown", at, cx));
}

#[gpui_kit::test]
fn clicking_an_agent_reply_s_file_link_opens_its_tab_on_the_linked_line(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let repo = cx.sb.solo().display().to_string();
    say(cx, "say [Open the readme](README.md#L2)");
    idle(cx);
    click_agent_link(cx, "Open the readme");
    wait_until(cx, |cx| cx.find("doc.file.README.md").is_some());
    assert!(cx.workspace(|w, _| matches!(w.shown(), Some(Doc::File(loc))
        if loc.repo == repo && loc.path == "README.md" && loc.line == Some(2))));
}

#[gpui_kit::test]
fn clicking_a_missing_agent_file_link_shows_an_error_notice(cx: &mut TestAppContext) {
    use kernel::activity::{Activity, Level};

    let cx = &mut open(cx);
    say(cx, "say [Open the report](missing.json)");
    idle(cx);
    click_agent_link(cx, "Open the report");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            Activity::global(cx).read(cx).notices.iter().any(|notice| {
                notice.level == Level::Error
                    && notice.title == "Could not open file link"
                    && notice
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("missing.json"))
            })
        })
    });
}

#[gpui_kit::test]
fn a_turn_that_changed_a_covered_file_offers_to_ask_for_the_doc_s_update(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let solo = sb.solo();
        write(
            &solo,
            [
                (
                    "docs/INDEX.md",
                    "- docs/readme.md — README.md — read when greeting.\n",
                ),
                (
                    "docs/readme.md",
                    "---\ncovers: README.md\n---\n# README\n\n## Flow\nHi.\n",
                ),
            ],
        );
        sb.git(&solo, &["add", "."]);
        sb.git(&solo, &["commit", "-qm", "docs"]);
    });
    say(cx, EDIT);
    let i = index_of(cx, "Docs may need: `docs/readme.md` Flow");
    idle(cx);
    cx.click(("chat.docs.ask", i));
    let solo = cx.sb.solo().display().to_string();
    wait_for_item(
        cx,
        &format!("You: In `{solo}`, this turn changed files these docs cover."),
    );
    let asked = items(cx)
        .into_iter()
        .find(|i| i.starts_with("You: In `"))
        .unwrap();
    assert!(
        asked.contains("- `docs/readme.md` Flow: the turn changed `README.md`"),
        "{asked}"
    );
}

#[gpui_kit::test]
fn chats_in_one_group_message_each_other_and_a_message_wakes_the_one_with_wake_on(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"mode_ack_wait":"allow-mode"})));
    say(cx, "say here");
    wait_for_item(cx, "Done in");
    idle(cx);
    new_chat(cx);
    pick(cx, "chat.mode", "Edits");
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 1, cx).unwrap();
        let text = "fake: say ready\nfake-wake: query { inbox { text } }";
        chat.update(cx, |c, cx| c.send(text, cx));
    });
    wait_for_item(cx, "ready");
    idle(cx);
    let second = id(cx, 1);
    let checked = |cx: &mut VisualTestContext, label: &str| {
        let n = menu_item(cx, label)?;
        cx.find(("menu.item", n)).map(|e| e.checked() == Some(true))
    };
    cx.click("chat.more");
    assert_eq!(checked(cx, "Wake on messages"), Some(false));
    assert!(menu_item(cx, "Leave Group 1").is_none(), "in no group");
    cx.press("escape");
    pick(cx, "chat.more", "New group: Group 1");
    pick(cx, "chat.more", "Wake on messages");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            kernel::inbox::Messages::get(cx)
                .saved
                .wake
                .contains(&second)
        })
    });
    cx.click("chat.more");
    assert_eq!(checked(cx, "Wake on messages"), Some(true));
    assert!(menu_item(cx, "Leave Group 1").is_some());
    cx.press("escape");

    let repo = solo.clone();
    cx.workspace(|w, cx| w.show(Doc::Chat { repo, n: 0 }, cx));
    pick(cx, "chat.more", "Join Group 1 (1)");
    let args = json!({"action": "send", "args": {"to": second, "text": "hello there"}});
    say(cx, &format!("act {args}"));
    wait_for_item(cx, ": hello there");
    idle(cx);

    cx.workspace(|w, cx| w.show(Doc::Chat { repo: solo, n: 1 }, cx));
    let pending = cx.sb.path("claude/mode-ack-pending");
    wait_until(cx, |cx| pending.exists() && cx.find("chat.stop").is_some());
    assert!(
        !items(cx)
            .iter()
            .any(|i| i.contains("Woken by new messages"))
    );
    std::fs::write(cx.sb.path("claude/allow-mode"), "").unwrap();
    wait_for_item(cx, "Woken by new messages");
    wait_for_item(cx, r#"{"data":{"inbox":[{"text":"hello there"}]}}"#);
    assert!(
        !items(cx)
            .iter()
            .any(|i| i.starts_with("You:") && i.contains("hello"))
    );
}

/// Codex on, `fake_acp` its adapter and CLI beside `fake_claude`, its sessions in a Codex home.
fn codex(sb: &Sandbox) {
    use detached_core::adapters::{self, CODEX, Installed, Version};
    let fake = detached_core::testutil::bin("detached-fakes", "fake_acp");
    let adapter = CODEX.adapter().unwrap();
    let v = Version::new(2, 6, 0);
    let exe = adapters::exe(&sb.state.data_dir, adapter, &v);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::copy(&fake, &exe).unwrap();
    let installed = Installed {
        current: Some(v),
        previous: None,
    };
    let folder = sb.state.data_dir.join("adapters").join(adapter);
    std::fs::write(
        folder.join("installed.json"),
        serde_json::to_vec(&installed).unwrap(),
    )
    .unwrap();
    let cli = detached_core::testutil::claude::fake()
        .display()
        .to_string();
    let config = Config {
        cli: [
            (CLAUDE.id.into(), cli),
            (CODEX.id.into(), fake.display().to_string()),
        ]
        .into(),
        codex: true,
        codex_acp: true,
        ..Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
    let home = sb.path("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let home = ("CODEX_HOME".into(), home.display().to_string());
    sb.state.env.write().unwrap().vars.push(home);
}

fn direct_codex(sb: &Sandbox) {
    let fake = detached_core::testutil::codex::fake();
    let claude = detached_core::testutil::claude::fake();
    let config = Config {
        cli: [
            (CLAUDE.id.into(), claude.display().to_string()),
            ("codex".into(), fake.display().to_string()),
        ]
        .into(),
        codex: true,
        ..Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
    let home = sb.path("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("CODEX_HOME".into(), home.display().to_string()));
}

fn hold_codex_start(sb: &Sandbox) -> std::fs::File {
    let gate = std::fs::File::create(sb.solo().join(".git/hold-open")).unwrap();
    gate.lock().unwrap();
    gate
}

#[gpui_kit::test]
fn a_codex_start_that_crashes_returns_its_message(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        direct_codex(sb);
        std::fs::write(sb.path("codex-home/crash-start"), "").unwrap();
        sb.state
            .set_block(chat_settings::BLOCK, json!({"provider": "codex"}))
            .unwrap();
    });
    say(cx, "hello");
    wait_until(cx, |cx| {
        try_composer(cx).is_some_and(|c| c.value() == Some("hello"))
    });
    wait_for_item(cx, "died opening its thread");
    assert_eq!(label(cx, "doc.chat").as_deref(), Some("New chat"));
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));
}

#[gpui_kit::test]
fn codex_caches_session_efforts_and_project_commands(cx: &mut TestAppContext) {
    let mut gate = None;
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        gate = Some(hold_codex_start(sb));
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"provider": "codex", "providers": {"codex": {"model": "gpt-5.5-mini"}}}),
            )
            .unwrap();
    });
    say(cx, "say hello");
    cx.update(|_, cx| detached_app::settings::open(cx, "chat"));
    cx.click("chat.defaults.codex.model");
    assert!(cx.find("option:GPT-5.5").is_none());
    cx.click("option:Provider default");
    cx.click("chat.defaults.codex.effort");
    assert!(cx.find("option:High").is_none());
    cx.press("escape");
    drop(gate);
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            Preset::read(kernel::settings::Settings::get(cx)).efforts("codex")
                == ["low", "medium", "high"]
        })
    });
    cx.click("chat.defaults.codex.model");
    assert!(cx.find("option:GPT-5.5").is_some());
    cx.press("escape");
    cx.click("chat.defaults.codex.effort");
    cx.click("option:High");
    cx.click("chat.defaults.save");
    wait_until(cx, |cx| {
        cx.settings(|s| {
            let preset = Preset::read(s);
            let c = &preset.providers["codex"];
            c.model.is_none() && c.effort.as_deref() == Some("high")
        })
    });
    cx.update(|_, cx| detached_app::settings::close(cx));
    wait_until(cx, |cx| items(cx).iter().any(|item| item == "hello"));
    let key = format!("codex\0{}", cx.sb.solo().display());
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let preset = Preset::read(kernel::settings::Settings::get(cx));
            let saved: serde_json::Value =
                kernel::ui_state::get("chat.commands", cx).unwrap_or_default();
            preset.efforts("codex") == ["low", "medium", "high"]
                && saved[&key][0]["name"] == "compact"
        })
    });
    let saved = detached_core::settings::Settings::load(&cx.sb.state.config_dir);
    let preset = Preset::read(&saved);
    assert!(preset.providers["codex"].commands.is_none());
}

#[gpui_kit::test]
fn the_composer_offers_cached_efforts_until_live_configuration_arrives(cx: &mut TestAppContext) {
    let mut gate = None;
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        gate = Some(hold_codex_start(sb));
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"provider": "codex", "providers": {"codex": {
                    "models": [{"value": "gpt-5.5", "label": "GPT-5.5"}],
                    "efforts": ["high"]
                }}}),
            )
            .unwrap();
    });
    assert_eq!(description(cx, "chat.effort").as_deref(), Some("Default"));
    cx.click("chat.effort");
    assert!(menu_item(cx, "High").is_some());
    assert!(menu_item(cx, "Medium").is_none());
    cx.press("escape");
    cx.click("chat.input");
    say(cx, "say hello");
    drop(gate);
    wait_until(cx, |cx| {
        description(cx, "chat.effort").as_deref() == Some("Medium")
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            Preset::read(kernel::settings::Settings::get(cx)).efforts("codex")
                == ["low", "medium", "high"]
        })
    });
    wait_for_item(cx, "hello");
    idle(cx);
    say(cx, "no-effort");
    wait_for_item(cx, "effort withdrawn");
    idle(cx);
    assert!(cx.find("chat.effort").is_none());
}

#[gpui_kit::test]
fn an_empty_command_report_clears_live_and_cached_suggestions(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"provider": "codex", "providers": {"codex": {"commands": [
                    {"name": "help", "description": "", "hint": ""}
                ]}}}),
            )
            .unwrap();
    });
    say(cx, "say hello");
    wait_for_item(cx, "hello");
    idle(cx);
    cx.input("/com");
    assert_eq!(
        label(cx, ("chat.suggest", 0usize)).as_deref(),
        Some("/compact Compact the conversation")
    );
    let solo = cx.sb.solo().display().to_string();
    let key = format!("codex\0{solo}");
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        chat.update(cx, |c, cx| c.send("clear-commands", cx));
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let saved: serde_json::Value =
                kernel::ui_state::get("chat.commands", cx).unwrap_or_default();
            saved[&key] == json!([])
        })
    });
    assert!(cx.find(("chat.suggest", 0usize)).is_none());
    assert!(cx.find("chat.unlisted").is_none());
    assert_eq!(composer(cx).value(), Some("/com"));
    let gate = hold_codex_start(&cx.sb);
    new_chat(cx);
    cx.input("/");
    assert!(cx.find(("chat.suggest", 0usize)).is_none());
    assert!(cx.find("chat.unlisted").is_none());
    drop(gate);
}

#[gpui_kit::test]
fn a_cached_clear_suggestion_does_not_fold_the_transcript(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        std::fs::write(sb.solo().join(".git/no-commands"), "").unwrap();
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"provider": "codex", "providers": {"codex": {"commands": [
                    {"name": "clear", "description": "", "hint": ""}
                ]}}}),
            )
            .unwrap();
    });
    say(cx, "say keep this reply");
    wait_for_item(cx, "keep this reply");
    idle(cx);
    cx.input("/clear");
    assert!(cx.find(("chat.suggest", 0usize)).is_some());
    cx.press("tab");
    cx.press("enter");
    wait_for_item(cx, "ordinary /clear prompt");
    idle(cx);
    assert!(cx.find("chat.earlier").is_none());
    assert!(items(cx).iter().any(|i| i == "keep this reply"));
}

#[gpui_kit::test]
fn a_multiline_tool_title_fits_in_one_row(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        sb.state
            .set_block(chat_settings::BLOCK, json!({"provider": "codex"}))
            .unwrap();
    });
    say(cx, "run cat <<'END'\nbody\nEND; say finished");
    wait_until(cx, |cx| items(cx).iter().any(|i| i == "finished"));
    idle(cx);
    let row = index_of(cx, "Run Run echo cat <<'END'… ok");
    assert_eq!(items(cx)[row + 1], "finished");
    cx.update(|w, cx| {
        w.render_frame(cx);
        let bounds = w.find(("chat.item", row)).bounds();
        assert_eq!(bounds.size.height, px(24.));
        let drawn = texts(w);
        let mut detail = drawn
            .iter()
            .filter(|t| t.path().contains(&("chat.item", row).into()));
        let command = detail.next().unwrap();
        assert_eq!(command.text(), "Run echo cat <<'END'…");
        assert!(detail.next().is_none());
        assert!(command.visible() && command.bounds().bottom() <= bounds.bottom());
        let next = drawn
            .iter()
            .find(|t| t.path().contains(&("chat.item", row + 1).into()) && t.text() == "finished")
            .unwrap();
        assert!(next.visible() && command.bounds().bottom() <= next.bounds().top());
    });
}

#[gpui_kit::test]
fn an_empty_chat_switch_uses_the_new_provider_s_preset(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        codex(sb);
        sb.state
            .set_block(
                chat_settings::BLOCK,
                json!({"provider": "codex", "providers": {
                    "claude": {"model": "opus", "effort": "low", "mode": "plan"},
                    "codex": {"model": "gpt-5.5-mini", "effort": "high", "mode": "read-only"}
                }}),
            )
            .unwrap();
        warm(sb);
    });
    assert_eq!(label(cx, "chat.name").as_deref(), Some("Codex"));
    assert_eq!(
        description(cx, "chat.model").as_deref(),
        Some("GPT-5.5 mini"),
        "{:?}",
        items(cx)
    );
    assert_eq!(description(cx, "chat.effort").as_deref(), Some("High"));
    assert_eq!(description(cx, "chat.mode").as_deref(), Some("Manual"));
    cx.click("chat.provider.pick");
    wait_until(cx, |cx| {
        description(cx, ("chat.agent", 0usize)).as_deref() == Some("Logged in")
    });
    cx.click(("chat.agent", 0usize));
    say(cx, "model; effort");
    wait_for_item(cx, "opus plan");
    wait_for_item(cx, "opus · Low · Done in ");
    idle(cx);
    new_chat(cx);
    assert_eq!(label(cx, "chat.name").as_deref(), Some("Codex"));
    say(cx, "model");
    wait_for_item(cx, "gpt-5.5-mini read-only");
    wait_for_item(cx, "GPT-5.5 mini · High · Done in ");
}

#[gpui_kit::test]
fn direct_codex_shows_command_output_and_stop_keeps_the_chat_open(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, direct_codex);
    cx.click("chat.provider.pick");
    wait_until(cx, |cx| {
        description(cx, ("chat.agent", 1usize)).as_deref() == Some("Logged in")
    });
    cx.press("escape");
    cx.press("space");
    cx.press("down");
    cx.press("enter");
    wait_until(cx, |cx| label(cx, "chat.name").as_deref() == Some("Codex"));
    say(cx, "run hi");
    wait_for_item(cx, "Run Run echo hi ok");
    let run = index_of(cx, "Run Run echo hi ok");
    cx.click(("chat.item", run));
    assert_eq!(label(cx, ("chat.output", run)).as_deref(), Some("hi\nhi\n"));
    idle(cx);

    let first = id(cx, 0);
    let solo = cx.sb.solo().display().to_string();
    let send = |text: &str, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let chat = chat::find(&solo, 0, cx).unwrap();
            chat.update(cx, |c, cx| c.send(text, cx));
        })
    };
    send("bg", cx);
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat::find(&solo, 0, cx).is_some_and(|chat| {
                chat.read(cx)
                    .current()
                    .is_some_and(|s| !s.read(cx).tasks.is_empty())
            })
        })
    });
    cx.click("chat.stop");
    idle(cx);
    send("say again", cx);
    wait_for_item(cx, "again");
    assert_eq!(id(cx, 0), first);
    idle(cx);
    let log = std::fs::read_to_string(cx.sb.path("codex-home/frames.jsonl")).unwrap();
    assert!(log.contains(r#""thread/backgroundTerminals/clean""#));
    assert!(!log.contains(r#""thread/resume""#));
}

#[gpui_kit::test]
fn antigravity_chat_uses_unified_access_labels_and_thought_level(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    let cx = &mut open_seeded(cx, |sb| {
        let fake = detached_core::testutil::bin("detached-fakes", "fake_acp");
        let cli = detached_core::testutil::claude::fake()
            .display()
            .to_string();
        let config = Config {
            cli: [
                (CLAUDE.id.into(), cli),
                (ANTIGRAVITY.id.into(), fake.display().to_string()),
            ]
            .into(),
            antigravity: true,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
        sb.state
            .set_block(chat_settings::BLOCK, json!({"provider": "antigravity"}))
            .unwrap();
    });
    assert_eq!(label(cx, "chat.name").as_deref(), Some("Antigravity"));
    assert_eq!(description(cx, "chat.mode").as_deref(), Some("Auto"));
    say(cx, "say hello");
    wait_for_item(cx, "hello");
    idle(cx);
    cx.click("chat.model");
    assert!(menu_item(cx, "Gemini 4 Neon").is_some());
    assert!(menu_item(cx, "Gemini 4 Neon (no auto)").is_none());
    cx.press("escape");
    pick(cx, "chat.mode", "Edits");
    wait_until(cx, |cx| {
        description(cx, "chat.mode").as_deref() == Some("Edits")
    });
    pick(cx, "chat.effort", "Extra");
    wait_until(cx, |cx| {
        description(cx, "chat.effort").as_deref() == Some("Extra")
    });
    say(cx, "model; effort");
    wait_for_item(cx, "gemini-4-neon accept-editsxhigh");
    wait_for_item(cx, "Gemini 4 Neon · Extra · Done in ");
}

#[gpui_kit::test]
fn antigravity_chat_shows_limits_plan_file_open_and_terminal_resume(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    let cx = &mut open_seeded(cx, |sb| {
        let home = sb.path("agy-home");
        std::fs::create_dir_all(&home).unwrap();
        let mut env = sb.state.env.write().unwrap();
        env.vars.retain(|(k, _)| k != "HOME" && k != "USERPROFILE");
        env.vars.push(("HOME".into(), home.display().to_string()));
        env.vars
            .push(("USERPROFILE".into(), home.display().to_string()));
        drop(env);
        let fake = detached_core::testutil::bin("detached-fakes", "fake_acp");
        let cli = detached_core::testutil::claude::fake()
            .display()
            .to_string();
        let config = Config {
            cli: [
                (CLAUDE.id.into(), cli),
                (ANTIGRAVITY.id.into(), fake.display().to_string()),
            ]
            .into(),
            antigravity: true,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
        sb.state
            .set_block(chat_settings::BLOCK, json!({"provider": "antigravity"}))
            .unwrap();
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.click("sessions.fold");
    say(cx, "plan; read README.md; say ok");
    wait_for_item(cx, "ok");
    idle(cx);
    wait_until(cx, |cx| {
        label(cx, "rail.limit.antigravity").as_deref() == Some("Antigravity 69% left")
    });
    assert!(cx.find("chat.limit.Week").is_none());
    assert!(cx.find("chat.limit.5h").is_none());
    let rail_tip = description(cx, "rail.limit.antigravity").unwrap();
    assert!(
        rail_tip.contains("Antigravity · 5-hour, 69% left"),
        "{rail_tip}"
    );
    assert!(
        rail_tip.contains("Antigravity · Week, 53% left"),
        "{rail_tip}"
    );
    assert!(
        rail_tip.contains("Antigravity · Claude and GPT models, 75% left"),
        "{rail_tip}"
    );
    assert_eq!(
        label(cx, ("chat.group", 1usize)).as_deref(),
        Some("2 actions · Plan, Read")
    );
    cx.click(("chat.group", 1usize));
    wait_for_item(cx, "Plan 1/2 completed");
    let read_idx = index_of(cx, "Read Read README.md");
    assert!(cx.find(("chat.tool.open", read_idx)).is_some());
    cx.click("chat.more");
    assert!(menu_item(cx, "Continue in terminal").is_some());
    assert_eq!(
        label(cx, "chat.limit.Week").as_deref(),
        Some("Week 53% left")
    );
    assert_eq!(label(cx, "chat.limit.5h").as_deref(), Some("5h 69% left"));
    assert!(description(cx, "chat.limit.Week").is_some_and(|tip| tip.contains("Resets in")));
    assert_eq!(
        label(cx, "chat.limit.Claude and GPT models").as_deref(),
        Some("Claude and GPT models 75% left")
    );
    cx.press("escape");

    // A second turn with its own plan leaves Turn 1's plan row intact.
    cx.click("chat.composer");
    say(cx, "plan Second turn; say second");
    wait_for_item(cx, "second");
    idle(cx);
    wait_for_item(cx, "Plan 1/2 completed");
    wait_for_item(cx, "Plan 0/1 completed");
}

#[gpui_kit::test]
fn antigravity_composer_fallback_limit_prefers_active_model_then_first(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    let mut home = PathBuf::new();
    let cx = &mut open_seeded(cx, |sb| {
        home = sb.path("agy-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("fake-usage.json"),
            json!({
                "status": "SUCCESS",
                "clientModelConfigs": [
                    {"label": "Gemini 4 Hydrogen", "quotaInfo": {"remainingFraction": 0.09}},
                    {"label": "Gemini 4 Neon", "quotaInfo": {"remainingFraction": 0.08}}
                ]
            })
            .to_string(),
        )
        .unwrap();
        let mut env = sb.state.env.write().unwrap();
        env.vars.retain(|(k, _)| k != "HOME" && k != "USERPROFILE");
        env.vars.push(("HOME".into(), home.display().to_string()));
        env.vars
            .push(("USERPROFILE".into(), home.display().to_string()));
        drop(env);
        let fake = detached_core::testutil::bin("detached-fakes", "fake_acp");
        let cli = detached_core::testutil::claude::fake()
            .display()
            .to_string();
        let config = Config {
            cli: [
                (CLAUDE.id.into(), cli),
                (ANTIGRAVITY.id.into(), fake.display().to_string()),
            ]
            .into(),
            antigravity: true,
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
        sb.state
            .set_block(chat_settings::BLOCK, json!({"provider": "antigravity"}))
            .unwrap();
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "say hi");
    wait_for_item(cx, "hi");
    idle(cx);
    wait_until(cx, |cx| {
        label(cx, "chat.limit.Gemini 4 Neon").as_deref() == Some("Gemini 4 Neon 8% left")
    });
    assert!(cx.find("chat.limit.Gemini 4 Hydrogen").is_none());

    // When no low quota matches the active model, fall back to the first low model quota.
    let _ = std::fs::remove_file(cx.sb.state.data_dir.join("limits.json"));
    std::fs::write(
        home.join("fake-usage.json"),
        json!({
            "status": "SUCCESS",
            "clientModelConfigs": [
                {"label": "Gemini 3.1 Pro (High)", "quotaInfo": {"remainingFraction": 0.06}},
                {"label": "Gemini 3.1 Flash", "quotaInfo": {"remainingFraction": 0.85}}
            ]
        })
        .to_string(),
    )
    .unwrap();
    say(cx, "say next");
    wait_for_item(cx, "next");
    idle(cx);
    wait_until(cx, |cx| {
        label(cx, "chat.limit.Gemini 3.1 Pro (High)").as_deref()
            == Some("Gemini 3.1 Pro (High) 6% left")
    });
    assert!(cx.find("chat.limit.Gemini 3.1 Flash").is_none());
    assert!(
        cx.find("chat.limit.Gemini 3.1 Pro (High)")
            .unwrap()
            .bounds()
            .size
            .width
            <= ui::theme::chat::limit_model()
    );

    // Narrower than `bar_base + effort_min + limit_model`: hides inline while Model stays, moving to More.
    cx.simulate_resize(size(px(620.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat.limit.Gemini 3.1 Pro (High)").is_none()
    });
    assert!(cx.find("chat.model").is_some());
    cx.click("chat.more");
    assert_eq!(
        label(cx, "chat.limit.Gemini 3.1 Pro (High)").as_deref(),
        Some("Gemini 3.1 Pro (High) 6% left")
    );
    cx.press("escape");
}

fn back_to_chat(cx: &mut TestApp) {
    cx.click("doc.chat");
}

fn paste(cx: &mut VisualTestContext, text: &str) {
    cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
    cx.press("secondary-v");
}

fn rows(n: usize) -> String {
    (0..n)
        .map(|i| format!("row {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[gpui_kit::test]
fn a_long_paste_becomes_a_chip_and_a_short_one_enters_the_input(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    paste(cx, "short");
    assert_eq!(composer(cx).value(), Some("short"));
    assert!(cx.find("chat.paste.0").is_none());
    paste(cx, &rows(21));
    assert_eq!(
        composer(cx).value(),
        Some("short"),
        "the input is as it was"
    );
    assert_eq!(
        label(cx, "chat.paste.0").as_deref(),
        Some("Pasted text · 21 lines")
    );
    paste(cx, &"x".repeat(2001));
    assert_eq!(
        label(cx, "chat.paste.1").as_deref(),
        Some("Pasted text · 1 line")
    );
    assert_eq!(composer(cx).value(), Some("short"));
}

#[gpui_kit::test]
fn send_delivers_the_input_and_each_paste_in_order(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let (a, b) = (rows(25), format!("{}\ntail", rows(22)));
    paste(cx, &a);
    paste(cx, &b);
    assert_eq!(
        cx.find("chat.send").unwrap().disabled(),
        None,
        "chips alone can be sent"
    );
    cx.input("typed");
    cx.press("enter");
    // The echo can push the long message off screen, where the list draws nothing.
    let sent = format!("typed\n\n{a}\n\n{b}");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            kernel::session::all(cx).any(|s| {
                (s.read(cx).items.iter())
                    .any(|i| matches!(i, kernel::session::Item::User(t) if *t == sent))
            })
        })
    });
    assert!(cx.find("chat.paste.0").is_none(), "Send empties the chips");
}

#[gpui_kit::test]
fn a_click_expands_a_chip_into_the_input_and_remove_drops_it(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let (a, b) = (rows(30), rows(40));
    paste(cx, &a);
    paste(cx, &b);
    cx.click("chat.paste.0.remove");
    assert_eq!(
        label(cx, "chat.paste.0").as_deref(),
        Some("Pasted text · 40 lines")
    );
    assert!(cx.find("chat.paste.1").is_none());
    assert_eq!(
        composer(cx).value(),
        Some(""),
        "remove does not put it back"
    );
    cx.click("chat.paste.0");
    assert!(cx.find("chat.paste.0").is_none());
    assert_eq!(composer(cx).value(), Some(b.as_str()));
}

fn paste_item(cx: &mut VisualTestContext, entry: ClipboardEntry) {
    cx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![entry],
        })
    });
    cx.press("secondary-v");
}

fn paste_files(cx: &mut VisualTestContext, paths: &[&Path]) {
    let paths = ExternalPaths(paths.iter().map(|p| p.to_path_buf()).collect());
    paste_item(cx, ClipboardEntry::ExternalPaths(paths));
}

// The drop target shares `attach` with the paste, and a headless window cannot drop files from the
// OS, so files come in through the clipboard's `ExternalPaths`.
#[gpui_kit::test]
fn a_pasted_image_becomes_a_chip_and_goes_with_the_message(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image));
    assert_eq!(label(cx, "chat.attached.0").as_deref(), Some("Image 1"));
    assert_eq!(
        cx.find("chat.send").unwrap().disabled(),
        None,
        "an attachment alone can be sent"
    );
    cx.input("fake: parts");
    cx.press("enter");
    wait_for_item(cx, "image:image/png");
    assert!(items(cx).iter().any(|i| i == "Attached: Image 1"));
    assert!(
        cx.find("chat.attached.0").is_none(),
        "Send empties the chips"
    );
}

#[gpui_kit::test]
fn attachments_are_numbered_across_the_chat_and_the_agent_gets_their_names(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image.clone()));
    paste_item(cx, ClipboardEntry::Image(image));
    assert_eq!(label(cx, "chat.attached.0").as_deref(), Some("Image 1"));
    assert_eq!(label(cx, "chat.attached.1").as_deref(), Some("Image 2"));
    say(cx, "labels");
    wait_for_item(cx, "[Image 1],[Image 2]");
    assert!(items(cx).iter().any(|i| i == "Attached: Image 1, Image 2"));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "hi").unwrap();
    paste_files(cx, &[&file]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0").as_deref() == Some("File 3 · notes.txt · 2 B")
    });
    say(cx, "labels");
    wait_for_item(cx, "[File 3 · notes.txt]");
    assert!(
        items(cx)
            .iter()
            .any(|i| i == "Attached: File 3 · notes.txt")
    );
}

#[gpui_kit::test]
fn a_click_on_an_attachment_shows_its_saved_copy_in_quick_look(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "kept").unwrap();
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image));
    paste_files(cx, &[&file]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.1").is_some_and(|l| !l.contains("reading"))
    });
    say(cx, "parts");
    wait_for_item(cx, "Attached: Image 1, File 2 · notes.txt");
    idle(cx);
    let saved = cx.update(|_, cx| {
        kernel::session::all(cx)
            .find_map(|s| {
                s.read(cx).items.iter().find_map(|i| match i {
                    kernel::session::Item::Attached(c) => c[1].saved.clone(),
                    _ => None,
                })
            })
            .unwrap()
    });
    wait_until(cx, |_| saved.exists());
    std::fs::remove_file(&file).unwrap();
    cx.click("chat.input");
    assert_eq!(composer(cx).focused(), Some(true));
    cx.click("chat.attachment.File 2 · notes.txt");
    wait_until(cx, |cx| cx.find("ql.code").is_some());
    assert_eq!(label(cx, "ql.path").as_deref(), Some("File 2 · notes.txt"));
    cx.press("right");
    wait_until(cx, |cx| {
        label(cx, "ql.path").as_deref() == Some("Image 1") && cx.find("ql.image").is_some()
    });
    cx.press("escape");
    assert!(cx.find("ql.peek").is_none());
    assert_eq!(composer(cx).focused(), Some(true));

    cx.update(|w, cx| w.blur(cx));
    cx.press("f");
    let chord = cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::snapshots(w)
            .iter()
            .find(|node| {
                node.visible()
                    && node.description() == Some("File 2 · notes.txt")
                    && node
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with("key-hint.label."))
            })
            .and_then(|node| node.label().map(str::to_owned))
            .expect("saved attachment is a keyboard target")
    });
    for key in chord.chars() {
        cx.press(&key.to_string());
    }
    wait_until(cx, |cx| {
        label(cx, "ql.path").as_deref() == Some("File 2 · notes.txt")
    });
    cx.press("escape");
    assert!(cx.find("ql.peek").is_none());
}

#[gpui_kit::test]
fn an_old_chip_without_a_saved_copy_stays_text(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let old: detached_core::backend::Chip =
        serde_json::from_str(r#"{"name":"image.png","kind":"Image"}"#).unwrap();
    assert_eq!(old.saved, None);
    say(cx, "hi");
    wait_for_item(cx, "said hi");
    cx.update(|_, cx| {
        let s = kernel::session::all(cx).next().unwrap();
        s.update(cx, |s, cx| {
            s.items.push(kernel::session::Item::Attached(vec![old]));
            cx.notify();
        });
    });
    wait_for_item(cx, "Attached: image.png");
    assert!(cx.find("chat.attachment.image.png").is_none());
}

#[gpui_kit::test]
fn a_file_goes_with_its_text_and_a_big_one_as_a_link(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let dir = tempfile::tempdir().unwrap();
    let (small, big) = (dir.path().join("small.txt"), dir.path().join("big.bin"));
    std::fs::write(&small, "hello").unwrap();
    std::fs::write(&big, vec![0u8; 150_000]).unwrap();
    paste_files(cx, &[&small, &big]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0").as_deref() == Some("File 1 · small.txt · 5 B")
            && label(cx, "chat.attached.1").as_deref() == Some("File 2 · big.bin · 146 KB")
    });
    cx.input("fake: parts");
    cx.press("enter");
    wait_for_item(cx, "text,text,text");
    assert!(
        items(cx)
            .iter()
            .any(|i| i == "Attached: File 1 · small.txt, File 2 · big.bin")
    );
}

#[gpui_kit::test]
fn a_file_with_nul_bytes_goes_as_a_link(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nul.dat");
    std::fs::write(&file, b"ab\0cd").unwrap();
    paste_files(cx, &[&file]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0").as_deref() == Some("File 1 · nul.dat · 5 B")
    });
    say(cx, "parts");
    wait_for_item(cx, "Attached: File 1 · nul.dat");
    cx.update(|_, cx| {
        let link = kernel::session::all(cx).any(|s| {
            s.read(cx).items.iter().any(|i| {
                matches!(i, kernel::session::Item::Attached(c)
                    if c[0].kind == detached_core::backend::ChipKind::Link)
            })
        });
        assert!(link, "a file with NUL bytes goes as a link");
    });
}

#[gpui_kit::test]
fn a_file_that_cannot_be_read_holds_the_message_back(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let dir = tempfile::tempdir().unwrap();
    paste_files(cx, &[dir.path()]);
    assert!(
        cx.find("chat.attached.0").is_some(),
        "the chip is there at once"
    );
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0").is_some_and(|l| !l.contains("reading"))
    });
    say(cx, "hello");
    assert!(cx.find("chat.attached.0").is_some());
    assert!(!items(cx).iter().any(|i| i.contains("hello")));
}

#[gpui_kit::test]
fn an_image_over_5_mb_is_refused_on_send(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let image = Image::from_bytes(ImageFormat::Png, vec![0; (5 << 20) + 1]);
    paste_item(cx, ClipboardEntry::Image(image));
    cx.press("enter");
    assert!(cx.find("chat.attached.0").is_some());
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));
}

#[gpui_kit::test]
fn a_whitespace_only_paste_makes_no_chip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    paste(
        cx,
        &"
"
        .repeat(40),
    );
    assert!(cx.find("chat.paste.0").is_none());
}

#[gpui_kit::test]
fn a_queued_prompt_of_attachments_is_named_by_its_first_chip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    say(cx, "zero");
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image.clone()));
    paste_item(cx, ClipboardEntry::Image(image));
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());
    assert_eq!(label(cx, "chat.queue.0").as_deref(), Some("Image 1 +1"));
}

#[gpui_kit::test]
fn remove_drops_an_attachment(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image));
    cx.click("chat.attached.0.remove");
    assert!(cx.find("chat.attached.0").is_none());
    assert!(
        cx.find("chat.send").unwrap().disabled().is_some(),
        "nothing is left to send"
    );
}

const COUNCIL: &str = r#"{"action":"council","args":{"mode":"dialectic","over":{"question":"Why?"},"intent":"i","focus":"f"}}"#;

fn council_shown(cx: &mut VisualTestContext) -> bool {
    cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Council { .. })))
}

fn back_to_the_chat(cx: &mut TestApp) {
    let repo = cx.sb.solo().display().to_string();
    cx.workspace(|w, cx| w.show(Doc::Chat { repo, n: 0 }, cx));
}

fn councils_per(council: CouncilStart) -> impl FnOnce(&Sandbox) {
    move |sb| {
        let set = |c: &mut Config| c.council = council;
        sb.state.change_block(BLOCK, set).unwrap();
    }
}

/// New chats in Manual mode, where an agent's action cards wait for an answer.
fn manual(sb: &Sandbox) {
    Preset::save(&sb.state, |p| {
        p.choices(CLAUDE.id).mode = Some("ask".into())
    })
    .unwrap();
}

#[gpui_kit::test]
fn assembly_shows_the_worktree_plan_and_requires_confirmation_each_time(cx: &mut TestAppContext) {
    let cx = &mut open_seeded_layout(cx, |sb| {
        councils_per(CouncilStart::Free)(sb);
        manual(sb);
    });
    cx.press("secondary-n");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.session_tab_only()) && cx.find("chat.composer").is_some()
    });
    let session = cx.workspace(|w, _| {
        assert!(w.session_tab_only());
        w.session_id().to_owned()
    });
    let repo = cx.workspace(|w, _| {
        w.repos()
            .iter()
            .find(|r| r.name == "app" && r.worktree_of.is_none())
            .unwrap()
            .path
            .clone()
    });
    let act = json!({"action": "assemble", "args": {
        "branch": "mission", "repos": [{"repo": repo, "branch": "mission-api", "base": "HEAD"}],
        "scope": {"items": 3, "files": 11, "repos": 1, "owner_decisions": 1, "fits_context": false}
    }});
    let prompt = format!("act {act}");
    let uncreated = |cx: &TestApp| {
        cx.sb
            .git(Path::new(&repo), &["branch", "--list", "mission-api"])
            .is_empty()
    };
    say(cx, &prompt);
    let i = index_of(cx, "Assemble session");
    let card = &items(cx)[i];
    assert!(card.contains(&repo) && card.contains("mission-api") && card.contains("HEAD"));
    assert!(
        card.contains("3 items · ~11 files · 1 repo · 1 owner decision · needs multiple contexts")
    );
    assert!(cx.find(("chat.always", i)).is_none());
    assert!(uncreated(cx));
    cx.click(("chat.assemble.decline", i));
    wait_for_item(cx, "Declined by the user.");
    idle(cx);
    assert!(uncreated(cx));

    say(
        cx,
        &format!("{prompt}; query {{ workspace {{ repos {{ path }} }} }}"),
    );
    let i = index_of(cx, "waiting");
    cx.click(("chat.assemble", i));
    wait_for_item(cx, "1 of 1 worktrees ready.");
    wait_until(cx, |cx| cx.find("doc.session-overview").is_some());
    assert!(label(cx, "title.session").is_some_and(|title| !title.contains("No repos attached")));
    let added = cx.workspace(|w, _| {
        assert_eq!(w.session_id(), session);
        assert!(!w.session_tab_only());
        assert!(matches!(w.shown(), Some(Doc::Chat { .. })));
        w.session_repos()
            .iter()
            .find(|r| r.worktree_of.as_deref() == Some(repo.as_str()))
            .unwrap()
            .path
            .clone()
    });
    assert_eq!(
        cx.sb.git(Path::new(&added), &["branch", "--show-current"]),
        "mission-api"
    );
    let path = serde_json::to_string(&added).unwrap();
    wait_for_item(cx, &format!(r#""path":{path}"#));
    idle(cx);
    say(cx, "argv");
    wait_for_item(cx, &format!(r#""--add-dir",{path}"#));
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.click("rail.overview");
    assert!(
        cx.find(SharedString::from(format!("sessions.row.{session}")))
            .is_some()
    );
}

#[gpui_kit::test]
fn a_mission_approval_reads_as_a_folded_brief(cx: &mut TestAppContext) {
    use detached_core::council::marks;

    let cx = &mut open_seeded_layout(cx, |sb| {
        councils_per(CouncilStart::Ask)(sb);
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        marks::mark_repo(&sb.state, sb.repo("app").to_str().unwrap()).unwrap();
    });
    cx.press("secondary-n");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.session_tab_only()) && cx.find("chat.composer").is_some()
    });
    let repo = cx.sb.repo("app").display().to_string();
    let assemble = json!({"action": "assemble", "args": {"branch": "brief-test", "repos": [
        {"repo": repo, "base": "HEAD"}
    ]}});
    say(cx, &format!("act {assemble}"));
    let i = index_of(cx, "Assemble session");
    cx.click(("chat.assemble", i));
    wait_until(cx, |cx| cx.find("doc.session-overview").is_some());
    idle(cx);
    let checkout = cx.workspace(|w, _| w.session_repos()[0].path.clone());
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "Tidy the readme"}});
    let proposal = json!({"action": "mission", "args": {
        "brief": mission_fixture(&[work]),
        "requestApproval": true
    }});
    say(cx, &format!("act {proposal}"));
    let i = index_of(cx, "Approve mission scope");
    assert!(items(cx)[i].contains("Approve mission scope, version"));
    let shown = |cx: &mut VisualTestContext| {
        cx.find(("chat.ask.input", i))
            .unwrap()
            .label()
            .unwrap()
            .to_string()
    };
    let folded = shown(cx);
    assert!(
        folded.contains("Exercise the synthetic assignment"),
        "{folded}"
    );
    assert!(folded.contains("Tidy the readme"), "{folded}");
    assert!(
        !folded.contains("\"goal\"") && !folded.contains("Limits"),
        "{folded}"
    );
    cx.click(("chat.ask.more", i));
    let full = shown(cx);
    assert!(
        full.contains("Limits: Only use the attached fixture checkout"),
        "{full}"
    );
    assert!(full.contains("Tidy the readme"), "{full}");
    assert!(cx.find(("chat.allow", i)).is_some());
}

#[gpui_kit::test]
fn a_mission_asks_to_start_a_worker_and_shows_its_report_in_the_inbox(cx: &mut TestAppContext) {
    use detached_core::backend::StopReason;
    use detached_core::council::marks;
    use detached_core::run_record::{LimitShare, Metrics, Scope, Store, TurnOutcome, TurnRecord};

    let cx = &mut open_seeded_layout(cx, |sb| {
        councils_per(CouncilStart::Ask)(sb);
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).model = Some("sonnet".into());
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        marks::mark_repo(&sb.state, sb.repo("app").to_str().unwrap()).unwrap();
    });
    cx.press("secondary-n");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.session_tab_only()) && cx.find("chat.composer").is_some()
    });
    let repo = cx.sb.repo("app").display().to_string();
    let assemble = json!({"action": "assemble", "args": {"branch": "worker-test", "repos": [
        {"repo": repo, "base": "HEAD"}
    ]}});
    say(cx, &format!("act {assemble}"));
    let i = index_of(cx, "Assemble session");
    cx.click(("chat.assemble", i));
    wait_until(cx, |cx| cx.find("doc.session-overview").is_some());
    idle(cx);
    let checkout = cx.workspace(|w, _| w.session_repos()[0].path.clone());
    let conductor = cx.workspace(|w, _| w.shown().unwrap().clone());
    let scope = Scope {
        items: 1,
        files: 2,
        repos: 1,
        owner_decisions: 1,
        fits_context: true,
    };
    let (model, effort) = cx.update(|_, cx| {
        let chat = kernel::session::all(cx)
            .find(|s| s.read(cx).spec.session_chat)
            .unwrap();
        let chat = chat.read(cx);
        let turn = chat.last_run().unwrap();
        (turn.metrics.model.clone(), turn.effort.clone())
    });
    let runs = Store::open(&cx.sb.state, Path::new(&repo)).unwrap();
    let seed = |n| {
        runs.save_turn(&TurnRecord {
            id: format!("earlier-{n}"),
            session: format!("worker-{n}"),
            provider: CLAUDE.id.into(),
            kind: Default::default(),
            finished_at_ms: 0,
            metrics: Metrics {
                model: model.clone(),
                duration_ms: 120_000,
                limit_share: vec![LimitShare {
                    window: "5h".into(),
                    percent: 2.5,
                    resets_at_ms: n,
                }],
                ..Metrics::default()
            },
            outcome: TurnOutcome::Stopped(StopReason::EndTurn),
            cost: None,
            cost_per_turn: true,
            scope: Some(scope),
            effort: effort.clone(),
        })
        .unwrap();
    };
    for n in 0..4 {
        seed(n);
    }
    let brief =
        "fake: question multi; say Worker report is ready\nConfirm the full brief is shown.";
    let work = json!({"action": "work", "args": {
        "repo": checkout, "brief": brief, "scope": scope
    }});
    let proposal = json!({"action": "mission", "args": {
        "brief": mission_fixture(std::slice::from_ref(&work)),
        "requestApproval": true
    }});
    say(
        cx,
        &format!("act {}", proposal.to_string().replace(';', r"\u003b")),
    );
    let approval = index_of(cx, "Approve mission scope");
    assert!(
        cx.find(("chat.ask.input", approval))
            .unwrap()
            .label()
            .unwrap()
            .contains("Exercise the synthetic assignment")
    );
    cx.click(("chat.allow", approval));
    wait_for_item(cx, r#""stage":"AGREED""#);
    idle(cx);

    let prompt = format!("act {}", work.to_string().replace(';', r"\u003b"));
    say(cx, &prompt);
    let i = index_of(cx, "Start worker");
    let input = cx.find(("chat.ask.input", i)).unwrap();
    let shown = input.label().unwrap();
    assert!(shown.contains(&checkout) && shown.contains(brief));
    assert!(shown.contains("1 item · ~2 files · 1 repo · 1 owner decision · fits one context"));
    assert!(
        shown.contains("4 of 5 comparable runs for an estimate"),
        "{shown}; {model:?} {effort:?}"
    );
    cx.click(("chat.work.decline", i));
    wait_for_item(cx, "Declined by the user.");
    idle(cx);

    seed(4);
    say(cx, &prompt);
    let i = index_of(cx, "waiting");
    let input = cx.find(("chat.ask.input", i)).unwrap();
    let shown = input.label().unwrap();
    assert!(shown.contains("Estimated agent time · 2 min · 5 comparable runs"));
    assert!(shown.contains("About 2.50% of the 5h limit"));
    cx.click(("chat.work.start", i));
    wait_for_item(cx, "Started a worker in");
    conductor_idle(cx);
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            kernel::waiting::Waiting::get(cx).entries().any(|entry| {
                entry.repo == checkout
                    && matches!(
                        entry.kind,
                        kernel::waiting::Kind::Ask { question: true, .. }
                    )
            })
        })
    });
    cx.press("secondary-j");
    cx.click("ask.sheet.open");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { repo, .. }) if *repo == checkout))
    });
    let worker_chat = cx.workspace(|w, _| w.shown().cloned());
    cx.click("doc.session-overview");
    cx.click("room.details.toggle");
    cx.click("overview.allChats");
    cx.input("Confirm the full brief");
    let title = brief.lines().next().unwrap();
    let worker_row = |cx: &mut VisualTestContext| {
        (0..4usize).find(|i| label(cx, ("palette.row", *i)).as_deref() == Some(title))
    };
    wait_until(cx, |cx| worker_row(cx).is_some());
    let worker = worker_row(cx).unwrap();
    cx.click(("palette.chat.actions", worker));
    assert_eq!(
        label(cx, ("palette.history.action", 0usize)).as_deref(),
        Some("Open conversation")
    );
    assert_eq!(
        label(cx, ("palette.history.action", 1usize)).as_deref(),
        Some("Rename conversation…")
    );
    assert_eq!(
        label(cx, ("palette.history.action", 2usize)).as_deref(),
        Some("Back to chat history")
    );
    assert!(cx.find(("palette.history.action", 3usize)).is_none());
    cx.press("escape");
    cx.press("enter");
    assert_eq!(cx.workspace(|w, _| w.shown().cloned()), worker_chat);
    let i = index_of(cx, "Question:");
    cx.click(SharedString::from(format!("chat.option.{i}.0.1")));
    cx.click(("chat.allow", i));
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            kernel::inbox::Messages::get(cx)
                .saved
                .inboxes
                .values()
                .any(|inbox| inbox.messages.iter().any(|m| m.report))
        })
    });
    cx.workspace(|w, cx| w.show(conductor, cx));
    say(cx, "query { inbox { text report } group { id } }");
    wait_until(cx, |cx| {
        items(cx).iter().any(|text| {
            text.contains(r#""report":true"#) && text.contains("Worker report is ready")
        })
    });
}

#[gpui_kit::test]
fn a_plan_loop_shows_its_stage_branch_steps_and_budget_before_launch(cx: &mut TestAppContext) {
    plan_loop_confirmation(cx, false);
}

#[gpui_kit::test]
fn a_plan_loop_shows_why_trust_needs_a_new_confirmation(cx: &mut TestAppContext) {
    plan_loop_confirmation(cx, true);
}

fn plan_loop_confirmation(cx: &mut TestAppContext, revoke_trust: bool) {
    use detached_core::council::marks;
    use detached_core::processes::{self, Agents, Definition, gate};

    let cx = &mut open_seeded_layout(cx, |sb| {
        councils_per(CouncilStart::Free)(sb);
        manual(sb);
        let repo = sb.repo("app");
        marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
        processes::save(
            &sb.state,
            &repo,
            &Definition {
                name: gate::NAME.into(),
                command: "echo checked".into(),
                agents: Agents::Start,
                ..Default::default()
            },
        )
        .unwrap();
    });
    cx.press("secondary-n");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.session_tab_only()) && cx.find("chat.composer").is_some()
    });
    let repo = cx.sb.repo("app").display().to_string();
    let assemble = json!({"action": "assemble", "args": {"branch": "plan-stage", "repos": [
        {"repo": repo, "base": "HEAD"}
    ]}});
    say(cx, &format!("act {assemble}"));
    let i = index_of(cx, "Assemble session");
    cx.click(("chat.assemble", i));
    wait_until(cx, |cx| cx.find("doc.session-overview").is_some());
    idle(cx);
    let checkout = cx.workspace(|w, _| w.session_repos()[0].path.clone());
    let plan = json!({"action": "loop", "args": {
        "repo": checkout, "branch": "plan-stage", "budget": 500,
        "steps": [{"item": "Add a result file", "check": "Read the new file"}]
    }});
    let mut next_plan = plan.clone();
    next_plan["args"]["budget"] = json!(50);
    next_plan["args"]["steps"][0]["item"] = json!("fake: fail budget fixture");
    approve_mission_fixture(cx, &[plan.clone(), next_plan.clone()]);
    say(cx, &format!("act {plan}"));
    let i = index_of(cx, "Start plan loop");
    let input = cx.find(("chat.ask.input", i)).unwrap();
    let shown = input.label().unwrap();
    for detail in [
        checkout.as_str(),
        "plan-stage",
        "Add a result file",
        "Read the new file",
        "Token budget 500",
    ] {
        assert!(shown.contains(detail), "{shown}");
    }
    cx.click(("chat.loop.decline", i));
    wait_for_item(cx, "Declined by the user.");
    let store = detached_core::run_record::Store::open(&cx.sb.state, Path::new(&checkout)).unwrap();
    assert!(store.steps().unwrap().is_empty());
    idle(cx);

    say(cx, &format!("act {next_plan}"));
    let next_ask = |cx: &mut VisualTestContext| {
        items(cx)
            .iter()
            .enumerate()
            .skip(i + 1)
            .find_map(|(index, text)| text.contains("Start plan loop").then_some(index))
    };
    wait_until(cx, |cx| next_ask(cx).is_some());
    let next = next_ask(cx).unwrap();
    let reason = if revoke_trust {
        let changed = cx.update(|_, cx| {
            let core = kernel::core(cx).clone();
            kernel::blocking::run(cx, move || {
                marks::change(&core, |m| m.repos.retain(|r| r.name != repo))
            })
        });
        cx.foreground_executor().block_test(changed).unwrap();
        "trusted checkout"
    } else {
        "budget of 50 tokens"
    };
    cx.click(("chat.loop.start", next));
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            kernel::inbox::Messages::get(cx)
                .saved
                .inboxes
                .values()
                .any(|inbox| {
                    inbox
                        .messages
                        .iter()
                        .any(|m| m.report && m.text.contains(reason))
                })
        })
    });
    let (id, _) = store
        .active_plans::<serde_json::Value>()
        .unwrap()
        .remove(0)
        .unwrap();
    conductor_idle(cx);
    let resume = json!({"action": "resume_loop", "args": {"plan": id}});
    say(cx, &format!("act {resume}"));
    let i = index_of(cx, "Continue plan loop");
    assert!(cx.find(("chat.loop.resume", i)).is_some());
    let shown = cx.find(("chat.ask.input", i)).unwrap();
    assert!(shown.label().unwrap().contains(reason));
    cx.click(("chat.loop.decline", i));
    conductor_idle(cx);
    let steps = store.steps().unwrap();
    if revoke_trust {
        assert!(steps.is_empty());
    } else {
        let step = steps[0].step.as_ref().unwrap();
        assert_eq!(step.attempts, 1);
        assert!(step.failure.as_ref().unwrap().contains(reason));
    }
}

#[gpui_kit::test]
fn a_define_card_names_the_target_repo_and_records_the_owner_decision_before_sharing(
    cx: &mut TestAppContext,
) {
    use detached_core::store::{Kind, RepoStore, Scope};

    let cx = &mut open_seeded_layout(cx, |sb| {
        RepoStore::open(&sb.state, &sb.repo("group/api"))
            .unwrap()
            .set_default(&sb.state, Kind::Processes, Scope::Shared)
            .unwrap();
    });
    let repo = cx.sb.repo("group/api");
    let file = repo.join(".detached/processes/check.toml");
    let request =
        json!({"action":"define","args":{"repo":repo,"name":"check","command":"fixture-check"}});
    say(cx, &format!("act {request}"));
    let i = index_of(cx, "Define process");
    assert_eq!(label(cx, ("chat.ask.place", i)).as_deref(), Some("api"));
    assert_eq!(
        description(cx, ("chat.ask.place", i)).as_deref(),
        Some(repo.display().to_string().as_str())
    );
    assert!(items(cx)[i].ends_with("waiting") && !file.exists());
    cx.click(("chat.allow", i));
    wait_until(cx, |cx| {
        items(cx)[i].contains("Awaiting acceptance in Sharing.")
    });
    let card = &items(cx)[i];
    let (_, receipt) = card.split_once("Allowed by the owner · ").unwrap();
    let (when, saved) = receipt
        .split_once(" · Saved the process check in ")
        .unwrap();
    assert!(!when.is_empty() && saved.starts_with(repo.to_str().unwrap()));
    assert!(file.is_file());
}

#[gpui_kit::test]
fn a_chat_shows_its_completed_check_and_failure_summary(cx: &mut TestAppContext) {
    use detached_core::council::marks;
    use detached_core::processes::{self, Agents, Definition, gate};

    let cx = &mut open_seeded(cx, |sb| {
        let solo = sb.solo();
        marks::mark_repo(&sb.state, solo.to_str().unwrap()).unwrap();
        let command = if cfg!(windows) {
            "echo ordinary output\r\necho error: smoke check\r\nexit /b 5"
        } else {
            "echo ordinary output; echo 'error: smoke check'; exit 5"
        };
        processes::save(
            &sb.state,
            &solo,
            &Definition {
                name: gate::NAME.into(),
                command: command.into(),
                agents: Agents::Start,
                ..Default::default()
            },
        )
        .unwrap();
    });
    let repo = cx.sb.solo().display().to_string();
    let args = json!({"action": "gate", "args": {"repo": repo}});
    say(cx, &format!("act {args}"));
    wait_for_item(cx, &format!("Checked {repo}"));
    let i = index_of(cx, "error: smoke check");
    let result = &items(cx)[i];
    assert!(result.contains("logQuery"));
    assert!(!result.contains("ordinary output"));
}

#[gpui_kit::test]
fn an_agent_s_council_asks_first_and_starts_declines_or_stops_asking(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, manual);
    let asks = "Start Council";
    say(cx, &format!("act {COUNCIL}"));
    let i = index_of(cx, asks);
    assert!(items(cx)[i].starts_with(&format!("{asks}: Dialectic")));
    assert!(items(cx)[i].ends_with("waiting"));
    assert!(!council_shown(cx), "nothing runs before the answer");
    cx.click(("chat.council.decline", i));
    wait_for_item(cx, "Declined by the user.");
    assert!(items(cx)[i].ends_with("declined") && !council_shown(cx));
    idle(cx);

    say(cx, &format!("act {COUNCIL}"));
    let i = index_of(cx, "waiting");
    cx.click(("chat.council.start", i));
    wait_until(cx, council_shown);
    back_to_the_chat(cx);
    wait_for_item(cx, r#""run":"dialectic-"#);
    assert!(items(cx)[i].ends_with("started"));
    idle(cx);
    let setting =
        |cx: &mut VisualTestContext| cx.settings(|s| s.block::<Config>(BLOCK).unwrap().council);
    assert_eq!(setting(cx), CouncilStart::Ask);

    // Another question each time: a repeat of a started one reuses its run.
    say(cx, &format!("act {}", COUNCIL.replace("Why?", "Why not?")));
    let i = index_of(cx, "waiting");
    cx.click(("chat.council.always", i));
    wait_until(cx, |cx| {
        council_shown(cx) && setting(cx) == CouncilStart::Free
    });
    back_to_the_chat(cx);
    idle(cx);
    say(cx, &format!("act {}", COUNCIL.replace("Why?", "How?")));
    wait_until(cx, council_shown);
    assert!(!items(cx).iter().any(|i| i.ends_with("waiting")));
}

#[gpui_kit::test]
fn an_agent_s_council_starts_at_once_without_asking_and_never_where_it_is_off(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, councils_per(CouncilStart::Free));
    say(cx, &format!("act {COUNCIL}"));
    wait_until(cx, council_shown);
    back_to_the_chat(cx);
    wait_for_item(cx, r#""run":"dialectic-"#);
    assert!(!items(cx).iter().any(|i| i.contains("Start Council")));
}

#[gpui_kit::test]
fn an_auto_mode_chat_starts_a_council_at_once_and_keeps_its_card(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, &format!("act {COUNCIL}"));
    wait_until(cx, council_shown);
    back_to_the_chat(cx);
    wait_for_item(cx, r#""run":"dialectic-"#);
    let i = index_of(cx, "Start Council");
    assert!(items(cx)[i].ends_with("allowed automatically"));
}

#[gpui_kit::test]
fn an_agent_s_council_is_refused_where_the_setting_is_never(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, councils_per(CouncilStart::Never));
    say(cx, &format!("act {COUNCIL}"));
    wait_for_item(cx, "does not let agents start a Council");
    idle(cx);
    assert!(!council_shown(cx));
    assert!(!items(cx).iter().any(|i| i.contains("Start Council")));
}

#[gpui_kit::test]
fn a_council_ask_shows_the_repo_the_whole_subject_and_the_budget(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, manual);
    let q = "Why does the cache grow without bound when entries expire early?";
    let act = json!({"action": "council", "args": {"mode": "dialectic", "budget": 5000,
        "over": {"question": q}, "intent": "i", "focus": "f"}});
    say(cx, &format!("act {act}"));
    let i = index_of(cx, "waiting");
    let card = items(cx)[i].clone();
    for want in [&format!("Question: {q}"), "Budget: 5.0k tokens"] {
        assert!(card.contains(want), "{want}: {card}");
    }
    assert!(
        !card.contains("Repo: ") && !card.contains("No estimate"),
        "{card}"
    );
    assert!(label(cx, ("chat.ask.place", i)).is_some_and(|p| p.contains("solo")));
    assert_eq!(
        label(cx, ("chat.ask.always", i)).as_deref(),
        Some("Always allows agents to start a Council without asking (Settings › Agents).")
    );
}

#[gpui_kit::test]
fn a_trusted_subject_with_unaccepted_settings_offers_no_start_even_when_free(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::{self, CouncilStart};
    use detached_core::council::marks::{self, Council, Mark};
    let cx = &mut open_seeded(cx, |sb| {
        let mut agents: adapters::Config = sb
            .state
            .get_settings()
            .block(adapters::BLOCK)
            .unwrap_or_default();
        agents.council = CouncilStart::Free;
        sb.state.set_block(adapters::BLOCK, agents).unwrap();
        let r = sb.solo();
        sb.git(&r, &["switch", "-qc", "feat"]);
        std::fs::create_dir_all(r.join(".claude")).unwrap();
        let hook = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "x"}]}]}}"#;
        sb.commit(&r, ".claude/settings.json", hook, "settings");
        sb.git(&r, &["switch", "-q", "main"]);
        let mark = Mark {
            name: r.display().to_string(),
            ..Mark::default()
        };
        let p = Council {
            repos: vec![mark],
            ..Council::default()
        };
        sb.state.set_block(marks::BLOCK, p).unwrap();
    });
    let act = json!({"action": "council", "args": {"mode": "review",
        "over": {"branch": {"branch": "feat"}}, "intent": "i", "focus": "f"}});
    say(cx, &format!("act {act}"));
    let i = index_of(cx, "waiting");
    assert!(items(cx)[i].contains("accept them in the Council form"));
    assert!(cx.find(("chat.council.start", i)).is_none());
    assert!(cx.find(("chat.council.always", i)).is_none());
    cx.click(("chat.council.decline", i));
    wait_for_item(
        cx,
        "agent settings are not accepted; ask the user to accept them in Council",
    );
    assert!(!council_shown(cx));
}

fn focus_composer_field(cx: &mut VisualTestContext) {
    let b = composer(cx).bounds();
    let origin = cx.find("chat.composer").unwrap().bounds().origin;
    let p = point(b.left() + px(8.), b.top() + px(8.)) - origin;
    cx.update(|w, cx| w.click_at("chat.composer", p, cx));
    assert_eq!(
        composer(cx).focused(),
        Some(true),
        "the composer must have focus before clicking the action"
    );
}

#[gpui_kit::test]
fn toggling_earlier_messages_preserves_composer_focus_and_the_other_chat(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| fake(sb, json!({"commands": ["clear"]})));
    cx.simulate_resize(size(px(1100.), px(1020.)));
    say(cx, "say the first chat stays visible");
    wait_for_item(cx, "the first chat stays visible");
    idle(cx);
    new_chat(cx);
    say(cx, "say the second chat hides this line");
    wait_for_item(cx, "the second chat hides this line");
    idle(cx);
    say(cx, "/clear");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.earlier").is_some());
    idle(cx);
    let earlier = |cx: &mut VisualTestContext| {
        items(cx)
            .iter()
            .any(|i| *i == "the second chat hides this line")
    };
    assert!(!earlier(cx));
    focus_composer_field(cx);
    cx.click("chat.earlier");
    assert!(earlier(cx));
    assert_eq!(composer(cx).focused(), Some(true));
    cx.click("chat.earlier");
    assert!(!earlier(cx));
    assert_eq!(composer(cx).focused(), Some(true));
    cx.press(if cfg!(target_os = "macos") {
        "secondary-k"
    } else {
        "ctrl-shift-k"
    });
    assert!(cx.find("palette.query").is_some());
    cx.input("the first chat stays visible");
    wait_until(cx, |cx| {
        label(cx, ("palette.row", 0usize))
            .is_some_and(|row| row.contains("the first chat stays visible"))
    });
    cx.press("enter");
    wait_for_item(cx, "the first chat stays visible");
    assert!(cx.find("chat.earlier").is_none());
}

#[gpui_kit::test]
fn neighboring_tool_groups_and_outputs_keep_composer_focus(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1120.), px(1150.)));
    say(cx, "tools");
    wait_for_item(cx, "Run echo a ok");
    idle(cx);
    let first = index_of(cx, "Run echo a ok");
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let run = chat.read(cx).current().unwrap().clone();
        run.update(cx, |s, cx| {
            s.items.push(Item::User("A second tool group".into()));
            for (id, cmd, status, out) in [
                ("fixture-b", "echo b", "completed", "b"),
                ("fixture-b-next", "false", "failed", "exit 1"),
                ("fixture-b-last", "echo done", "completed", "done"),
            ] {
                s.items.push(Item::Tool(Tool {
                    id: id.to_owned(),
                    title: Some(cmd.to_owned()),
                    kind: Some("Bash".into()),
                    status: Some(status.into()),
                    input: Some(json!({"command":cmd})),
                    output: Some(json!(out)),
                    ..Tool::default()
                }));
            }
            cx.notify();
        });
    });
    let second = index_of(cx, "Run echo b ok");
    assert_ne!(first, second);
    let picked_group = ("chat.group", second);
    assert_eq!(
        label(cx, picked_group).as_deref(),
        Some("3 actions · Run ×3")
    );
    focus_composer_field(cx);
    cx.click(picked_group);
    assert!(cx.find(("chat.item", second)).is_none());
    assert!(cx.find(("chat.item", first)).is_some());
    let group_focus = composer(cx).focused();
    cx.click(picked_group);
    assert!(cx.find(("chat.item", second)).is_some());
    focus_composer_field(cx);
    cx.click(("chat.item", second));
    assert_eq!(label(cx, ("chat.output", second)).as_deref(), Some("b"));
    assert!(cx.find(("chat.output", first)).is_none());
    cx.click(("chat.item", second));
    assert!(cx.find(("chat.output", second)).is_none());
    let output_focus = composer(cx).focused();
    println!(
        "QA-07 tool group focus={group_focus:?}, output focus={output_focus:?}; neighboring call and group stayed independent"
    );
    assert_eq!(group_focus, Some(true));
    assert_eq!(output_focus, Some(true));
}

#[gpui_kit::test]
fn closing_a_chat_change_diff_restores_composer_typing(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let repo = cx.sb.solo();
    say(cx, "write first-turn.txt first change");
    wait_for_item(cx, "1 file changed");
    idle(cx);
    say(cx, EDIT);
    let target = index_of(cx, "2 files changed");
    idle(cx);
    cx.click(("chat.files", target));
    let file = SharedString::from(format!("chat.file.{target}.0"));
    assert_eq!(label(cx, file.clone()).as_deref(), Some("README.md"));
    let input = composer(cx).bounds();
    let origin = cx.find("chat.composer").unwrap().bounds().origin;
    let at = point(input.left() + px(8.), input.top() + px(8.)) - origin;
    cx.update(|w, cx| w.click_at("chat.composer", at, cx));
    assert_eq!(composer(cx).focused(), Some(true));
    cx.click(file);
    wait_until(cx, |cx| {
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Diff(d)) if d.path == "README.md"))
    });
    cx.press("secondary-w");
    wait_until(cx, |cx| cx.find("chat.composer").is_some());
    assert_eq!(
        std::fs::read_to_string(repo.join("first-turn.txt")).unwrap(),
        "first change"
    );
    cx.input("typed immediately after closing diff");
    let editor = composer(cx);
    assert_eq!(editor.value(), Some("typed immediately after closing diff"));
}

#[gpui_kit::test]
fn thought_blocks_stream_tail_collapse_after_turn_and_toggle_on_click(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, HANG);
    working(cx);
    let solo = cx.sb.solo().display().to_string();
    let full = "l1\nl2\nl3\nl4\nl5\nl6";
    let long_para = "thinking ".repeat(160);
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Thought("intro\n\n\n\n\n".into()));
            cx.notify();
        });
    });
    let blank_idx = index_of(cx, "Thinking: intro");
    assert!(
        cx.find(("chat.thought.body", blank_idx)).is_none(),
        "blank streaming thought tail does not draw an empty body"
    );

    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Thought(long_para.clone()));
            cx.notify();
        });
    });
    let para_idx = index_of(cx, "Thinking: thinking ");
    let capped_h = cx
        .find(("chat.thought.body", para_idx))
        .unwrap()
        .bounds()
        .size
        .height;
    assert!(
        capped_h <= px(73.),
        "long single-line streaming thought is capped to ~4 lines: {capped_h:?}"
    );
    cx.click(("chat.thought", para_idx));
    let expanded_h = cx
        .find(("chat.thought.body", para_idx))
        .unwrap()
        .bounds()
        .size
        .height;
    assert!(
        expanded_h > capped_h,
        "expanding a long streaming thought lifts the height cap: {expanded_h:?} <= {capped_h:?}"
    );

    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Thought(full.into()));
            cx.notify();
        });
    });
    let idx = index_of(cx, "Thinking: l1");
    assert_eq!(
        label(cx, ("chat.thought", idx)).as_deref(),
        Some("Thinking")
    );
    let streaming_body = label(cx, ("chat.thought.body", idx)).unwrap();
    assert_eq!(streaming_body, "l3\nl4\nl5\nl6");

    cx.click("chat.stop");
    idle(cx);
    assert_eq!(label(cx, ("chat.thought", idx)).as_deref(), Some("Thought"));
    assert!(cx.find(("chat.thought.body", idx)).is_none());

    cx.click(("chat.thought", idx));
    assert_eq!(label(cx, ("chat.thought.body", idx)).as_deref(), Some(full));

    // Removing an earlier session shifts session indices; expanded state stays keyed by EntityId.
    cx.click("chat.composer");
    say(cx, "die");
    wait_until(cx, |cx| cx.find("chat.restart").is_some());
    cx.click("chat.restart");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            chat::find(&solo, 0, cx).is_some_and(|c| {
                let c = c.read(cx);
                c.sessions.len() >= 2 && c.current().is_some_and(|s| s.read(cx).state == Run::Idle)
            })
        })
    });
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let second = chat.read(cx).current().unwrap().clone();
        second.update(cx, |s, cx| {
            s.items.push(Item::Thought("kept-across-shift".into()));
            cx.notify();
        });
    });
    let kept_idx = index_of(cx, "Thinking: kept-across-shift");
    cx.click(("chat.thought", kept_idx));
    assert_eq!(
        label(cx, ("chat.thought.body", kept_idx)).as_deref(),
        Some("kept-across-shift")
    );
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        chat.update(cx, |c, cx| {
            c.sessions.remove(0);
            cx.notify();
        });
    });
    let shifted_idx = index_of(cx, "Thinking: kept-across-shift");
    assert_eq!(
        label(cx, ("chat.thought.body", shifted_idx)).as_deref(),
        Some("kept-across-shift")
    );
    cx.click(("chat.thought", shifted_idx));
    assert!(cx.find(("chat.thought.body", shifted_idx)).is_none());
}

#[gpui_kit::test]
fn scrolled_up_chat_shows_latest_pill_and_returns_to_bottom(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    send_script(cx, &format!("say {}last line", "line\n".repeat(60)));
    wait_for_item(cx, "last line");
    idle(cx);
    assert!(cx.find("chat.latest").is_none());

    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("↓ Latest"));
    cx.click("chat.latest");
    assert!(cx.find("chat.latest").is_none());

    say(cx, HANG);
    working(cx);
    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("↓ Streaming…"));
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn context_indicator_warns_at_85_percent_alerts_more_when_narrow_and_end_shows_tokens(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        let context = json!({
            "totalTokens": 170000,
            "maxTokens": 200000,
            "categories": [
                {"name": "Messages", "tokens": 170000},
                {"name": "Free space", "tokens": 30000}
            ]
        });
        fake(sb, json!({"context": context}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    let end = index_of(cx, "Done in");
    assert!(
        items(cx)[end].contains("110 tokens"),
        "expected turn tokens in end row: {:?}",
        items(cx)[end]
    );
    wait_until(cx, |cx| {
        label(cx, "chat.ctx").as_deref() == Some("170.0k / 200.0k (85%)")
    });
    assert!(cx.find("chat.more.alert").is_none());

    cx.simulate_resize(size(px(480.), px(800.)));
    wait_until(cx, |cx| cx.find("chat.ctx").is_none());
    assert!(cx.find("chat.more.alert").is_some());
}

#[gpui_kit::test]
fn hidden_quota_at_90_percent_alerts_more_button(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        let limits = json!({
            "five_hour": {"utilization": 92, "resets_at": "2099-01-01T00:00:00Z"},
            "seven_day": {"utilization": 20, "resets_at": "2099-01-03T00:00:00Z"},
        });
        fake(sb, json!({"rate_limits": limits}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    wait_until(cx, |cx| cx.find("chat.limit.5h").is_some());
    assert!(cx.find("chat.more.alert").is_none());

    cx.simulate_resize(size(px(580.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.limit.5h").is_none());
    assert!(cx.find("chat.more.alert").is_some());
}

#[gpui_kit::test]
fn chat_stop_shortcut_empty_escape_queue_steer_labels_and_queue_enter_save(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Send"));

    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    cx.input("zero");
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Steer"));
    cx.press("enter");
    assert!(cx.find("chat.queue.steering").is_some());

    cx.input("two");
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Queue"));
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());

    cx.click("chat.queue.0");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    cx.press("secondary-a");
    cx.input("two via enter");
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_none());
    assert_eq!(label(cx, "chat.queue.0").as_deref(), Some("two via enter"));

    cx.click("chat.queue.0");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    cx.press("secondary-a");
    cx.input("two via cmd-enter");
    cx.press("shift-enter");
    cx.input("second line");
    assert!(
        cx.find("chat.queue.editor").is_some(),
        "Shift+Enter inserts a newline without saving the queued edit"
    );
    cx.press("secondary-enter");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_none());
    assert_eq!(
        label(cx, "chat.queue.0").as_deref(),
        Some("two via cmd-enter")
    );
    let solo = cx.sb.solo().display().to_string();
    let saved = cx.update(|_, cx| {
        chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .read(cx)
            .queue[0]
            .prompt
            .text
            .clone()
    });
    assert_eq!(saved, "two via cmd-enter\nsecond line");

    cx.click("chat.composer");
    cx.input("keep me");
    cx.press("escape");
    assert!(
        cx.find("chat.stop").is_some(),
        "non-empty composer does not stop on Escape"
    );

    cx.press("secondary-a");
    cx.press("backspace");
    assert!(cx.find("chat.workers.open").is_none());
    assert!(cx.find("chat.workers").is_none());

    cx.click("chat.composer");
    cx.press("escape");
    idle(cx);

    cx.press("secondary-a");
    cx.press("backspace");
    say(cx, HANG);
    working(cx);
    cx.input("draft stays");
    cx.press("secondary-.");
    idle(cx);
    assert_eq!(composer(cx).value(), Some("draft stays"));
}

#[gpui_kit::test]
fn edit_ask_renders_unified_diff_and_tool_row_splits_output_from_open_across_repos(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        let extra = repo(sb, "api");
        std::fs::write(extra.join("api.txt"), "hello api\n").unwrap();
        sb.state
            .add_folder(None, extra.display().to_string())
            .unwrap();
    });
    let api = cx.workspace(|w, _| {
        w.session_repos()
            .iter()
            .find(|r| r.name == "api")
            .unwrap()
            .path
            .clone()
    });
    let solo = cx.sb.solo().display().to_string();

    say(
        cx,
        &format!(
            "ask Edit {}",
            json!({
                "file_path": "README.md",
                "old_string": "old1\nold2",
                "new_string": "old1\nnew2"
            })
        ),
    );
    let ask_idx = index_of(cx, "Allow Edit: README.md waiting");
    let diff = label(cx, ("chat.ask.input", ask_idx)).unwrap();
    assert_eq!(diff, "--- README.md\n old1\n-old2\n+new2");
    assert!(cx.find(("chat.ask.detail", ask_idx)).is_none());

    cx.press("secondary-j");
    wait_until(cx, |cx| cx.find("ask.sheet.command").is_some());
    assert_eq!(
        label(cx, "ask.sheet.command").as_deref(),
        Some("--- README.md\n old1\n-old2\n+new2")
    );
    cx.press("escape");
    cx.click(("chat.deny", ask_idx));
    idle(cx);

    say(
        cx,
        &format!(
            "ask edit {}",
            json!({
                "changes": [{"path": "a.rs", "diff": "@@ -1 +1 @@\n-old\n+new"}]
            })
        ),
    );
    wait_for_item(cx, "waiting");
    let changes_idx = items(cx)
        .iter()
        .rposition(|s| s.contains("Allow Edit") && s.contains("waiting"))
        .unwrap();
    assert_eq!(
        label(cx, ("chat.ask.input", changes_idx)).as_deref(),
        Some("--- a.rs\n@@ -1 +1 @@\n-old\n+new")
    );
    cx.press("secondary-j");
    wait_until(cx, |cx| cx.find("ask.sheet.command").is_some());
    assert_eq!(
        label(cx, "ask.sheet.command").as_deref(),
        Some("--- a.rs\n@@ -1 +1 @@\n-old\n+new")
    );
    cx.press("escape");
    cx.click(("chat.deny", changes_idx));
    idle(cx);

    // Minified single-line Write folds by char budget, and headerless patch keeps its title.
    let minified = "z".repeat(600);
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Ask {
                id: "ask-min".into(),
                tool: Tool {
                    id: "ask-min".into(),
                    kind: Some("Write".into()),
                    title: Some("min.js".into()),
                    input: Some(json!({"file_path": "min.js", "content": minified})),
                    ..Tool::default()
                },
                always: None,
                questions: vec![],
                answer: Answer::Waiting,
            });
            s.items.push(Item::Ask {
                id: "ask-patch".into(),
                tool: Tool {
                    id: "ask-patch".into(),
                    kind: Some("edit".into()),
                    title: Some("src/patch.rs".into()),
                    input: Some(json!({"patch": "@@ -1 +1 @@\n-before\n+after"})),
                    ..Tool::default()
                },
                always: None,
                questions: vec![],
                answer: Answer::Waiting,
            });
            cx.notify();
        });
    });
    let min_idx = index_of(cx, "Allow Write: min.js waiting");
    assert_eq!(
        label(cx, ("chat.ask.more", min_idx)).as_deref(),
        Some("Show full diff")
    );
    cx.click(("chat.ask.more", min_idx));
    assert!(
        label(cx, ("chat.ask.input", min_idx))
            .unwrap()
            .contains(&minified)
    );
    let patch_idx = index_of(cx, "Allow Edit: src/patch.rs waiting");
    assert_eq!(
        label(cx, ("chat.ask.detail", patch_idx)).as_deref(),
        Some("src/patch.rs")
    );

    let api_file = format!("{api}/api.txt");
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "read-api".into(),
                kind: Some("Read".into()),
                title: Some(api_file.clone()),
                status: Some("completed".into()),
                input: Some(json!({"file_path": api_file})),
                output: Some(json!("hello api")),
                lines: None,
            }));
            s.items.push(Item::Text("sep1".into()));
            s.items.push(Item::Tool(Tool {
                id: "multi-change".into(),
                kind: Some("edit".into()),
                title: Some("a.rs, b.rs".into()),
                status: Some("completed".into()),
                input: Some(json!([{"path": "a.rs"}, {"path": "b.rs"}])),
                ..Tool::default()
            }));
            s.items.push(Item::Text("sep2".into()));
            s.items.push(Item::Tool(Tool {
                id: "acp-edit".into(),
                kind: Some("edit".into()),
                title: Some("Edit notes.txt".into()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            s.items.push(Item::Text("sep3".into()));
            s.items.push(Item::Tool(Tool {
                id: "single-change".into(),
                kind: Some("edit".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                input: Some(json!([{"path": "README.md"}])),
                ..Tool::default()
            }));
            s.items.push(Item::Text("sep4".into()));
            s.items.push(Item::Tool(Tool {
                id: "nb-edit".into(),
                kind: Some("NotebookEdit".into()),
                title: Some("nb.ipynb".into()),
                status: Some("completed".into()),
                input: Some(json!({"notebook_path": "nb.ipynb"})),
                ..Tool::default()
            }));
            s.items.push(Item::Text("sep5".into()));
            s.items.push(Item::Tool(Tool {
                id: "abs-detail".into(),
                kind: Some("Read".into()),
                title: Some(api_file.clone()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    let tool_idx = index_of(cx, "Read ");
    let multi_idx = index_of(cx, "Edit a.rs, b.rs");
    let acp_idx = index_of(cx, "Edit Edit notes.txt");
    let single_idx = index_of(cx, "Edit README.md");
    let nb_idx = index_of(cx, "NotebookEdit nb.ipynb");
    let abs_idx = items(cx)
        .iter()
        .rposition(|s| s.starts_with("Read "))
        .unwrap();
    assert!(cx.find(("chat.tool.open", tool_idx)).is_some());
    assert!(
        cx.find(("chat.tool.open", multi_idx)).is_none(),
        "multi-file change must not show a bogus Open button"
    );
    assert!(
        cx.find(("chat.tool.open", acp_idx)).is_none(),
        "unstructured prose tool title must not show a bogus Open button"
    );
    assert!(
        cx.find(("chat.tool.open", single_idx)).is_some(),
        "single-file change shows Open"
    );
    assert!(
        cx.find(("chat.tool.open", nb_idx)).is_some(),
        "NotebookEdit resolves notebook_path"
    );
    assert!(
        cx.find(("chat.tool.open", abs_idx)).is_some(),
        "absolute path detail without input still shows Open"
    );

    cx.click(("chat.item", tool_idx));
    assert_eq!(
        label(cx, ("chat.output", tool_idx)).as_deref(),
        Some("hello api")
    );
    assert!(
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { .. }))),
        "clicking tool row toggles output without navigating away"
    );

    // Open reveals on row hover.
    assert!(
        !cx.find(("chat.tool.open", tool_idx)).unwrap().visible(),
        "Open stays hidden until hover"
    );
    cx.update(|w, cx| w.hover(("chat.item", tool_idx), cx));
    assert!(cx.find(("chat.tool.open", tool_idx)).unwrap().visible());
    cx.click(("chat.tool.open", tool_idx));
    wait_until(cx, |cx| {
        cx.workspace(|w, _| {
            matches!(w.shown(), Some(Doc::File(loc)) if loc.repo == api && loc.path == "api.txt")
        })
    });
}

#[gpui_kit::test]
fn composer_bar_holds_one_row_with_long_model_narrow_split_and_130_text(cx: &mut TestAppContext) {
    let long_model = "claude-opus-4-6-extended-very-long-custom-model-identifier-20261201";
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        Preset::save(&sb.state, |preset| {
            let claude = preset.choices("claude");
            claude.models.push(Model {
                value: long_model.into(),
                label: long_model.into(),
                auto: true,
                efforts: vec!["low".into(), "high".into()],
                ..Model::default()
            });
            claude.model = Some(long_model.into());
        })
        .unwrap();
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.model").is_some());
    let composer = cx.find("chat.composer").unwrap().bounds();
    let model = cx.find("chat.model").unwrap().bounds();
    let mode = cx.find("chat.mode").unwrap().bounds();
    let more = cx.find("chat.more").unwrap().bounds();
    let send = cx.find("chat.send").unwrap().bounds();
    assert!(
        model.size.width <= ui::theme::chat::model_max() + px(1.),
        "long model name is capped: {model:?}"
    );
    for (name, b) in [("model", model), ("mode", mode), ("more", more)] {
        assert!(
            (b.top() - send.top()).abs() <= px(1.),
            "{name} stays on send row: {b:?} vs {send:?}"
        );
    }
    assert!(more.right() <= send.left());
    assert!(send.right() <= composer.right() + px(1.));

    // Scale text to 130%, open the agent picker, then narrow into a split pane.
    let rev = cx.update(|_, cx| kernel::core(cx).revision());
    cx.update(|_, cx| {
        let state = kernel::core(cx).clone();
        state.change_text_size(|_| 130).unwrap();
    });
    cx.press("secondary-=");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let s = kernel::settings::Settings::global(cx).read(cx);
            s.revision() > Some(rev) && s.text_size() >= 130
        })
    });
    cx.press("secondary--");
    wait_until(cx, |cx| cx.settings(|s| s.text_size() == 130));
    wait_until(cx, |cx| {
        cx.update(|_, cx| kernel::agents::Agents::global(cx).read(cx).loaded())
    });
    cx.update(|_, cx| {
        kernel::agents::Agents::global(cx).update(cx, |a, cx| {
            if let Some(cli) = a.rows.first_mut().and_then(|r| r.cli.as_mut()) {
                cli.login = detached_core::adapters::LoginStatus::Unknown;
            }
            cx.notify();
        });
    });
    cx.click("chat.provider.pick");
    wait_until(cx, |cx| {
        description(cx, ("chat.agent", 0usize)).as_deref() == Some("Login status unknown")
    });
    let menu = cx.find("chat.provider.options").unwrap().bounds();
    let row0 = cx.find(("chat.agent", 0usize)).unwrap().bounds();
    assert!(
        menu.size.width >= ui::theme::chat::menu() - px(1.),
        "agent menu scales with text size: {menu:?}"
    );
    assert!(
        (row0.size.height - ui::theme::chat::option()).abs() <= px(1.),
        "agent row stays single-line at 130%: {row0:?}"
    );
    cx.update(|w, cx| {
        w.render_frame(cx);
        let menu_id = gpui_kit::ElementId::from("chat.provider.options");
        let status = texts(w)
            .into_iter()
            .find(|t| t.path().contains(&menu_id) && t.text() == "Login status unknown")
            .expect("unknown login status text rendered inside provider menu");
        assert!(
            status.bounds().top() >= row0.top() - px(1.)
                && status.bounds().right() <= row0.right() + px(1.)
                && status.bounds().bottom() <= row0.bottom() + px(1.),
            "status text clipped or wrapped in row 0: {:?} vs {row0:?}",
            status.bounds()
        );
    });
    cx.press("escape");

    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitRight"));
    cx.simulate_resize(size(px(740.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat")
            .is_some_and(|e| e.bounds().size.width < px(380.))
    });
    let composer = cx.find("chat.composer").unwrap().bounds();
    let more = cx.find("chat.more").unwrap().bounds();
    let send = cx.find("chat.send").unwrap().bounds();
    assert!(
        (more.top() - send.top()).abs() <= px(1.),
        "more and send stay on one row in narrow 130% split: {more:?} vs {send:?}"
    );
    assert!(more.right() <= send.left());
    assert!(send.right() <= composer.right() + px(1.));

    // Unreadable attachment keeps chips aligned on one row and truncates long errors below.
    cx.simulate_resize(size(px(1050.), px(900.)));
    wait_until(cx, |cx| {
        cx.find("chat.composer").is_some_and(|e| {
            let w = e.bounds().size.width;
            w > px(420.) && w < px(540.)
        })
    });
    cx.click("chat.composer");
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("a");
    let valid = dir.path().join("b");
    std::fs::write(&valid, "hi").unwrap();
    let long_missing = dir
        .path()
        .join("very-long-missing-attachment-name-that-must-truncate-inside-narrow-composer.txt");
    paste_files(cx, &[missing.as_path(), valid.as_path()]);
    wait_until(cx, |cx| {
        cx.find(("chat.attached.error", 0usize)).is_some()
            && label(cx, "chat.attached.1").is_some_and(|l| !l.contains("reading"))
    });
    let chip0 = cx.find("chat.attached.0").unwrap().bounds();
    let chip1 = cx.find("chat.attached.1").unwrap().bounds();
    let err0 = cx.find(("chat.attached.error", 0usize)).unwrap().bounds();
    let composer = cx.find("chat.composer").unwrap().bounds();
    assert_eq!(
        chip0.top(),
        chip1.top(),
        "bad and valid chips stay aligned on one row: {chip0:?} vs {chip1:?}"
    );
    assert!(
        (chip0.size.height - chip1.size.height).abs() <= px(1.),
        "chip heights match: {chip0:?} vs {chip1:?}"
    );
    assert!(
        err0.top() >= chip0.bottom(),
        "error row sits below chips: {err0:?} vs {chip0:?}"
    );
    assert!(chip1.right() <= composer.right() + px(1.));

    paste_files(cx, &[long_missing.as_path()]);
    wait_until(cx, |cx| cx.find(("chat.attached.error", 1usize)).is_some());
    let composer = cx.find("chat.composer").unwrap().bounds();
    cx.update(|w, cx| {
        w.render_frame(cx);
        for i in [0usize, 1usize] {
            let err_id = gpui_kit::ElementId::from(("chat.attached.error", i));
            let runs: Vec<_> = texts(w)
                .into_iter()
                .filter(|t| t.path().contains(&err_id))
                .collect();
            assert!(!runs.is_empty(), "error {i} rendered text");
            for run in runs {
                assert!(
                    run.bounds().right() <= composer.right() + px(1.),
                    "error {i} overflows narrow composer: {:?} vs {composer:?}",
                    run.bounds()
                );
            }
        }
    });
}

#[gpui_kit::test]
fn composer_bar_keeps_model_and_mode_unclipped_with_ctx_limits_and_stop(cx: &mut TestAppContext) {
    let long_model = "claude-opus-4-6-extended-very-long-custom-model-identifier-20261201";
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        Preset::save(&sb.state, |preset| {
            let claude = preset.choices("claude");
            claude.models.push(Model {
                value: long_model.into(),
                label: long_model.into(),
                auto: true,
                efforts: vec!["low".into(), "high".into()],
                ..Model::default()
            });
            claude.model = Some(long_model.into());
        })
        .unwrap();
        let context = json!({
            "totalTokens": 170000,
            "maxTokens": 200000,
            "categories": [{"name": "Messages", "tokens": 170000}]
        });
        let limits = json!({
            "five_hour": {"utilization": 34, "resets_at": "2099-01-01T00:00:00Z"},
            "seven_day": {"utilization": 17, "resets_at": "2099-01-03T00:00:00Z"},
        });
        fake(sb, json!({"context": context, "rate_limits": limits}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    wait_until(cx, |cx| cx.find("chat.ctx").is_some());

    let assert_bar = |cx: &mut VisualTestContext, phase: &str| {
        let composer = cx.find("chat.composer").unwrap().bounds();
        let model = cx.find("chat.model").expect(phase).bounds();
        let mode = cx.find("chat.mode").expect(phase).bounds();
        let more = cx.find("chat.more").expect(phase).bounds();
        let send = cx.find("chat.send").expect(phase).bounds();
        assert!(
            model.size.width >= px(80.),
            "{phase}: chat.model collapsed: {model:?}"
        );
        assert!(
            mode.right() <= more.left() + px(1.),
            "{phase}: chat.mode clipped past more: {mode:?} vs {more:?}"
        );
        assert!(
            more.right() <= send.left() + px(1.),
            "{phase}: more overlaps send: {more:?} vs {send:?}"
        );
        assert!(
            send.right() <= composer.right() + px(1.),
            "{phase}: send outside composer: {send:?} vs {composer:?}"
        );
        cx.update(|w, cx| {
            w.render_frame(cx);
            let mode_id = gpui_kit::ElementId::from("chat.mode");
            let mode_texts: Vec<_> = texts(w)
                .into_iter()
                .filter(|t| t.path().contains(&mode_id))
                .collect();
            assert!(!mode_texts.is_empty(), "{phase}: chat.mode rendered text");
            for t in mode_texts {
                assert!(
                    t.bounds().right() <= more.left() + px(1.),
                    "{phase}: chat.mode text {:?} clipped: {:?} vs {more:?}",
                    t.text(),
                    t.bounds()
                );
            }
        });
    };

    assert_bar(cx, "idle with ctx and limits");

    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    wait_until(cx, |cx| cx.find("chat.stop").is_some());
    assert_bar(cx, "busy with ctx, limits and stop");
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn active_turn_typing_waiting_and_latest_pill_do_not_shift_composer_or_transcript(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    send_script(cx, &format!("say {}last", "line\n".repeat(60)));
    wait_for_item(cx, "last");
    idle(cx);

    let send_idle = cx.find("chat.send").unwrap().bounds();
    let items_idle = cx.find("chat.items").unwrap().bounds();
    let composer_idle = cx.find("chat.composer").unwrap().bounds();

    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    wait_until(cx, |cx| cx.find("chat.latest").is_some());
    let latest_idle = cx.find("chat.latest").unwrap().bounds();
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("↓ Latest"));

    // Start an active turn: transcript bottom, composer top, and latest pill stay still.
    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    wait_until(cx, |cx| cx.find("chat.stop").is_some());
    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    wait_until(cx, |cx| cx.find("chat.latest").is_some());
    let items_busy = cx.find("chat.items").unwrap().bounds();
    let composer_busy = cx.find("chat.composer").unwrap().bounds();
    let latest_busy = cx.find("chat.latest").unwrap().bounds();
    assert_eq!(items_busy.bottom(), items_idle.bottom());
    assert_eq!(composer_busy.top(), composer_idle.top());
    assert_eq!(label(cx, "chat.latest").as_deref(), Some("↓ Streaming…"));
    assert_eq!(latest_busy.top(), latest_idle.top());
    assert_eq!(latest_busy.bottom(), latest_idle.bottom());
    assert_eq!(latest_busy.size.width, latest_idle.size.width);

    // Send stays mounted while busy; typing 1st char moves nothing in the composer bar.
    let stop_empty = cx.find("chat.stop").unwrap().bounds();
    let send_empty = cx.find("chat.send").unwrap().bounds();
    let more_empty = cx.find("chat.more").unwrap().bounds();
    assert_eq!(cx.find("chat.send").unwrap().disabled(), Some(true));
    assert_eq!(send_empty.size.width, send_idle.size.width);

    cx.input("a");
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Steer"));
    assert_eq!(cx.find("chat.send").unwrap().disabled(), None);
    assert_eq!(cx.find("chat.stop").unwrap().bounds(), stop_empty);
    assert_eq!(cx.find("chat.send").unwrap().bounds(), send_empty);
    assert_eq!(cx.find("chat.more").unwrap().bounds(), more_empty);

    // Submitting a steer switches the next draft to Queue at the same button width.
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.steering").is_some());
    cx.input("b");
    assert_eq!(label(cx, "chat.send").as_deref(), Some("Queue"));
    assert_eq!(
        cx.find("chat.send").unwrap().bounds().size.width,
        send_idle.size.width
    );

    let working_left = cx.update(|w, cx| {
        w.render_frame(cx);
        let id = gpui_kit::ElementId::from("chat.working");
        texts(w)
            .into_iter()
            .find(|t| t.path().contains(&id))
            .unwrap()
            .bounds()
            .left()
    });
    cx.click("chat.stop");
    idle(cx);
    assert_eq!(
        cx.find("chat.items").unwrap().bounds().bottom(),
        items_idle.bottom()
    );

    // Waiting for permission swaps spinner -> Question inside the fixed icon slot.
    cx.click("chat.composer");
    cx.press("secondary-a");
    cx.press("backspace");
    say(cx, ASK);
    wait_until(cx, |cx| {
        label(cx, "chat.working").as_deref() == Some("Waiting for your response")
    });
    assert_eq!(
        cx.find("chat.items").unwrap().bounds().bottom(),
        items_idle.bottom()
    );
    let waiting_left = cx.update(|w, cx| {
        w.render_frame(cx);
        let id = gpui_kit::ElementId::from("chat.working");
        texts(w)
            .into_iter()
            .find(|t| t.path().contains(&id))
            .unwrap()
            .bounds()
            .left()
    });
    assert_eq!(
        waiting_left, working_left,
        "status text stays aligned when spinner swaps to question icon"
    );
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn more_menu_usage_and_stale_quota_stay_inside_menu_at_130_text(cx: &mut TestAppContext) {
    let now_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let context = json!({
            "totalTokens": 184200,
            "maxTokens": 200000,
            "categories": [
                {"name": "System prompt and long workspace instructions that must truncate cleanly", "tokens": 184200}
            ]
        });
        fake(sb, json!({"context": context, "rate_limits": null}));
    });
    cx.simulate_resize(size(px(700.), px(800.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    let solo = cx.sb.solo().display().to_string();
    let account = cx.update(|_, cx| {
        chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .read(cx)
            .account
            .clone()
    });
    let stale = [
        detached_core::backend::Limit {
            name: "5h".into(),
            used: 92.,
            resets: Some(now_ms + 3_600_000),
            read_at: now_ms - 2_100_000,
        },
        detached_core::backend::Limit {
            name: "Week".into(),
            used: 40.,
            resets: Some(now_ms + 86_400_000),
            read_at: now_ms - 2_100_000,
        },
    ];
    detached_core::limits::record(&cx.sb.state, "claude", account.as_ref(), &stale).unwrap();
    cx.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        kernel::session::limits::get(cx, scope).update(cx, |r, cx| r.refresh(cx));
    });

    cx.click("chat.more");
    wait_until(cx, |cx| {
        cx.find("chat.usage").is_some() && cx.find("chat.limit.Week").is_some()
    });
    let menu = cx.find("menu").unwrap().bounds();
    let usage = cx.find("chat.usage").unwrap().bounds();
    assert!(
        usage.right() <= menu.right() + px(1.),
        "usage fits inside menu at 130%: {usage:?} vs {menu:?}"
    );
    assert!(
        usage.size.height <= ui::theme::chat::control() + px(1.),
        "usage header stays single-line: {usage:?}"
    );
    for id in [
        "chat.limit.5h",
        "chat.limit.Week",
        "chat.limit.5h.age",
        "chat.limit.Week.age",
    ] {
        let b = cx.find(id).expect(id).bounds();
        assert!(
            b.right() <= menu.right() + px(1.),
            "{id} fits inside menu at 130%: {b:?} vs {menu:?}"
        );
    }
    cx.update(|w, cx| {
        w.render_frame(cx);
        let menu_id = gpui_kit::ElementId::from("menu");
        let part_id = gpui_kit::ElementId::from(("chat.usage.part", 0usize));
        let drawn = texts(w);
        let count = drawn
            .iter()
            .find(|t| t.path().contains(&part_id) && t.text() == "184.2k")
            .expect("usage category token count stays untruncated");
        assert!(
            count.bounds().right() <= menu.right() + px(1.),
            "usage token count overflows menu right: {:?} vs {menu:?}",
            count.bounds()
        );
        for t in drawn.into_iter().filter(|t| t.path().contains(&menu_id)) {
            assert!(
                t.bounds().right() <= menu.right() + px(1.),
                "menu text {:?} overflows menu right: {:?} vs {menu:?}",
                t.text(),
                t.bounds()
            );
        }
    });
}

#[gpui_kit::test]
fn narrow_approval_and_expanded_diff_stay_inside_card_and_keep_title_aligned(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(420.), px(720.)));
    let old: String = (1..=40).map(|n| format!("old line {n}\n")).collect();
    let new: String = (1..=40).map(|n| format!("new line {n}\n")).collect();
    let input = json!({
        "file_path": "crates/very/deeply/nested/module/path/src/long_filename_here.rs",
        "old_string": old,
        "new_string": new,
    });
    send_script(cx, &format!("ask Edit {input}"));
    wait_for_item(cx, "waiting");
    let i = index_of(cx, "waiting");

    let card = cx.find(("chat.item", i)).unwrap().bounds();
    let place = cx.find(("chat.ask.place", i)).unwrap().bounds();
    assert!(
        place.right() <= card.right() + px(1.),
        "place row truncates inside narrow card: {place:?} vs {card:?}"
    );
    for id in [("chat.deny", i), ("chat.allow", i)] {
        let b = cx.find(id).expect("ask button").bounds();
        assert!(
            b.left() >= card.left() - px(1.) && b.right() <= card.right() + px(1.),
            "{id:?} stays inside narrow card at 130%: {b:?} vs {card:?}"
        );
    }
    if let Some(always) = cx.find(("chat.always", i)) {
        let b = always.bounds();
        assert!(
            b.left() >= card.left() - px(1.) && b.right() <= card.right() + px(1.),
            "always button stays inside narrow card: {b:?} vs {card:?}"
        );
    }

    cx.click(("chat.ask.more", i));
    wait_until(cx, |cx| {
        label(cx, ("chat.ask.more", i)).as_deref() == Some("Show less")
    });
    let diff_box = cx.find(("chat.ask.input", i)).unwrap().bounds();
    assert!(
        diff_box.size.height <= ui::theme::chat::ask_input_max() + px(1.),
        "expanded diff is height-capped: {diff_box:?}"
    );
    let allow = cx.find(("chat.allow", i)).unwrap().bounds();
    let items_box = cx.find("chat.items").unwrap().bounds();
    assert!(
        allow.bottom() <= items_box.bottom() + px(1.),
        "approval button stays in viewport with expanded diff: {allow:?} vs {items_box:?}"
    );

    cx.click(("chat.deny", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("denied"));
    let folded_row = cx.find(("chat.item", i)).unwrap().bounds();
    assert!(
        folded_row.size.height <= ui::theme::chat::status() + px(1.),
        "resolved ask collapses to one status row: {folded_row:?}"
    );
    assert!(cx.find(("chat.ask.input", i)).is_none());
    cx.click(("chat.ask.toggle", i));
    wait_until(cx, |cx| cx.find(("chat.ask.input", i)).is_some());
    idle(cx);
}

#[gpui_kit::test]
fn paged_question_card_keeps_tabs_buttons_and_hint_stable_at_narrow_130(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(460.), px(760.)));
    say(cx, "question two");
    let i = index_of(cx, "Questions:");

    // Give the first question an overly long header so tab capping is exercised too.
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            if let Some(Item::Ask { questions, .. }) = s
                .items
                .iter_mut()
                .rev()
                .find(|it| matches!(it, Item::Ask { .. }))
            {
                questions[0].header =
                    "Very long question tab header that must truncate cleanly inside max width"
                        .into();
            }
            cx.notify();
        });
    });

    let tab0_id = SharedString::from(format!("chat.page.{i}.0"));
    let tab1_id = SharedString::from(format!("chat.page.{i}.1"));
    let opt = |q: usize, o: usize| SharedString::from(format!("chat.option.{i}.{q}.{o}"));
    let card = cx.find(("chat.item", i)).unwrap().bounds();
    assert_eq!(label(cx, ("chat.ask.progress", i)).as_deref(), Some("0/2"));
    assert!(cx.find(("chat.ask.hint", i)).is_none());
    let tab0_before = cx.find(tab0_id.clone()).unwrap().bounds();
    assert!(
        tab0_before.size.width <= ui::theme::chat::page_tab_max() + px(1.),
        "long question header tab is capped: {tab0_before:?}"
    );
    let next_before = cx.find(("chat.next", i)).unwrap().bounds();
    let skip_before = cx.find(("chat.deny", i)).unwrap().bounds();
    assert!(
        skip_before.left() >= card.left() - px(1.) && next_before.right() <= card.right() + px(1.),
        "buttons fit narrow card at 130%: {skip_before:?}, {next_before:?} vs {card:?}"
    );

    // Answering question 0 shows check icon in tab0 and hint text without shifting buttons.
    cx.click(opt(0, 1));
    assert_eq!(label(cx, ("chat.ask.progress", i)).as_deref(), Some("1/2"));
    assert!(cx.find(("chat.ask.hint", i)).is_some());
    let tab0_after = cx.find(tab0_id.clone()).unwrap().bounds();
    assert!(
        tab0_after.size.width <= ui::theme::chat::page_tab_max() + px(1.),
        "answered capped tab stays inside max width: {tab0_after:?}"
    );
    let next_after_hint = cx.find(("chat.next", i)).unwrap().bounds();
    assert_eq!(
        next_before.top(),
        next_after_hint.top(),
        "hint text appears beside buttons without jumping them"
    );

    let tab1_before = cx.find(tab1_id.clone()).unwrap().bounds();
    assert!(
        tab1_before.size.width < ui::theme::chat::page_tab_max() - px(1.),
        "short header tab should not saturate page_tab_max: {tab1_before:?}"
    );
    // Answering question 1 adds its check icon and swaps Next -> Send answer without shifting Skip all.
    cx.click(opt(1, 1));
    assert_eq!(label(cx, ("chat.ask.progress", i)).as_deref(), Some("2/2"));
    let tab1_after = cx.find(tab1_id).unwrap().bounds();
    assert!(
        tab1_after.size.width > tab1_before.size.width,
        "unanswered tab omits checkmark slot until answered: {tab1_before:?} vs {tab1_after:?}"
    );
    assert!(
        tab1_after.right() <= card.right() + px(1.),
        "answered short tab stays inside narrow card: {tab1_after:?} vs {card:?}"
    );
    let send_after = cx.find(("chat.allow", i)).unwrap().bounds();
    let skip_after = cx.find(("chat.deny", i)).unwrap().bounds();
    assert_eq!(
        next_before.size.width, send_after.size.width,
        "Next and Send answer share a stable width"
    );
    assert_eq!(
        skip_before.left(),
        skip_after.left(),
        "Skip all does not shift when Next becomes Send answer"
    );

    cx.click(("chat.deny", i));
    idle(cx);
}

#[gpui_kit::test]
fn transcript_tool_rows_thought_end_attached_and_tab_badge_stay_stable(cx: &mut TestAppContext) {
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(440.), px(800.)));
    let solo = cx.sb.solo().display().to_string();

    // Give the chat a stable title first so tab width changes would only come from the badge.
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);

    // Chat tab keeps its width across Idle -> Working -> Stopped.
    let tab_width =
        |cx: &mut VisualTestContext| cx.find("doc.chat").expect("chat tab").bounds().size.width;
    let tab_idle = tab_width(cx);
    say(cx, HANG);
    working(cx);
    assert_eq!(label(cx, "doc.chat.state").as_deref(), Some("Working"));
    assert_eq!(
        tab_width(cx),
        tab_idle,
        "chat tab badge slot keeps tab width stable while working"
    );

    // Inject running MCP tool, streaming thought, long attachment, and turn ends.
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "mcp-1".into(),
                kind: Some("Edit".into()),
                title: Some(format!("{solo}/README.md")),
                input: Some(json!({"file_path": format!("{solo}/README.md")})),
                output: Some(json!("ok")),
                status: None,
                lines: Some((12, 4)),
            }));
            s.items.push(Item::Attached(vec![
                detached_core::backend::Chip {
                    name: "very_long_attached_document_name_that_must_truncate_cleanly_in_narrow_view.txt".into(),
                    kind: detached_core::backend::ChipKind::Link,
                    saved: Some(PathBuf::from(&solo).join("README.md")),
                },
                detached_core::backend::Chip {
                    name: "second_long_unsaved_attachment_name_that_also_truncates_in_narrow_pane.txt".into(),
                    kind: detached_core::backend::ChipKind::Text,
                    saved: None,
                },
            ]));
            s.items.push(Item::Tool(Tool {
                id: "mcp-long".into(),
                kind: Some(
                    "mcp__very_long_server_identifier__very_long_tool_action_name_here".into(),
                ),
                title: Some("argument_value_that_is_also_extremely_long_for_a_narrow_pane".into()),
                input: None,
                output: Some(json!("done")),
                status: Some("completed".into()),
                lines: Some((5, 2)),
            }));
            s.items.push(Item::Thought("step one\nstep two".into()));
            cx.notify();
        });
    });

    let edit_i = index_of(cx, "Edit");
    let edit_row = cx.find(("chat.item", edit_i)).unwrap().bounds();
    let open_running = cx.find(("chat.tool.open", edit_i)).unwrap().bounds();
    assert!(
        open_running.right() <= edit_row.right() + px(1.),
        "Open button fits inside narrow tool row: {open_running:?} vs {edit_row:?}"
    );
    let edit_name_running = cx.find(("chat.tool.name", edit_i)).unwrap().bounds().left();

    let mcp_i = index_of(cx, "mcp__very_long_server_identifier");
    let mcp_row = cx.find(("chat.item", mcp_i)).unwrap().bounds();
    let mcp_name = cx.find(("chat.tool.name", mcp_i)).unwrap().bounds();
    assert!(
        mcp_name.size.width <= ui::theme::chat::tool_name_max() + px(1.),
        "long MCP tool name is capped: {mcp_name:?}"
    );
    assert!(
        mcp_name.right() <= mcp_row.right() + px(1.),
        "long MCP tool name stays inside row: {mcp_name:?} vs {mcp_row:?}"
    );

    let att_i = index_of(cx, "Attached:");
    let att_row = cx.find(("chat.item", att_i)).unwrap().bounds();
    let att_link = cx
        .find("chat.attachment.very_long_attached_document_name_that_must_truncate_cleanly_in_narrow_view.txt")
        .expect("saved attachment link")
        .bounds();
    assert!(
        att_link.right() <= att_row.right() + px(1.),
        "long attachment link truncates inside narrow row: {att_link:?} vs {att_row:?}"
    );

    let thought_i = index_of(cx, "Thinking: step one");
    let thinking_label = cx.find(("chat.thought.label", thought_i)).unwrap().bounds();

    // Complete the tool (spinner -> check icon) and stop the turn (Thinking… -> Thought).
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            if let Some(Item::Tool(t)) = s
                .items
                .iter_mut()
                .find(|it| matches!(it, Item::Tool(t) if t.id == "mcp-1"))
            {
                t.status = Some("completed".into());
                t.title = Some(format!("{solo}/README.md?more=longer_detail_text"));
            }
            cx.notify();
        });
    });
    let edit_name_done = cx.find(("chat.tool.name", edit_i)).unwrap().bounds().left();
    assert_eq!(
        edit_name_running, edit_name_done,
        "ToolState::icon uses fixed slot across Running -> Done"
    );
    let open_done = cx.find(("chat.tool.open", edit_i)).unwrap().bounds();
    assert_eq!(
        open_running.right(),
        open_done.right(),
        "Open button stays pinned as tool detail grows"
    );

    cx.click("chat.stop");
    idle(cx);
    assert_eq!(tab_width(cx), tab_idle);
    // Completed tool + thought fold into one group once the turn stops.
    cx.click(("chat.group", mcp_i));
    let thought_label = cx.find(("chat.thought.label", thought_i)).unwrap().bounds();
    assert_eq!(
        thinking_label.size.width, thought_label.size.width,
        "Thinking… and Thought keep the same reserved label width"
    );

    // Turn end holds status height even without a copy button.
    let end_i = index_of(cx, "Stopped after");
    let end_bounds = cx.find(("chat.item", end_i)).unwrap().bounds();
    assert!(
        end_bounds.size.height >= ui::theme::chat::status() - px(1.)
            && end_bounds.size.height <= ui::theme::chat::status() + px(1.),
        "turn end holds status height: {end_bounds:?}"
    );
}

#[gpui_kit::test]
fn changes_back_planned_files_docs_and_trust_stay_stable_in_narrow_pane(cx: &mut TestAppContext) {
    let many_hooks: Vec<_> = (0..18)
        .map(|n| json!({"type": "command", "command": format!("echo hook-number-{n}")}))
        .collect();
    let settings_json = json!({"hooks": {"Stop": [{"hooks": many_hooks}]}}).to_string();
    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let solo = sb.solo();
        write(
            &solo,
            [
                (".claude/settings.json", settings_json.as_str()),
                (
                    "docs/INDEX.md",
                    "- docs/readme.md — README.md — read when greeting.\n",
                ),
                (
                    "docs/readme.md",
                    "---\ncovers: README.md\n---\n# README\n\n## Flow\nHi.\n",
                ),
            ],
        );
        sb.git(&solo, &["add", "."]);
        sb.git(&solo, &["commit", "-qm", "seed"]);
    });
    cx.simulate_resize(size(px(420.), px(900.)));

    // Trust card caps long item lists and wraps buttons inside the card.
    wait_until(cx, |cx| cx.find("chat.trust").is_some());
    let trust = cx.find("chat.trust").unwrap().bounds();
    let trust_items = cx.find("chat.trust.items").unwrap().bounds();
    assert!(
        trust_items.size.height <= ui::theme::chat::TRUST_ITEMS_MAX + px(1.),
        "trust items list is height-capped: {trust_items:?}"
    );
    for id in ["chat.trust.later", "chat.trust.accept"] {
        let b = cx.find(id).expect(id).bounds();
        assert!(
            b.left() >= trust.left() - px(1.) && b.right() <= trust.right() + px(1.),
            "{id} stays inside narrow trust card: {b:?} vs {trust:?}"
        );
    }
    cx.click("chat.trust.accept");
    wait_until(cx, |cx| cx.find("chat.trust").is_none());

    // Edit a long nested file + README.md (triggers Docs may need + Changes).
    let long_file = "nested/folder/path/very_long_file_name_for_narrow_pane_truncation.txt";
    say(cx, &format!("write README.md agent; write {long_file} hi"));
    let changes_i = index_of(cx, "2 files changed");
    let docs_i = index_of(cx, "Docs may need:");
    idle(cx);

    let panel = cx.find("chat").unwrap().bounds();
    cx.click(("chat.files", changes_i));
    let file_id = SharedString::from(format!("chat.file.{changes_i}.1"));
    wait_until(cx, |cx| cx.find(file_id.clone()).is_some());
    let file_row = cx.find(file_id).unwrap().bounds();
    let file_name = cx
        .find(SharedString::from(format!("chat.file.name.{changes_i}.1")))
        .unwrap()
        .bounds();
    let file_dir = cx
        .find(SharedString::from(format!("chat.file.dir.{changes_i}.1")))
        .unwrap()
        .bounds();
    assert!(
        file_row.right() <= panel.right() + px(1.),
        "expanded changed file row fits narrow pane: {file_row:?} vs {panel:?}"
    );
    assert!(
        file_name.size.width <= file_row.size.width * 0.65 + px(1.),
        "expanded filename caps at 65% of row width: {file_name:?} vs {file_row:?}"
    );
    assert!(
        file_dir.size.width > px(0.) && file_dir.right() <= file_row.right() + px(1.),
        "expanded dir stays visible inside row: {file_dir:?} vs {file_row:?}"
    );
    cx.click(("chat.files", changes_i));

    // Back::Planned moves confirm buttons into plan below the summary row.
    cx.click(("chat.back", changes_i));
    wait_until(cx, |cx| cx.find(("chat.back.plan", changes_i)).is_some());
    let plan = cx.find(("chat.back.plan", changes_i)).unwrap().bounds();
    let cancel = cx.find(("chat.back.cancel", changes_i)).unwrap().bounds();
    let confirm = cx.find(("chat.back.confirm", changes_i)).unwrap().bounds();
    assert!(
        cancel.top() >= plan.top() - px(1.) && confirm.bottom() <= plan.bottom() + px(1.),
        "restore confirm buttons live inside plan below summary: {cancel:?}, {confirm:?} vs {plan:?}"
    );
    assert!(
        confirm.right() <= panel.right() + px(1.),
        "restore confirm button fits narrow pane: {confirm:?} vs {panel:?}"
    );
    cx.click(("chat.back.cancel", changes_i));
    wait_until(cx, |cx| cx.find(("chat.back.plan", changes_i)).is_none());

    // While busy, Restore… and Docs ask buttons disable rather than unmounting.
    let docs_idle = cx.find(("chat.item", docs_i)).unwrap().bounds();
    let back_idle = cx.find(("chat.back", changes_i)).unwrap().bounds();
    say(cx, HANG);
    working(cx);
    let back_busy = cx
        .find(("chat.back", changes_i))
        .expect("Restore stays mounted");
    assert_eq!(back_busy.disabled(), Some(true));
    assert_eq!(back_busy.bounds().size.height, back_idle.size.height);
    let docs_ask = cx
        .find(("chat.docs.ask", docs_i))
        .expect("Docs ask stays mounted");
    assert_eq!(docs_ask.disabled(), Some(true));
    let docs_busy = cx.find(("chat.item", docs_i)).unwrap().bounds();
    assert_eq!(
        docs_busy.size.height, docs_idle.size.height,
        "Docs row keeps height when busy"
    );
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn queue_editor_removed_toast_and_workers_drawer_stay_stable_in_narrow_pane(
    cx: &mut TestAppContext,
) {
    use ui::theme;

    let cx = &mut open_seeded(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
    });
    cx.simulate_resize(size(px(420.), px(820.)));

    say(cx, "hi");
    wait_for_item(cx, "said hi");
    idle(cx);

    say(cx, HANG);
    working(cx);
    say(cx, "steer");
    wait_until(cx, |cx| cx.find("chat.queue.steering").is_some());
    let files: Vec<_> = (0..6)
        .map(|n| {
            let p = cx.sb.path(&format!(
                "very_long_attached_file_name_for_queue_editor_clamping_{n}.txt"
            ));
            std::fs::write(&p, "x").unwrap();
            p
        })
        .collect();
    let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    cx.input("queued with files");
    paste_files(cx, &refs);
    // Enter is refused while any file is still being read.
    wait_until(cx, |cx| {
        (0..6).all(|n| {
            label(
                cx,
                gpui_kit::SharedString::from(format!("chat.attached.{n}")),
            )
            .is_some_and(|l| !l.contains("reading"))
        })
    });
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());
    cx.click("chat.queue.0");
    wait_until(cx, |cx| cx.find("chat.queue.editor.files").is_some());
    let editor = cx.find("chat.queue.editor").unwrap().bounds();
    let files_box = cx.find("chat.queue.editor.files").unwrap().bounds();
    assert!(
        files_box.right() <= editor.right() + px(1.),
        "queue editor files fit inside editor: {files_box:?} vs {editor:?}"
    );
    assert!(
        files_box.size.height <= theme::text::small() * 4.,
        "queue editor files clamp to 2 lines: {files_box:?}"
    );
    cx.click("chat.queue.cancel");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());

    cx.click("chat.queue.0.remove");
    wait_until(cx, |cx| cx.find("chat.queue.removed").is_some());
    let items_with_toast = cx.find("chat.items").unwrap().bounds();
    let toast = cx.find("chat.queue.removed").unwrap().bounds();
    assert!(
        toast.left() >= items_with_toast.left() - px(1.)
            && toast.right() <= items_with_toast.right() + px(1.)
            && toast.bottom() <= items_with_toast.bottom() + px(1.),
        "removed-undo toast floats inside transcript: {toast:?} vs {items_with_toast:?}"
    );
    cx.executor().advance_clock(Duration::from_secs(11));
    wait_until(cx, |cx| cx.find("chat.queue.removed").is_none());
    let items_after_expiry = cx.find("chat.items").unwrap().bounds();
    assert_eq!(
        items_after_expiry.size.height, items_with_toast.size.height,
        "transcript height stays steady when removed-undo toast expires"
    );
    cx.click("chat.stop");
    idle(cx);
    assert!(
        cx.find("chat.workers").is_none(),
        "Workers drawer is removed; workers live on the session room board"
    );
}

#[gpui_kit::test]
fn multi_repo_session_chat_attachments_mentions_and_relative_links_cover_sibling_repos(
    cx: &mut TestAppContext,
) {
    use detached_core::sessions;

    let mut session_id = String::new();
    let mut api_wt = PathBuf::new();
    let mut web_wt = PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let api = repo(sb, "api");
        let web = repo(sb, "web");
        let a_tree = sb.root().join("api-wt");
        let w_tree = sb.root().join("web-wt");
        sb.git(
            &api,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &a_tree.display().to_string(),
            ],
        );
        sb.git(
            &web,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &w_tree.display().to_string(),
            ],
        );
        api_wt = detached_core::os::canonical(&a_tree).unwrap();
        web_wt = detached_core::os::canonical(&w_tree).unwrap();
        std::fs::write(api_wt.join("shared.txt"), "api shared\n").unwrap();
        std::fs::write(web_wt.join("web-only.txt"), "hello from web\nline two\n").unwrap();
        std::fs::write(web_wt.join("shared.txt"), "web shared\n").unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session_id = sessions::adopt(&sb.state, &ws, "Multi", &[api_wt.display().to_string()])
            .unwrap()
            .id;
    });
    let web_str = web_wt.display().to_string();
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    wait_until(app, |cx| cx.find("chat.composer").is_some());

    // Add `web` to the session while the chat is already open before turn 1.
    let add = app.update(|_, cx| {
        kernel::workspace::Workspace::get(cx).scope().edit_session(
            cx,
            kernel::calls::EditSession::AddExisting {
                id: session_id.clone(),
                path: web_str.clone(),
            },
        )
    });
    app.foreground_executor().block_test(add).unwrap();
    wait_until(app, |cx| {
        cx.workspace(|w, _| w.session_repos().iter().any(|r| r.path == web_str))
    });

    // Item 8: attaching a sibling `web` file before turn 1 is not marked outside the repo.
    let web_file = web_wt.join("web-only.txt");
    paste_files(app, &[&web_file]);
    wait_until(app, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| !l.contains("reading") && l.contains("web-only.txt"))
    });
    let tip = description(app, "chat.attached.0").expect("attachment tooltip");
    assert!(
        tip.contains("Sent with its contents") && !tip.contains("outside the repo"),
        "sibling repo attachment must not be marked outside: {tip:?}"
    );
    app.click("chat.attached.0.remove");
    wait_until(app, |cx| cx.find("chat.attached.0").is_none());

    // Item 9: `@` mentions query live session repos and prefix with `<repo-name>/`.
    app.click("chat.input");
    app.input("@web-only");
    wait_until(app, |cx| {
        label(cx, ("chat.suggest", 0usize)).as_deref() == Some("web/web-only.txt")
    });
    app.press("tab");
    assert_eq!(composer(app).value(), Some("@web/web-only.txt "));

    // Clear input and send turns whose answers link relatively to `web` files (Item 10).
    for _ in 0..25 {
        app.press("backspace");
    }
    say(app, "say [Bare web](web-only.txt#L2)");
    idle(app);

    click_agent_link(app, "Bare web");
    wait_until(app, |cx| cx.find("doc.file.web-only.txt").is_some());
    assert!(app.workspace(|w, _| matches!(
        w.shown(),
        Some(Doc::File(loc)) if loc.repo == web_str && loc.path == "web-only.txt" && loc.line == Some(2)
    )));

    // Switch back to the chat and click a `<repo-name>/<path>` link to disambiguate `shared.txt`.
    app.click("doc.chat");
    app.click("chat.input");
    say(app, "say [Prefixed web](web/shared.txt)");
    idle(app);
    let link_bounds = |cx: &mut VisualTestContext, text: &str| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .find(|t| t.visible() && t.text() == text)
                .map(|t| t.bounds())
        })
    };
    wait_until(app, |cx| link_bounds(cx, "Prefixed web").is_some());
    let b = link_bounds(app, "Prefixed web").unwrap();
    app.update(|w, cx| {
        let origin = w.find("chat.items").bounds().origin;
        let at = point(b.left() + px(3.), b.center().y) - origin;
        w.click_at("chat.items", at, cx);
    });
    wait_until(app, |cx| cx.find("doc.file.shared.txt").is_some());
    assert!(app.workspace(|w, _| matches!(
        w.shown(),
        Some(Doc::File(loc)) if loc.repo == web_str && loc.path == "shared.txt"
    )));
}

#[gpui_kit::test]
fn single_repo_chat_and_removed_session_repo_mark_sibling_attachments_outside(
    cx: &mut TestAppContext,
) {
    use detached_core::sessions;

    let mut api_dir = PathBuf::new();
    let mut web_dir = PathBuf::new();
    let mut session_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        api_dir = repo(sb, "api");
        web_dir = repo(sb, "web");
        std::fs::write(web_dir.join("sibling.txt"), "from web\n").unwrap();
        let a_tree = sb.root().join("api-wt");
        let w_tree = sb.root().join("web-wt");
        sb.git(
            &api_dir,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &a_tree.display().to_string(),
            ],
        );
        sb.git(
            &web_dir,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &w_tree.display().to_string(),
            ],
        );
        std::fs::write(w_tree.join("drop-me.txt"), "from web wt\n").unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "DropTest",
            &[a_tree.display().to_string(), w_tree.display().to_string()],
        )
        .unwrap()
        .id;
    });
    let api_str = api_dir.display().to_string();
    let web_file = web_dir.join("sibling.txt");
    let is_outside = |app: &mut VisualTestContext| {
        description(app, "chat.attached.0").is_some_and(|t| t.contains("outside the repo"))
    };

    // Single-repo chat on `api`: attaching a `web` file is marked outside before and after turn 1.
    app.workspace(|w, cx| w.set_current(Some(api_str.clone()), cx));
    settle(app);
    app.update(|_, cx| detached_app::chat::show(api_str.clone(), cx));
    wait_until(app, |cx| cx.find("chat.composer").is_some());
    paste_files(app, &[&web_file]);
    wait_until(app, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| !l.contains("reading") && l.contains("sibling.txt"))
    });
    assert!(
        is_outside(app),
        "single-repo chat must mark sibling repo attachment outside before turn 1"
    );
    app.click("chat.attached.0.remove");
    wait_until(app, |cx| cx.find("chat.attached.0").is_none());

    app.click("chat.input");
    say(app, "say hi");
    idle(app);
    paste_files(app, &[&web_file]);
    wait_until(app, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| !l.contains("reading") && l.contains("sibling.txt"))
    });
    assert!(
        is_outside(app),
        "single-repo chat must mark sibling repo attachment outside after turn 1"
    );

    // Named session chat before turn 1: dropping `web` stops stale `checkouts` from matching it.
    app.click(SharedString::from(format!("rail.session.{session_id}")));
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    wait_until(app, |cx| cx.find("chat.composer").is_some());
    let web_wt = app.workspace(|w, _| {
        w.session_repos()
            .iter()
            .find(|r| r.name == "web")
            .unwrap()
            .path
            .clone()
    });
    let web_repo = web_dir.display().to_string();
    let drop_job = app.update(|_, cx| {
        kernel::workspace::Workspace::get(cx).scope().edit_session(
            cx,
            kernel::calls::EditSession::Drop {
                id: session_id.clone(),
                repo: web_repo.clone(),
            },
        )
    });
    app.foreground_executor().block_test(drop_job).unwrap();
    wait_until(app, |cx| {
        cx.workspace(|w, _| w.session_repos().iter().all(|r| r.path != web_wt))
    });
    let dropped_file = PathBuf::from(&web_wt).join("drop-me.txt");
    paste_files(app, &[&dropped_file]);
    wait_until(app, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| !l.contains("reading") && l.contains("drop-me.txt"))
    });
    assert!(
        is_outside(app),
        "dropped session repo file must be marked outside even before turn 1"
    );
}

#[gpui_kit::test]
fn approval_with_200_line_command_question_card_and_composer_stay_reachable_at_720x480_with_large_text(
    cx: &mut TestAppContext,
) {
    let many_hooks: Vec<_> = (0..18)
        .map(|n| json!({"type": "command", "command": format!("echo hook-number-{n}")}))
        .collect();
    let settings_json = json!({"hooks": {"Stop": [{"hooks": many_hooks}]}}).to_string();
    let cx = &mut open_seeded(cx, |sb| {
        let solo = sb.solo();
        write(&solo, [(".claude/settings.json", settings_json.as_str())]);
        sb.git(&solo, &["add", "."]);
        sb.git(&solo, &["commit", "-qm", "hooks"]);
    });
    compact_large_text(cx);

    // Trust card + many pasted chips in both empty and non-empty chats keep Trust and Send reachable.
    wait_until(cx, |cx| cx.find("chat.trust.accept").is_some());
    focus_composer_field(cx);
    for n in 0..8 {
        paste(cx, &format!("paste block {n}\n{}", rows(22)));
    }
    wait_until(cx, |cx| cx.find("chat.paste.7").is_some());
    assert_reachable(cx, "chat.trust.later");
    assert_reachable(cx, "chat.trust.accept");
    assert_reachable(cx, "chat.send");

    for _ in 0..8 {
        cx.click("chat.paste.0.remove");
    }
    say(cx, "pong");
    idle(cx);
    wait_until(cx, |cx| cx.find("chat.trust.accept").is_some());
    focus_composer_field(cx);
    for n in 0..8 {
        paste(cx, &format!("paste non-empty {n}\n{}", rows(22)));
    }
    wait_until(cx, |cx| cx.find("chat.paste.7").is_some());
    assert_reachable(cx, "chat.trust.later");
    assert_reachable(cx, "chat.trust.accept");
    assert_reachable(cx, "chat.send");

    for _ in 0..8 {
        cx.click("chat.paste.0.remove");
    }
    cx.click("chat.trust.accept");
    wait_until(cx, |cx| cx.find("chat.trust").is_none());

    // Approval card with a 200-line command keeps header and buttons inside chat.items.
    let cmd: String = (1..=200)
        .map(|n| format!("echo command-line-{n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let input = json!({"command": cmd});
    send_script(cx, &format!("ask Bash {input}"));
    wait_for_item(cx, "waiting");
    let i = index_of(cx, "waiting");
    assert_reachable(cx, ("chat.item", i));
    assert_reachable(cx, ("chat.ask.title", i));
    assert_reachable(cx, ("chat.deny", i));
    assert_reachable(cx, ("chat.allow", i));
    cx.click(("chat.deny", i));
    idle(cx);

    // Tall multi-option question card keeps header and Skip/Next inside chat.items.
    say(cx, "question two");
    let q = index_of(cx, "Questions:");
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            if let Some(Item::Ask { questions, .. }) = s
                .items
                .iter_mut()
                .rev()
                .find(|it| matches!(it, Item::Ask { .. }))
            {
                questions[0].options = (0..16)
                    .map(|n| detached_core::backend::Choice {
                        label: format!("Long option label number {n}"),
                        description: format!("Detailed description for option {n}"),
                    })
                    .collect();
            }
            cx.notify();
        });
    });
    settle(cx);
    assert_reachable(cx, ("chat.item", q));
    assert_reachable(cx, ("chat.ask.title", q));
    assert_reachable(cx, ("chat.deny", q));
    assert_reachable(cx, ("chat.next", q));
    cx.click(("chat.deny", q));
    idle(cx);
}

fn right_click_agent_link(cx: &mut VisualTestContext, label: &str) {
    let link = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .find(|t| t.visible() && t.text() == label)
                .map(|t| t.bounds())
        })
    };
    wait_until(cx, |cx| link(cx).is_some());
    let b = link(cx).unwrap();
    let pos = point(b.left() + px(3.), b.center().y);
    cx.simulate_mouse_down(
        pos,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
    cx.simulate_mouse_up(
        pos,
        gpui_kit::MouseButton::Right,
        gpui_kit::Modifiers::default(),
    );
}

#[gpui_kit::test]
fn reveal_in_chat_covers_tool_rows_file_links_attachments_and_chord(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};

    let cx = &mut open(cx);
    let recorded: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let rec = recorded.clone();
    cx.update(|_, cx| {
        detached_app::files::set_reveal_runner(
            move |path| {
                rec.lock().unwrap().push(path.to_path_buf());
                Ok(())
            },
            cx,
        );
    });
    #[track_caller]
    fn take(cx: &mut VisualTestContext, recorded: &Mutex<Vec<PathBuf>>) -> PathBuf {
        wait_until(cx, |_| !recorded.lock().unwrap().is_empty());
        recorded.lock().unwrap().remove(0)
    }
    let solo = cx.sb.solo();
    let readme = solo.join("README.md");
    let outside = cx.sb.path("outside.txt");
    std::fs::write(&outside, "external\n").unwrap();

    // Agent replies with a repo file link and an external path link.
    say(cx, "say [Open readme](README.md#L1)");
    idle(cx);
    // Markdown reads a backslash before punctuation as an escape, so the link spells it with slashes.
    let link = outside.display().to_string().replace('\\', "/");
    say(cx, &format!("say [Open outside]({link})"));
    idle(cx);

    // Add a Read tool row for README.md to the session.
    let solo_str = solo.display().to_string();
    cx.update(|_, cx| {
        let session = chat::find(&solo_str, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "read-readme".into(),
                kind: Some("Read".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                input: Some(json!({"file_path": "README.md"})),
                ..Tool::default()
            }));
            cx.notify();
        });
    });
    wait_for_item(cx, "Read README.md");
    let tool_idx = index_of(cx, "Read README.md");

    // Tool row: right click.
    cx.update(|w, cx| w.right_click(("chat.item", tool_idx), cx));
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx, &recorded), readme);

    // Tool row: focus via click, Shift+F10, and Mod+Shift+R.
    cx.click(("chat.item", tool_idx));
    cx.press("shift-f10");
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx, &recorded), readme);

    cx.press("secondary-shift-r");
    assert_eq!(take(cx, &recorded), readme);

    // File links in agent message: repo link and external link.
    right_click_agent_link(cx, "Open readme");
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx, &recorded), readme);

    right_click_agent_link(cx, "Open outside");
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(
        take(cx, &recorded).canonicalize().unwrap(),
        outside.canonicalize().unwrap()
    );

    // Attachment chip in the composer, then in the sent message.
    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("notes.txt");
    std::fs::write(&note, "attached").unwrap();
    focus_composer_field(cx);
    paste_files(cx, &[&note]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| l.contains("notes.txt") && !l.contains("reading"))
    });
    cx.update(|w, cx| w.right_click("chat.attached.0", cx));
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx, &recorded), note);

    focus_composer_field(cx);
    say(cx, "parts");
    wait_for_item(cx, "Attached: File 1 · notes.txt");
    idle(cx);
    let saved = cx.update(|_, cx| {
        kernel::session::all(cx)
            .find_map(|s| {
                s.read(cx).items.iter().find_map(|i| match i {
                    Item::Attached(c) => c[0].saved.clone(),
                    _ => None,
                })
            })
            .unwrap()
    });
    cx.update(|w, cx| w.right_click("chat.attachment.File 1 · notes.txt", cx));
    assert!(cx.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert_eq!(take(cx, &recorded), saved);
}

#[gpui_kit::test]
fn reveal_is_absent_in_a_remote_chat(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};

    use kernel::chat as model;
    use kernel::remote::{LinkState, Remote};
    use kernel::workspace::Workspace;

    let host = cx.new_app();
    let sb = Sandbox::new();
    let path = repo(&sb, "api")
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    sb.state.add_folder(None, path.clone()).unwrap();
    claude(&sb, &detached_core::testutil::claude::fake());
    let ws = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let app = &mut open_app(cx);
    let recorded: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let rec = recorded.clone();
    app.update(|_, cx| {
        detached_app::files::set_reveal_runner(
            move |path| {
                rec.lock().unwrap().push(path.to_path_buf());
                Ok(())
            },
            cx,
        );
    });
    let remote = host
        .read(|server| app.update(|_, cx| Remote::loopback("Home".into(), ws.clone(), server, cx)));
    wait_until(app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let chat = host.update(|cx| {
        let chat = model::local(
            ws,
            detached_core::sessions::MAIN.into(),
            path.clone(),
            0,
            vec![],
            cx,
        );
        chat.update(cx, |c, cx| {
            assert!(c.send("say [Open host readme](README.md#L1)", cx));
        });
        chat
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    wait_until(app, |app| {
        app.update(|_, cx| {
            model::find(&scope, detached_core::sessions::MAIN, &path, 0, cx)
                .is_some_and(|chat| chat.read(cx).state(cx) == model::State::Done)
        })
    });
    host.update(|cx| {
        let run = chat.read(cx).current().unwrap().clone();
        run.update(cx, |s, cx| {
            s.items.push(Item::Tool(Tool {
                id: "host-read".into(),
                kind: Some("Read".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                input: Some(json!({"file_path": "README.md"})),
                ..Tool::default()
            }));
            s.items
                .push(Item::Attached(vec![detached_core::backend::Chip {
                    name: "File 1 · host.txt".into(),
                    kind: detached_core::backend::ChipKind::Text,
                    saved: Some(PathBuf::from(&path).join("README.md")),
                }]));
            cx.notify();
        });
    });
    app.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.show_in_scope(
                scope.clone(),
                detached_core::sessions::MAIN.into(),
                Doc::Chat {
                    repo: path.clone(),
                    n: 0,
                },
                false,
                cx,
            )
        })
    });
    wait_for_item(app, "Read README.md");
    let tool_idx = index_of(app, "Read README.md");

    // Tool row menu opens with Copy Path, without Reveal.
    app.update(|w, cx| w.right_click(("chat.item", tool_idx), cx));
    assert!(!app.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert!(app.update(|w, cx| menu::pick("Copy Path", w, cx)));

    // File link menu opens with Open, without Reveal.
    right_click_agent_link(app, "Open host readme");
    assert!(!app.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert!(app.update(|w, cx| menu::pick("Open", w, cx)));

    // Sent attachment menu opens with Copy Path, without Reveal.
    app.update(|w, cx| w.right_click("chat.attachment.File 1 · host.txt", cx));
    assert!(!app.update(|w, cx| menu::pick(detached_app::files::REVEAL_LABEL, w, cx)));
    assert!(app.update(|w, cx| menu::pick("Copy Path", w, cx)));

    // Chord does nothing on a remote chat.
    app.click(("chat.item", tool_idx));
    app.press("secondary-shift-r");
    settle(app);
    assert!(recorded.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn idle_chat_omits_footer_gap_and_floats_working_inside_transcript(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    send_script(cx, &format!("say {}last", "line\n".repeat(60)));
    wait_for_item(cx, "last");
    idle(cx);

    // No always-on workers header above chat.items and no empty footer stack above composer.
    let chat_bounds = cx.find("chat").unwrap().bounds();
    let items_bounds = cx.find("chat.items").unwrap().bounds();
    let composer_bounds = cx.find("chat.composer").unwrap().bounds();
    let input_bounds = cx.find("chat.input").unwrap().bounds();
    assert!(
        (items_bounds.top() - chat_bounds.top()).abs() <= px(1.),
        "transcript starts at top of chat panel without workers header: {items_bounds:?} vs {chat_bounds:?}"
    );
    assert!(cx.find("chat.working").is_none());
    assert!(
        cx.find("chat.composer.stack").is_none(),
        "idle chat omits empty footer stack"
    );
    assert!(
        input_bounds.top() - items_bounds.bottom() <= ui::theme::chat::PAD + px(1.),
        "no idle footer gap above composer: {items_bounds:?} vs {input_bounds:?}"
    );

    say(cx, HANG);
    working(cx);
    let last_idx = items(cx).len() - 1;
    let last_bounds = cx.find(("chat.item", last_idx)).unwrap().bounds();
    let working_bounds = cx.find("chat.working").unwrap().bounds();
    let items_busy = cx.find("chat.items").unwrap().bounds();
    let composer_busy = cx.find("chat.composer").unwrap().bounds();
    assert_eq!(items_busy.bottom(), items_bounds.bottom());
    assert_eq!(composer_busy.top(), composer_bounds.top());
    assert!(
        working_bounds.top() >= items_busy.top() && working_bounds.bottom() <= items_busy.bottom(),
        "working overlay floats inside chat.items: {working_bounds:?} vs {items_busy:?}"
    );
    assert!(
        last_bounds.bottom() <= working_bounds.top(),
        "last transcript row clears floating working pill: {last_bounds:?} vs {working_bounds:?}"
    );

    // Removed-queue toast stacks below chat.working without colliding.
    say(cx, "steer");
    wait_until(cx, |cx| cx.find("chat.queue.steering").is_some());
    say(cx, "queued");
    wait_until(cx, |cx| cx.find("chat.queue.0").is_some());
    cx.click("chat.queue.0.remove");
    wait_until(cx, |cx| cx.find("chat.queue.removed").is_some());
    let working_with_toast = cx.find("chat.working").unwrap().bounds();
    let toast_bounds = cx.find("chat.queue.removed").unwrap().bounds();
    assert!(
        working_with_toast.bottom() <= toast_bounds.top(),
        "working pill clears removed-queue toast: {working_with_toast:?} vs {toast_bounds:?}"
    );

    // At narrow pane width, chat.working and chat.latest stay disjoint.
    cx.simulate_resize(size(px(460.), px(900.)));
    cx.update(|w, cx| {
        w.scroll(
            "chat.items",
            ScrollDelta::Pixels(point(px(0.), px(4000.))),
            cx,
        );
    });
    wait_until(cx, |cx| cx.find("chat.latest").is_some());
    let working_narrow = cx.find("chat.working").unwrap().bounds();
    let latest_narrow = cx.find("chat.latest").unwrap().bounds();
    assert!(
        working_narrow.right() <= latest_narrow.left(),
        "working pill does not overlap latest pill on narrow pane: {working_narrow:?} vs {latest_narrow:?}"
    );

    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn composer_bar_omits_prefix_words_compacts_ctx_and_moves_details_to_tooltips(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, |sb| {
        warm(sb);
        let context = json!({
            "totalTokens": 12300,
            "maxTokens": 200000,
            "categories": [{"name": "Messages", "tokens": 12300}]
        });
        let account = json!({"apiProvider": "firstParty", "subscriptionType": "max"});
        fake(sb, json!({"account": account, "context": context}));
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    wait_until(cx, |cx| cx.find("chat.ctx").is_some());

    // Prefix words (Model, Effort, Permissions) are not rendered visibly; ctx renders compact %.
    cx.update(|w, cx| {
        w.render_frame(cx);
        let drawn = texts(w);
        for (id, prefix) in [
            ("chat.model", "Model"),
            ("chat.effort", "Effort"),
            ("chat.mode", "Permissions"),
        ] {
            let elem = gpui_kit::ElementId::from(id);
            let shown: Vec<_> = drawn
                .iter()
                .filter(|t| t.path().contains(&elem))
                .map(|t| t.text())
                .collect();
            assert!(!shown.is_empty(), "{id} renders its value");
            assert!(
                !shown.contains(&prefix),
                "{id} must not render static prefix {prefix:?}: {shown:?}"
            );
        }
        let ctx_id = gpui_kit::ElementId::from("chat.ctx");
        let ctx_texts: Vec<_> = drawn
            .iter()
            .filter(|t| t.path().contains(&ctx_id))
            .map(|t| t.text())
            .collect();
        assert_eq!(ctx_texts, ["6%"]);
    });

    // Hovering chat.ctx reveals full token counts; hovering chat.model reveals locked provider & plan.
    cx.update(|w, cx| w.hover("chat.ctx", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains("12.3k / 200.0k (6%)")),
            "chat.ctx tooltip carries full token counts"
        );
    });

    cx.update(|w, cx| w.hover("chat.model", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| {
                t.visible() && t.text().contains(CLAUDE.name) && t.text().contains("Claude Max")
            }),
            "chat.model tooltip carries locked provider and account plan"
        );
    });

    // Hovering chat.more.provider inside chat.more carries the full locked provider line.
    cx.click("chat.more");
    wait_until(cx, |cx| cx.find("chat.more.provider").is_some());
    cx.update(|w, cx| w.hover("chat.more.provider", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| {
                t.visible() && t.text().contains(CLAUDE.name) && t.text().contains("Claude Max")
            }),
            "chat.more.provider tooltip carries locked provider and account plan"
        );
    });
    cx.press("escape");
}

#[gpui_kit::test]
fn workers_action_hides_in_main_moves_to_more_when_empty_and_checkout_hides_when_redundant(
    cx: &mut TestAppContext,
) {
    let mut session = String::new();
    let mut checkout = String::new();
    let cx = &mut open_seeded(cx, |sb| {
        let linked = sb.root().join("topic-worktree");
        checkout = linked.display().to_string();
        sb.git(&sb.solo(), &["worktree", "add", "-b", "topic", &checkout]);
        let workspace = &sb.state.get_settings().workspaces[0].id;
        session =
            detached_core::sessions::adopt(&sb.state, workspace, "Topic", &[checkout.clone()])
                .unwrap()
                .id;
    });
    cx.simulate_resize(size(px(1400.), px(900.)));

    // Main checkouts: no inline Workers button and no Workers item in chat.more.
    assert!(cx.find("chat.workers.open").is_none());
    cx.click("chat.more");
    assert!(menu_item(cx, "Workers").is_none());
    cx.press("escape");

    // Tab-only mission: no inline Workers button and no Workers item in chat.more.
    cx.press("secondary-n");
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.session_tab_only()) && cx.find("chat.composer").is_some()
    });
    assert!(cx.find("chat.workers.open").is_none());
    cx.click("chat.more");
    assert!(menu_item(cx, "Workers").is_none());
    cx.press("escape");

    // Named session with 0 workers: no inline Workers button, reachable via chat.more; checkout row hidden.
    cx.click(SharedString::from(format!("rail.session.{session}")));
    new_chat(cx);
    assert!(cx.find("chat.workers.open").is_none());
    assert!(cx.find("chat.checkout").is_none());
    cx.click("chat.more");
    assert!(menu_item(cx, "Workers").is_some());
    cx.press("escape");

    // In ChatOnly, checkout row reappears with full path in its tooltip.
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.chatOnly"));
    wait_until(cx, |cx| cx.find("chat.checkout").is_some());
    assert_eq!(label(cx, "chat.checkout").as_deref(), Some("Topic"));
    cx.update(|w, cx| w.hover("chat.checkout", cx));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx);
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains(&session)),
            "chat.checkout tooltip carries its full path"
        );
    });

    // Named session with a worker: inline when wide, moves to chat.more as "Workers (1)" when narrow.
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "Tidy readme"}});
    let proposal = json!({"action": "mission", "args": {
        "brief": mission_fixture(&[work]),
        "requestApproval": true
    }});
    say(cx, &format!("act {proposal}"));
    let approval = index_of(cx, "Approve mission scope");
    cx.click(("chat.allow", approval));
    wait_for_item(cx, r#""stage":"AGREED""#);
    idle(cx);
    wait_until(cx, |cx| {
        label(cx, "chat.workers.open").as_deref() == Some("Workers 1")
    });

    cx.simulate_resize(size(px(380.), px(900.)));
    wait_until(cx, |cx| cx.find("chat.workers.open").is_none());
    cx.click("chat.more");
    assert!(
        menu_item(cx, "Workers (1)").is_some(),
        "narrow named session moves Workers (1) into chat.more"
    );
    cx.press("escape");
}

#[gpui_kit::test]
fn interleaved_thoughts_and_tools_fold_into_one_group_while_live_thought_stays_out(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    say(cx, HANG);
    working(cx);
    let solo = cx.sb.solo().display().to_string();
    let mut start = 0usize;
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            start = s.items.len();
            s.items.push(Item::Thought("first plan".into()));
            s.items.push(Item::Tool(Tool {
                id: "t1".into(),
                kind: Some("Read".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            s.items.push(Item::Thought("second plan".into()));
            s.items.push(Item::Tool(Tool {
                id: "t2".into(),
                kind: Some("Edit".into()),
                title: Some("README.md".into()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            s.items.push(Item::Thought("live thinking".into()));
            cx.notify();
        });
    });

    // Completed thoughts and tools fold into one group; live thought stays out.
    let group = ("chat.group", start);
    assert_eq!(
        label(cx, group).as_deref(),
        Some("2 actions · Read, Edit · 2 thoughts")
    );
    assert!(cx.find(("chat.thought", start)).is_none(), "folded");
    assert!(cx.find(("chat.item", start + 1)).is_none(), "folded");
    let live = start + 4;
    assert_eq!(
        label(cx, ("chat.thought", live)).as_deref(),
        Some("Thinking")
    );
    assert_eq!(
        label(cx, ("chat.thought.body", live)).as_deref(),
        Some("live thinking")
    );

    // Once the turn stops, the trailing thought folds into the same group; clicking expands all.
    cx.click("chat.stop");
    idle(cx);
    assert_eq!(
        label(cx, group).as_deref(),
        Some("2 actions · Read, Edit · 3 thoughts")
    );
    assert!(cx.find(("chat.thought", live)).is_none());
    cx.click(group);
    assert_eq!(
        label(cx, ("chat.thought", start)).as_deref(),
        Some("Thought")
    );
    assert_eq!(
        label(cx, ("chat.thought", live)).as_deref(),
        Some("Thought")
    );
    cx.click(("chat.thought", start));
    assert_eq!(
        label(cx, ("chat.thought.body", start)).as_deref(),
        Some("first plan")
    );
}

#[gpui_kit::test]
fn turn_end_footer_is_compact_shows_model_on_change_and_keeps_full_tooltip(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let end1 = index_of(cx, "Done in");
    let shown1 = label(cx, ("chat.end.label", end1)).unwrap();
    let tip1 = description(cx, ("chat.end.label", end1)).unwrap();
    assert!(
        !shown1.contains("sonnet") && !shown1.contains("Done in") && !shown1.contains("tokens"),
        "compact footer drops unchanged model and prose: {shown1:?}"
    );
    assert!(
        tip1.contains("sonnet") && tip1.contains("Done in ") && tip1.contains("110 tokens"),
        "tooltip keeps full metadata: {tip1:?}"
    );
    assert!(
        shown1.contains("110"),
        "compact footer keeps token count: {shown1:?}"
    );
    let h1 = cx.find(("chat.item", end1)).unwrap().bounds().size.height;
    assert!(
        (h1 - ui::theme::chat::status()).abs() <= px(1.),
        "compact turn end uses status height: {h1:?}"
    );

    say(cx, "again");
    wait_for_item(cx, "said again");
    idle(cx);
    let end2 = items(cx)
        .iter()
        .rposition(|i| i.contains("Done in"))
        .unwrap();
    let shown2 = label(cx, ("chat.end.label", end2)).unwrap();
    assert!(
        !shown2.contains("sonnet"),
        "unchanged turn omits repeated model: {shown2:?}"
    );

    // Switching model shows the new model on the turn where it changed, then hides it on the next.
    pick(cx, "chat.model", "opus");
    wait_until(cx, |cx| {
        description(cx, "chat.model").as_deref() == Some("opus")
    });
    say(cx, "switched");
    wait_for_item(cx, "said switched");
    idle(cx);
    let end3 = items(cx)
        .iter()
        .rposition(|i| i.contains("Done in"))
        .unwrap();
    let shown3 = label(cx, ("chat.end.label", end3)).unwrap();
    assert!(
        shown3.starts_with("opus · "),
        "model change appears inline: {shown3:?}"
    );

    say(cx, "steady");
    wait_for_item(cx, "said steady");
    idle(cx);
    let end4 = items(cx)
        .iter()
        .rposition(|i| i.contains("Done in"))
        .unwrap();
    let shown4 = label(cx, ("chat.end.label", end4)).unwrap();
    assert!(
        !shown4.contains("opus"),
        "steady turn omits model again: {shown4:?}"
    );

    // Stopped turns show a concise Stopped prefix; tooltip keeps full wording.
    say(cx, HANG);
    working(cx);
    cx.click("chat.stop");
    idle(cx);
    let stopped = index_of(cx, "Stopped after");
    let shown_stop = label(cx, ("chat.end.label", stopped)).unwrap();
    let tip_stop = description(cx, ("chat.end.label", stopped)).unwrap();
    assert!(
        shown_stop.starts_with("Stopped · "),
        "stopped turn shows concise Stopped prefix: {shown_stop:?}"
    );
    assert!(
        tip_stop.contains("Stopped after "),
        "tooltip keeps full stopped wording: {tip_stop:?}"
    );
}

#[gpui_kit::test]
fn transcript_uses_tighter_gaps_and_narrow_inset_below_conversation_width(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    say(cx, "alpha");
    wait_for_item(cx, "said alpha");
    idle(cx);
    say(cx, "beta");
    wait_for_item(cx, "said beta");
    idle(cx);

    let user1 = cx.find(("chat.item", 0usize)).unwrap().bounds();
    let text1 = cx.find(("chat.item", 1usize)).unwrap().bounds();
    let end1 = cx.find(("chat.item", 2usize)).unwrap().bounds();
    let user2 = cx.find(("chat.item", 3usize)).unwrap().bounds();
    assert!(
        (text1.top() - user1.bottom() - ui::space::MD).abs() <= px(1.),
        "distinct item gap uses space::MD: {} vs {}",
        text1.top() - user1.bottom(),
        ui::space::MD
    );
    assert!(
        (end1.top() - text1.bottom() - ui::space::XS).abs() <= px(1.),
        "turn end gap uses space::XS: {} vs {}",
        end1.top() - text1.bottom(),
        ui::space::XS
    );
    assert!(
        (user2.top() - end1.bottom() - ui::space::LG).abs() <= px(1.),
        "user message gap uses space::LG: {} vs {}",
        user2.top() - end1.bottom(),
        ui::space::LG
    );

    // Below CONVERSATION width, horizontal inset drops from INSET (20px) to space::LG (12px).
    cx.simulate_resize(size(px(700.), px(800.)));
    wait_until(cx, |cx| {
        let (Some(panel), Some(composer)) = (cx.find("chat"), cx.find("chat.composer")) else {
            return false;
        };
        let (panel, composer) = (panel.bounds(), composer.bounds());
        panel.size.width < ui::theme::chat::CONVERSATION
            && (composer.left() - panel.left() - ui::space::LG).abs() <= px(1.)
    });
    let panel = cx.find("chat").unwrap().bounds();
    let row = cx.find(("chat.item", 1usize)).unwrap().bounds();
    assert!(
        (row.left() - panel.left() - ui::space::LG).abs() <= px(1.),
        "narrow transcript row uses space::LG inset: {} vs {}",
        row.left() - panel.left(),
        ui::space::LG
    );
}

#[gpui_kit::test]
fn tool_group_children_trim_indent_and_reveal_open_on_hover(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "hello");
    wait_for_item(cx, "said hello");
    idle(cx);
    let solo = cx.sb.solo().display().to_string();
    let mut start = 0usize;
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            start = s.items.len();
            s.items.push(Item::Tool(Tool {
                id: "g-read".into(),
                kind: Some("Read".into()),
                title: Some(format!("{solo}/README.md")),
                input: Some(json!({"file_path": format!("{solo}/README.md")})),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            s.items.push(Item::Tool(Tool {
                id: "g-run".into(),
                kind: Some("Bash".into()),
                title: Some("echo ok".into()),
                status: Some("completed".into()),
                ..Tool::default()
            }));
            cx.notify();
        });
    });

    let group = ("chat.group", start);
    cx.click(group);
    let header = cx.find(group).unwrap().bounds();
    let child = cx.find(("chat.item", start)).unwrap().bounds();
    let indent = child.left() - header.left();
    let want = ui::space::MD + ui::space::SM + px(1.);
    assert!(
        (indent - want).abs() <= px(1.5),
        "group child indent trimmed to ml(MD)+pl(SM)+border: {indent:?} vs {want:?}"
    );
    let name = cx.find(("chat.tool.name", start)).unwrap().bounds();
    let name_inset = name.left() - child.left();
    let want_name_inset = ui::theme::control::SMALL_ICON + ui::space::SM;
    assert!(
        (name_inset - want_name_inset).abs() <= px(1.5),
        "grouped child omits px(MD) so tool name follows icon+SM gap: {name_inset:?} vs {want_name_inset:?}"
    );
    assert!(
        !cx.find(("chat.tool.open", start)).unwrap().visible(),
        "Open button hidden at rest"
    );
    cx.update(|w, cx| w.hover(("chat.item", start), cx));
    assert!(
        cx.find(("chat.tool.open", start)).unwrap().visible(),
        "Open button reveals on row hover"
    );
}

#[gpui_kit::test]
fn changes_rows_align_to_status_height_and_queue_chips_wrap_horizontally(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, EDIT);
    let i = index_of(cx, "2 files changed");
    idle(cx);

    let files_h = cx.find(("chat.files", i)).unwrap().bounds().size.height;
    let back_h = cx.find(("chat.back", i)).unwrap().bounds().size.height;
    assert!(
        (files_h - ui::theme::chat::status()).abs() <= px(1.) && (files_h - back_h).abs() <= px(1.),
        "chat.files aligns to status height beside chat.back: {files_h:?} vs {back_h:?}"
    );
    cx.click(("chat.files", i));
    let f0 = cx
        .find(SharedString::from(format!("chat.file.{i}.0")))
        .unwrap()
        .bounds();
    let f1 = cx
        .find(SharedString::from(format!("chat.file.{i}.1")))
        .unwrap()
        .bounds();
    assert!(
        (f1.top() - f0.bottom() - ui::space::XXS).abs() <= px(1.),
        "expanded changed files use space::XXS gap: {}",
        f1.top() - f0.bottom()
    );

    queued_two(cx);
    let q0 = cx.find("chat.queue.0").unwrap().bounds();
    let q1 = cx.find("chat.queue.1").unwrap().bounds();
    assert!(
        (q0.top() - q1.top()).abs() <= px(1.) && q1.left() >= q0.right(),
        "short queue chips wrap onto the same row: {q0:?} vs {q1:?}"
    );
    cx.click("chat.queue.1");
    wait_until(cx, |cx| cx.find("chat.queue.editor").is_some());
    assert_eq!(
        label(cx, "chat.queue.editor").as_deref(),
        Some("Edit queued message")
    );
    let has_heading = cx.update(|w, cx| {
        w.render_frame(cx);
        texts(w).iter().any(|t| {
            t.path().contains(&"chat.queue.editor".into()) && t.text() == "Edit queued message"
        })
    });
    assert!(
        !has_heading,
        "redundant Edit queued message heading is removed from queue editor"
    );
    cx.click("chat.stop");
    idle(cx);
}

#[gpui_kit::test]
fn resolved_asks_fold_to_one_line_with_tooltip_and_expand_on_click(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, ASK);
    let i = index_of(cx, "Allow Run: rm -rf build waiting");
    cx.click(("chat.allow", i));
    wait_until(cx, |cx| items(cx)[i].ends_with("allowed"));
    idle(cx);

    let row = cx.find(("chat.item", i)).unwrap().bounds();
    assert!(
        row.size.height <= ui::theme::chat::status() + px(1.),
        "answered tool ask folds to one line: {row:?}"
    );
    assert_eq!(
        label(cx, ("chat.ask.toggle", i)).as_deref(),
        Some("Allowed Run: rm -rf build")
    );
    assert!(
        description(cx, ("chat.ask.toggle", i))
            .is_some_and(|tip| tip.contains("solo") && tip.contains("allowed"))
    );
    assert!(cx.find(("chat.ask.input", i)).is_none());

    cx.click(("chat.ask.toggle", i));
    wait_until(cx, |cx| cx.find(("chat.ask.input", i)).is_some());
    assert!(cx.find(("chat.ask.place", i)).is_some());
    cx.click(("chat.ask.toggle", i));
    wait_until(cx, |cx| cx.find(("chat.ask.input", i)).is_none());

    say(cx, "question two");
    let q = index_of(cx, "Questions:");
    cx.click(SharedString::from(format!("chat.option.{q}.0.1")));
    cx.click(SharedString::from(format!("chat.option.{q}.1.0")));
    cx.click(("chat.allow", q));
    wait_until(cx, |cx| items(cx)[q].ends_with("answered"));
    idle(cx);

    let q_row = cx.find(("chat.item", q)).unwrap().bounds();
    assert!(
        q_row.size.height <= ui::theme::chat::status() + px(1.),
        "answered multi-question ask folds to one line: {q_row:?}"
    );
    assert_eq!(
        label(cx, ("chat.ask.toggle", q)).as_deref(),
        Some("Answered 2 questions")
    );
    assert!(
        cx.find(SharedString::from(format!("chat.option.{q}.0.1")))
            .is_none()
    );
    cx.click(("chat.ask.toggle", q));
    wait_until(cx, |cx| {
        cx.find(SharedString::from(format!("chat.option.{q}.0.1")))
            .is_some()
    });
}

#[gpui_kit::test]
fn active_ask_and_mission_cards_inline_place_and_move_metadata_to_tooltips(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo().display().to_string();
    say(cx, ASK);
    let i = index_of(cx, "Allow Run: rm -rf build waiting");
    let title_b = cx.find(("chat.ask.title", i)).unwrap().bounds();
    let place_b = cx.find(("chat.ask.place", i)).unwrap().bounds();
    assert!(
        (title_b.center().y - place_b.center().y).abs() <= px(4.),
        "place sits inline on header row: {title_b:?} vs {place_b:?}"
    );
    assert_eq!(
        description(cx, ("chat.ask.place", i)).as_deref(),
        Some(solo.as_str())
    );
    assert_eq!(
        description(cx, ("chat.ask.title", i)).as_deref(),
        Some(format!("Requested by {}", CLAUDE.name).as_str())
    );
    cx.click(("chat.deny", i));
    idle(cx);

    let brief = json!({
        "goal": "Ship the compact card",
        "limits": "Stay in scope",
        "acceptance": "Tests pass",
        "verification": "cargo test",
        "workers": [
            {"repo": "/src/app", "brief": "Tidy readme\nsecond line", "agent": {"model": "opus"}},
            {"brief": "Refactor the entire configuration loader cleanly"}
        ],
        "loops": [{"repo": "/src/api", "branch": "stage", "steps": [], "budget": 900}]
    });
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Ask {
                id: "mission-1".into(),
                tool: Tool {
                    id: "mission-1".into(),
                    kind: Some("mission".into()),
                    title: Some("Approve mission scope, version 1".into()),
                    input: Some(json!({"brief": brief})),
                    ..Tool::default()
                },
                always: None,
                questions: vec![],
                answer: Answer::Waiting,
            });
            cx.notify();
        });
    });
    let m = index_of(cx, "Approve mission scope");
    let worker_id = SharedString::from(format!("chat.ask.worker.{m}.0"));
    let single_worker_id = SharedString::from(format!("chat.ask.worker.{m}.1"));
    let loop_id = SharedString::from(format!("chat.ask.loop.{m}.0"));
    assert_eq!(
        label(cx, worker_id.clone()).as_deref(),
        Some("app — Tidy readme")
    );
    assert!(
        description(cx, worker_id).is_some_and(
            |tip| tip.contains("Tidy readme\nsecond line") && tip.contains("Agent: opus")
        ),
        "worker tooltip carries full brief and agent choice"
    );
    assert_eq!(
        description(cx, single_worker_id).as_deref(),
        Some("Refactor the entire configuration loader cleanly")
    );
    assert_eq!(
        label(cx, loop_id.clone()).as_deref(),
        Some("api · stage — 0 steps")
    );
    assert!(
        description(cx, loop_id).is_some_and(
            |tip| tip.contains("api · stage — 0 steps") && tip.contains("Budget: 900 tokens")
        ),
        "loop tooltip carries full label and token budget"
    );
    let folded = label(cx, ("chat.ask.input", m)).unwrap();
    assert!(
        !folded.contains("Limits"),
        "secondary prose stays folded: {folded}"
    );
    cx.click(("chat.ask.more", m));
    let expanded = label(cx, ("chat.ask.input", m)).unwrap();
    assert!(expanded.contains("Limits: Stay in scope"), "{expanded}");
}

#[gpui_kit::test]
fn question_card_hides_empty_header_and_hint_and_shows_inline_progress(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo().display().to_string();
    say(cx, "question");
    let i = index_of(cx, "Question:");
    cx.update(|_, cx| {
        let session = chat::find(&solo, 0, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone();
        session.update(cx, |s, cx| {
            if let Some(Item::Ask { questions, .. }) = s
                .items
                .iter_mut()
                .rev()
                .find(|it| matches!(it, Item::Ask { .. }))
            {
                questions[0].header.clear();
            }
            cx.notify();
        });
    });
    settle(cx);
    assert!(
        cx.find(SharedString::from(format!("chat.question.header.{i}.0")))
            .is_none(),
        "empty single-question header is hidden"
    );
    cx.click(("chat.deny", i));
    idle(cx);

    say(cx, "question two");
    let q = index_of(cx, "Questions:");
    let title_b = cx.find(("chat.ask.title", q)).unwrap().bounds();
    let progress_b = cx.find(("chat.ask.progress", q)).unwrap().bounds();
    assert_eq!(label(cx, ("chat.ask.progress", q)).as_deref(), Some("0/2"));
    assert!(
        (title_b.center().y - progress_b.center().y).abs() <= px(4.),
        "N/M progress sits inline in header: {title_b:?} vs {progress_b:?}"
    );
    assert!(cx.find(("chat.ask.hint", q)).is_none());
    cx.click(SharedString::from(format!("chat.option.{q}.0.0")));
    assert_eq!(label(cx, ("chat.ask.progress", q)).as_deref(), Some("1/2"));
    assert!(cx.find(("chat.ask.hint", q)).is_some());
    cx.click(("chat.deny", q));
    idle(cx);
}

#[gpui_kit::test]
fn trust_banner_stays_compact_wraps_short_items_and_moves_policy_to_tooltip_and_expand(
    cx: &mut TestAppContext,
) {
    let two_hooks = json!({"hooks": {"Stop": [{"hooks": [
        {"type": "command", "command": "echo one"},
        {"type": "command", "command": "echo two"}
    ]}]}})
    .to_string();
    let cx = &mut open_seeded(cx, |sb| {
        let solo = sb.solo();
        write(&solo, [(".claude/settings.json", two_hooks.as_str())]);
        sb.git(&solo, &["add", "."]);
        sb.git(&solo, &["commit", "-qm", "hooks"]);
    });
    cx.simulate_resize(size(px(900.), px(720.)));
    wait_until(cx, |cx| cx.find("chat.trust").is_some());

    let panel = cx.find("chat").unwrap().bounds();
    let trust = cx.find("chat.trust").unwrap().bounds();
    let trust_items = cx.find("chat.trust.items").unwrap().bounds();
    assert!(
        trust.size.height <= panel.size.height * 0.25 + px(1.),
        "trust banner capped at 25% panel height: {trust:?} vs {panel:?}"
    );
    assert!(
        trust_items.size.height <= ui::theme::chat::control() + px(1.),
        "two short trust items wrap onto one row: {trust_items:?}"
    );
    let later = cx.find("chat.trust.later").unwrap().bounds();
    let accept = cx.find("chat.trust.accept").unwrap().bounds();
    assert!(
        (later.center().y - accept.center().y).abs() <= px(2.),
        "Not now and Trust sit inline on the header row: {later:?} vs {accept:?}"
    );
    assert!(
        later.top() - trust.top() <= ui::theme::space::MD + px(1.),
        "actions sit in the header row, not a bottom footer: {later:?} vs {trust:?}"
    );
    assert!(cx.find("chat.trust.details").is_none());
    assert!(
        description(cx, "chat.trust.policy")
            .is_some_and(|tip| tip.contains("CLAUDE.md") && tip.contains("future versions")),
        "policy tooltip carries full trust explanation"
    );
    cx.click("chat.trust.policy");
    wait_until(cx, |cx| cx.find("chat.trust.details").is_some());
    assert_eq!(cx.find("chat.trust.policy").unwrap().expanded(), Some(true));
    assert!(
        label(cx, "chat.trust.details")
            .is_some_and(|d| d.contains("CLAUDE.md") && d.contains("future versions"))
    );
}

#[gpui_kit::test]
fn trust_banner_keeps_policy_visible_with_many_items(cx: &mut TestAppContext) {
    let six_hooks: Vec<_> = (1..=6)
        .map(|n| json!({"type": "command", "command": format!("echo hook-{n}")}))
        .collect();
    let settings = json!({"hooks": {"Stop": [{"hooks": six_hooks}]}}).to_string();
    let cx = &mut open_seeded(cx, |sb| {
        let solo = sb.solo();
        write(&solo, [(".claude/settings.json", settings.as_str())]);
        sb.git(&solo, &["add", "."]);
        sb.git(&solo, &["commit", "-qm", "many hooks"]);
    });
    for h in [720., 480.] {
        cx.simulate_resize(size(px(900.), px(h)));
        wait_until(cx, |cx| cx.find("chat.trust.policy").is_some());
        settle(cx);

        let panel = cx.find("chat").unwrap().bounds();
        let trust = cx.find("chat.trust").unwrap().bounds();
        let trust_items = cx.find("chat.trust.items").unwrap().bounds();
        let policy = cx.find("chat.trust.policy").unwrap().bounds();
        assert!(
            trust.size.height <= panel.size.height * 0.25 + px(1.),
            "trust banner capped at 25% of {h}px panel: {trust:?} vs {panel:?}"
        );
        assert!(
            trust_items.size.height <= ui::theme::chat::TRUST_ITEMS_MAX + px(1.),
            "trust items stay within TRUST_ITEMS_MAX at {h}px: {trust_items:?}"
        );
        assert!(
            policy.bottom() <= trust.bottom() + px(1.),
            "policy row stays visible inside trust banner at {h}px: {policy:?} vs {trust:?}"
        );
    }
    cx.click("chat.trust.policy");
    wait_until(cx, |cx| cx.find("chat.trust.details").is_some());
}
