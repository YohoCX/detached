//! Chat permission prompts, question cards, trust banners, and action approval card tests.

use super::*;

const HOOK: &str = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo hi"}]}]}}"#;
const COUNCIL: &str = r#"{"action":"council","args":{"mode":"dialectic","over":{"question":"Why?"},"intent":"i","focus":"f"}}"#;

fn open(cx: &mut TestAppContext) -> TestApp {
    open_seeded(cx, |_| {})
}

fn open_seeded(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox)) -> TestApp {
    super::open_seeded(cx, |sb| {
        seed(sb);
        step_by_step(sb);
    })
}

fn open_seeded_layout(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox)) -> TestApp {
    super::open_seeded_layout(cx, |sb| {
        seed(sb);
        step_by_step(sb);
    })
}

/// The chat of a mission that has no repositories yet.
fn open_mission(cx: &mut TestAppContext, seed: impl FnOnce(&Sandbox)) -> TestApp {
    let mut id = String::new();
    let mut app = open_seeded_layout(cx, |sb| {
        seed(sb);
        let set = detached_core::sessions::new_mission(&sb.state, None).unwrap();
        id = set.1.id;
    });
    app.click(SharedString::from(format!("sessions.row.{id}")));
    wait_until(&mut app, |cx| {
        cx.workspace(|w, _| w.session_tab_only()) && cx.find("chat.composer").is_some()
    });
    app
}

fn council_shown(cx: &mut VisualTestContext) -> bool {
    cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Council { .. })))
}

/// Every start waits for an answer: by the setting, and by the chat's own mode.
fn asking(sb: &Sandbox) {
    step_by_step(sb);
    councils_per(CouncilStart::Ask)(sb);
}

fn councils_per(council: CouncilStart) -> impl FnOnce(&Sandbox) {
    move |sb| {
        let set = |c: &mut Config| c.council = council;
        sb.state.change_block(BLOCK, set).unwrap();
    }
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
    let place = "solo (main)";
    let cmd = format!("{}\nrm -rf /tmp/hidden", "x".repeat(250));
    say(cx, &format!("ask Bash {}", json!({"command": cmd})));
    let i = index_of(cx, "Allow Run:");
    wait_until(cx, |cx| {
        label(cx, ("chat.ask.place", i)).as_deref() == Some(place)
    });
    assert_eq!(
        label(cx, ("chat.ask.input", i)).as_deref(),
        Some(cmd.as_str())
    );
    assert!(
        cx.find(("chat.ask.more", i)).is_none(),
        "Bash is never folded"
    );
    assert!(
        cx.find(("chat.ask.detail", i)).is_none(),
        "its beginning is not said twice"
    );
    assert!(
        cx.find(("chat.group", i - 1)).is_none(),
        "a step that waits for a yes is not work yet"
    );
    assert_eq!(
        label(cx, ("chat.always", i)).as_deref(),
        Some("Always allow exactly this")
    );
    assert!(description(cx, ("chat.always", i)).is_some_and(|d| d.contains("this exact command")));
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
    assert_eq!(label(cx, ("chat.ask.place", i)).as_deref(), Some(place));
    let folded = label(cx, ("chat.ask.input", i)).unwrap();
    assert!(!folded.contains("line 8"), "folded at first: {folded}");
    assert_eq!(
        label(cx, ("chat.always", i)).as_deref(),
        Some("Always allow exactly this")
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
    assert_eq!(cx.find(right_id).unwrap().checked(), Some(true));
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
        cx.find(id(0, 1)).unwrap().checked(),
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
            a.message()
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
    assert_eq!(
        label(cx, "chat.trust.items").as_deref(),
        Some("Hook Stop: echo hi")
    );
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
        label(cx, "chat.trust.items").as_deref(),
        Some("Hook Stop: echo bye")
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
fn assembly_shows_the_worktree_plan_and_requires_confirmation_each_time(cx: &mut TestAppContext) {
    let cx = &mut open_mission(cx, |sb| {
        councils_per(CouncilStart::Free)(sb);
        step_by_step(sb);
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
    let i = index_of(cx, "Add worktrees");
    let card = &items(cx)[i];
    assert!(card.contains(&repo) && card.contains("mission-api") && card.contains("HEAD"));
    assert!(card.contains(
        "3 items, about 11 files in 1 repository, 1 decision of yours, too large for one go"
    ));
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
    wait_until(cx, |cx| cx.workspace(|w, _| !w.session_repos().is_empty()));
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
    let shown = items(cx);
    let own = "The setup is approved, the agent went on";
    assert_eq!(shown.iter().filter(|i| *i == own).count(), 1, "{shown:?}");
    let sent = |i: &String| i.starts_with("You: The approved") || i.starts_with("Reopening");
    assert!(!shown.iter().any(sent), "{shown:?}");
    say(cx, "argv");
    wait_for_item(cx, &format!(r#""--add-dir",{path}"#));
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.click("page.today");
    assert!(
        cx.find(SharedString::from(format!("sessions.row.{session}")))
            .is_some()
    );
}

#[gpui_kit::test]
fn a_mission_approval_reads_as_a_folded_brief(cx: &mut TestAppContext) {
    use detached_core::council::marks;

    let cx = &mut open_mission(cx, |sb| {
        councils_per(CouncilStart::Ask)(sb);
        marks::mark_repo(&sb.state, sb.repo("app").to_str().unwrap()).unwrap();
    });
    let repo = cx.sb.repo("app").display().to_string();
    let assemble = json!({"action": "assemble", "args": {"branch": "brief-test", "repos": [
        {"repo": repo, "base": "HEAD"}
    ]}});
    say(cx, &format!("act {assemble}"));
    let i = index_of(cx, "Add worktrees");
    cx.click(("chat.assemble", i));
    wait_until(cx, |cx| cx.workspace(|w, _| !w.session_repos().is_empty()));
    idle(cx);
    let checkout = cx.workspace(|w, _| w.session_repos()[0].path.clone());
    let work = json!({"action": "work", "args": {"repo": checkout, "brief": "Tidy the readme"}});
    let proposal = json!({"action": "mission", "args": {
        "brief": mission_fixture(&[work]),
        "requestApproval": true
    }});
    say(cx, &format!("act {proposal}"));
    let i = index_of(cx, "Approve the mission");
    assert!(items(cx)[i].contains("Approve the mission, version"));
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

    let cx = &mut open_mission(cx, |sb| {
        councils_per(CouncilStart::Ask)(sb);
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).model = Some("sonnet".into());
            p.choices(CLAUDE.id).mode = Some("ask".into());
        })
        .unwrap();
        marks::mark_repo(&sb.state, sb.repo("app").to_str().unwrap()).unwrap();
    });
    let repo = cx.sb.repo("app").display().to_string();
    let assemble = json!({"action": "assemble", "args": {"branch": "worker-test", "repos": [
        {"repo": repo, "base": "HEAD"}
    ]}});
    say(cx, &format!("act {assemble}"));
    let i = index_of(cx, "Add worktrees");
    cx.click(("chat.assemble", i));
    wait_until(cx, |cx| cx.workspace(|w, _| !w.session_repos().is_empty()));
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
            mission: None,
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
    let approval = index_of(cx, "Approve the mission");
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
    assert!(shown.contains("1 item, about 2 files in 1 repository, 1 decision of yours"));
    assert!(
        !shown.contains("similar runs"),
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
    assert!(shown.contains("About 2 min, as 5 similar runs took"));
    assert!(shown.contains("about 2.50% of the 5h limit"));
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
    open_tab(cx, "tab.team");
    let worker = cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::snapshots(w)
            .iter()
            .find(|node| {
                node.visible()
                    && node
                        .label()
                        .is_some_and(|l| l.starts_with("fake: question multi"))
            })
            .and_then(|node| node.path().last().cloned())
            .expect("the worker stands in the team")
    });
    cx.click(worker);
    wait_until(cx, |cx| {
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Chat { repo, .. }) if *repo == checkout))
    });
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
    use detached_core::settings::repo_defaults::{self, ExceptionEdit};

    let cx = &mut open_mission(cx, |sb| {
        councils_per(CouncilStart::Free)(sb);
        step_by_step(sb);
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
    let repo = cx.sb.repo("app").display().to_string();
    let assemble = json!({"action": "assemble", "args": {"branch": "plan-stage", "repos": [
        {"repo": repo, "base": "HEAD"}
    ]}});
    say(cx, &format!("act {assemble}"));
    let i = index_of(cx, "Add worktrees");
    cx.click(("chat.assemble", i));
    wait_until(cx, |cx| cx.workspace(|w, _| !w.session_repos().is_empty()));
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
        "Budget: 500 tokens",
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
                let ws = core.get_settings().workspaces[0].id.clone();
                let untrusted = ExceptionEdit::Trust(None);
                repo_defaults::edit_exception(&core, &ws, &repo, untrusted).map(drop)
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
    let cx = &mut open_seeded(cx, asking);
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
    wait_for_item(cx, r#""run":"dialectic-"#);
    assert!(!council_shown(cx), "agent Council leaves chat shown");
    assert!(items(cx)[i].ends_with("started"));
    idle(cx);
    let setting =
        |cx: &mut VisualTestContext| cx.settings(|s| s.block::<Config>(BLOCK).unwrap().council);
    assert_eq!(setting(cx), CouncilStart::Ask);

    // Another question each time: a repeat of a started one reuses its run.
    let runs_before = cx.update(|_, cx| kernel::council::live::all(cx).len());
    say(cx, &format!("act {}", COUNCIL.replace("Why?", "Why not?")));
    let i = index_of(cx, "waiting");
    cx.click(("chat.council.always", i));
    wait_until(cx, |cx| {
        setting(cx) == CouncilStart::Free
            && cx.update(|_, cx| kernel::council::live::all(cx).len() > runs_before)
    });
    assert!(!council_shown(cx));
    idle(cx);
    let runs_before = cx.update(|_, cx| kernel::council::live::all(cx).len());
    say(cx, &format!("act {}", COUNCIL.replace("Why?", "How?")));
    wait_until(cx, |cx| {
        cx.update(|_, cx| kernel::council::live::all(cx).len() > runs_before)
    });
    assert!(!council_shown(cx));
    assert!(!items(cx).iter().any(|i| i.ends_with("waiting")));
}

#[gpui_kit::test]
fn an_agent_s_council_starts_at_once_without_asking_and_never_where_it_is_off(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_seeded(cx, councils_per(CouncilStart::Free));
    say(cx, &format!("act {COUNCIL}"));
    wait_for_item(cx, r#""run":"dialectic-"#);
    assert!(!council_shown(cx));
    assert!(!cx.update(|_, cx| kernel::council::live::all(cx).is_empty()));
    assert!(!items(cx).iter().any(|i| i.contains("Start Council")));
}

#[gpui_kit::test]
fn an_auto_mode_chat_starts_a_council_at_once_and_keeps_its_card(cx: &mut TestAppContext) {
    let cx = &mut super::open_seeded(cx, councils_per(CouncilStart::Ask));
    say(cx, &format!("act {COUNCIL}"));
    wait_for_item(cx, r#""run":"dialectic-"#);
    assert!(!council_shown(cx));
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
    let cx = &mut open_seeded(cx, asking);
    let q = "Why does the cache grow without bound when entries expire early?";
    let act = json!({"action": "council", "args": {"mode": "dialectic", "budget": 5000,
        "over": {"question": q}, "intent": "i", "focus": "f"}});
    say(cx, &format!("act {act}"));
    let i = index_of(cx, "waiting");
    let card = items(cx)[i].clone();
    assert!(card.contains(&format!("Question: {q}")), "{card}");
    assert!(
        !card.contains("Budget:") && !card.contains("Repo: ") && !card.contains("No estimate"),
        "{card}"
    );
    assert!(label(cx, ("chat.ask.place", i)).is_some_and(|p| p.contains("solo")));
    assert!(label(cx, ("chat.council.always", i)).is_some());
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
                danger: None,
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
                danger: None,
            });
            cx.notify();
        });
    });
    let min_idx = index_of(cx, "Allow Write: min.js waiting");
    assert_eq!(
        label(cx, ("chat.ask.more", min_idx)).as_deref(),
        Some("Show all")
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
    let acp_idx = index_of(cx, "Edit notes.txt");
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

    cx.update(|w, cx| w.hover(("chat.step", tool_idx), cx));
    assert!(cx.find(("chat.tool.open", tool_idx)).unwrap().visible());
    cx.click(("chat.tool.open", tool_idx));
    wait_until(cx, |cx| {
        cx.workspace(|w, _| {
            matches!(w.shown(), Some(Doc::File(loc)) if loc.repo == api && loc.path == "api.txt")
        })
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

    // What is asked scrolls, the answers stay.
    let down = ScrollDelta::Pixels(point(px(0.), px(-4000.)));
    cx.update(|w, cx| w.scroll(("chat.ask.input", i), down, cx));
    cx.click(("chat.ask.more", i));
    wait_until(cx, |cx| {
        label(cx, ("chat.ask.more", i)).as_deref() == Some("Show less")
    });
    let diff_box = cx.find(("chat.ask.input", i)).unwrap().bounds();
    assert!(
        diff_box.size.height <= kit::tokens::height::line() * 20. + px(1.),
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
        folded_row.size.height <= kit::tokens::height::row() + px(1.),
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
    let tab0_before = cx.find(tab0_id.clone()).unwrap().bounds();
    assert!(
        tab0_before.right() <= card.right(),
        "a long name of a question is cut: {tab0_before:?}"
    );
    let next_before = cx.find(("chat.next", i)).unwrap().bounds();
    let skip_before = cx.find(("chat.deny", i)).unwrap().bounds();
    assert!(
        next_before.left() >= card.left() - px(1.) && skip_before.right() <= card.right() + px(1.),
        "buttons fit narrow card at 130%: {skip_before:?}, {next_before:?} vs {card:?}"
    );

    // Answering question 0 shows a check in its tab and moves no button.
    cx.click(opt(0, 1));
    let tab0_after = cx.find(tab0_id.clone()).unwrap().bounds();
    assert!(
        tab0_after.right() <= card.right(),
        "it stays cut once answered: {tab0_after:?}"
    );
    let tab1_before = cx.find(tab1_id.clone()).unwrap().bounds();
    // Answering question 1 adds its check icon and swaps Next -> Send answer without shifting Skip all.
    cx.click(opt(1, 1));
    let tab1_after = cx.find(tab1_id).unwrap().bounds();
    assert!(
        tab1_after.size.width > tab1_before.size.width,
        "unanswered tab omits checkmark slot until answered: {tab1_before:?} vs {tab1_after:?}"
    );
    assert!(
        tab1_after.right() <= card.right() + px(1.),
        "answered short tab stays inside narrow card: {tab1_after:?} vs {card:?}"
    );
    cx.click(("chat.deny", i));
    idle(cx);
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
    assert_reachable(cx, ("chat.ask", i));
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
    assert_reachable(cx, ("chat.ask", q));
    assert_reachable(cx, ("chat.deny", q));
    assert_reachable(cx, ("chat.next", q));
    cx.click(("chat.deny", q));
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
        row.size.height <= kit::tokens::height::row() + px(1.),
        "answered tool ask folds to one line: {row:?}"
    );
    assert_eq!(
        label(cx, ("chat.ask.toggle", i)).as_deref(),
        Some("You allowed, rm -rf build")
    );
    assert!(cx.find(("chat.ask.input", i)).is_none());

    cx.click(("chat.ask.toggle", i));
    wait_until(cx, |cx| cx.find(("chat.ask.input", i)).is_some());
    assert!(label(cx, ("chat.ask.place", i)).is_some_and(|place| place.contains("solo")));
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
        q_row.size.height <= kit::tokens::height::row() + px(1.),
        "answered multi-question ask folds to one line: {q_row:?}"
    );
    assert_eq!(
        label(cx, ("chat.ask.toggle", q)).as_deref(),
        Some("You answered, 2 questions")
    );
    assert!(
        cx.find(SharedString::from(format!("chat.option.{q}.0.1")))
            .is_none()
    );
    cx.click(("chat.ask.toggle", q));
    wait_until(cx, |cx| cx.find(("chat.ask.place", q)).is_some());
}

#[gpui_kit::test]
fn asks_say_their_place_and_a_mission_s_terms_open_from_its_card(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let solo = cx.sb.solo().display().to_string();
    say(cx, ASK);
    let i = index_of(cx, "Allow Run: rm -rf build waiting");
    assert_eq!(
        label(cx, ("chat.ask", i)).as_deref(),
        Some("Run this command?")
    );
    assert_eq!(
        description(cx, ("chat.ask.place", i)).as_deref(),
        Some(solo.as_str())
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
                    title: Some("Approve the mission, version 1".into()),
                    input: Some(json!({"brief": brief})),
                    ..Tool::default()
                },
                always: None,
                questions: vec![],
                answer: Answer::Waiting,
                danger: None,
            });
            cx.notify();
        });
    });
    let m = index_of(cx, "Approve the mission");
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
fn a_question_is_the_title_of_its_card_and_several_are_counted(cx: &mut TestAppContext) {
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
    assert_eq!(label(cx, ("chat.ask", i)).as_deref(), Some("Which one?"));
    cx.click(("chat.deny", i));
    idle(cx);

    say(cx, "question two");
    let q = index_of(cx, "Questions:");
    assert_eq!(label(cx, ("chat.ask", q)).as_deref(), Some("2 questions"));
    cx.click(SharedString::from(format!("chat.option.{q}.0.0")));
    assert_eq!(label(cx, ("chat.allow", q)).as_deref(), Some("Send answer"));
    cx.click(("chat.deny", q));
    idle(cx);
}

#[gpui_kit::test]
fn the_card_of_a_repo_s_settings_tells_what_trust_means(cx: &mut TestAppContext) {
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
        let trust = cx.find("chat.trust").unwrap().bounds();
        for id in ["chat.trust.accept", "chat.trust.later", "chat.trust.policy"] {
            let button = cx.find(id).unwrap().bounds();
            assert!(
                button.bottom() <= trust.bottom(),
                "{id} at {h}px: {button:?} in {trust:?}"
            );
        }
        assert_reachable(cx, "chat.send");
    }
    assert!(cx.find("chat.trust.details").is_none());
    cx.click("chat.trust.policy");
    wait_until(cx, |cx| cx.find("chat.trust.details").is_some());
    assert!(
        label(cx, "chat.trust.details")
            .is_some_and(|d| d.contains("CLAUDE.md") && d.contains("future versions"))
    );
}

#[gpui_kit::test]
fn asks_come_one_at_a_time_and_a_no_can_say_what_to_do_instead(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, ASK);
    let i = index_of(cx, "Allow Run: rm -rf build waiting");
    let solo = cx.sb.solo().display().to_string();
    cx.update(|_, cx| {
        let chat = chat::find(&solo, 0, cx).unwrap();
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items.push(Item::Ask {
                id: "second".into(),
                tool: Tool {
                    kind: Some("Bash".into()),
                    title: Some("cargo test".into()),
                    input: Some(json!({"command": "cargo test", "description": "Run the tests"})),
                    ..Tool::default()
                },
                always: None,
                questions: vec![],
                answer: Answer::Waiting,
                danger: None,
            });
            cx.notify();
        });
    });
    settle(cx);
    assert!(cx.find(("chat.ask", i)).is_some());
    assert!(cx.find(("chat.ask", i + 1)).is_none(), "it waits its turn");
    assert_eq!(
        composer(cx).focused(),
        Some(true),
        "an ask leaves the keyboard"
    );

    cx.click(("chat.ask.tell", i));
    cx.press("escape");
    assert!(cx.find("chat.ask.telling").is_none());
    assert_eq!(composer(cx).focused(), Some(true));
    cx.click(("chat.ask.tell", i));
    cx.input("say use trash instead");
    cx.press("enter");
    wait_until(cx, |cx| items(cx)[i].ends_with("denied"));
    assert_eq!(
        label(cx, ("chat.ask", i + 1)).as_deref(),
        Some("Run the tests?")
    );
    wait_for_item(cx, "You: say use trash instead");
}

#[gpui_kit::test]
fn a_workers_ask_shows_in_the_leads_chat_and_is_answered_there(cx: &mut TestAppContext) {
    use detached_core::council::marks;
    use detached_core::sessions::tasks::{self, Edit, State as TaskState};

    let mut session = String::new();
    let cx = &mut super::open_seeded_layout(cx, |sb| {
        councils_per(CouncilStart::Free)(sb);
        Preset::save(&sb.state, |p| {
            p.choices(CLAUDE.id).mode = Some("auto".into());
        })
        .unwrap();
        marks::mark_repo(&sb.state, sb.repo("app").to_str().unwrap()).unwrap();
        let set = detached_core::sessions::new_mission(&sb.state, None).unwrap();
        session = set.1.id;
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    let row_id = SharedString::from(format!("sessions.row.{session}"));
    let about_id = SharedString::from(format!("sessions.about.{session}"));
    cx.click(row_id.clone());
    wait_until(cx, |cx| {
        cx.workspace(|w, _| w.session_tab_only()) && cx.find("chat.composer").is_some()
    });

    let repo = cx.sb.repo("app").display().to_string();
    let assemble = json!({"action": "assemble", "args": {"branch": "waiting-card", "repos": [
        {"repo": repo, "base": "HEAD"}
    ]}});
    say(cx, &format!("act {assemble}"));
    wait_until(cx, |cx| cx.workspace(|w, _| !w.session_repos().is_empty()));
    idle(cx);
    let checkout = cx.workspace(|w, _| w.session_repos()[0].path.clone());

    let drop_cmd = "docker exec pg psql -U u -d postgres -c 'drop database app_task8_test'";
    let work1 = json!({"action": "work", "args": {
        "repo": checkout,
        "brief": format!("Clean test database\nfake: bash {drop_cmd}; say Cleaned up")
    }});
    let work2 = json!({"action": "work", "args": {
        "repo": checkout,
        "brief": "Stop shared cache\nfake: bash docker stop foreign-redis; say Stopped"
    }});
    let proposal = json!({"action": "mission", "args": {
        "brief": mission_fixture(&[work1.clone(), work2.clone()]),
        "requestApproval": true
    }});
    say(
        cx,
        &format!("act {}", proposal.to_string().replace(';', r"\u003b")),
    );
    wait_for_item(cx, r#""stage":"AGREED""#);
    idle(cx);

    say(
        cx,
        &format!("act {}", work1.to_string().replace(';', r"\u003b")),
    );
    wait_until(cx, |cx| cx.find("chat.waiting").is_some());
    conductor_idle(cx);
    assert_eq!(
        label(cx, "chat.waiting").as_deref(),
        Some("Delete the database app_task8_test")
    );
    let card = within(cx, "chat.waiting");
    assert!(card.contains("Clean test database"), "{card}");
    assert!(
        card.contains("It can't be brought back, and this mission did not make it."),
        "{card}"
    );
    assert!(cx.find("chat.waiting.allow.0").is_some());
    assert!(cx.find("chat.waiting.deny.0").is_some());
    assert!(cx.find("chat.waiting.next").is_none());

    // Menu tip says what is asked, and clicking the mission from Home opens its chat.
    wait_until(cx, |cx| {
        label(cx, about_id.clone())
            .is_some_and(|l| l.contains("Delete the database app_task8_test"))
    });
    cx.click("page.today");
    wait_until(cx, |cx| cx.find("chat.waiting").is_none());
    cx.click(row_id.clone());
    wait_until(cx, |cx| cx.find("chat.waiting").is_some());

    // A task whose worker waits says `Waits for you` in the panel and opens that ask on click.
    let worker_id = cx.update(|_, cx| {
        kernel::waiting::Waiting::get(cx)
            .entries()
            .find_map(|e| match &e.kind {
                kernel::waiting::Kind::Ask { session, .. } => {
                    session.upgrade()?.read(cx).id.clone()
                }
                _ => None,
            })
            .unwrap()
    });
    let ws = cx.workspace(|w, _| w.id().unwrap().to_owned());
    cx.update(|_, cx| {
        let core = kernel::core(cx);
        let mut edit = Edit::add("Clean test database".into(), TaskState::Now);
        edit.items[0].by = Some(worker_id.clone());
        tasks::log(core, &ws, &session, &edit).unwrap();
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        kernel::workset::tasks::get(cx, scope).update(cx, |r, cx| r.refresh(cx));
    });
    cx.workspace(|w, cx| w.show(Doc::SessionOverview, cx));
    wait_until(cx, |cx| {
        within(cx, ("mission.task", 1usize)).contains("Waits for you")
    });
    let task_row = within(cx, ("mission.task", 1usize));
    assert!(
        task_row.contains("Delete the database app_task8_test"),
        "{task_row}"
    );
    cx.click(("mission.task", 1usize));
    wait_until(cx, |cx| {
        cx.find("chat.waiting").is_none() && items(cx).iter().any(|item| item.ends_with("waiting"))
    });
    cx.click(row_id);
    wait_until(cx, |cx| cx.find("chat.waiting").is_some());

    // Several waiting asks stand as one card with `1 of 2` and a way to the next.
    cx.click("chat.composer");
    say(
        cx,
        // What waits for the owner is added to the last step.
        &format!(
            "act {}; say Sent",
            work2.to_string().replace(';', r"\u003b")
        ),
    );
    wait_until(cx, |cx| {
        within(cx, "chat.waiting").contains(" of 2") && cx.find("chat.waiting.next").is_some()
    });
    let first = "Delete the database app_task8_test";
    assert_eq!(label(cx, "chat.waiting").as_deref(), Some(first));
    cx.click("chat.waiting.next");
    wait_until(cx, |cx| {
        label(cx, "chat.waiting").as_deref() == Some("Stop the container foreign-redis")
    });

    // Answering both from the lead's chat lets both workers finish.
    cx.click("chat.waiting.allow.0");
    wait_until(cx, |cx| cx.find("chat.waiting.next").is_none());
    cx.click("chat.waiting.allow.0");
    wait_until(cx, |cx| cx.find("chat.waiting").is_none());
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let reports: Vec<&str> = kernel::inbox::Messages::get(cx)
                .saved
                .inboxes
                .values()
                .flat_map(|inbox| inbox.messages.iter().filter(|m| m.report))
                .map(|m| m.text.as_str())
                .collect();
            reports.iter().any(|t| t.contains("Cleaned up"))
                && reports.iter().any(|t| t.contains("Stopped"))
        })
    });
}
