//! The box one writes in: what a message carries, and how its agent works.

use detached_core::backend::SlashCommand;
use detached_core::chat_settings::Preset;
use gpui_kit::test::{TestEventExt, TestWindowExt};

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::work::{begins_over, begins_to};

const WORDS: &str = "Retry payments\nfake: say Payments wait";

everywhere!(the_choices_of_a_chat_are_kept, |place| {
    let me = &mut begins_to(place, WORDS, "{}");
    me.sees("Payments wait");
    for (of, one) in [
        ("Default model", "opus"),
        ("Effort", "High"),
        ("On its own", "Plans first"),
    ] {
        me.press(of);
        me.press(one);
        me.key("escape");
    }
    for turn in 1..=2 {
        me.says(&format!("Again\nfake: model; effort; say Turn {turn}"));
        me.hears(&format!("Turn {turn}"));
        let both = ["opus plan", "effort high"];
        me.comes_to("other choices", |look| {
            both.iter().all(|way| look.times(way) == turn)
        });
        if turn == 1 {
            me.restarts();
            me.goes_to("Retry payments");
        }
    }
    me.press_by("Search or run a command", "More");
    me.press("Use these settings for new missions");
    me.key("secondary-n");
    me.says("Refund\nfake: model; effort");
    me.hears("opus plan");
    me.hears("effort high");
});

everywhere!(what_is_pasted_goes_whole_and_is_counted_on, |place| {
    let me = &mut begins_to(place, WORDS, "{}");
    me.sees("Payments wait");
    me.pastes_a_picture();
    me.sees("Image 1");
    me.says("Look\nfake: parts");
    me.hears("text,text,image:image/png");
    let notes = me.sb.path("notes.txt");
    std::fs::write(&notes, "one two").unwrap();
    me.pastes_files(&[notes]);
    me.pastes_a_picture();
    me.pastes_a_picture();
    let long: String = (0..30).map(|n| format!("line {n}\n")).collect();
    me.pastes_text(&long);
    me.sees("File 2 · notes.txt");
    me.sees("Pasted, 30 lines");
    me.sees("Image 4");
    me.press("Remove Image 3");
    me.sees_no("Image 4");
    me.says("And at these\nfake: labels; parts");
    me.hears("[File 2 · notes.txt],[Image 3]");
    me.hears("text,text,text,text,image:image/png");
    std::fs::remove_file(me.sb.path("notes.txt")).unwrap();
    me.press("File 2 · notes.txt");
    me.finds_written("one two");
    me.key("escape");
    me.points_at("Show all");
    me.press("Copy the message");
    me.has_copied("line 0\nline 1\n");
    me.has_copied("line 28\nline 29");
});

#[test]
fn what_cannot_go_holds_its_message_back() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    let (big, folder) = (me.sb.path("big.png"), me.sb.path("repos"));
    std::fs::write(&big, vec![0; (5 << 20) + 1]).unwrap();
    me.pastes_files(&[folder, big]);
    me.sees("File 1 · repos: Not a file");
    me.sees("Image 2: Over 5 MB: the agent refuses it");
    me.says("Look\nfake: say Looked");
    me.press("Remove File 1 · repos");
    me.key("enter");
    me.sees("Image 1: Over 5 MB");
    me.press("Remove Image 1");
    me.finds_written("Look");
    me.key("enter");
    me.hears("Looked");
}

#[test]
fn a_way_the_model_does_not_know_is_told_and_comes_back() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    me.press("Default model");
    me.press("old");
    me.sees("Asked for Auto, the session runs in Manual.");
    me.press("old");
    me.press("haiku");
    me.says("Look\nfake: model");
    me.hears("haiku auto");
}

everywhere!(what_is_typed_and_waits_outlives_the_app, |place| {
    let me = &mut begins_to(
        place,
        "Retry payments\nfake: say Payments wait; wait gate",
        "{}",
    );
    me.sees("Payments wait");
    me.pastes_a_picture();
    me.says("Look at this\nfake: parts");
    me.sees("Image 1");
    let notes = me.sb.path("notes.txt");
    std::fs::write(&notes, "one two").unwrap();
    me.pastes_files(&[notes]);
    me.types("Not yet sent\nfake: parts");
    me.sees("File 2 · notes.txt");
    me.restarts();
    me.goes_to("Retry payments");
    me.finds_written("Not yet sent");
    me.sees("File 2 · notes.txt");
    me.sees("Image 1");
    me.press("Send now");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.hears("text,text,image:image/png");
    me.key("enter");
    me.hears("text,text,text");
});

#[test]
fn a_file_goes_though_its_machine_began_anew_as_it_was_read() {
    let me = &mut begins_to(Place::OtherMachine, WORDS, "{}");
    me.sees("Payments wait");
    let notes = me.sb.path("notes.txt");
    std::fs::write(&notes, "one two").unwrap();
    let busy = me.has_no_free_thread();
    me.pastes_files(&[notes]);
    me.sees("notes.txt");
    me.starts_anew_there();
    drop(busy);
    me.sees("Payments wait");
    me.sees_no("Waits for its machine");
    me.says("Look\nfake: parts");
    me.hears("text,text,text");
}

#[test]
fn one_writes_on_and_sends_while_the_machine_of_a_chat_begins_anew() {
    let me = &mut begins_to(Place::OtherMachine, WORDS, "{}");
    me.sees("Payments wait");
    let notes = me.sb.path("notes.txt");
    std::fs::write(&notes, "one two").unwrap();
    let busy = me.has_no_free_thread();
    me.pastes_files(&[notes]);
    me.sees("notes.txt");
    me.types("Look");
    me.starts_anew_there_silently();
    me.sees_no("Waits for its machine");
    me.types("\nfake: parts");
    me.finds_written("Look\nfake: parts");
    me.key("enter");
    me.finds_written("Look\nfake: parts");
    me.news_comes();
    me.sees("File 1 · notes.txt");
    me.finds_written("Look\nfake: parts");
    drop(busy);
    me.hears("text,text,text");
    me.comes_to("the words are still there", |look| {
        !look.holds("fake: parts")
    });
}

#[test]
fn a_message_that_waits_does_not_go_by_itself_once_one_changes_it_or_its_chat() {
    let me = &mut begins_to(Place::OtherMachine, WORDS, "{}");
    me.sees("Payments wait");
    let waits = |me: &mut Person, change: &dyn Fn(&mut Person)| {
        me.types("fake: say Too early");
        me.starts_anew_there_silently();
        me.sees_no("Waits for its machine");
        me.key("enter");
        change(me);
        me.news_comes();
        me.sees("Payments wait");
        me.stands_still_for(700);
        me.finds_written("fake: say Too early");
        me.key("secondary-a");
        me.key("backspace");
    };
    waits(me, &|me| me.types(" or not"));
    waits(me, &|me| {
        me.press("Default model");
        me.press("opus");
    });
}

#[test]
fn a_message_that_cannot_go_now_stays_in_the_box_and_one_is_told() {
    let me = &mut begins_to(Place::OtherMachine, WORDS, "{}");
    me.sees("Payments wait");
    me.loses_the_line();
    me.sees("Waits for its machine");
    me.says("fake: say Refunds go");
    me.sees("Home cannot be reached now: the message stays in the box");
    me.has_the_line_again();
    me.sees_no("Waits for its machine");
    me.finds_written("fake: say Refunds go");
    me.key("enter");
    me.hears("Refunds go");
}

#[test]
fn a_picture_pasted_right_before_the_quit_is_kept() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    me.comes_to_rest();
    let busy = me.has_no_free_thread();
    me.pastes_a_picture();
    me.sees("Image 1");
    let next = me.closes();
    me.opens(next);
    me.goes_to("Retry payments");
    me.sees("Image 1");
    me.says("Look\nfake: parts");
    me.hears("text,text,image:image/png");
    drop(busy);
}

everywhere!(commands_and_files_are_found_by_a_few_letters, |place| {
    let me = &mut begins_over(place, WORDS, "{}", |sb, api| {
        std::fs::create_dir(api.join("src")).unwrap();
        sb.commit(api, "src/payments.rs", "", "payments");
        sb.git(api, &["push", "-q"]);
    });
    me.sees("Payments wait");
    me.types("/sec");
    me.sees_no("/review");
    me.press("/security-check");
    me.finds_written("/security-check ");
    me.types("in @paym");
    me.sees("payments.rs");
    me.key("enter");
    me.finds_written("/security-check in @src/payments.rs ");
});

#[test]
fn a_deaf_agent_is_ended_and_what_waited_comes_back() {
    let me = &mut begins_to(
        Place::Here,
        "Retry payments\nfake: say Payments wait; hang",
        "{}",
    );
    me.sees("Payments wait");
    for words in ["First after", "Second after"] {
        me.says(words);
        me.sees(words);
    }
    me.press("Stop");
    me.sees("Stopping…");
    me.finds_written("First after\n\nSecond after");
    me.waits(30);
    me.sees("its process was ended");
    me.key("secondary-a");
    me.says("fake: say Here again");
    me.hears("Here again");
}

#[test]
fn keys_stop_an_agent_and_keep_what_is_typed() {
    let me = &mut begins_to(Place::Here, WORDS, r#"{"init_wait": "go"}"#);
    me.sees("Starting Claude");
    me.types("More");
    me.key("secondary-.");
    me.finds_written("fake: say Payments wait\nMore");
    std::fs::write(me.sb.path("claude/go"), "").unwrap();
    me.key("enter");
    me.hears("Payments wait");
    me.says("Look\nfake: say Looking; hang");
    me.hears("Looking");
    me.types("Not yet");
    me.key("escape");
    me.sees("Working 1");
    me.key("secondary-.");
    me.sees_no("Working 1");
    me.finds_written("Not yet");
}

#[test]
fn what_is_said_before_the_app_has_read_its_work_begins_a_mission() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    let next = me.closes();
    me.opens_and(next, |cx| {
        cx.update(|w, cx| w.press("secondary-n", cx));
        cx.update(|w, cx| w.input("Refund\nfake: say Refunds wait", cx));
        cx.update(|w, cx| w.press("enter", cx));
    });
    me.hears("Refunds wait");
}

everywhere!(what_new_missions_start_with_is_set, |place| {
    let me = &mut begins_to(place, WORDS, "{}");
    me.sees("Payments wait");
    me.key("secondary-,");
    me.press("Agents");
    me.press("New missions");
    for (of, one) in [("Model", "opus"), ("Effort", "High")] {
        me.press(of);
        me.press(one);
    }
    me.press("Step by step");
    me.restarts();
    me.key("secondary-n");
    me.says("Refund\nfake: model; effort; say Refunds wait");
    me.hears("Refunds wait");
    me.sees("opus default");
    me.sees("effort high");
});

everywhere!(
    the_box_says_how_full_the_agent_is_and_what_is_left,
    |place| {
        let agent = r#"{"account": {"subscriptionType": "max"}, "rate_limits": {"five_hour": {"utilization": 31, "resets_at": "2099-01-01T00:00:00Z"}},
        "context":{"totalTokens":53000,"maxTokens":200000,"categories":[{"name":"System prompt","tokens":3000},{"name":"Messages","tokens":50000}]}}"#;
        let me = &mut begins_to(place, WORDS, agent);
        me.press("Context 26%");
        me.sees("53.0k of 200.0k");
        me.sees("System prompt");
        me.sees("50.0k");
        me.key("escape");
        me.press("Default model");
        me.press("Agent");
        me.sees("5-hour, 69% left");
    }
);

everywhere!(a_refused_setting_switch_is_told_and_reverts, |place| {
    let me = &mut begins_to(
        place,
        WORDS,
        r#"{"lacks":["set_model","apply_flag_settings","set_permission_mode"]}"#,
    );
    me.sees("Payments wait");
    for (i, (of, one, why)) in [
        ("Default model", "opus", "set_model"),
        ("Effort", "High", "apply_flag_settings"),
        ("On its own", "Plans first", "set_permission_mode"),
    ]
    .into_iter()
    .enumerate()
    {
        me.press(of);
        me.press(one);
        me.key("escape");
        me.comes_to(why, |look| {
            look.times("The agent kept its setting:") == i + 1 && look.times(why) > 0
        });
    }
    me.says("Check\nfake: model; effort; say Kept live");
    me.hears("Kept live");
    me.hears("default auto");
    me.sees_no("effort high");
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("Default model");
    me.sees("Effort");
    me.sees_no("High");
    me.sees("On its own");
    me.says("Again\nfake: model; effort; say Kept after");
    me.hears("Kept after");
    me.sees_no("effort high");
    me.comes_to("kept model and mode", |look| {
        look.times("default auto") == 2 || look.answers("fallback-opus auto")
    });
});

#[test]
fn a_double_click_on_remove_drops_only_one_attachment() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    me.pastes_a_picture();
    me.pastes_a_picture();
    me.sees("Image 2");
    me.press_twice("Remove Image 1");
    me.sees_no("Image 2");
    me.press("Remove Image 1");
    me.sees_no("Image 1");
}

everywhere!(
    an_empty_chat_follows_what_new_missions_start_with,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            common::codex(sb);
            let review = SlashCommand {
                name: "security-check".into(),
                description: "Check security".into(),
                hint: String::new(),
            };
            let known = |p: &mut Preset| p.choices("claude").commands = Some(vec![review]);
            Preset::save(&sb.state, known).unwrap();
        });
        me.goes_to("Home");
        me.press("New chat");
        me.sees("On its own");
        me.types("/sec");
        me.sees("/security-check");
        for _ in 0..4 {
            me.key("backspace");
        }
        me.opens_settings("Agents", "New missions");
        me.press("Agent");
        me.press("Codex");
        me.press("Step by step");
        me.has_set("Works", "Step by step");
        me.press("Back");
        me.sees("Step by step");
        me.says("Hello\nacp: say From Codex");
        me.hears("From Codex");
    }
);

#[test]
fn a_text_too_big_for_another_machine_is_told_from_a_file_that_is_no_text() {
    let me = &mut begins_to(Place::OtherMachine, WORDS, "{}");
    me.sees("Payments wait");
    let (big, bin) = (me.sb.path("big.log"), me.sb.path("raw.bin"));
    std::fs::write(&big, "a".repeat(150_000)).unwrap();
    std::fs::write(&bin, [0xff, 0xfe, 0, 1]).unwrap();
    me.pastes_files(&[big, bin]);
    me.sees("raw.bin: Attach a text file or image from this computer");
    me.sees("big.log: Over 100 KB");
}

#[test]
fn offline_and_paused_send_controls_explain_why() {
    let all_grey = |me: &mut Person, name: &str| {
        me.comes_to(&format!("{name:?} is not grey with a reason"), |l| {
            let found = l.called(name);
            !found.is_empty()
                && found.iter().all(|e| {
                    e.disabled() == Some(true) && e.description().is_some_and(|d| !d.is_empty())
                })
        });
    };

    let me = &mut begins_over(
        Place::OtherMachine,
        "Update\nfake: in api; write src/w.rs pub fn w2() {}; say Updated",
        "{}",
        |sb, api| {
            common::step_by_step(sb);
            common::write(
                api,
                [
                    (
                        "docs/INDEX.md",
                        "- docs/src.md — src — read when src changes.\n",
                    ),
                    (
                        "docs/src.md",
                        "---\ncovers:\n  - src\n---\n# src\n\n## Purpose\nWatches.\n",
                    ),
                    ("src/w.rs", "pub fn w() {}\n"),
                ],
            );
            sb.git(api, &["add", "."]);
            sb.git(api, &["commit", "-qm", "docs"]);
            sb.git(api, &["push", "-q"]);
        },
    );
    me.hears("Updated");
    me.sees("Update them");
    me.says("Run\nfake: ask Bash {\"command\":\"rm -rf build\"}");
    me.press("Tell it what to do");
    all_grey(me, "Send");
    me.press("Back");
    me.press("Not now");
    me.sees("You said no to");

    me.goes_into("Message");
    me.types("Still here");
    me.loses_the_line();
    all_grey(me, "Send");
    all_grey(me, "Update them");
    me.key("enter");
    me.finds_written("Still here");
    me.sees("Home cannot be reached now: the message stays in the box");

    me.has_the_line_again();
    me.sees_no("Waits for its machine");
    me.calls_are_lost(true);
    me.press("Update them");
    all_grey(me, "Update them");
    all_grey(me, "Send");
    me.calls_are_lost(false);

    let prep = &mut begins_over(
        Place::OtherMachine,
        "Look\nfake: say Looked",
        "{}",
        |sb, _| {
            std::fs::write(sb.path("repos/api/.git/worktrees"), "").unwrap();
        },
    );
    prep.sees("Could not prepare api: ");
    prep.comes_to("no way to try again", |l| l.buttons("Try again") > 0);
    prep.loses_the_line();
    all_grey(prep, "Try again");
}

#[test]
fn a_long_paste_replaces_the_selection_in_the_box() {
    let me = &mut begins_to(Place::Here, WORDS, "{}");
    me.sees("Payments wait");
    let long = format!(
        "{}fake: say Got it",
        (0..30).map(|n| format!("line {n}\n")).collect::<String>()
    );
    me.types("old words");
    me.key("secondary-a");
    me.pastes_text(&long);
    me.sees("Pasted, 31 lines");
    me.comes_to("the selected text stayed", |l| !l.holds("old words"));
    me.key("secondary-z");
    me.finds_written("old words");
    me.press("Remove Pasted, 31 lines");
    me.key("secondary-a");
    me.pastes_text(&long);
    me.sees("Pasted, 31 lines");
    me.key("enter");
    me.hears("Got it");
    me.sees_no("old words");
}

#[test]
fn escape_closes_the_find_bar_before_stopping_the_agent() {
    let me = &mut begins_to(Place::Here, "Look\nfake: say Looking; hang", "{}");
    me.hears("Looking");
    me.sees("Working 1");
    me.key("secondary-f");
    me.sees("Match case");
    me.goes_into("Message");
    me.key("escape");
    let look = me.stands_still();
    assert_eq!(
        look.buttons("Match case"),
        0,
        "Escape left the find bar open{}",
        look.describe()
    );
    assert!(
        look.says("Working 1"),
        "Escape stopped the agent instead of only closing find{}",
        look.describe()
    );
    me.key("escape");
    me.sees_no("Working 1");
}

#[test]
fn escaped_commands_stay_closed_and_shift_enter_adds_a_line() {
    let me = &mut begins_to(
        Place::Here,
        "Retry payments\nfake: say Payments wait; wait gate; say More; wait done",
        "{}",
    );
    me.sees("Payments wait");
    me.types("/sec");
    me.sees("/security-check");
    me.key("shift-enter");
    me.sees_no("/security-check");
    me.finds_written("/sec\n");
    me.key("backspace");
    me.sees("/security-check");
    me.key("escape");
    me.sees_no("/security-check");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.hears("More");
    let look = me.stands_still();
    assert!(
        !look.says("/security-check"),
        "escaped command list came back on chat update{}",
        look.describe()
    );
    me.key("enter");
    me.sees("/sec");
    assert_eq!(me.stands_still().times("/security-check"), 0);
    std::fs::write(me.sb.path("claude/done"), "").unwrap();
    me.hears("said /sec");
    me.types("/sec");
    me.sees("/security-check");
}

#[test]
fn composer_suggestions_leave_queued_edits_and_moved_carets_alone() {
    let me = &mut begins_over(
        Place::Here,
        "Retry payments\nfake: say Payments wait; wait gate",
        "{}",
        |sb, api| {
            std::fs::create_dir(api.join("src")).unwrap();
            sb.commit(api, "src/payments.rs", "", "payments");
            sb.git(api, &["push", "-q"]);
        },
    );
    me.sees("Payments wait");
    me.types("first line");
    me.key("shift-enter");
    me.types("second line");
    me.key("enter");
    me.sees("first line");

    me.types("/sec");
    me.sees("/security-check");
    me.key("left");
    me.sees_no("/security-check");
    me.key("tab");
    assert!(!me.stands_still().holds("/security-check"));
    me.goes_into("Message");
    me.key("secondary-a");
    me.key("backspace");

    me.types("@paym");
    me.sees("payments.rs");
    me.key("left");
    me.sees_no("payments.rs");
    me.key("tab");
    assert!(!me.stands_still().holds("src/payments.rs"));
    me.goes_into("Message");
    me.key("secondary-a");
    me.key("backspace");

    me.types("/sec");
    me.sees("/security-check");
    me.press("first line");
    me.sees("Edit queued message");
    me.sees_no("/security-check");
    me.key("up");
    me.types("!");
    me.key("down");
    me.types("?");
    me.finds_written("first line!\nsecond line?");
    me.key("tab");
    let look = me.stands_still();
    assert!(
        look.holds("/sec") && !look.holds("/security-check"),
        "Tab in queued editor accepted main composer suggestion{}",
        look.describe()
    );
    me.key("escape");
    me.sees_no("Edit queued message");
    me.finds_written("/sec");

    me.key("secondary-a");
    me.key("backspace");
    let queued_at = me.place_of("first line");
    me.cx.update(|w, cx| {
        w.input("@paym", cx);
        w.pointer_move(queued_at, None, cx);
        w.pointer_down(queued_at, gpui_kit::MouseButton::Left, cx);
        w.pointer_up(queued_at, gpui_kit::MouseButton::Left, cx);
    });
    me.sees("Edit queued message");
    me.waits(1);
    let look = me.stands_still();
    assert!(
        !look.says("payments.rs"),
        "late @-mention appeared while editing queued message{}",
        look.describe()
    );
    me.key("escape");
    me.sees_no("Edit queued message");
    me.finds_written("@paym");
}

everywhere!(
    clicking_another_queued_message_saves_the_open_edit,
    |place| {
        let me = &mut begins_to(
            place,
            "Retry payments\nfake: say Payments wait; wait gate",
            "{}",
        );
        me.sees("Payments wait");
        me.types("First queued");
        me.key("enter");
        me.sees("First queued");
        me.types("Second queued");
        me.key("enter");
        me.sees("Second queued");

        me.press("First queued");
        me.sees("Edit queued message");
        me.types(" edited");
        me.press("Second queued");
        me.sees("First queued edited");
        me.finds_written("Second queued");

        me.key("secondary-a");
        me.key("backspace");
        me.press("First queued edited");
        me.sees("Write a prompt or attach a file.");
        me.sees("Edit queued message");
        me.key("escape");
        me.sees_no("Edit queued message");

        std::fs::write(me.sb.path("claude/gate"), "").unwrap();
        me.hears("said First queued edited");
        me.hears("said Second queued");
    }
);
