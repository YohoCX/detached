//! What an agent asks, and what comes of the answer.

use detached_core::adapters::{BLOCK, Config, CouncilStart};
use detached_core::api;
use detached_core::git::testutil::Sandbox;
use gpui_kit::SystemNotificationResponse;
use serde_json::json;

use crate::common;
use crate::hand::{Look, Person, Place, everywhere};
use crate::work::begins_over;

const FIRST: &str = r#"Retry payments
fake: ask Bash {"command":"rm -rf build"}; say One done"#;

/// The agent asks before each change and command.
fn begins(place: Place, words: &str) -> Person {
    begins_over(place, words, "{}", |sb, _| common::step_by_step(sb))
}

everywhere!(an_act_is_allowed_once_or_for_good_or_not_at_all, |place| {
    let me = &mut begins(place, FIRST);
    let again = |me: &mut Person, done: &str| {
        let ask = r#"ask Bash {"command":"rm -rf build"}"#;
        me.says(&format!("Again\nfake: {ask}; say {done}"));
    };
    let done = |me: &mut Person, picked: &str, done: &str| {
        me.hears(done);
        me.sees(picked);
    };
    me.sees("Allow once");
    me.key("1");
    me.key("backspace");
    me.press("Allow once");
    done(me, "You allowed", "One done");
    again(me, "Two done");
    me.press("Not now");
    done(me, "You said no to", "Two done");
    again(me, "Three done");
    me.press("Always allow exactly this");
    done(me, "You always allow", "Three done");
    again(me, "Four done");
    done(me, "rm -rf build", "Four done");
});

everywhere!(
    an_act_allowed_twice_on_a_slow_line_is_answered_once,
    |place| {
        let me = &mut begins(place, FIRST);
        me.press_again_at_once("Allow once");
        me.hears("One done");
        me.stands_still();
        me.sees_no("no longer waiting");
    }
);

everywhere!(questions_are_answered_one_after_another, |place| {
    let me = &mut begins(place, "Retry payments\nfake: question two");
    me.press("Right");
    me.press("Up");
    me.press("Send answer");
    me.sees(r#"answered {"And then?":"Up","Which one?":"Right"}"#);
    me.says("And now\nfake: question two");
    me.sees("Skip all");
    me.key("1");
    me.sees("Down");
    me.press("In my own words");
    me.types("2 of them");
    me.key("enter");
    me.sees(r#"answered {"And then?":"2 of them","Which one?":"Left"}"#);
    me.says("And now\nfake: question two");
    me.press("In my own words");
    me.types("Both");
    me.key("enter");
    me.sees("Down");
    me.key("1");
    me.sees(r#"answered {"And then?":"Up","Which one?":"Both"}"#);
    me.says("And now\nfake: question two");
    me.press("Skip all");
    me.sees("answered null");
});

everywhere!(a_no_says_what_to_do_instead, |place| {
    let me = &mut begins(place, FIRST);
    me.press("Tell it what to do");
    me.types("say Took the bin");
    me.key("enter");
    me.sees("picked deny");
    me.hears("Took the bin");
});

#[test]
fn an_ask_goes_with_a_stop() {
    let me = &mut begins(Place::Here, FIRST);
    me.sees("Not now");
    me.press("Stop");
    me.sees("Not answered");
    me.sees_no("Not now");
    me.says("fake: say Still here");
    me.hears("Still here");
}

#[test]
fn an_ask_is_answered_with_the_keyboard_alone() {
    let me = &mut begins(Place::Here, FIRST);
    me.sees("Not now");
    me.goes_to("Machines");
    me.sees_no("Not now");
    me.key("secondary-j");
    me.sees("Not now");
    let held = |me: &mut Person| {
        let look = me.stands_still_for(0);
        let one = look.called("Allow once")[0].focused();
        one == Some(true)
    };
    let mut keys = 0;
    while !held(me) {
        me.key("tab");
        keys += 1;
        assert!(keys < 60, "Tab does not come to the answer");
    }
    me.key("enter");
    me.sees("picked allow");
}

#[test]
fn a_long_command_leaves_its_answers_in_reach() {
    let lines: Vec<_> = (0..60).map(|n| format!("echo {n}")).collect();
    let input = json!({"command": lines.join("\n")});
    let ask = |n| format!("Retry payments\nfake: ask Bash {input}; say {n} done");
    let me = &mut begins(Place::Here, &ask("One"));
    me.sizes(720., 480.);
    (0..4).for_each(|_| me.key("secondary-="));
    for n in ["One", "Two"] {
        let reach = |me: &mut Person| {
            me.comes_to("the answers are out of sight", |look| {
                let all = ["Allow once", "Not now"].map(|b| look.called(b));
                all.iter().all(|b| b.first().is_some_and(|b| b.visible()))
            });
        };
        reach(me);
        me.press("Allow once");
        me.hears(&format!("{n} done"));
        if n == "One" {
            me.says(&ask("Two"));
        }
    }
}

everywhere!(what_an_agent_wants_to_start_waits_for_a_yes, |place| {
    let words = "Retry payments\nfake: say Payments wait";
    let me = &mut begins_over(place, words, "{}", |sb, api| {
        common::step_by_step(sb);
        common::mark_trusted(sb, api);
        let asks = |c: &mut Config| c.council = CouncilStart::Ask;
        sb.state.change_block(BLOCK, asks).unwrap();
    });
    me.sees("Payments wait");
    let (api, web) = (me.tree("feature/mission"), me.sb.path("repos/web"));
    let council = json!({"action": "council", "args": {"repo": api, "mode": "dialectic",
        "over": {"question": "Why?"}, "intent": "i", "focus": "f"}});
    let worker = json!({"action": "work", "args": {"repo": api, "brief": "fake: say Helped"}});
    let add = json!({"action": "assemble", "args": {
        "branch": "more", "repos": [{"repo": web, "base": "HEAD"}]
    }});
    for (n, act, yes) in [
        (1, add, "Add worktrees"),
        (2, worker, "Start"),
        (3, council, "Start"),
    ] {
        let words = |what: &str| format!("Go\nfake: act {act}; say {what} {n}");
        me.says(&words("Not"));
        me.press("Not now");
        me.hears(&format!("Not {n}"));
        me.says(&words("Did"));
        me.press_by("Not now", yes);
        me.hears(&format!("Did {n}"));
    }
    me.sees("api, web");
});

everywhere!(what_workers_ask_is_answered_in_the_lead_s_chat, |place| {
    let words = "Retry payments\nfake: say Payments wait";
    let me = &mut begins_over(place, words, "{}", common::mark_trusted);
    me.sees("Payments wait");
    let api = me.tree("feature/mission");
    for (what, command, asks) in [
        (
            "Clean",
            "docker stop foreign-redis",
            "Stop the container foreign-redis",
        ),
        (
            "Drop",
            "docker rm foreign-pg",
            "Remove the container foreign-pg",
        ),
    ] {
        let brief = format!("{what} it\nfake: bash {command}; say {what} done");
        let act = json!({"action": "work", "args": {"repo": api, "brief": brief}});
        let act = act.to_string().replace(';', "\\u003b");
        me.says(&format!("{what}\nfake: act {act}; say {what} given"));
        me.hears(&format!("{what} given"));
        me.sees(asks);
    }
    me.sees(" of 2");
    me.press("Next");
    me.sees("docker rm foreign-pg");
    me.press("Allow once");
    me.sees_no(" of 2");
    me.sees("docker stop foreign-redis");
    me.press("Not now");
    me.sees("2 done");
    me.sees_no("Not now");
});

#[test]
fn a_no_to_a_worker_says_what_to_do_instead() {
    let words = "Retry payments\nfake: say Payments wait";
    let me = &mut begins_over(Place::Here, words, "{}", common::mark_trusted);
    me.sees("Payments wait");
    let api = me.tree("feature/mission");
    let brief = "Clean it\nfake: bash docker stop foreign-redis; say Cleaned";
    let act = json!({"action": "work", "args": {"repo": api, "brief": brief}});
    let act = act.to_string().replace(';', "\\u003b");
    me.says(&format!("Share it out\nfake: act {act}; say Shared"));
    me.sees("Stop the container foreign-redis");
    me.press("Add a tool");
    me.press_by("Checks", "Agents");
    me.press_page("Clean it");
    me.press("Tell it what to do");
    me.types("Stop ours alone");
    me.key("enter");
    me.sees("Refused by you: Stop ours alone");
    me.hears("Cleaned");
}

#[test]
fn an_ask_is_answered_over_the_other_apps() {
    let me = &mut begins(Place::Here, "Retry payments\nfake: say Payments wait");
    me.sees("Payments wait");
    common::start_alerts(&mut me.cx, true);
    me.says(r#"fake: ask Bash {"command":"rm -rf build"}"#);
    me.looks_away();
    me.in_the_small_window(|me| {
        me.key("1");
        me.walks_to("tab", "Allow once");
        me.key("enter");
    });
    me.sees("picked allow");
    me.says("fake: question");
    me.in_the_small_window(|me| {
        me.sees("Right");
        me.key("2");
    });
    me.sees(r#"answered {"Which one?":"Right"}"#);
    me.says("Again\nfake: question");
    me.in_the_small_window(|me| me.sees("Right"));
    me.cx.update(|w, _| w.activate_window());
    let windows = me.cx.clone();
    me.comes_to("the small window stays", |_| windows.windows().len() == 1);
    me.press("Right");
}

#[test]
fn the_keys_of_the_small_window_go_on_when_a_field_of_it_goes() {
    let me = &mut begins(Place::Here, "Retry payments\nfake: say Payments wait");
    me.sees("Payments wait");
    common::start_alerts(&mut me.cx, true);
    me.says("fake: question two");
    me.looks_away();
    me.in_the_small_window(|me| {
        me.press_by("Which one?", "In my own words");
        me.press("Right");
        me.key("1");
    });
    me.sees(r#"answered {"And then?":"Up","Which one?":"Right"}"#);
}

#[test]
fn a_chat_that_waits_says_so_while_the_person_is_away() {
    let me = &mut begins(Place::Here, "Retry payments\nfake: say Payments wait");
    me.cx.update(|w, _| w.activate_window());
    me.sees("Payments wait");
    common::start_alerts(&mut me.cx, false);
    me.says(FIRST);
    me.press("Allow once");
    me.hears("One done");
    let told = me.cx.shown_system_notifications();
    assert!(told.is_empty(), "{told:?}");
    me.says(&FIRST.replace("ask", "wait gate; ask"));
    me.goes_to("Machines");
    me.looks_away();
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("1 ask");
    assert_eq!(me.cx.windows().len(), 1);
    let told = me.cx.shown_system_notifications().remove(0);
    assert_eq!(told.title, "Claude Agent is waiting for you");
    assert!(told.body.contains("Retry payments"), "{}", told.body);
    let answer = SystemNotificationResponse {
        tag: told.tag,
        action_id: None,
    };
    me.cx.simulate_system_notification_response(answer);
    me.press("Allow once");
}

/// A person at a chat in a repository that is a folder of its own, whose settings run `hi`.
fn alone(place: Place) -> Person {
    alone_with(place, |_| ())
}

fn alone_with(place: Place, more: impl FnOnce(&Sandbox)) -> Person {
    let mut me = Person::at(place, |sb| {
        more(sb);
        let alone = sb.path("alone");
        std::fs::rename(common::repo(sb, "api"), &alone).unwrap();
        std::fs::create_dir(alone.join(".claude")).unwrap();
        runs(sb, "echo hi");
        api::add_folder(&sb.state, None, alone.display().to_string()).unwrap();
    });
    me.press("New chat");
    me.sees("Hook Stop: echo hi");
    me
}

fn hook(command: &str) -> String {
    let hook = json!({"type": "command", "command": command});
    json!({"hooks": {"Stop": [{"hooks": [hook]}]}}).to_string()
}

fn runs(sb: &Sandbox, command: &str) {
    std::fs::write(sb.path("alone/.claude/settings.json"), hook(command)).unwrap();
}

everywhere!(
    what_the_repository_of_a_mission_runs_waits_until_it_is_trusted,
    |place| {
        let words = "Retry payments\nfake: repos";
        let me = &mut begins_over(place, words, "{}", |sb, api| {
            std::fs::create_dir(api.join(".claude")).unwrap();
            sb.commit(api, ".claude/settings.json", &hook("echo hi"), "Hooks");
            sb.git(api, &["push", "-q"]);
        });
        me.sees("Trust the agent settings of api?");
        me.sees("Hook Stop: echo hi");
        me.hears("given 0 repositories");
        me.press("Not now");
        me.sees_no("Hook Stop");
        me.says("Look\nfake: say Two done");
        me.hears("Two done");
        me.sees_no("Hook Stop");
        match place {
            Place::OtherMachine => me.starts_anew_there(),
            _ => me.restarts(),
        }
        me.goes_to("Retry payments");
        me.press("Trust");
        me.sees_no("Hook Stop");
        me.says("Look\nfake: repos");
        me.hears("given 1 repositories");
        me.key("secondary-n");
        me.press("api");
        me.key("secondary-n");
        me.types("Refunds\nfake: repos");
        me.key("enter");
        me.hears("given 1 repositories");
        me.sees_no("Hook Stop");
    }
);

#[test]
fn an_agent_that_needs_trust_asks_until_it_has_it() {
    for place in [Place::Here, Place::OtherMachine] {
        let me = &mut alone_with(place, common::codex);
        me.press("Default model");
        me.press("Agent");
        me.press("Codex");
        me.press("Not now");
        me.sees_no("Hook Stop");
        me.says("Look\nacp: say Here I am");
        me.sees("Hook Stop: echo hi");
        me.press("Trust");
        if place == Place::OtherMachine {
            me.press("Put back in the box");
        }
        me.key("enter");
        me.hears("Here I am");
    }
}

#[test]
fn what_a_repository_runs_waits_until_it_is_trusted() {
    for place in [Place::Here, Place::OtherMachine] {
        let me = &mut alone(place);
        me.says("fake: settings");
        me.hears("project settings off");
        me.says("fake: wait gate; say It goes on");
        me.sees("Working");
        me.press("Trust");
        me.sees_no("Hook Stop");
        std::fs::write(me.sb.path("claude/gate"), "").unwrap();
        me.hears("It goes on");
        me.says("fake: settings");
        me.hears("project settings on");
    }
}

#[test]
fn a_repository_that_runs_something_else_is_trusted_anew() {
    for place in [Place::Here, Place::OtherMachine] {
        trusted_anew(place);
    }
}

fn trusted_anew(place: Place) {
    let me = &mut alone(place);
    let kept = me.sb.state.config_dir.join("agent-trust.json");
    std::fs::create_dir(&kept).unwrap();
    me.press("Trust");
    me.sees("Cannot save the trust");
    std::fs::remove_dir(kept).unwrap();
    me.press("Trust");
    me.sees_no("Hook Stop");
    me.says("Look\nfake: settings");
    me.hears("project settings on");
    me.restarts();
    me.goes_to("Look");
    me.says("fake: settings; say Again");
    me.hears("Again");
    me.sees_no("project settings off");
    runs(&me.sb, "echo bye");
    me.says("fake: settings");
    me.hears("project settings off");
    me.sees("Hook Stop: echo bye");
    me.press("Not now");
    me.sees_no("Hook Stop");
}

#[test]
fn a_double_click_answers_only_one_ask_and_an_ended_ask_keeps_what_was_typed() {
    let words = concat!(
        "Retry payments\nfake: ",
        r#"ask Bash {"command":"echo first"}; ask Bash {"command":"echo second"}; say Both done"#,
    );
    let me = &mut begins(Place::Here, words);
    me.sees("echo first");
    me.press("Allow once");
    me.sees("echo second");
    me.clicks_second("Allow once");
    assert!(!me.stands_still().answers("Both done"));
    me.press("Tell it what to do");
    me.types("use the cache instead");
    me.press("Stop");
    me.sees("Not answered");
    me.finds_written("use the cache instead");
    me.press_field("Message");
    me.key("secondary-a");
    me.key("backspace");

    let unsent = |me: &mut Person| {
        let look = me.stands_still();
        assert_eq!(look.called("Send answer")[0].disabled(), Some(true));
    };
    me.says("Again\nfake: question two");
    me.press("Left");
    me.sees("And then?");
    me.clicks_second("Up");
    unsent(me);
    me.press("Skip all");
    me.sees("answered null");
    // One of many is ticked and unticked as fast as one likes.
    me.says("Again\nfake: question multi");
    me.press_twice("Left");
    unsent(me);
}

/// What stands over the message box and its digits, by the keyboard alone.
#[test]
fn a_question_is_answered_with_the_keyboard() {
    let digit = |look: &Look| {
        let left = look.called("Left");
        let mut texts = look.texts.iter().filter(|t| t.text() == "1");
        texts.any(|t| {
            left.iter()
                .any(|choice| t.path().starts_with(choice.path()))
        })
    };
    let me = &mut begins(Place::Here, "Retry payments\nfake: question two");
    me.comes_to("no digit at the choice", digit);
    me.types("draft");
    me.comes_to("a digit that would only be written", |l| !digit(l));
    me.key("secondary-a");
    me.key("backspace");
    me.comes_to("the digit is not back", digit);
    me.press("In my own words");
    me.key("secondary-.");
    me.sees("Not answered");
    me.types("goes on");
    me.finds_written("goes on");
    me.key("secondary-a");
    me.key("backspace");

    me.says("fake: question multi-two");
    me.goes_to("Home");
    me.sees("Left");
    me.walks_to("tab", "Left");
    me.key("space");
    me.comes_to("Space does not pick a choice", |l| {
        l.called("Left").iter().any(|e| e.checked() == Some(true))
    });
}

everywhere!(a_worker_that_asks_is_named_by_its_brief, |place| {
    let words = "Retry payments\nfake: say Payments wait";
    let me = &mut begins_over(place, words, "{}", common::mark_trusted);
    me.sees("Payments wait");
    let brief = "Clean containers\nfake: bash docker stop foreign-redis";
    let args = json!({"repo": me.tree("feature/mission"), "brief": brief});
    let act = json!({"action": "work", "args": args});
    me.says(&format!("Clean\nfake: act {act}; say Clean given"));
    me.hears("Clean given");
    me.sees("Stop the container foreign-redis");
    if me.stands_still().buttons("Hide the panel") > 0 {
        me.press("Hide the panel");
    }
    me.comes_to("the panel stays", |l| l.buttons("Show the panel") > 0);
    let look = me.stands_still();
    assert!(look.answers("Clean containers"), "{}", look.describe());
});

everywhere!(
    a_typed_question_keeps_an_invalid_answer_in_the_form,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            common::codex(sb);
        });
        me.goes_to("Home");
        me.press("New chat");
        me.press("Default model");
        me.press("Agent");
        me.press("Codex");
        me.goes_into("Message");
        me.says("Check\nacp: elicit-types");
        me.sees("Enable strict mode?");
        me.press("In my own words");
        me.types("maybe");
        me.key("enter");
        me.sees("Enable strict mode?");
        me.sees_no("How many retries?");
        me.press("Yes");
        me.sees("How many retries?");
        me.press("In my own words");
        me.types("three");
        me.key("enter");
        me.sees("How many retries?");
        me.sees_no("Sample rate?");
        me.key("secondary-a");
        me.types("3");
        me.key("enter");
        me.sees("Sample rate?");
        me.press("In my own words");
        me.types("NaN");
        me.key("enter");
        me.sees("Sample rate?");
        me.sees_no("Any note?");
        me.key("secondary-a");
        me.types("0.5");
        me.key("enter");
        me.sees("Any note?");
        me.press("In my own words");
        me.types("ok");
        me.press("Retries");
        me.goes_into("Your answer");
        me.key("secondary-a");
        me.types("bad");
        me.cannot("Send answer");
        me.key("enter");
        me.sees("How many retries?");
        me.key("secondary-a");
        me.types("3");
        me.press("Send answer");
        me.sees(
            r#"elicit {"action":"accept","content":{"a_flag":true,"b_count":3,"c_rate":0.5,"d_note":"ok"}}"#,
        );
    }
);

#[test]
fn enter_after_an_answer_on_home_begins_no_mission() {
    let me = &mut begins(Place::Here, "Retry payments\nfake: question");
    me.goes_to("Home");
    me.types("Half written");
    me.press("In my own words");
    me.types("Both");
    me.key("enter");
    me.sees("Nothing needs you");
    me.key("enter");
    me.stands_still();
    me.comes_to("the draft has begun", |look| look.holds("Half written"));
}

everywhere!(
    questions_answered_on_home_keep_answers_and_blocked_council_says_why,
    |place| {
        let words = "Retry payments\nfake: question multi-two; say One done";
        let me = &mut begins_over(place, words, "{}", |sb, api| {
            common::step_by_step(sb);
            common::mark_trusted(sb, api);
            std::fs::create_dir(api.join(".claude")).unwrap();
            sb.commit(api, ".claude/settings.json", &hook("echo hi"), "Hooks");
            sb.git(api, &["push", "-q"]);
        });
        me.sees("Which one?");
        me.goes_to("Home");
        me.sees("Which one?");
        if place == Place::OtherMachine {
            me.loses_the_line();
            me.sees("Its machine cannot be reached");
            me.sees_no("In my own words");
            me.press("Left");
            assert!(
                me.stands_still()
                    .called("Left")
                    .iter()
                    .all(|e| e.checked() != Some(true))
            );
            me.has_the_line_again();
            me.sees("Send answer");
        }
        me.press_by("Which one?", "In my own words");
        me.types("Custom");
        me.finds_written("Custom");
        me.press_by("Which one?", "In my own words");
        me.comes_to("own words stayed checked on Home", |l| {
            !l.holds("Custom")
                && l.called("In my own words")
                    .iter()
                    .all(|e| e.checked() != Some(true))
        });
        me.press("Left");
        me.press("Up");
        me.press("Send answer");
        me.sees("Nothing needs you");
        me.goes_to("Retry payments");
        me.hears("One done");
        me.press("You answered");
        me.comes_to("answered choices missing", |l| {
            l.answers("Left") && l.answers("Up")
        });

        me.press("Not now");
        me.sees_no("Hook Stop");
        let api = me.tree("feature/mission");
        let council = json!({"action": "council", "args": {"repo": api, "mode": "dialectic",
            "over": {"question": "Why?"}, "intent": "i", "focus": "f"}});
        me.goes_into("Message");
        me.says(&format!("Check\nfake: act {council}; say Council done"));
        me.sees("Start a Council?");
        me.goes_to("Home");
        me.sees("Start a Council?");
        me.sees("Its agent settings are not accepted: accept them in the Council form first.");
        me.sees("Question: Why?");
        me.sees_no("blocked:");
        let look = me.stands_still();
        assert_eq!(look.times("Its agent settings are not accepted"), 1);
        me.press("Not now");
        me.goes_to("Retry payments");
        me.hears("Council done");
    }
);

#[test]
fn own_words_and_digits_work_across_multi_and_two_questions() {
    let me = &mut begins(Place::Here, "Retry payments\nfake: question multi");
    me.sees("Which one?");
    me.press("In my own words");
    me.types("Mine");
    me.finds_written("Mine");
    me.press("In my own words");
    me.comes_to("own words stayed checked in chat", |l| {
        !l.holds("Mine")
            && l.called("In my own words")
                .iter()
                .all(|e| e.checked() != Some(true))
    });
    me.press("Skip");
    me.sees("answered null");

    common::start_alerts(&mut me.cx, true);
    me.says("fake: question two");
    me.looks_away();
    me.in_the_small_window(|me| {
        me.press_by("Which one?", "In my own words");
        me.types("Both");
        me.key("enter");
        me.key("1");
    });
    me.sees(r#"answered {"And then?":"Up","Which one?":"Both"}"#);

    me.says("fake: question multi-two");
    me.in_the_small_window(|me| {
        me.sees("Down");
        me.key("1");
        me.comes_to("digit did not pick second question", |l| {
            l.called("Up").iter().any(|e| e.checked() == Some(true))
        });
        me.key("1");
        me.comes_to("digit did not pick first question", |l| {
            l.called("Left").iter().any(|e| e.checked() == Some(true))
        });
        me.press("Send answer");
    });
    me.sees(r#"answered {"And then?":"Up","Which one?":"Left"}"#);
}

everywhere!(
    a_worker_ask_is_answered_in_its_own_chat_during_lead_handoff,
    |place| {
        let words = "Retry payments\nfake: say Payments wait\nfake-wake: say Let owner decide";
        let me = &mut begins_over(place, words, "{}", common::mark_trusted);
        me.hears("Payments wait");
        let api = me.tree("feature/mission");
        let brief = "Clean it\nfake: ask; say Cleaned";
        let act = json!({"action": "work", "args": {"repo": api, "brief": brief}});
        let act = act.to_string().replace(';', "\\u003b");
        me.says(&format!("Share it out\nfake: act {act}; say Shared"));
        me.hears("Let owner decide");
        me.shows_the_panel();
        me.press("Add a tool");
        me.press_by("Checks", "Agents");
        me.press_page("Clean it");
        me.sees("Allow once");
        me.press("Allow once");
        me.sees_no("no longer waiting");
        me.hears("Cleaned");
        me.sees("You allowed");
    }
);

#[test]
fn the_small_window_keeps_typing_on_escape_and_updates_when_offline() {
    let me = &mut begins(Place::Here, "Retry payments\nfake: say Payments wait");
    me.sees("Payments wait");
    common::start_alerts(&mut me.cx, true);
    me.says("fake: question");
    me.looks_away();
    me.in_the_small_window(|me| {
        me.press("In my own words");
        me.types("Keep this");
        me.finds_written("Keep this");
        me.key("escape");
        assert_eq!(me.cx.windows().len(), 2);
        me.finds_written("Keep this");
        me.sees("Right");
        me.key("escape");
    });
    let windows = me.cx.clone();
    me.comes_to("the small window did not close on second Escape", |_| {
        windows.windows().len() == 1
    });
    me.press("Right");
    me.press("Send answer");
    me.sees(r#"answered {"Which one?":"Right"}"#);

    let me = &mut begins(
        Place::OtherMachine,
        "Retry payments\nfake: say Payments wait",
    );
    me.sees("Payments wait");
    common::start_alerts(&mut me.cx, true);
    me.says(FIRST);
    me.looks_away();
    me.in_the_small_window(|me| {
        me.sees("Allow once");
        me.loses_the_line();
        me.sees("Its machine cannot be reached");
        me.sees_no("Allow once");
        me.has_the_line_again();
        me.sees("Allow once");
        me.press("Allow once");
    });
    me.hears("One done");
}

everywhere!(
    an_ask_the_agent_takes_back_leaves_the_chat_and_home,
    |place| {
        let words = "Retry payments\nfake: cancel-ask gate; wait done; say Back";
        let me = &mut begins(place, words);
        me.sees("Allow once");
        me.goes_to("Home");
        me.sees("Allow once");
        std::fs::write(me.sb.path("claude/gate"), "").unwrap();
        me.sees("Nothing needs you");
        me.sees_no("Allow once");
        me.goes_to("Retry payments");
        me.sees("Not answered");
        me.sees_no("Allow once");
        std::fs::write(me.sb.path("claude/done"), "").unwrap();
        me.hears("Back");
    }
);

everywhere!(
    a_dangerous_always_button_matches_across_chat_home_popup_and_lead,
    |place| {
        let has_always = |me: &mut Person, label: &str, tip: &str| {
            let what = format!("{label:?} with tip {tip:?}");
            me.comes_to(&what, |l| {
                l.called(label)
                    .iter()
                    .any(|e| e.label() == Some(label) && e.description() == Some(tip))
            });
        };
        let words = "Retry payments\nfake: say Payments wait";
        let me = &mut begins_over(place, words, "{}", common::mark_trusted);
        me.hears("Payments wait");
        common::start_alerts(&mut me.cx, true);
        let api = me.tree("feature/mission");
        let push = format!("git -C '{}' push origin main", api.display());
        me.says(&format!("fake: bash {push}; say Pushed"));
        let push_label = "Always let it push to main in api";
        let push_tip = "From now on it may push to main in api, with no question";
        me.looks_away();
        me.in_the_small_window(|me| has_always(me, push_label, push_tip));
        me.cx.update(|w, _| w.activate_window());
        let windows = me.cx.clone();
        me.comes_to("the small window stays", |_| windows.windows().len() == 1);
        has_always(me, push_label, push_tip);
        me.goes_to("Home");
        has_always(me, push_label, push_tip);
        me.press(push_label);
        me.sees("Nothing needs you");
        me.goes_to("Retry payments");
        me.hears("Pushed");
        let config = me.sb.state.config_dir.clone();
        me.comes_to("always rule not saved", |_| {
            !detached_core::asks::Rules::read(&detached_core::settings::Settings::load(&config))
                .always
                .is_empty()
        });
        me.goes_into("Message");
        me.says(&format!("fake: bash {push}; say Pushed again"));
        me.hears("Pushed again");

        let brief = "Clean it\nfake: bash docker stop foreign-redis; say Clean done";
        let act = json!({"action": "work", "args": {"repo": api, "brief": brief}});
        let act = act.to_string().replace(';', "\\u003b");
        me.says(&format!("Clean\nfake: act {act}; say Clean given"));
        me.hears("Clean given");
        let stop_tip = "From now on it may stop programs it did not start, with no question";
        has_always(me, "Always let it", stop_tip);
        me.press("Not now");
        me.sees_no("Stop the container foreign-redis");
    }
);
