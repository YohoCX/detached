//! The first page: new work, what waits, what is ready, what is at work.

#[path = "today/branch.rs"]
mod branch;

use std::path::Path;
use std::time::Duration;

use detached_app::{chat, pages};
use detached_core::adapters::{BLOCK, CLAUDE, CODEX, Config, PROVIDERS};
use detached_core::backend::Model;
use detached_core::chat_settings::Preset;
use detached_core::sessions;
use detached_core::sessions::acceptance::{Action, Row};
use detached_core::sessions::tasks::{self, Goes};
use detached_core::testutil::claude::fake;
use detached_forge_fake::Status;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, ElementId, SharedString, TestAppContext, VisualTestContext, px, size};
use kernel::agents::Edit;
use kernel::doc::Doc;
use kernel::session::Item;
use kernel::ui_state;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;

use crate::common::mission::{Topic, topic};
use crate::common::*;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn off(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.find(id).unwrap().disabled() == Some(true)
}

fn open(cx: &mut TestAppContext, names: &[&str]) -> TestApp {
    let app = open_app_with(cx, |sb| {
        for name in names {
            repo(sb, name);
        }
        claude(sb, &fake());
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app
}

fn hour_ago() -> i64 {
    detached_core::os::now() as i64 - 3600
}

fn waits(app: &mut VisualTestContext) {
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_some())
    });
}

fn said(app: &mut VisualTestContext, repo: &str, words: &str) -> bool {
    app.update(|_, cx| {
        chat::find(repo, 0, cx).is_some_and(|chat| {
            let mut feed = chat.read(cx).feed(cx);
            feed.any(|(_, item)| matches!(item, Item::Text(t) if t.contains(words)))
        })
    })
}

#[gpui_kit::test]
fn new_work_starts_in_the_chat_with_the_picked_repositories(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api", "web", "docs"]);
    wait_until(app, |app| app.find("today.repo.web").is_some());
    assert!(off(app, "today.start"));
    app.click("today.repo.api");
    app.click("today.repo.web");
    assert_eq!(app.find("today.repo.api").unwrap().checked(), Some(true));
    let model = |app: &mut VisualTestContext, id: &'static str| {
        app.find(id).and_then(|e| e.label().map(String::from))
    };
    let picked = model(app, "today.agent");
    assert_eq!(picked.as_deref(), Some("Default model"));
    app.press("secondary-n");
    app.input("say Ready to work");
    app.press("enter");
    wait_until(app, |app| app.find("mission.chat").is_some());
    wait_until(app, |app| {
        app.workspace(|w, cx| {
            let set = w
                .view(cx)
                .sessions()
                .iter()
                .find(|s| s.id == w.view(cx).session_id());
            set.is_some_and(|s| s.members.len() == 2 && s.members.iter().all(|m| m.state.usable()))
        })
    });
    wait_until(app, |app| app.find("chat.preparing").is_none());
    wait_until(app, |app| {
        app.update(|_, cx| {
            let chats = chat::open(cx);
            chats.iter().any(|(.., c)| {
                let mut feed = c.read(cx).feed(cx);
                feed.any(|(_, item)| matches!(item, Item::Text(t) if t.contains("Ready to work")))
            })
        })
    });
    assert_eq!(model(app, "chat.agent"), picked, "both say it one way");
    app.press("secondary-n");
    assert!(off(app, "today.start"), "the sent words are gone");
    app.input("Next");
    assert!(!off(app, "today.start"), "the keyboard is in the field");
}

#[gpui_kit::test]
fn the_words_of_a_started_mission_are_not_in_a_page_made_anew(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api"]);
    let draft = |app: &mut TestApp| {
        app.update(|_, cx| {
            let key = Workspace::get(cx).scope().id().ui_key("today.draft", &[]);
            ui_state::get::<String>(&key, cx).unwrap_or_default()
        })
    };
    app.press("secondary-n");
    app.input("say Ready to work");
    assert_eq!(draft(app), "say Ready to work");
    app.press("enter");
    wait_until(app, |app| app.find("mission.chat").is_some());
    assert_eq!(draft(app), "");

    app.update(|w, cx| {
        cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
        w.remove_window();
    });
    app.run_until_parked();
    let window = app.cx.cx.update(detached_app::shell::open).unwrap();
    app.cx = VisualTestContext::from_window(window, &app.cx);
    settle(app);
    act(app, "mission.new");
    assert!(off(app, "today.start"), "the field is empty");
}

#[gpui_kit::test]
fn a_mission_that_could_not_be_prepared_says_why_and_tries_again(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api"]);
    let main = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let blocked = Path::new(&main).join(".git/worktrees");
    std::fs::write(&blocked, "").unwrap();
    app.press("secondary-n");
    app.input("say Ready to work");
    app.click("today.start");
    wait_until(app, |app| app.find("chat.prepare").is_some());
    let line = label(app, "chat.preparing").unwrap();
    assert!(line.starts_with("Could not prepare api: "), "{line}");
    assert_eq!(
        label(app, ("chat.held", 0usize)).as_deref(),
        Some("You: say Ready to work")
    );
    std::fs::remove_file(&blocked).unwrap();
    app.click("chat.prepare");
    wait_until(app, |app| {
        app.find("chat.preparing").is_none() && app.find(("chat.item", 0usize)).is_some()
    });
}

#[gpui_kit::test]
fn the_first_words_come_back_when_the_agent_does_not_start(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api"]);
    let died = serde_json::json!({"init_exit": true}).to_string();
    std::fs::write(app.sb.path("claude/fake.json"), died).unwrap();
    act(app, "mission.new");
    app.input("Fix the readme");
    app.press("enter");
    wait_until(app, |app| app.find("mission.chat").is_some());
    wait_until(app, |app| {
        crate::chat::try_composer(app).is_some_and(|c| c.value() == Some("Fix the readme"))
    });
}

#[gpui_kit::test]
fn an_app_without_repositories_offers_to_add_one(cx: &mut TestAppContext) {
    let app = &mut open(cx, &[]);
    wait_until(app, |app| app.find("today.addRepo").is_some());
    app.press("secondary-n");
    app.input("Nothing takes this");
    assert!(off(app, "today.start"));

    let api = repo(&app.sb, "api");
    app.click("today.addRepo");
    wait_until(app, |app| app.find("add.choose").is_some());
    app.click("add.choose");
    app.simulate_path_prompt_response(|_| Some(vec![api]));
    wait_until(app, |app| {
        let go = app.find("add.go");
        go.is_some_and(|b| b.disabled() != Some(true))
    });
    app.click("add.go");
    wait_until(app, |app| app.find("today.repo.api").is_some());
}

#[gpui_kit::test]
fn without_an_agent_nothing_starts_and_the_words_stay(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        let nowhere = PROVIDERS.map(|p| (p.id.into(), "/nowhere/agent".into()));
        let config = Config {
            cli: nowhere.into(),
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
    });
    act(app, "mission.new");
    app.input("Fix the readme");
    app.press("enter");
    wait_until(app, |app| app.find("today.noAgent").is_some());
    assert!(app.find("today.agent").is_none());
    assert!(off(app, "today.start"));
    app.update(|w, cx| w.hover("today.start", cx));
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    let why = app.update(|w, cx| {
        w.render_frame(cx);
        let mut texts = texts(w).into_iter();
        texts.any(|t| t.visible() && t.text() == "It starts once an agent is set up")
    });
    assert!(why, "Start says why it is off");
    app.press("enter");
    app.workspace(|w, cx| {
        assert_eq!(
            w.view(cx)
                .sessions()
                .iter()
                .filter(|s| s.id != "main")
                .count(),
            0
        )
    });

    app.click("today.setUpAgent");
    wait_until(app, |app| app.find("settings.agents").is_some());
    let cli = fake().display().to_string();
    app.update(|_, cx| {
        let scope = Workspace::get(cx).scope().clone();
        scope
            .edit_agents(cx, Edit::Cli(CLAUDE.id.into(), cli))
            .detach();
    });
    app.click("settings.close");
    wait_until(app, |app| app.find("today.agent").is_some());
    assert!(!off(app, "today.start"), "the words are still there");
}

#[gpui_kit::test]
fn an_agent_that_is_installed_but_off_is_named_and_turned_on(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        let codex = detached_core::testutil::codex::fake();
        let config = Config {
            cli: [
                (CLAUDE.id.into(), "/nowhere/agent".into()),
                (CODEX.id.into(), codex.display().to_string()),
                ("antigravity".into(), "/nowhere/agent".into()),
            ]
            .into(),
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|w, cx| pages::open(pages::FIRST, w, cx));
    wait_until(app, |app| app.find("today.turnOn.codex").is_some());
    assert_eq!(
        label(app, "first.agents.state").as_deref(),
        Some("Codex is installed, turned off. Advised: without one Detached is a git client")
    );

    act(app, "mission.new");
    wait_until(app, |app| {
        label(app, "today.noAgent").as_deref() == Some("Codex is installed, turned off")
    });
    app.click("today.turnOn.codex");
    wait_until(app, |app| app.find("today.agent").is_some());
    assert!(app.find("today.noAgent").is_none());
    app.click("today.agent");
    app.click("today.provider");
    app.click("today.agents");
    wait_until(app, |app| app.find("settings.agents").is_some());
}

#[gpui_kit::test]
fn home_picks_the_model_and_the_effort_with_the_menu_of_a_chat(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &fake());
        Preset::save(&sb.state, |p| {
            let claude = p.choices(CLAUDE.id);
            let models = [("opus", 4), ("sonnet", 4), ("haiku", 3)].into_iter();
            let models = models.flat_map(|(family, major)| {
                (1..=3).map(move |minor| Model {
                    value: format!("claude-{family}-{major}-{minor}"),
                    label: format!("{family} {major}.{minor}"),
                    auto: true,
                    efforts: vec!["low".into(), "high".into()],
                    ..Model::default()
                })
            });
            claude.models = models.collect();
            claude.model = Some("claude-opus-4-3".into());
            claude.effort = Some("high".into());
        })
        .unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    act(app, "mission.new");
    wait_until(app, |app| {
        label(app, "today.agent").as_deref() == Some("opus 4.3")
    });
    assert_eq!(label(app, "today.effort").as_deref(), Some("High"));

    app.click("today.effort");
    app.click("today.effort.low");
    assert_eq!(label(app, "today.effort").as_deref(), Some("Low"));

    app.click("today.agent");
    assert!(app.find("today.model.claude-sonnet-4-3").is_some());
    assert!(app.find("today.model.claude-opus-4-1").is_none());
    app.click("today.models.older");
    app.click("today.older.claude-opus-4-1");
    assert_eq!(label(app, "today.agent").as_deref(), Some("opus 4.1"));
    let effort = label(app, "today.effort");
    assert_eq!(effort.as_deref(), Some("High"), "the usual one again");

    app.click("today.effort");
    app.click("today.effort.low");
    app.input("say Ready to work");
    app.press("enter");
    wait_until(app, |app| app.find("mission.chat").is_some());
    wait_until(app, |app| {
        label(app, "chat.effort").as_deref() == Some("Low")
    });
    assert_eq!(label(app, "chat.agent").as_deref(), Some("opus 4.1"));
}

#[gpui_kit::test]
fn an_ask_is_answered_in_place_and_the_key_goes_to_where_it_waits(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api"]);
    let repo = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let input = serde_json::json!({"command": "make clean", "description": "Start afresh"});
    app.update(|_, cx| chat::ask(repo.clone(), format!("ask Bash {input}"), cx));
    waits(app);
    app.click("page.today");
    assert_eq!(label(app, "today").as_deref(), Some("1 mission needs you"));
    assert_eq!(label(app, "today.allow.0").as_deref(), Some("Allow once"));
    assert_eq!(
        label(app, "today.always.0").as_deref(),
        Some("Always allow")
    );
    assert_eq!(label(app, "today.deny.0").as_deref(), Some("Not now"));

    app.press("secondary-j");
    wait_until(app, |app| {
        app.workspace(
            |w, cx| matches!(w.view(cx).shown(), Some(Doc::Chat { repo: r, .. }) if *r == repo),
        ) && app.find("today").is_none()
    });

    app.click("page.today");
    app.click("today.deny.0");
    wait_until(app, |app| {
        label(app, "today").as_deref() == Some("Nothing needs you")
    });
    assert!(app.find("today.allow.0").is_none());
}

#[gpui_kit::test]
fn an_act_on_the_list_says_why_it_asks(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api"]);
    let repo = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let command = format!("{}git push origin main", "make a-step\n".repeat(30));
    let input = serde_json::json!({"command": command, "description": "Share it"});
    app.update(|_, cx| chat::ask(repo.clone(), format!("ask Bash {input}"), cx));
    waits(app);
    app.click("page.today");
    let why = app.update(|_, cx| {
        let chat = chat::find(&repo, 0, cx).unwrap();
        let mut feed = chat.read(cx).feed(cx);
        feed.find_map(|(_, item)| match item {
            Item::Ask { danger, .. } => Some(danger.as_ref()?.why.clone()),
            _ => None,
        })
    });
    let why = format!("{}.", why.expect("a push to main is on the list"));
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|text| text.text().contains(&why)),
            "{why}"
        );
        let whole = texts(w).iter().any(|text| text.text().contains(&command));
        assert!(whole, "a part of the command is not shown");
    });
}

#[gpui_kit::test]
fn a_question_waits_for_a_choice(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api"]);
    let repo = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    app.update(|_, cx| chat::ask(repo.clone(), "question".into(), cx));
    waits(app);
    app.click("page.today");
    assert!(off(app, "today.answer.0"));
    app.click("today.option.0.0.1");
    assert!(!off(app, "today.answer.0"));
    app.click("today.answer.0");
    wait_until(app, |app| said(app, &repo, "Right"));
    wait_until(app, |app| app.find("today.answer.0").is_none());
}

#[gpui_kit::test]
fn a_question_takes_several_choices_and_own_words(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api"]);
    let repo = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    app.update(|_, cx| chat::ask(repo.clone(), "question multi".into(), cx));
    waits(app);
    app.click("page.today");
    app.click("today.option.0.0.0");
    app.click("today.option.0.0.1");
    app.click("today.own.0.0");
    app.click("today.words.0.0");
    app.input("Somewhere");
    app.click("today.answer.0");
    wait_until(app, |app| said(app, &repo, "Left, Right, Somewhere"));
}

#[gpui_kit::test]
fn a_failed_chat_restarts_from_its_card(cx: &mut TestAppContext) {
    let app = &mut open(cx, &["api"]);
    let repo = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    app.update(|_, cx| chat::ask(repo.clone(), "die".into(), cx));
    let state = |app: &mut VisualTestContext| {
        app.update(|_, cx| chat::find(&repo, 0, cx).map(|c| c.read(cx).state(cx)))
    };
    wait_until(app, |app| state(app) == Some(chat::State::Failed));
    app.click("page.today");
    wait_until(app, |app| app.find("today.restart.0").is_some());
    app.click("today.restart.0");
    wait_until(app, |app| state(app) == Some(chat::State::Idle));
    wait_until(app, |app| app.find("today.restart.0").is_none());
}

#[gpui_kit::test]
fn work_at_hand_and_news_follow_the_workspace(cx: &mut TestAppContext) {
    let mut other = String::new();
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &fake());
        other = sb.state.save_workspace("Other".into(), None).unwrap();
    });
    let (ws, repo) = app.workspace(|w, cx| {
        (
            w.view(cx).id().unwrap().to_owned(),
            w.view(cx).repos()[0].path.clone(),
        )
    });
    app.update(|_, cx| chat::ask(repo.clone(), "wait gate; say Job complete".into(), cx));
    app.click("page.today");
    let main = || SharedString::from(format!("today.working.{}", sessions::MAIN));
    wait_until(app, |app| app.find(main()).is_some());
    app.workspace(|w, cx| w.switch(other.clone(), cx));
    wait_until(app, |app| app.find(main()).is_none());
    app.workspace(|w, cx| w.switch(ws.clone(), cx));
    wait_until(app, |app| app.find(main()).is_some());

    app.update(|_, cx| ui_state::set("today.since", hour_ago(), cx));
    std::fs::write(app.sb.path("claude/gate"), "").unwrap();
    wait_until(app, |app| app.find("today.away").is_some());
    assert!(app.find(main()).is_none());
    app.click("today.away.read");
    assert!(app.find("today.away").is_none());
}

#[gpui_kit::test]
fn news_open_their_chat_when_main_has_the_same_tab_number(cx: &mut TestAppContext) {
    let mut mission = String::new();
    let words = "The export writes every invoice of the last year, with its tests";
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &fake());
        let ws = &sb.state.get_settings().workspaces[0].id;
        mission = sessions::new_mission(&sb.state, Some(ws)).unwrap().1.id;
    });
    let (ws, repo) = app.workspace(|w, cx| {
        (
            w.view(cx).id().unwrap().to_owned(),
            w.view(cx).repos()[0].path.clone(),
        )
    });
    app.update(|_, cx| {
        chat::session(&repo, 0, cx);
        let chat = kernel::chat::local(ws, mission.clone(), repo.clone(), 0, vec![], cx);
        assert!(chat.update(cx, |c, cx| c.send(format!("say ## {words}"), cx)));
    });
    app.click("page.today");
    app.update(|_, cx| ui_state::set("today.since", hour_ago(), cx));
    let id = app.update(|_, cx| {
        let chats = kernel::chat::all(Workspace::get(cx).scope().id(), cx);
        let mut chats = chats.filter(|c| c.read(cx).owner().is_some_and(|o| o.1 == mission));
        chats.next().unwrap().read(cx).id().to_owned()
    });
    let row = SharedString::from(format!("today.away.{id}"));
    wait_until(app, |app| app.find(row.clone()).is_some());
    let row_at = app.find(row.clone()).unwrap().bounds();
    let whole = app.update(|w, _| {
        let mut lines = texts(w).into_iter().filter(|t| t.text() == words);
        lines.any(|t| t.bounds().size.width > row_at.size.width * 0.6)
    });
    assert!(whole, "cut in {row_at:?}");
    app.click(row);
    wait_until(app, |app| {
        app.workspace(|w, cx| {
            w.view(cx).session_id() == mission
                && matches!(w.view(cx).shown(), Some(Doc::Chat { repo: shown, n: 0 }) if shown == &repo)
        })
    });
}

fn shown(app: &mut VisualTestContext, words: &str) -> bool {
    app.update(|w, cx| {
        w.render_frame(cx);
        texts(w).iter().any(|text| text.text().contains(words))
    })
}

fn open_another_workspace(app: &mut TestApp) {
    let made = app.update(|_, cx| {
        let core = kernel::core(cx).clone();
        kernel::blocking::run(cx, move || core.save_workspace("Other".into(), None))
    });
    let other = app.foreground_executor().block_test(made).unwrap();
    wait_until(app, |app| {
        app.workspace(|w, cx| {
            w.switch(other.clone(), cx);
            w.view(cx).id() == Some(&other)
        })
    });
}

/// Finished work over api and web; that of the repositories in `main` goes to the local main.
fn finished(cx: &mut TestAppContext, main: &[usize]) -> (TestApp, Topic) {
    let mut made = None;
    let app = open_app_with(cx, |sb| {
        let topic = topic(sb, &["api", "web"]);
        for &at in main {
            let repo = topic.repos[at].display().to_string();
            Goes::Main.set(&sb.state, repo).unwrap();
        }
        made = Some(topic);
        claude(sb, &fake());
    });
    app.simulate_resize(size(px(1600.), px(1000.)));
    (app, made.unwrap())
}

#[gpui_kit::test]
fn finished_work_for_the_local_main_is_merged_from_its_row(cx: &mut TestAppContext) {
    let (mut app, topic) = finished(cx, &[0, 1]);
    let app = &mut app;
    let id = topic.set.id.clone();
    let merge = || SharedString::from(format!("today.merge.{id}"));
    wait_until(app, |app| {
        let button = app.find(merge());
        button.is_some_and(|b| b.disabled().is_none())
    });
    app.click(merge());
    assert!(
        app.find("today.merge.back").is_some(),
        "two are asked about"
    );
    app.click(merge());
    wait_until(app, |app| noticed(app, "Merged retry into main"));
    for repo in &topic.repos {
        let log = app.sb.git(repo, &["log", "--format=%s", "main"]);
        assert!(log.contains("Back off twice as long"), "{log}");
    }
    wait_until(app, |app| app.find(merge()).is_none());
}

#[gpui_kit::test]
fn the_question_before_a_merge_names_only_what_is_merged(cx: &mut TestAppContext) {
    let mut made = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api", "web", "ui"]);
        for repo in &topic.repos {
            Goes::Main
                .set(&sb.state, repo.display().to_string())
                .unwrap();
        }
        sb.git(&topic.repos[1], &["merge", "-q", "--ff-only", "retry"]);
        sb.git(&topic.repos[1], &["push", "-q", "origin", "main"]);
        made = Some(topic);
        claude(sb, &fake());
    });
    app.simulate_resize(size(px(1600.), px(1000.)));
    let merge = SharedString::from(format!("today.merge.{}", made.unwrap().set.id));
    wait_until(app, |app| ready(app, merge.clone()));
    app.click(merge);
    assert!(shown(app, "Merge into the main branch of api, ui?"));
}

fn noticed(app: &mut VisualTestContext, words: &str) -> bool {
    app.activity(|a, _| a.notices.iter().any(|n| n.title == words))
}

/// Commits to the main of repository `at` what another mission merged there, and waits until the
/// mission's work is known to go on top of it.
fn move_main(app: &mut TestApp, topic: &Topic, at: usize) {
    app.sb
        .commit(&topic.repos[at], "other.txt", "other", "Another mission");
    let read = topic.repos[at].to_str().unwrap();
    app.update(|_, cx| kernel::invalidate::status(cx, read).detach());
    wait_until(app, |app| {
        app.update(|_, cx| rows(topic, cx).is_some_and(|rows| rows[at].can_rebase()))
    });
    settle(app);
}

fn rows<'a>(topic: &Topic, cx: &'a App) -> Option<&'a [Row]> {
    let mut sets = Workspace::get(cx).sessions().iter();
    let set = sets.find(|set| set.id == topic.set.id)?;
    kernel::workset::acceptance::loaded_preview(cx, set)
}

#[gpui_kit::test]
fn finished_work_goes_on_top_of_a_main_that_moved(cx: &mut TestAppContext) {
    let (mut app, topic) = finished(cx, &[0, 1]);
    let app = &mut app;
    let merge = SharedString::from(format!("today.merge.{}", topic.set.id));
    wait_until(app, |app| ready(app, merge.clone()));
    move_main(app, &topic, 1);
    wait_until(app, |app| ready(app, merge.clone()));
    assert!(shown(app, "api, web · can be merged"));
    app.click(merge.clone());
    app.click(merge.clone());
    wait_until(app, |app| noticed(app, "Merged retry into main"));
    let logs = [0, 1].map(|at: usize| {
        let repo = &topic.repos[at];
        app.sb.git(repo, &["log", "--format=%s", "main"])
    });
    assert_eq!(
        logs,
        [
            "Back off twice as long\nRetry with a delay",
            "Back off twice as long\nAnother mission\nRetry with a delay"
        ]
    );
}

#[gpui_kit::test]
fn work_put_on_top_of_a_main_that_moved_is_checked_again_before_it_merges(cx: &mut TestAppContext) {
    use detached_core::council::marks::mark_repo;
    use detached_core::processes::{self, Agents, Definition, gate};

    let mut made = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        Goes::Main
            .set(&sb.state, topic.repos[0].display().to_string())
            .unwrap();
        let check = Definition {
            name: gate::NAME.into(),
            command: "exit 0".into(),
            agents: Agents::Start,
            ..Definition::default()
        };
        processes::save(&sb.state, &topic.trees[0], &check).unwrap();
        mark_repo(&sb.state, topic.repos[0].to_str().unwrap()).unwrap();
        made = Some(topic);
        claude(sb, &fake());
    });
    app.simulate_resize(size(px(1600.), px(1000.)));
    let topic = made.unwrap();
    let merge = SharedString::from(format!("today.merge.{}", topic.set.id));
    wait_until(app, |app| shown(app, "api · Run the repository check"));
    assert!(!ready(app, merge.clone()));
    let check = app.update(|_, cx| {
        let picked = rows(&topic, cx).unwrap()[0].selection().unwrap();
        let scope = Workspace::get(cx).scope();
        scope.accept_session(cx, topic.set.id.clone(), vec![picked], Action::Check)
    });
    app.foreground_executor().block_test(check).unwrap();
    wait_until(app, |app| ready(app, merge.clone()));

    move_main(app, &topic, 0);
    wait_until(app, |app| ready(app, merge.clone()));
    app.click(merge.clone());
    let words = "retry is on top of main now. Run its check again, then merge it";
    wait_until(app, |app| noticed(app, words));
    wait_until(app, |app| shown(app, "api · Run the repository check"));
    assert!(!ready(app, merge));
    let log = |app: &TestApp, at| app.sb.git(&topic.repos[0], &["log", "--format=%s", at]);
    assert_eq!(log(app, "main"), "Another mission\nRetry with a delay");
    assert_eq!(
        log(app, "retry"),
        "Back off twice as long\nAnother mission\nRetry with a delay"
    );
}

#[gpui_kit::test]
fn finished_work_waits_for_a_main_with_changes_and_says_so(cx: &mut TestAppContext) {
    let (mut app, topic) = finished(cx, &[0, 1]);
    let app = &mut app;
    let merge = SharedString::from(format!("today.merge.{}", topic.set.id));
    wait_until(app, |app| ready(app, merge.clone()));
    for repo in &topic.repos {
        std::fs::write(repo.join("src/retry.rs"), "mine\n").unwrap();
        let read = repo.to_str().unwrap();
        app.update(|_, cx| kernel::invalidate::status(cx, read).detach());
    }
    wait_until(app, |app| {
        shown(app, "main has changes that are not committed")
    });
    assert!(!ready(app, merge));
}

/// The row says what the panel says, and its button opens the panel without moving a main.
#[track_caller]
fn follows_the_panel(cx: &mut TestAppContext, main: &[usize], words: &str) {
    let (mut app, topic) = finished(cx, main);
    let app = &mut app;
    let id = topic.set.id.clone();
    let next = SharedString::from(format!("today.next.{id}"));
    wait_until(app, |app| {
        label(app, next.clone()).as_deref() == Some("Open merge request")
    });
    let merge = SharedString::from(format!("today.merge.{id}"));
    assert!(app.find(merge).is_none());
    assert!(shown(app, &format!("api, web · {words}")));
    app.click(next);
    wait_until(app, |app| {
        label(app, "mission.next").as_deref() == Some(words) && app.find("mission.open").is_some()
    });
    settle(app);
    for repo in &topic.repos {
        let log = app.sb.git(repo, &["log", "--format=%s", "main"]);
        assert!(!log.contains("Back off twice as long"), "{log}");
    }
}

#[gpui_kit::test]
fn a_new_check_is_opened_from_the_row_that_waits_for_it_and_accepted(cx: &mut TestAppContext) {
    use detached_core::store::{Kind, RepoStore, Scope};

    let mut made = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api", "web"]);
        for repo in &topic.repos {
            Goes::Main
                .set(&sb.state, repo.display().to_string())
                .unwrap();
        }
        let store = RepoStore::open(&sb.state, &topic.repos[0]).unwrap();
        store
            .set_default(&sb.state, Kind::Processes, Scope::Shared)
            .unwrap();
        let tree = &topic.trees[0];
        write(
            tree,
            [(".detached/processes/check.toml", r#"command = "true""#)],
        );
        sb.git(tree, &["add", "-f", ".detached"]);
        sb.git(tree, &["commit", "-qm", "A check"]);
        made = Some(topic);
        claude(sb, &fake());
    });
    app.simulate_resize(size(px(1600.), px(1000.)));
    let look = SharedString::from(format!("today.check.{}", made.unwrap().set.id));
    wait_until(app, |app| app.find(look.clone()).is_some());
    assert_eq!(
        label(app, look.clone()).as_deref(),
        Some("Look at the check")
    );
    app.click(look.clone());
    let accept = "sharing.focus.review";
    for id in [accept, "sharing.focus.check.toml.Shared.confirm"] {
        reveal_setting(app, id);
        app.click(id);
    }
    wait_until(app, |app| app.find(accept).is_none());
    app.press("escape");
    wait_until(app, |app| {
        shown(app, "api, web · Run the repository check") && app.find(look.clone()).is_none()
    });
}

#[gpui_kit::test]
fn finished_work_for_merge_requests_offers_to_open_them(cx: &mut TestAppContext) {
    follows_the_panel(cx, &[], "2 files in api, web");
}

#[gpui_kit::test]
fn finished_work_of_both_kinds_follows_the_panel(cx: &mut TestAppContext) {
    follows_the_panel(cx, &[0], "1 file in web");
}

#[gpui_kit::test]
fn finished_work_in_a_merge_request_says_how_it_stands(cx: &mut TestAppContext) {
    let mut made = None;
    let app = &mut open_app_with(cx, |sb| {
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[("lint", Status::Success)]);
        made = Some(topic);
        claude(sb, &fake());
    });
    let topic = made.unwrap();
    app.simulate_resize(size(px(1600.), px(1000.)));
    wait_until(app, |app| shown(app, "api · Checks passed, ready to merge"));
    let next = SharedString::from(format!("today.next.{}", topic.set.id));
    assert_eq!(label(app, next.clone()).as_deref(), Some("Merge"));
    app.click(next);
    wait_until(app, |app| ready(app, "merge.open"));
}

#[gpui_kit::test]
fn a_long_ask_stays_in_the_page_at_800_with_large_text(cx: &mut TestAppContext) {
    let app = &mut open(
        cx,
        &["a-repository-with-a-very-long-name-for-one-button", "web"],
    );
    app.update(|_, cx| {
        let core = kernel::core(cx).clone();
        core.change_text_size(|_| 130).unwrap();
    });
    app.simulate_resize(size(px(800.), px(600.)));
    let repo = app.workspace(|w, cx| w.view(cx).repos()[0].path.clone());
    let input = serde_json::json!({"command": "cargo test --workspace -- ".repeat(20)});
    app.update(|_, cx| chat::ask(repo, format!("ask Bash {input}"), cx));
    waits(app);
    app.update(|w, cx| pages::open(pages::TODAY, w, cx));
    let page = app.find("today").unwrap().bounds();
    for id in [
        "today.field",
        "today.start",
        "today.allow.0",
        "today.deny.0",
    ] {
        let at = app.find(id).unwrap().bounds();
        assert!(
            at.left() >= page.left() && at.right() <= page.right(),
            "{id}: {at:?} in {page:?}"
        );
    }
}

fn seed_fix_round(sb: &Sandbox, tree: &Path, session: &str) {
    use detached_core::council::record::{
        End as CouncilEnd, Event as CouncilEvent, Record, Started, Subject,
    };
    use detached_core::council::run as council_run;
    use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
    use std::collections::BTreeMap;

    let head = sb.git(tree, &["rev-parse", "HEAD"]);
    let base = sb.git(tree, &["rev-parse", "main"]);
    let rec =
        Record::create(&council_run::dir(&sb.state, tree, "retry", "r-fix").unwrap()).unwrap();
    let now = detached_core::council::record::now();
    let started = Started {
        subject: Subject {
            repo: tree.display().to_string(),
            branch: "retry".into(),
            remote: false,
            base: "main".into(),
            base_sha: base,
            head_sha: head,
            of: Default::default(),
        },
        mode: "review".into(),
        trusted: true,
        seats: vec![],
        prompts: BTreeMap::new(),
        cli: None,
        schema: 1,
        limits: vec![],
        priors: vec![],
        untrusted: false,
        budget: None,
        codex: false,
        ask: None,
        depth: Default::default(),
        lenses: vec![],
        session: Some(session.into()),
        who: Default::default(),
    };
    rec.append(now, &CouncilEvent::RunStarted(Box::new(started)))
        .unwrap();
    // An agent's own: findings of a Council the person starts wait for them.
    let session = "lead".into();
    rec.append(now, &CouncilEvent::Asker { session }).unwrap();
    rec.append(
        now + 1,
        &CouncilEvent::Finding {
            participant: "f1".into(),
            id: "f1-1".into(),
            finding: HostFinding {
                severity: Severity::Major,
                class: Class::Correctness,
                title: "Fix retry".into(),
                body: "Detail".into(),
                fix: None,
                file: "src/retry.rs".into(),
                line: 2,
                end_line: None,
                quote: "100 << attempt.min(6)".into(),
                lenses: vec!["bugs".into()],
            },
            unverified: None,
        },
    )
    .unwrap();
    rec.append(
        now + 2,
        &CouncilEvent::Verdict {
            participant: "v1".into(),
            model: "sonnet".into(),
            verdict: Verdict {
                finding: "f1-1".into(),
                verdict: Judged::Confirmed,
                quote: "100 << attempt.min(6)".into(),
                body: None,
                same_as: None,
            },
            earlier: vec![],
        },
    )
    .unwrap();
    rec.append(
        now + 3,
        &CouncilEvent::RunEnded(CouncilEnd::Done { gate: None }),
    )
    .unwrap();
}

pub fn working_fixture(cx: &mut TestAppContext) -> (TestApp, Topic) {
    use detached_core::adapters::CouncilStart;
    use detached_core::council::marks::{BLOCK as COUNCIL_BLOCK, Council as CouncilMarks, Mark};
    use detached_core::processes::{self, Agents, Definition};

    let mut made = None;
    let app = open_app_with(cx, |sb| {
        let t = topic(sb, &["api"]);
        let tree = t.trees[0].display().to_string();
        Goes::Main
            .set(&sb.state, t.repos[0].display().to_string())
            .unwrap();
        claude(sb, &fake());
        sb.state
            .change_block(BLOCK, |c: &mut Config| c.council = CouncilStart::Free)
            .unwrap();
        sb.state
            .set_block(
                COUNCIL_BLOCK,
                CouncilMarks {
                    repos: vec![Mark {
                        name: tree,
                        ..Mark::default()
                    }],
                    ..CouncilMarks::default()
                },
            )
            .unwrap();
        let dir = &sb.state.config_dir;
        let done = r#"{"action": "done", "args": {"nothing_found": false}}"#;
        let mode = "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n[[seat]]\nrole = \"f2\"\nmodel = \"sonnet\"\n+++\nReview it.\n";
        write(&dir.join("modes"), [("review.md", mode)]);
        let role = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: wait cgo;act {done}\n");
        write(
            &dir.join("roles"),
            [("f1.md", role.clone()), ("f2.md", role)],
        );
        seed_fix_round(sb, &t.trees[0], &t.set.id);
        processes::create(
            &sb.state,
            &t.trees[0],
            &Definition {
                name: "dev".into(),
                command: "sleep 30".into(),
                agents: Agents::Start,
                ..Definition::default()
            },
        )
        .unwrap();
        made = Some(t);
    });
    app.simulate_resize(size(px(1600.), px(1000.)));
    (app, made.unwrap())
}

fn mission_lead(
    app: &mut VisualTestContext,
    ws: &str,
    id: &str,
    tree: &str,
) -> gpui_kit::Entity<kernel::session::Session> {
    use detached_core::backend::{Kind as ChatKind, Spec};
    use kernel::session::{Session, State as RunState};

    let lead = app.update(|_, cx| {
        let repos = Workspace::get(cx)
            .sessions()
            .iter()
            .find(|s| s.id == id)
            .map(|s| {
                s.members
                    .iter()
                    .map(|m| detached_core::types::RepoInfo {
                        name: "api".into(),
                        path: m.path.clone(),
                        folder: String::new(),
                        worktree_of: Some(m.repo.clone()),
                        read_only: false,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut spec = Spec::new(&CLAUDE, tree, ChatKind::Chat);
        spec.mode = "auto".into();
        Session::open_in_workset(spec, None, repos, (ws.into(), id.into()), cx)
    });
    wait_until(app, |app| {
        app.update(|_, cx| lead.read(cx).state == RunState::Idle)
    });
    lead
}

#[gpui_kit::test]
fn a_worker_and_a_council_with_the_lead_at_rest_show_working_and_paused_council_needs_you(
    cx: &mut TestAppContext,
) {
    use kernel::council::live;
    use kernel::session::State as RunState;

    let (mut app, topic) = working_fixture(cx);
    let app = &mut app;
    let id = topic.set.id.clone();
    let tree = topic.trees[0].display().to_string();
    let ready_id = SharedString::from(format!("today.ready.{id}"));
    let working_id = SharedString::from(format!("today.working.{id}"));
    let about_id = SharedString::from(format!("sessions.about.{id}"));

    wait_until(app, |app| app.find(ready_id.clone()).is_some());
    let lead = mission_lead(app, &topic.ws, &id, &tree);

    // Worker alone (lead at rest).
    let work_call = serde_json::json!({
        "action": "work",
        "args": {"repo": tree, "brief": "\nfake: wait wgo"}
    });
    app.update(|_, cx| lead.update(cx, |s, cx| s.prompt(format!("act {work_call}"), cx)));
    wait_until(app, |app| {
        app.update(|_, cx| lead.read(cx).state == RunState::Idle)
            && app.find(working_id.clone()).is_some()
    });
    assert!(app.find(ready_id.clone()).is_none());
    assert!(
        label(app, about_id.clone())
            .unwrap_or_default()
            .contains("1 agent")
    );
    std::fs::write(app.sb.path("claude/wgo"), "").unwrap();
    wait_until(app, |app| {
        app.find(ready_id.clone()).is_some() && app.find(working_id.clone()).is_none()
    });

    // Council alone (lead at rest).
    let council_call = serde_json::json!({
        "action": "council",
        "args": {
            "mode": "review",
            "repo": tree,
            "over": {"branch": {"branch": "retry", "base": "main"}},
            "intent": "gate before merge",
            "focus": "bugs"
        }
    });
    app.update(|_, cx| lead.update(cx, |s, cx| s.prompt(format!("act {council_call}"), cx)));
    wait_until(app, |app| {
        app.update(|_, cx| {
            lead.read(cx).state == RunState::Idle
                && live::all(cx)
                    .iter()
                    .any(|c| c.read(cx).phase == live::Phase::Running)
        }) && app.find(working_id.clone()).is_some()
    });
    assert!(app.find(ready_id.clone()).is_none());
    assert!(
        label(app, about_id.clone())
            .unwrap_or_default()
            .contains("Council")
    );

    // Paused Council puts mission in Needs you with Go on that resumes it.
    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    let pause = |app: &mut VisualTestContext, go: &ElementId| {
        app.update(|w, cx| {
            council.update(cx, |c, cx| {
                c.state.paused = Some("Paused for owner".into());
                cx.notify();
            });
            w.render_frame(cx);
        });
        wait_until(app, |app| app.find(go.clone()).is_some());
        assert_eq!(label(app, go.clone()).as_deref(), Some("Go on"));
    };
    let go_on = |app: &mut VisualTestContext, go: ElementId| {
        app.click(go);
        wait_until(app, |app| {
            app.update(|_, cx| council.read(cx).state.paused.is_none())
        });
    };
    let on_home = ElementId::from("today.council.go.0");
    pause(app, &on_home);
    assert!(app.find(ready_id.clone()).is_none() && app.find(working_id.clone()).is_none());
    assert!(
        label(app, about_id)
            .unwrap_or_default()
            .contains("Council paused")
    );
    go_on(app, on_home.clone());
    wait_until(app, |app| app.find(working_id.clone()).is_some());
    app.click(SharedString::from(format!("sessions.row.{id}")));
    for go in [
        "chat.council.goOn".into(),
        ("mission.wait.open", 0usize).into(),
    ] {
        pause(app, &go);
        go_on(app, go);
    }
    app.click("page.today");
    pause(app, &on_home);
    open_another_workspace(app);
    app.click("page.today");
    app.click("today.open.0");
    wait_until(app, |app| {
        app.workspace(|w, cx| {
            w.view(cx).id() == Some(&topic.ws)
                && w.view(cx).session_id() == id
                && matches!(w.view(cx).shown(), Some(Doc::Council { .. }))
        })
    });
    app.click("page.today");
    go_on(app, on_home);
    wait_until(app, |app| app.find(working_id.clone()).is_some());
    std::fs::write(app.sb.path("claude/cgo"), "").unwrap();
    wait_until(app, |app| {
        app.update(|_, cx| council.read(cx).phase == live::Phase::Ended)
            && app.find(ready_id.clone()).is_some()
    });
}

#[gpui_kit::test]
fn a_fix_and_a_now_task_show_working_while_a_kept_server_stays_ready(cx: &mut TestAppContext) {
    use detached_core::sessions::tasks::{Edit as TaskEdit, Item as TaskItem, State as TaskState};
    use kernel::calls::{FindingRef, FixAction};
    use kernel::council::fixes;

    let (mut app, topic) = working_fixture(cx);
    let app = &mut app;
    let id = topic.set.id.clone();
    let tree = topic.trees[0].display().to_string();
    let ready_id = SharedString::from(format!("today.ready.{id}"));
    let working_id = SharedString::from(format!("today.working.{id}"));
    let about_id = SharedString::from(format!("sessions.about.{id}"));
    wait_until(app, |app| app.find(ready_id.clone()).is_some());

    // Fix alone (lead at rest).
    let finding = FindingRef::from([tree.as_str(), "retry", "r-fix", "f1-1"]);
    let pv_task = app.update(|_, cx| Workspace::get(cx).scope().preview_fix(cx, finding.clone()));
    let (pv, _) = app.foreground_executor().block_test(pv_task).unwrap();
    let start_fix = app.update(|_, cx| {
        Workspace::get(cx).scope().fix_action(
            cx,
            finding.clone(),
            FixAction::Start {
                preview: Box::new(pv),
                brief: "fake: wait fgo; say Fixed".into(),
            },
        )
    });
    app.foreground_executor().block_test(start_fix).unwrap();
    wait_until(app, |app| {
        app.find(working_id.clone()).is_some()
            && label(app, about_id.clone())
                .unwrap_or_default()
                .contains("Fix")
    });
    assert!(app.find(ready_id.clone()).is_none());
    std::fs::write(app.sb.path("claude/fgo"), "").unwrap();
    wait_until(app, |app| {
        app.update(|_, cx| fixes::all(cx).all(|f| !f.read(cx).phase.active()))
            && app.find(ready_id.clone()).is_some()
    });

    // Task in Now is work.
    let add_now = TaskEdit {
        items: vec![TaskItem {
            title: Some("Finish check".into()),
            state: Some(TaskState::Now),
            by: Some("owner".into()),
            ..TaskItem::default()
        }],
        ..TaskEdit::default()
    };
    let added = app.update(|_, cx| {
        let scope = Workspace::get(cx).scope().clone();
        kernel::workset::tasks::edit(cx, scope, id.clone(), add_now)
    });
    app.foreground_executor().block_test(added).unwrap();
    wait_until(app, |app| app.find(working_id.clone()).is_some());
    assert!(app.find(ready_id.clone()).is_none());

    let put = |app: &mut VisualTestContext, state| {
        let done = app.update(|_, cx| {
            let scope = Workspace::get(cx).scope().clone();
            kernel::workset::tasks::edit(cx, scope, id.clone(), TaskEdit::set_state(1, state))
        });
        app.foreground_executor().block_test(done).unwrap();
    };
    put(app, TaskState::Waiting);
    wait_until(app, |app| app.find("today.open.0").is_some());
    assert!(app.find(working_id.clone()).is_none() && app.find(ready_id.clone()).is_none());
    let about = label(app, about_id.clone()).unwrap_or_default();
    assert!(about.contains("1 task waits for you"), "{about}");
    put(app, TaskState::Stuck);
    wait_until(app, |app| app.find("today.open.0").is_none());
    assert!(app.find(ready_id.clone()).is_none(), "work is left");
    put(app, TaskState::Done);
    wait_until(app, |app| {
        app.find(ready_id.clone()).is_some() && app.find(working_id.clone()).is_none()
    });

    // A kept server is no work.
    let started = app.update(|_, cx| kernel::proc::start(cx, &tree, "dev", false));
    app.foreground_executor().block_test(started).unwrap();
    wait_until(app, |app| {
        app.update(|_, cx| {
            kernel::proc::get(cx, &tree, "dev")
                .is_some_and(|p| p.read(cx).state == kernel::proc::State::Running)
        })
    });
    settle(app);
    assert!(app.find(ready_id).is_some(), "kept server is not work");
    assert!(app.find(working_id).is_none(), "kept server is not work");
    let stopped = app.update(|_, cx| kernel::proc::stop(cx, &tree, "dev", false));
    app.foreground_executor().block_test(stopped).unwrap();
}

/// A task that waits for the owner's word.
fn to_decide() -> tasks::Edit {
    tasks::Edit {
        items: vec![tasks::Item {
            title: Some("Choose a color".into()),
            state: Some(tasks::State::Waiting),
            by: Some("owner".into()),
            ..tasks::Item::default()
        }],
        ..tasks::Edit::default()
    }
}

#[gpui_kit::test]
fn a_task_waits_on_home_also_in_a_workspace_not_opened_yet(cx: &mut TestAppContext) {
    let mut made = None;
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        let ws = sb.state.save_workspace("Other".into(), None).unwrap();
        let set = sessions::new_mission(&sb.state, Some(&ws)).unwrap().1;
        tasks::edit(&sb.state, &ws, &set.id, &to_decide()).unwrap();
        made = Some((ws, set.id));
    });
    let (ws, id) = made.unwrap();
    start_alerts(app, false);
    app.click("page.today");
    wait_until(app, |app| {
        label(app, "today.open.0").as_deref() == Some("Answer")
    });
    app.click("today.open.0");
    wait_until(app, |app| {
        app.workspace(|w, cx| w.view(cx).id() == Some(&ws) && w.view(cx).session_id() == id)
    });
}

#[gpui_kit::test]
fn a_task_that_waits_is_told_of_and_opens_from_another_workspace(cx: &mut TestAppContext) {
    let (mut app, topic) = finished(cx, &[]);
    let app = &mut app;
    start_alerts(app, false);
    app.deactivate_window();
    let added = app.update(|_, cx| {
        let scope = Workspace::get(cx).scope().clone();
        kernel::workset::tasks::edit(cx, scope, topic.set.id.clone(), to_decide())
    });
    app.foreground_executor().block_test(added).unwrap();
    wait_until(app, |app| !app.shown_system_notifications().is_empty());
    let told = app.shown_system_notifications().remove(0);
    assert_eq!(told.title, "Needs you");
    assert_eq!(told.body, "1 thing waits in Detached.");

    open_another_workspace(app);
    app.click("page.today");
    wait_until(app, |app| {
        label(app, "today.open.0").as_deref() == Some("Answer")
    });
    app.click("today.open.0");
    wait_until(app, |app| {
        app.workspace(|w, cx| {
            w.view(cx).id() == Some(&topic.ws) && w.view(cx).session_id() == topic.set.id
        }) && app.workspace(|w, cx| matches!(w.view(cx).shown(), Some(Doc::SessionOverview)))
            && shown(app, "Choose a color")
    });
}

#[gpui_kit::test]
fn answer_on_home_opens_the_field_under_the_whole_question(cx: &mut TestAppContext) {
    let why = "The bank rounds each payment, the shop rounds the sum of a day. ".repeat(3);
    let mut made = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api"]);
        let mut ask = to_decide();
        ask.items[0].why = Some(why.clone());
        ask.items.push(tasks::Item {
            title: Some("Choose a name".into()),
            state: Some(tasks::State::Waiting),
            ..tasks::Item::default()
        });
        tasks::edit(&sb.state, &topic.ws, &topic.set.id, &ask).unwrap();
        made = Some(topic);
    });
    let topic = made.unwrap();
    app.click("page.today");
    wait_until(app, |app| app.find("today.open.0").is_some());
    app.click("today.open.0");
    wait_until(app, |app| app.find("mission.tasks.field").is_some());
    let place = |app: &mut VisualTestContext, id: ElementId| app.find(id).unwrap().bounds();
    // What loads above moves them all down.
    wait_until(app, |app| {
        let field = place(app, "mission.tasks.field".into());
        place(app, ("mission.wait", 0usize).into()).bottom() <= field.top()
            && field.bottom() <= place(app, ("mission.wait", 1usize).into()).top()
    });
    assert!(shown(app, why.trim()), "the question is read whole");

    app.input("Round the sum");
    app.press("enter");
    let core = app.update(|_, cx| kernel::core(cx).clone());
    wait_until(app, |_| {
        let list = tasks::list(&core, &topic.ws, &topic.set.id).unwrap();
        list.tasks[0].state != tasks::State::Waiting
    });
    wait_until(app, |app| {
        app.find("mission.tasks.field").is_none() && app.find(("mission.wait", 1usize)).is_none()
    });
}

#[gpui_kit::test]
fn a_mission_says_what_its_pipeline_is_at_also_once_nothing_reads_it(cx: &mut TestAppContext) {
    let mut made = None;
    let app = &mut open_app_with(cx, |sb| {
        let mut t = topic(sb, &["api"]);
        t.open_mr(sb, 0, 142, &[("lint", Status::Failed)]);
        made = Some(t);
        claude(sb, &fake());
    });
    let mut topic = made.unwrap();
    let tree = topic.trees[0].display().to_string();
    let ready = SharedString::from(format!("today.ready.{}", topic.set.id));
    let about = SharedString::from(format!("sessions.about.{}", topic.set.id));
    let says = |app: &mut VisualTestContext, words: &str| {
        label(app, about.clone()).is_some_and(|l| l.contains(words))
    };
    let read = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            let scope = Workspace::get(cx).scope().id();
            let runs = kernel::forge::loaded_pipelines_in(cx, scope, &tree, Some(142));
            runs.map(|r| r.read(cx).value.is_some())
        })
    };
    let leave = |app: &mut VisualTestContext| {
        app.update(|w, cx| pages::open(pages::HISTORY, w, cx));
        app.executor().advance_clock(Duration::from_secs(21));
        wait_until(app, |app| read(app).is_none());
        settle(app);
    };
    app.simulate_resize(size(px(1600.), px(1000.)));

    wait_until(app, |app| read(app) == Some(true));
    settle(app);
    assert!(app.find(ready.clone()).is_none() && !says(app, "Ready for review"));
    leave(app);
    assert!(!says(app, "Ready for review"), "it failed when last seen");

    topic.open_mr(&app.sb, 0, 142, &[("e2e", Status::Running)]);
    app.update(|w, cx| pages::open(pages::TODAY, w, cx));
    wait_until(app, |app| says(app, "Pipeline"));
    assert!(app.find(ready.clone()).is_none());
    leave(app);
    assert!(!says(app, "Pipeline"), "nobody would see it end");
    assert!(!says(app, "Ready for review"));

    topic.open_mr(&app.sb, 0, 142, &[("e2e", Status::Success)]);
    app.update(|w, cx| pages::open(pages::TODAY, w, cx));
    wait_until(app, |app| app.find(ready.clone()).is_some());
    leave(app);
    assert!(says(app, "Ready for review"), "it passed at this commit");
}

#[gpui_kit::test]
fn the_workspace_chooser_counts_missions_with_mission_state(cx: &mut TestAppContext) {
    use detached_core::adapters::CouncilStart;
    use detached_core::council::marks;
    use detached_core::sessions::tasks::{Edit as TaskEdit, Item as TaskItem, State as TaskState};
    use detached_core::settings::WorkLimit;

    let mut ids = Vec::new();
    let mut config = std::path::PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        config = claude(sb, &fake());
        WorkLimit::NoLimit.save(&sb.state).unwrap();
        sb.state
            .change_block(BLOCK, |c: &mut Config| c.council = CouncilStart::Free)
            .unwrap();
        let api = repo(sb, "api");
        marks::mark_repo(&sb.state, &api.display().to_string()).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for name in ["Alpha", "Beta", "Gamma"] {
            let tree = sb.path(&format!("trees/{name}"));
            sb.git(
                &api,
                &["worktree", "add", "-qb", name, tree.to_str().unwrap()],
            );
            marks::mark_repo(&sb.state, &tree.display().to_string()).unwrap();
            let set = sessions::adopt(&sb.state, &ws, name, &[tree.display().to_string()]).unwrap();
            ids.push(set.id);
        }
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    let add_task = |app: &mut VisualTestContext,
                    session_id: &str,
                    title: &str,
                    state: TaskState,
                    brief: Option<&str>| {
        let edit = TaskEdit {
            items: vec![TaskItem {
                title: Some(title.into()),
                state: Some(state),
                brief: brief.map(Into::into),
                ..TaskItem::default()
            }],
            ..TaskEdit::default()
        };
        let done = app.update(|_, cx| {
            let scope = Workspace::get(cx).scope().clone();
            kernel::workset::tasks::edit(cx, scope, session_id.to_owned(), edit)
        });
        app.foreground_executor().block_test(done).unwrap();
    };
    add_task(
        app,
        &ids[0],
        "First work",
        TaskState::Now,
        Some("fake: wait wgo"),
    );
    add_task(
        app,
        &ids[0],
        "Second task same mission",
        TaskState::Now,
        Some("fake: wait wgo"),
    );
    add_task(
        app,
        &ids[1],
        "Other work",
        TaskState::Now,
        Some("fake: wait wgo"),
    );
    add_task(app, &ids[2], "Needs decision", TaskState::Waiting, None);

    wait_until(app, |app| {
        app.find(SharedString::from(format!("today.working.{}", ids[0])))
            .is_some()
            && app
                .find(SharedString::from(format!("today.working.{}", ids[1])))
                .is_some()
            && app.find("today.open.0").is_some()
    });

    app.press("secondary-o");
    wait_until(app, |app| app.find("places").is_some());
    wait_until(app, |app| {
        shown(app, "2 at work") && shown(app, "1 waits for you")
    });
    let desc = app
        .find(("places.row", 1usize))
        .and_then(|e| e.description().map(String::from));
    assert_eq!(desc.as_deref(), Some("2 at work, 1 waits for you"));

    std::fs::write(config.join("wgo"), "").unwrap();
    settle(app);
}

#[gpui_kit::test]
fn repositories_with_something_to_do_stand_over_those_up_to_date(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        for name in ["api", "web"] {
            behind(sb, name);
        }
        repo(sb, "docs");
        std::fs::write(repo(sb, "app").join("new.txt"), "one\n").unwrap();
    });
    app.simulate_resize(size(px(1400.), px(1200.)));
    let done = |app: &mut VisualTestContext| label(app, "today.done");
    let rows = |app: &mut VisualTestContext| {
        let rows = (0..4usize).filter_map(|i| app.find(("mission.checkout", i)));
        let names = rows.map(|row| row.label().unwrap_or_default().to_owned());
        names.collect::<Vec<_>>()
    };
    wait_until(app, |app| {
        label(app, "today.pull").as_deref() == Some("Pull all 2")
    });
    wait_until(app, |app| done(app).as_deref() == Some("1 up to date"));
    assert_eq!(rows(app), ["api", "app", "web"]);
    app.click("today.done");
    assert_eq!(rows(app), ["api", "app", "docs", "web"]);
    app.click("today.done");

    app.click("today.pull");
    wait_until(app, |app| done(app).as_deref() == Some("3 up to date"));
    assert_eq!(rows(app), ["app"]);
    wait_until(app, |app| app.find("today.pull").is_none());

    let path = app.workspace(|w, cx| {
        w.view(cx)
            .repos()
            .iter()
            .find(|r| r.name == "app")
            .unwrap()
            .path
            .clone()
    });
    app.click(("mission.checkout", 1usize));
    let page = app.update(|w, cx| pages::current(w, cx));
    assert_eq!(page, pages::Page::of(pages::REPOSITORY, path));
}

#[gpui_kit::test]
fn the_tools_of_all_repositories_open_from_home_and_lead_back(cx: &mut TestAppContext) {
    let mut mission = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let api = repo(sb, "api");
        std::fs::write(api.join("new.txt"), "one\n").unwrap();
        claude(sb, &fake());
        let ws = &sb.state.get_settings().workspaces[0].id;
        mission = sessions::new_mission(&sb.state, Some(ws)).unwrap().1.id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let row = SharedString::from(format!("sessions.row.{mission}"));
    let on_all = |app: &mut VisualTestContext| {
        assert!(app.workspace(|w, cx| w.view(cx).session_id() == sessions::MAIN));
        let title = label(app, "title.session");
        assert_eq!(title.as_deref(), Some("All repositories"));
        app.click("mission.home");
        assert!(on_page(app, "today"));
    };
    let from_a_mission = |app: &mut VisualTestContext, id: &'static str| {
        app.click(row.clone());
        app.click("page.today");
        app.click(id);
    };
    from_a_mission(app, "today.changes");
    wait_until(app, |app| app.find("changes.file.0.0").is_some());
    on_all(app);

    from_a_mission(app, "today.terminal");
    wait_until(app, |app| app.find("terminal.strip").is_some());
    on_all(app);
    from_a_mission(app, "today.terminal");
    assert!(app.find("terminal.strip").is_some(), "it does not close");
    on_all(app);

    from_a_mission(app, "today.chat");
    wait_until(app, |app| app.find("chat.composer").is_some());
    on_all(app);

    let next = ("mission.checkout.next", 0usize);
    assert_eq!(label(app, next).as_deref(), Some("Commit"));
    app.click(row.clone());
    app.click("page.today");
    app.click(next);
    wait_until(app, |app| app.find("mission.chat").is_some());
    let asked = app.update(|_, cx| {
        let chats = chat::open(cx).into_iter().map(|(.., chat)| chat);
        let mut chats = chats.filter(|c| c.read(cx).owner().is_some_and(|o| o.1 == sessions::MAIN));
        let chat = chats.next().unwrap().read(cx);
        chat.topic(cx).map(String::from)
    });
    let asked = asked.unwrap_or_default();
    assert!(asked.starts_with("Commit the work"), "{asked}");
    on_all(app);
}
