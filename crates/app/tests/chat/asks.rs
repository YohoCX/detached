//! Chat permission prompts, question cards, trust banners, and action approval card tests.

use super::*;

const HOOK: &str = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo hi"}]}]}}"#;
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
    let card_after = cx.find(("chat.item", i)).unwrap().bounds();
    assert_eq!(
        card.bottom() - next_before.bottom(),
        card_after.bottom() - next_after_hint.bottom(),
        "hint text appears beside buttons without a line of its own"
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
