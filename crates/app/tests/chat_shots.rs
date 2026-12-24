//! Pictures of a mission's chat in its states, drawn by `PAGES=mission-chat`; `GROUND=aurora` puts
//! the window over one.

use std::path::Path;

use crate::common;
use crate::shots::{save, shows, wait_until};

use detached_app::chat;
use detached_core::backend::{Choice, Question, StopReason, Tool};
use detached_core::git::testutil::Sandbox;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, HeadlessAppContext};
use kernel::session::{Answer, Back, Item, State};
use kernel::ui_state;
use kernel::workspace::Workspace;
use serde_json::{Value, json};

const FOUND: &str = "The index was built again on every key. Now each repository has **an index of \
its own**, and it changes only with the files. A project of 40,000 files answers in 46 ms instead \
of 812.\n\n- The search field keeps no copy of the file list.\n- Deleted files leave the results at \
once.\n\n```rust\npub fn query(&self, text: &str) -> Vec<Hit> {\n    self.index.read().search(text)\n}\n```";

struct Stand {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
}

impl Stand {
    fn settle(&mut self) {
        (0..30).for_each(|_| common::tick(&mut self.cx));
    }

    fn type_in(&mut self, text: &str, key: Option<&str>) {
        self.cx
            .update_window(self.window, |_, w, cx| {
                w.input(text, cx);
                key.into_iter().for_each(|key| w.press(key, cx));
            })
            .unwrap();
        self.settle();
    }

    fn click(&mut self, id: impl Into<gpui_kit::ElementId>) {
        self.cx
            .update_window(self.window, |_, w, cx| w.click(id, cx))
            .unwrap();
        self.settle();
    }

    /// What was said, in place of all there was.
    fn said(&mut self, items: Vec<Item>, state: State) {
        self.cx.update(|cx| {
            let chat = chat::open(cx)[0].2.clone();
            let session = chat.read(cx).current().unwrap().clone();
            session.update(cx, |s, cx| {
                s.items = items;
                s.state = state;
                s.discard_replayed();
                cx.notify();
            });
        });
        self.settle();
    }
}

fn tool(id: usize, kind: &str, title: &str, input: Value) -> Tool {
    Tool {
        id: format!("step-{id}"),
        kind: Some(kind.into()),
        title: Some(title.into()),
        input: Some(input),
        output: Some(json!("ok")),
        status: Some("completed".into()),
        ..Tool::default()
    }
}

fn talk() -> Vec<Item> {
    let steps = [
        ("Read", "crates/search/src/index.rs"),
        ("Edit", "crates/search/src/query.rs"),
        ("Bash", "cargo test -p search"),
    ];
    let steps = steps
        .iter()
        .enumerate()
        .map(|(i, (kind, title))| Item::Tool(tool(i, kind, title, json!({"file_path": title}))));
    let mut items = vec![Item::User(
        "Search is slow in big projects. Find why and fix it in both repositories.".into(),
    )];
    items.push(Item::Thought(
        "The index is built again on every key.".into(),
    ));
    items.extend(steps);
    items.push(Item::Text(FOUND.into()));
    items.push(Item::End {
        stop: Some(StopReason::EndTurn),
        ms: 134_000,
        config: Default::default(),
        record: None,
    });
    items
}

fn asks(tool: Tool, questions: Vec<Question>) -> Item {
    Item::Ask {
        id: tool.id.clone(),
        always: Some("cargo bench".into()),
        tool,
        questions,
        danger: None,
        answer: Answer::Waiting,
    }
}

fn question(header: &str, question: &str, options: &[(&str, &str)]) -> Question {
    let options = options.iter().map(|(label, description)| Choice {
        label: (*label).into(),
        description: (*description).into(),
    });
    Question {
        question: question.into(),
        header: header.into(),
        multi: false,
        options: options.collect(),
    }
}

pub fn draw(out: &Path) {
    let sb = Sandbox::new();
    std::fs::create_dir_all(sb.path("repos")).unwrap();
    let topic = crate::mission_shots::seed(&sb);
    let (cx, window) = common::headless(&sb, |cx| {
        for (var, key) in [("MODE", "theme.mode"), ("GROUND", "ground.kind")] {
            if let Ok(value) = std::env::var(var) {
                ui_state::set(key, value, cx);
            }
        }
    });
    let mut s = Stand { cx, window };
    let id = topic.set.id.clone();
    s.cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch_session(&id, cx)));
    s.cx.update_window(window, |_, w, cx| {
        detached_app::actions::dispatch(w, cx, "agent.chat")
    })
    .unwrap();
    s.settle();
    save(&mut s.cx, window, out, "chat-new");
    s.type_in("say Ready", Some("enter"));
    wait_until(&mut s.cx, |cx| {
        (0usize..4).any(|i| shows(cx, window, ("chat.item", i).into(), "Ready"))
    });

    let more = Item::User("Try it on the home server too.".into());
    let mut told = talk();
    told.push(more);
    s.said(told.clone(), State::Idle);
    save(&mut s.cx, window, out, "chat-talk");
    s.click(("chat.group", 1usize));
    save(&mut s.cx, window, out, "chat-steps");

    let bench = tool(
        9,
        "Bash",
        "cargo bench --bench index",
        json!({
            "command": "cargo bench --bench index",
            "description": "Runs the benchmark on the home server",
        }),
    );
    let mut asked = told.clone();
    asked.push(asks(
        Tool {
            status: None,
            output: None,
            ..bench
        },
        vec![],
    ));
    s.said(asked, State::Running);
    s.type_in("And compare it with the last version", None);
    save(&mut s.cx, window, out, "chat-ask");

    let which = [
        question(
            "Index",
            "Where should the index live?",
            &[
                ("In memory", "Fast, built again at each start"),
                ("On the disk", "Opens at once, takes 40 MB a project"),
            ],
        ),
        question(
            "Files",
            "Which files does it leave out?",
            &[("Ignored", "")],
        ),
    ];
    let mut asked = told.clone();
    asked.push(asks(
        tool(10, "AskUserQuestion", "", json!({})),
        which.into(),
    ));
    s.said(asked, State::Running);
    save(&mut s.cx, window, out, "chat-question");
    s.click("chat.agent");
    save(&mut s.cx, window, out, "chat-agent");
    s.type_in("", Some("escape"));
    s.said(answers(), State::Idle);
    save(&mut s.cx, window, out, "chat-answer");
    for (name, kind, title, input) in proposals() {
        let asked = Tool {
            status: None,
            output: None,
            ..tool(20, kind, title, input)
        };
        s.said(vec![asks(asked, vec![])], State::Running);
        save(&mut s.cx, window, out, &format!("chat-ask-{name}"));
    }
}

/// Each kind of block an answer may have, and what a turn leaves after it.
fn answers() -> Vec<Item> {
    let said = "## What I found\n\nThree places read the same file, see `crates/search/src/index.rs`.\n\n\
        | Place | Before | Now |\n| --- | ---: | ---: |\n| Search field | 812 ms | 46 ms |\n\
        | Go to file in a very long list of names | 640 ms | 38 ms |\n\n\
        > The index changes only with the files.\n\n\
        1. Read the files once.\n2. Keep what was read.\n   - and drop it on a change\n\n\
        ```sh\ncargo bench --bench index -- --save-baseline main --measurement-time 30 --warm-up-time 5\n```\n\n\
        - [x] Built\n- [ ] Released\n\n[The benchmark](https://example.com/bench) has the rest.";
    let file = |path: &str, status: &str| {
        serde_json::from_value(json!({
            "path": path, "origPath": null, "index": ".", "worktree": status, "conflicted": false
        }))
        .unwrap()
    };
    vec![
        Item::User("Show me the numbers.".into()),
        Item::Text(said.into()),
        Item::Changes {
            id: "changed".into(),
            repo: "/src/api".into(),
            start: "a".into(),
            end: "b".into(),
            files: vec![file("src/index.rs", "M"), file("src/query.rs", "A")],
            lines: Some((42, 7)),
            back: Back::Idle,
        },
        Item::End {
            stop: Some(StopReason::EndTurn),
            ms: 134_000,
            config: Default::default(),
            record: None,
        },
        Item::User("And now?".into()),
        Item::Error("The turn failed: the connection was lost".into()),
    ]
}

/// What an agent proposes, by the name of its picture.
fn proposals() -> Vec<(&'static str, &'static str, &'static str, Value)> {
    let scope =
        json!({"items": 2, "files": 4, "repos": 1, "owner_decisions": 1, "fits_context": true});
    let estimate = json!({"duration_ms": 1_260_000, "samples": 5, "limit_share": {}});
    let step = |item: &str| json!({"item": item, "check": "cargo test -p search", "paths": ["crates/search"]});
    vec![
        (
            "mission",
            "mission",
            "",
            json!({"brief": {
                "goal": "Make the search quick in big projects", "limits": "No new dependency",
                "acceptance": "Under 50 ms on 40,000 files", "verification": "cargo bench",
                "decisions": ["Keep the index in memory"],
                "workers": [{"repo": "/src/api", "brief": "Build the index once", "agent": {"model": "opus"}}],
                "loops": [{"repo": "/src/web", "branch": "search", "steps": [], "budget": 900_000}],
            }}),
        ),
        (
            "worktrees",
            kernel::workset::assembly::KIND,
            "",
            json!({"scope": scope, "estimate": estimate, "worktrees": ["api: feature/search from main", "web: feature/search from main"]}),
        ),
        (
            "worker",
            kernel::session::work::KIND,
            "Build the index once",
            json!({"scope": scope, "estimate": estimate, "checkout": "/src/api", "brief": "Build the index once and keep it.\nChange it only with the files."}),
        ),
        (
            "plan",
            kernel::session::plan_loop::KIND,
            "",
            json!({"checkout": "/src/api", "stage_branch": "search", "head": "3f2a9c1", "budget": 900_000, "steps": [step("Read the files once"), step("Drop what changed")]}),
        ),
        (
            "council",
            kernel::council::launch::KIND,
            "",
            json!({"repo": "api", "subject": "Review of feature/search", "budget": 900_000, "estimate": 640_000, "trusted": false, "why": "someone else wrote it"}),
        ),
        (
            "issue",
            kernel::jira::ACT_KIND,
            "",
            json!({"tracker": "Jira", "op": "transition", "key": "APP-12", "from": "To do", "to": "In progress", "summary": "Search is slow"}),
        ),
        (
            "forge",
            kernel::forge::ACT_KIND,
            "comment on !142",
            json!({"repo": "/src/api", "body": "The index is built once now."}),
        ),
        (
            "process",
            kernel::proc::DEFINE,
            "dev server",
            json!({"repo": "/src/web", "name": "dev", "command": "npm run dev"}),
        ),
        (
            "finish",
            kernel::finish::KIND,
            "",
            json!({"actions": ["Merge api into main", "Remove 2 worktrees", "Archive the mission"]}),
        ),
    ]
}
