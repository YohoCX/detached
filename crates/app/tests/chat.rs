#[path = "chat/asks.rs"]
mod asks;
#[path = "chat/attachments.rs"]
mod attachments;
#[path = "chat/composer.rs"]
mod composer;
#[path = "chat/delivery.rs"]
mod delivery;
#[path = "chat/history.rs"]
mod history;
#[path = "chat/transcript.rs"]
mod transcript;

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
    pick(app, "chat.more", "Wake on messages");
    wait_until(app, |app| {
        app.update(|_, cx| {
            kernel::inbox::Messages::in_scope(&scope, cx)
                .is_some_and(|view| view.saved.wake.contains(&conductor))
        })
    });
    app.update(|_, cx| {
        assert!(
            !kernel::inbox::Messages::get(cx)
                .saved
                .wake
                .contains(&conductor)
        )
    });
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

fn menu_labels(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0..64usize)
            .filter_map(|n| w.try_find(("menu.item", n))?.label().map(str::to_owned))
            .collect()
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

/// New chats in Manual mode, where an agent's action cards wait for an answer.
fn manual(sb: &Sandbox) {
    Preset::save(&sb.state, |p| {
        p.choices(CLAUDE.id).mode = Some("ask".into())
    })
    .unwrap();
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
    let fixture = detached_core::adapters::testutil::Fixture::new();
    fixture.publish_cli(
        1,
        &[detached_core::adapters::CliRule {
            name: CLAUDE.cli.into(),
            min_cli: Some(min.parse().unwrap()),
            blocked_cli: vec![],
        }],
    );
    detached_core::adapters::fetch(&fixture.url(), &fixture.key, &sb.state.data_dir).unwrap();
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
    let first = id(cx, 0);
    let second = id(cx, 1);
    let checked = |cx: &mut VisualTestContext, label: &str| {
        let n = menu_item(cx, label)?;
        cx.find(("menu.item", n)).map(|e| e.checked() == Some(true))
    };
    cx.click("chat.more");
    assert_eq!(checked(cx, "Wake on messages"), Some(false));
    cx.press("escape");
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
    cx.press("escape");

    cx.update(|_, cx| {
        kernel::inbox::join(cx, &second, Some("Group 1".into()));
        kernel::inbox::join(cx, &first, Some("Group 1".into()));
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            kernel::inbox::Messages::get(cx)
                .group(&first)
                .is_some_and(|g| g.members.contains(&second))
        })
    });

    let repo = solo.clone();
    cx.workspace(|w, cx| w.show(Doc::Chat { repo, n: 0 }, cx));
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

#[gpui_kit::test]
fn composer_menu_has_no_join_or_new_group_items(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "say ready");
    wait_for_item(cx, "ready");
    idle(cx);
    let conv = id(cx, 0);
    cx.update(|_, cx| {
        kernel::inbox::join(cx, "peer", Some("Group 1".into()));
        kernel::inbox::join(cx, &conv, Some("Group 2".into()));
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| kernel::inbox::Messages::get(cx).group(&conv).is_some())
    });

    cx.click("chat.more");
    let labels = menu_labels(cx);
    assert!(labels.iter().any(|l| l == "Wake on messages"), "{labels:?}");
    assert!(
        labels.iter().all(|l| !l.starts_with("Join ")
            && !l.starts_with("New group")
            && !l.starts_with("Leave ")),
        "unexpected group items in menu: {labels:?}"
    );
    cx.press("escape");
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
    wait_until_or(
        cx,
        |cx| try_composer(cx).is_some_and(|c| c.value() == Some("hello")),
        |cx| {
            format!(
                "composer={:?} items={:?}",
                try_composer(cx).and_then(|c| c.value().map(str::to_owned)),
                items(cx)
            )
        },
    );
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

#[gpui_kit::test]
fn antigravity_structured_questions_model_efforts_and_skills_forwarding(cx: &mut TestAppContext) {
    use detached_core::adapters::ANTIGRAVITY;
    use detached_core::store::{Kind as StoreKind, RepoStore};

    let cx = &mut open_seeded(cx, |sb| {
        let home = sb.path("agy-home");
        let claude_dir = sb.path("claude-config");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&claude_dir).unwrap();
        let mut env = sb.state.env.write().unwrap();
        env.vars
            .retain(|(k, _)| !matches!(k.as_str(), "HOME" | "USERPROFILE" | "CLAUDE_CONFIG_DIR"));
        env.vars.push(("HOME".into(), home.display().to_string()));
        env.vars
            .push(("USERPROFILE".into(), home.display().to_string()));
        env.vars
            .push(("CLAUDE_CONFIG_DIR".into(), claude_dir.display().to_string()));
        drop(env);

        let local = [(
            "SKILL.md".into(),
            b"---\ndescription: Check release rules\n---\nVerify release.".to_vec(),
        )]
        .into();
        RepoStore::open(&sb.state, &sb.solo())
            .unwrap()
            .write(&sb.state, StoreKind::Skills, "release-check", &local)
            .unwrap();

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

    say(cx, "params");
    wait_for_item(cx, "release-check");
    idle(cx);
    let params_item = items(cx)
        .into_iter()
        .find(|i| i.contains("release-check"))
        .unwrap();
    assert!(params_item.contains("Check release rules"), "{params_item}");
    assert!(params_item.contains("acp-skills"), "{params_item}");

    cx.click("chat.composer");
    say(cx, "elicit");
    let i = index_of(cx, "Questions:");
    let opt = |q: usize, o: usize| SharedString::from(format!("chat.option.{i}.{q}.{o}"));
    assert_eq!(label(cx, opt(0, 0)).as_deref(), Some("PostgreSQL"));
    cx.click(opt(0, 0));
    cx.click(opt(1, 0));
    cx.click(opt(1, 1));
    cx.click(("chat.allow", i));
    wait_for_item(cx, r#""a_db":"pg""#);
    idle(cx);
    let answer_item = items(cx)
        .into_iter()
        .find(|i| i.contains(r#""a_db":"pg""#))
        .unwrap();
    assert!(
        answer_item.contains(r#""b_features":["metrics","tracing"]"#),
        "{answer_item}"
    );
    assert!(
        answer_item.contains(r#""action":"accept""#),
        "{answer_item}"
    );

    pick(cx, "chat.effort", "Extra");
    wait_until(cx, |cx| {
        description(cx, "chat.effort").as_deref() == Some("Extra")
    });
    pick(cx, "chat.model", "Gemini 3.8 Flash");
    wait_until(cx, |cx| {
        description(cx, "chat.model").as_deref() == Some("Gemini 3.8 Flash")
            && description(cx, "chat.effort").as_deref() == Some("High")
    });
    cx.click("chat.effort");
    assert!(menu_item(cx, "High").is_some());
    assert!(menu_item(cx, "Extra").is_none());
    cx.press("escape");
}
