use std::collections::BTreeMap;
use std::sync::Arc;

use detached_core::adapters::CLAUDE;
use detached_core::backend::{Kind, Spec, Tool, Update};
use detached_core::git::testutil::Sandbox;
use detached_core::sessions::MAIN;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, AppContext, Entity, TestAppContext, WindowBounds, WindowOptions, px, size,
};
use kernel::session::{Item, Session};
use kernel::ui_state;

use super::ChatView;

#[test]
fn a_long_paste_stands_beside_the_words() {
    let lines = |n| "line\n".repeat(n);
    for (text, long) in [
        ("two\nlines".into(), false),
        (lines(20), false),
        (lines(21), true),
        ("a".repeat(2000), false),
        ("a".repeat(2001), true),
        ("\n".repeat(50), false),
    ] {
        assert_eq!(super::composer::is_long(&text), long, "{text:?}");
    }
}

#[test]
fn lru_evicts_least_recently_used_entry_and_respects_retain() {
    use super::transcript::Lru;

    let mut cache = Lru::new(3);
    cache.insert(1, "a");
    cache.insert(2, "b");
    cache.insert(3, "c");
    assert_eq!(cache.len(), 3);

    // Refresh key 1 so key 2 becomes the least recently used.
    assert_eq!(cache.touch_mut(&1), Some(&mut "a"));
    cache.insert(4, "d");
    assert_eq!(cache.len(), 3);
    assert_eq!(cache.get(&2), None);
    assert_eq!(cache.get(&1), Some(&"a"));
    assert_eq!(cache.get(&3), Some(&"c"));
    assert_eq!(cache.get(&4), Some(&"d"));

    // Updating an existing key refreshes it without evicting another entry.
    cache.insert(3, "c2");
    assert_eq!(cache.len(), 3);
    assert_eq!(cache.get(&3), Some(&"c2"));
    cache.insert(5, "e");
    assert_eq!(cache.len(), 3);
    assert_eq!(cache.get(&1), None);
    assert_eq!(cache.get(&3), Some(&"c2"));

    cache.retain(|k, _| *k >= 4);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.get(&3), None);
    assert_eq!(cache.get(&4), Some(&"d"));
    assert_eq!(cache.get(&5), Some(&"e"));
}

/// A window of a chat with `items`, and its session.
fn opened(
    cx: &mut TestAppContext,
    items: Vec<Item>,
) -> (AnyWindowHandle, Entity<ChatView>, Entity<Session>) {
    let Sandbox { dir, state } = Sandbox::new();
    let repo = dir.path().display().to_string();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        crate::actions::init(cx);
        ui_state::init(dir.path(), cx);
        crate::keymap::bind(&BTreeMap::new(), cx);
        kernel::init(Arc::new(state), cx);
        crate::register(cx);
        crate::appearance::init(cx);
        let chat = kernel::chat::local(String::new(), MAIN.into(), repo.clone(), 0, vec![], cx);
        let session = Session::test_session(Spec::new(&CLAUDE, &repo, Kind::Chat), cx);
        session.update(cx, |s, _| *s.items = items);
        chat.update(cx, |c, cx| c.attach_worker(session.clone(), cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(800.), px(600.)), cx)),
            ..WindowOptions::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| ChatView::new(chat.clone(), window, cx))
        })
        .unwrap();
        (window, view, session)
    })
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_chat_of_5000_items_draws_only_what_is_in_view(cx: &mut TestAppContext) {
    let turn = |n: usize| {
        let step = Tool {
            id: format!("step-{n}"),
            kind: Some("Read".into()),
            title: Some("README.md".into()),
            status: Some("completed".into()),
            ..Tool::default()
        };
        [
            Item::User(format!("Question {n}")),
            Item::Thought("Reads the file first.".into()),
            Item::Tool(step),
            Item::Text(format!("Answer **{n}** with `code`.\n\n- one\n- two")),
        ]
    };
    let (window, view, _) = opened(cx, (0..1250).flat_map(turn).collect());
    let began = std::time::Instant::now();
    render(cx, window);
    println!("opened in {:?}", began.elapsed());
    cx.read(|cx| {
        let view = view.read(cx);
        assert_eq!(view.transcript.as_ref().unwrap().items.len(), 5000);
        let drawn = view.texts.len();
        assert!((1..60).contains(&drawn), "{drawn} texts laid out");
        assert!(view.stick, "it opens at its end");
    });
}

#[gpui_kit::test]
fn streaming_tail_text_reuses_transcript_and_earlier_markdown_rows(cx: &mut TestAppContext) {
    let (window, view, session) = opened(cx, vec![]);
    session.update(cx, |s, cx| {
        s.record_test_update(Update::Text("First answer.".into()), cx);
        s.record_test_update(Update::User("Follow up".into()), cx);
        s.record_test_update(Update::Text("Streaming".into()), cx);
    });
    let session_id = session.entity_id();
    let render = |cx: &mut TestAppContext| render(cx, window);
    let counts = |cx: &mut TestAppContext, at| {
        cx.read(|cx| {
            let v = view.read(cx);
            (
                v.transcript_builds,
                v.markdown_checks.get(&at).copied().unwrap_or(0),
                v.markdown_updates.get(&at).copied().unwrap_or(0),
            )
        })
    };

    render(cx);
    let (builds_before, _, _) = counts(cx, (0, 0));
    assert!(builds_before >= 1);
    assert!(cx.read(|cx| view.read(cx).texts.get(&(session_id, 0)).is_some()));
    assert!(cx.read(|cx| view.read(cx).texts.get(&(session_id, 2)).is_some()));

    for delta in [" token 1", " token 2", " token 3"] {
        session.update(cx, |s, cx| {
            s.record_test_update(Update::Text(delta.into()), cx);
        });
        render(cx);
    }
    assert_eq!(counts(cx, (0, 0)), (builds_before, 0, 0));
    assert_eq!(counts(cx, (0, 2)).2, 3);
    assert_eq!(
        cx.read(|cx| view
            .read(cx)
            .texts
            .get(&(session_id, 2))
            .unwrap()
            .source
            .to_string()),
        "Streaming token 1 token 2 token 3"
    );

    session.update(cx, |s, cx| {
        s.record_test_update(Update::User("Next turn".into()), cx);
    });
    render(cx);
    assert_eq!(counts(cx, (0, 0)).0, builds_before + 1);
    assert_eq!(counts(cx, (0, 0)).2, 0);
    assert_eq!(counts(cx, (0, 2)).2, 3);
}

#[gpui_kit::test]
fn find_unfolds_refused_first_work_and_resolved_asks_and_keeps_reveal_focus(
    cx: &mut TestAppContext,
) {
    use detached_core::backend::Question;
    use gpui_kit::base::test_support::texts;
    use kernel::session::Answer;
    use kit::find::Searched;

    let refused = Tool {
        id: "t1".into(),
        kind: Some("execute".into()),
        title: Some("rm -rf build".into()),
        status: Some("failed".into()),
        ..Tool::default()
    };
    let edit = Tool {
        id: "t2".into(),
        kind: Some("edit".into()),
        title: Some("README.md".into()),
        status: Some("completed".into()),
        input: Some(serde_json::json!({"path": "README.md"})),
        output: Some(serde_json::json!("ok")),
        ..Tool::default()
    };
    let items = vec![
        Item::Tool(refused.clone()),
        Item::Tool(edit),
        Item::Ask {
            id: "a1".into(),
            tool: refused,
            answer: Answer::Rejected,
            always: None,
            questions: vec![],
            danger: None,
            by_lead: false,
            reason: None,
            answers: BTreeMap::new(),
        },
        Item::Ask {
            id: "a2".into(),
            tool: Tool::default(),
            answer: Answer::Once,
            always: None,
            questions: vec![Question {
                question: "Which way?".into(),
                header: "Way".into(),
                multi: false,
                options: vec![],
                kind: Default::default(),
            }],
            danger: None,
            by_lead: false,
            reason: None,
            answers: BTreeMap::new(),
        },
    ];
    let (window, view, session) = opened(cx, items);
    let session_id = session.entity_id();
    render(cx, window);

    view.update(cx, |v, cx| {
        v.go_to(&(0, 1), cx);
        v.go_to(&(0, 3), cx);
    });
    render(cx, window);

    cx.read(|cx| {
        let v = view.read(cx);
        assert!(v.open_work.contains(&(session_id, 1)));
        assert!(v.open_resolved_asks.contains("a2"));
    });
    cx.update_window(window, |_, w, cx| {
        w.activate_window();
        let shown: Vec<_> = texts(w).into_iter().map(|t| t.text().to_owned()).collect();
        assert!(
            shown.iter().any(|t| t.contains("Edit README.md")),
            "{shown:?}"
        );
        assert!(shown.iter().any(|t| t.contains("Which way?")), "{shown:?}");
        let mut reached = false;
        for _ in 0..40 {
            w.focus_next(cx);
            w.render_frame(cx);
            if w.try_find(("chat.step", 1usize))
                .is_some_and(|e| e.focused() == Some(true))
            {
                reached = true;
                break;
            }
        }
        assert!(reached, "tool step did not take focus");
        let reveal = crate::actions::all_in(Some(w), cx)
            .into_iter()
            .find(|(a, _)| a.id == "file.reveal")
            .unwrap()
            .1;
        assert_eq!(reveal, None);
    })
    .unwrap();
}

#[gpui_kit::test]
fn opening_a_past_chat_into_a_blank_view_restores_its_kept_draft_without_overwriting_typing(
    cx: &mut TestAppContext,
) {
    let Sandbox { dir, state } = Sandbox::new();
    let repo = dir.path().display().to_string();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        crate::actions::init(cx);
        ui_state::init(dir.path(), cx);
        crate::keymap::bind(&BTreeMap::new(), cx);
        kernel::init(Arc::new(state), cx);
        crate::register(cx);
        crate::appearance::init(cx);
    });
    let open_view = |cx: &mut TestAppContext, n: u32| {
        let repo = repo.clone();
        cx.update(|cx| {
            let chat = kernel::chat::local(String::new(), MAIN.into(), repo, n, vec![], cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(size(px(800.), px(600.)), cx)),
                ..WindowOptions::default()
            };
            let (window, view) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ChatView::new(chat.clone(), window, cx))
            })
            .unwrap();
            (window, view, chat)
        })
    };
    let type_draft = |cx: &mut TestAppContext, window, view: &Entity<ChatView>, text: &str| {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.input.update(cx, |s, cx| s.set_value(text, window, cx));
                v.keep(cx);
            });
        })
        .unwrap();
        render(cx, window);
    };

    for (n, id, text) in [
        (0, "conv-1", "Unsent draft"),
        (1, "conv-2", "Shelved draft"),
    ] {
        let (window, view, chat) = open_view(cx, n);
        type_draft(cx, window, &view, text);
        cx.update(|cx| {
            chat.update(cx, |c, cx| c.put_by(id, cx));
            kernel::chat::close(&chat, cx);
        });
    }

    // Simulate a 0.11.3 shelved draft that still carries `"cut": true`.
    cx.update(|cx| {
        let (key, mut legacy) = ui_state::values(cx)
            .find(|(k, _)| k.starts_with(kernel::chat::DRAFT) && k.ends_with("conv-1"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .insert("cut".into(), true.into());
        ui_state::set(&key, legacy, cx);
    });

    let (blank_window, blank_view, blank_chat) = open_view(cx, 2);
    render(cx, blank_window);
    assert_eq!(
        cx.read(|cx| blank_view.read(cx).input.read(cx).value().to_string()),
        ""
    );
    blank_chat.update(cx, |c, cx| c.open_past(&CLAUDE, "conv-1".into(), cx));
    render(cx, blank_window);
    assert_eq!(
        cx.read(|cx| blank_view.read(cx).input.read(cx).value().to_string()),
        "Unsent draft"
    );
    assert!(!cx.read(|cx| {
        let key = blank_chat.read(cx).ui_key(kernel::chat::DRAFT);
        ui_state::value(&key, cx)
            .and_then(|v| v["cut"].as_bool())
            .unwrap_or(false)
    }));

    let (typed_window, typed_view, typed_chat) = open_view(cx, 3);
    type_draft(cx, typed_window, &typed_view, "Already typing");
    typed_chat.update(cx, |c, cx| c.open_past(&CLAUDE, "conv-2".into(), cx));
    render(cx, typed_window);
    assert_eq!(
        cx.read(|cx| typed_view.read(cx).input.read(cx).value().to_string()),
        "Already typing"
    );
    cx.update_window(typed_window, |_, window, cx| {
        typed_view.update(cx, |v, cx| v.clear_composer(window, cx));
        typed_chat.update(cx, |_, cx| cx.notify());
    })
    .unwrap();
    render(cx, typed_window);
    assert_eq!(
        cx.read(|cx| typed_view.read(cx).input.read(cx).value().to_string()),
        ""
    );
}

#[gpui_kit::test]
fn unread_scroll_restore_tracks_visibility_and_streaming_text(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::texts;

    let (window, view, session) = opened(cx, vec![]);
    let body = "A line of the answer.\n\n".repeat(80);
    session.update(cx, |s, cx| {
        s.record_test_update(Update::User("First".into()), cx);
        s.record_test_update(Update::Text("Opening token".into()), cx);
    });
    render(cx, window);
    assert!(cx.read(|cx| view.read(cx).stick));

    // Stream into the already-started text item while away and return immediately (< 1 s).
    view.update(cx, |v, cx| v.set_visible(false, cx));
    session.update(cx, |s, cx| {
        s.record_test_update(Update::Text(format!("\n\n{body}Ending token")), cx);
    });
    view.update(cx, |v, cx| v.set_visible(true, cx));
    render(cx, window);
    cx.update_window(window, |_, w, _| {
        let shown: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_owned())
            .collect();
        assert!(
            shown.iter().any(|t| t.contains("Opening token")),
            "did not open at the streaming answer: {shown:?}"
        );
        assert!(
            !shown.iter().any(|t| t.contains("Ending token")),
            "jumped to the bottom past streamed text: {shown:?}"
        );
    })
    .unwrap();
    assert!(!cx.read(|cx| view.read(cx).stick));

    // Stay visible while another long answer arrives: must keep following the bottom.
    view.update(cx, |v, cx| {
        v.follow_end();
        cx.notify();
    });
    render(cx, window);
    assert!(cx.read(|cx| view.read(cx).stick));
    session.update(cx, |s, cx| {
        s.record_test_update(Update::User("Second".into()), cx);
        s.record_test_update(
            Update::Text(format!("Visible start\n\n{body}Visible end")),
            cx,
        );
    });
    render(cx, window);
    assert!(cx.read(|cx| view.read(cx).stick));

    // Fast return (< 1 s) after a new turn while away opens at the new turn.
    view.update(cx, |v, cx| v.set_visible(false, cx));
    session.update(cx, |s, cx| {
        s.record_test_update(Update::User("Third".into()), cx);
        s.record_test_update(Update::Text(format!("Fast start\n\n{body}Fast end")), cx);
    });
    view.update(cx, |v, cx| v.set_visible(true, cx));
    render(cx, window);
    cx.update_window(window, |_, w, _| {
        let shown: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_owned())
            .collect();
        assert!(
            shown
                .iter()
                .any(|t| t.contains("Fast start") || t.contains("Third")),
            "fast return did not open at the unread turn: {shown:?}"
        );
        assert!(
            !shown.iter().any(|t| t.contains("Fast end")),
            "fast return jumped past unread text: {shown:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn resolved_asks_show_lead_decision_reason_and_stored_question_answers(cx: &mut TestAppContext) {
    use detached_core::backend::Question;
    use gpui_kit::base::test_support::texts;
    use kernel::session::Answer;

    let items = vec![
        Item::Ask {
            id: "a1".into(),
            tool: Tool {
                id: "t1".into(),
                kind: Some("execute".into()),
                title: Some("echo hi".into()),
                ..Tool::default()
            },
            answer: Answer::Once,
            always: None,
            questions: vec![],
            danger: None,
            by_lead: true,
            reason: None,
            answers: BTreeMap::new(),
        },
        Item::Ask {
            id: "a2".into(),
            tool: Tool {
                id: "t2".into(),
                kind: Some("execute".into()),
                title: Some("rm -rf build".into()),
                ..Tool::default()
            },
            answer: Answer::Rejected,
            always: None,
            questions: vec![],
            danger: None,
            by_lead: true,
            reason: Some("Use the tests folder".into()),
            answers: BTreeMap::new(),
        },
        Item::Ask {
            id: "a3".into(),
            tool: Tool::default(),
            answer: Answer::Once,
            always: None,
            questions: vec![
                Question {
                    question: "Which one?".into(),
                    header: "Pick".into(),
                    multi: false,
                    options: vec![],
                    kind: Default::default(),
                },
                Question {
                    question: "And then?".into(),
                    header: "Then".into(),
                    multi: false,
                    options: vec![],
                    kind: Default::default(),
                },
            ],
            danger: None,
            by_lead: false,
            reason: None,
            answers: BTreeMap::from([
                ("Which one?".into(), "Right".into()),
                ("And then?".into(), "Up".into()),
            ]),
        },
    ];
    let (window, view, _) = opened(cx, items);
    view.update(cx, |v, cx| {
        v.open_resolved_asks.insert("a3".into());
        cx.notify();
    });
    render(cx, window);

    cx.update_window(window, |_, w, _| {
        let shown: Vec<_> = texts(w).into_iter().map(|t| t.text().to_owned()).collect();
        assert!(
            shown.iter().any(|t| t == "The main chat allowed"),
            "{shown:?}"
        );
        assert!(
            shown.iter().any(|t| t == "The main chat said no to"),
            "{shown:?}"
        );
        assert!(
            shown.iter().any(|t| t.contains("Use the tests folder")),
            "{shown:?}"
        );
        assert!(!shown.iter().any(|t| t == "You allowed"), "{shown:?}");
        assert!(!shown.iter().any(|t| t == "You said no to"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "Right"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "Up"), "{shown:?}");
    })
    .unwrap();
}

#[test]
fn always_words_matches_rule_length_kind_and_danger() {
    use detached_core::said::Rule;

    let cases = [
        (
            "cargo test",
            false,
            "Always allow cargo test",
            "From now on allows cargo test, with no question",
        ),
        (
            "this exact rm -rf build command",
            false,
            "Always allow exactly this",
            "From now on allows this exact rm -rf build command, with no question",
        ),
        (
            "running commands across every folder",
            false,
            "Always allow",
            "From now on allows running commands across every folder, with no question",
        ),
        (
            "push to main in api",
            true,
            "Always let it push to main in api",
            "From now on it may push to main in api, with no question",
        ),
        (
            "stop programs it did not start",
            true,
            "Always let it",
            "From now on it may stop programs it did not start, with no question",
        ),
    ];
    for (rule, danger, label, tip) in cases {
        assert_eq!(
            super::ask::always_words(&Rule::from(rule), danger),
            (label.into(), tip.into()),
            "{rule:?}"
        );
    }
}
