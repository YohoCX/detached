//! What is read in a chat: the steps of a turn, its answer, its files, and how it ended.

use gpui_kit::px;

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::work::{begins_over, begins_to};

const WORDS: &str = "Retry payments\nfake: say Payments wait";

const LONG: &str = "Payments **wait** for the bank.

```rust
fn retry() {}
```

| Name | Sum |
| --- | --- |
| Ann | 5 |

> Quoted words

[The page](README.md:1)

[A lost page](gone.rs)";

/// The agent has answered with the text of `LONG`.
fn answered(place: Place) -> Person {
    let words = "Retry payments\nfake: show long.md";
    let mut me = begins_over(place, words, "{}", |sb, _| {
        std::fs::write(sb.path("claude/long.md"), LONG).unwrap();
    });
    me.sees("Quoted words");
    me
}

everywhere!(the_steps_of_a_turn_unfold_to_what_they_gave, |place| {
    let me = &mut begins_to(place, WORDS, "{}");
    me.sees("Payments wait");
    me.says("Look\nfake: in api; tools; say Looked");
    me.hears("Looked");
    for again in [false, true] {
        if again {
            me.restarts();
            me.goes_to("Retry payments");
        }
        me.press("1 file, 2 commands, 1 failed");
        me.press("Run echo a");
        me.press("Copy the command");
        me.has_copied("echo a");
        me.press("Copy the code");
        me.has_copied("a");
        me.press("Run false");
        me.press_by("Edit README.md", "Copy the code");
        me.has_copied("exit 1");
    }
    me.press("Edit README.md");
    me.press("Open");
    me.press_tab("README.md");
    me.sees("hello");
});

everywhere!(an_answer_is_copied_whole_and_in_parts, |place| {
    let me = &mut answered(place);
    me.says("And now\nfake: say Second answer");
    me.hears("Second answer");
    me.press("Copy the code");
    me.has_copied("fn retry() {}");
    me.press("Copy the table");
    me.has_copied("| Ann | 5 |");
    me.press_by("Copy the table", "Copy the answer");
    me.has_copied(LONG);
    me.press_by("Send", "Copy the answer");
    me.has_copied("Second answer");
});

everywhere!(an_answer_broken_by_steps_is_copied_whole, |place| {
    let me = &mut begins_to(place, WORDS, "{}");
    me.sees("Payments wait");
    me.says("Look\nfake: in api; say First words; tools; say Last words");
    me.hears("Last words");
    me.press_by("Send", "Copy the answer");
    me.has_copied("First words\n\nLast words");
});

everywhere!(a_link_of_an_answer_opens_its_file, |place| {
    let words = "Retry payments\nfake: show long.md";
    let me = &mut begins_over(place, words, "{}", |sb, api| {
        std::fs::write(sb.path("home/notes.txt"), "home note\n").unwrap();
        sb.commit(api, "guide.txt", "first line\nsecond line\n", "guide");
        sb.commit(api, "range.txt", "first range\nsecond range\n", "range");
        sb.commit(api, "span.txt", "first span\nsecond span\n", "span");
        sb.git(api, &["push", "-q"]);
        let docs = common::repo(sb, "group/docs");
        sb.commit(&docs, "shared.txt", "shared note\n", "shared");
        let body = format!(
            "{LONG}\n\n[Of home](~/notes.txt)\n\n[By column](guide.txt:2:1)\n\n\
             [Hash range](range.txt#L2-L3)\n\n[By range](span.txt:2-3)\n\n\
             [Shared](group/docs/shared.txt)"
        );
        std::fs::write(sb.path("claude/long.md"), body).unwrap();
    });
    me.sees("Shared");
    me.press_words("A lost page");
    me.sees("Could not open file link");
    me.press_words("The page");
    me.press_tab("README.md");
    me.finds_written("hello");
    me.press_words("Of home");
    if place == Place::OtherMachine {
        me.press_tab("notes.txt");
        me.finds_written("home note");
    } else {
        me.finder_shows("notes.txt");
    }
    for (link, tab, line) in [
        ("By column", "guide.txt", "second line"),
        ("Hash range", "range.txt", "second range"),
        ("By range", "span.txt", "second span"),
    ] {
        me.press_words(link);
        me.press_tab(tab);
        me.finds_written(line);
        me.press_tab(tab);
        me.key("shift-end");
        me.key("secondary-c");
        me.has_copied(line);
    }
    me.press_words("Shared");
    me.press_tab("shared.txt");
    me.finds_written("shared note");
});

everywhere!(a_file_of_a_chat_is_shown_in_the_finder, |place| {
    let me = &mut answered(place);
    let notes = me.sb.path("notes.txt");
    std::fs::write(&notes, "one two").unwrap();
    me.pastes_files(&[notes]);
    me.says("Look\nfake: tools; say Looked");
    me.hears("Looked");
    me.press("1 file, 2 commands, 1 failed");
    let reveal = detached_app::files::REVEAL_LABEL;
    for (of, file) in [
        ("The page", "README.md"),
        ("Edit README.md", "README.md"),
        ("File 1 · notes.txt", "notes.txt"),
    ] {
        match of {
            "The page" => me.menu_of_words(of),
            _ => me.menu_of(of),
        }
        if place == Place::OtherMachine {
            me.stands_still();
            me.sees_no(reveal);
            me.key("escape");
        } else {
            me.press(reveal);
            me.finder_shows(file);
        }
    }
});

everywhere!(the_files_of_a_turn_go_back_and_forth, |place| {
    let words = "Retry payments\nfake: in api; write a.txt one; write c.txt one; say Payments wait";
    let me = &mut begins_to(place, words, "{}");
    me.sees("2 files changed");
    me.says("Refund\nfake: in api; write a.txt two; write b.txt two; say Refunds wait");
    me.hears("Refunds wait");
    let tree = me.tree("feature/mission");
    let has = |file: &str| std::fs::read_to_string(tree.join(file)).ok();
    me.comes_to("its files are not there", |look| {
        look.buttons("Restore") == 2
    });
    me.press_by("Send", "Restore");
    me.sees("Restore 2 files?");
    me.press_by("Cancel", "Restore");
    me.sees("Restored");
    assert_eq!(
        [has("a.txt").as_deref(), has("b.txt").as_deref()],
        [Some("one"), None]
    );
    me.press("Undo");
    me.press("Put back");
    let back = |file| has(file).as_deref() == Some("two");
    me.comes_to("the files did not come back", |_| {
        back("a.txt") && back("b.txt")
    });
    me.stands_still();
    me.press_by("Send", "Restore");
    me.sees("Restore 2 files?");
    std::fs::write(tree.join("b.txt"), "mine").unwrap();
    me.press_by("Cancel", "Restore");
    me.sees("nothing was done");
    me.sees("b.txt: stays: changed since the turn");
    me.sees("Restore 1 file?");
});

#[test]
fn a_turn_in_two_repositories_goes_back_in_the_one_asked() {
    let me = &mut Person::at(Place::Here, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.press("New chat");
    me.sees("What should we work on");
    me.says("Look\nfake: write api/README.md New; write web/a.txt one; say Looked");
    me.sees("1 file changed in api");
    me.sees("1 file changed in web");
    me.press_by("1 file changed in api", "Restore");
    me.press_by("Cancel", "Restore");
    me.sees("Restored");
    let has = |file: &str| std::fs::read_to_string(me.sb.path("repos").join(file)).ok();
    assert_ne!(has("api/README.md").as_deref(), Some("New"));
    assert_eq!(has("web/a.txt").as_deref(), Some("one"));
}

everywhere!(words_are_found_in_a_chat, |place| {
    let me = &mut begins_to(place, WORDS, "{}");
    me.sees("Payments wait");
    me.says("Look\nfake: tools; say The echo is back");
    me.hears("The echo is back");
    me.key("secondary-f");
    me.types("echo");
    me.sees("1 of 3");
    me.sees_no("Run echo a");
    me.key("enter");
    me.sees("2 of 3");
    me.sees("Run echo a");
    me.key("escape");
    me.sees_no("2 of 3");
});

#[test]
fn a_refused_act_is_found_once() {
    let me = &mut begins_over(Place::Here, WORDS, "{}", |sb, _| common::step_by_step(sb));
    me.sees("Payments wait");
    me.says(r#"fake: ask Bash {"command":"rm -rf build"}"#);
    me.press("Not now");
    me.sees("You said no to");
    me.key("secondary-f");
    me.types("rm -rf build");
    // What one said oneself, and the ask.
    me.sees("1 of 2");
}

everywhere!(an_answer_cut_off_says_why_and_goes_on, |place| {
    let me = &mut begins_to(place, "Retry payments\nfake: say Part; refusal", "{}");
    me.sees("Claude refused to answer this");
    assert_eq!(me.stands_still().buttons("Go on"), 0);
    me.says("Go\nfake: max-turns");
    me.sees("Claude stopped at the limit of steps in one turn");
    me.sees("Go on");
    me.says("Go\nfake: wait gate; say Half; max-tokens");
    me.sees("Stop");
    me.goes_to("Home");
    me.sees("1 agent");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees_no("1 agent");
    if place == Place::OtherMachine {
        me.starts_anew_there();
    }
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("The answer was cut off at the limit of its length");
    me.press("Go on");
    me.sees("said Go on from where you stopped.");
    me.sees_no("cut off at the limit");
});

#[test]
fn a_finished_remote_chat_is_not_shown_as_cut_off_after_restart() {
    let me = &mut begins_to(Place::OtherMachine, WORDS, "{}");
    me.sees("Payments wait");
    me.says("Finish\nfake: wait gate; say All done");
    me.sees("Stop");
    let next = me.closes();
    me.over_there(|host| {
        host.sees("1 agent");
        std::fs::write(host.sb.path("claude/gate"), "").unwrap();
        host.sees_no("1 agent");
        host.waits(31 * 60);
    });
    me.opens(next);
    me.goes_to("Retry payments");
    me.hears("All done");
    me.stands_still();
    me.sees_no("The app closed before the agent was done");
}

#[test]
fn a_chat_that_went_on_out_of_sight_opens_where_one_stopped_reading() {
    let lines = "A line of it.\n\n".repeat(80);
    let me = &mut begins_over(Place::Here, WORDS, "{}", |sb, _| {
        std::fs::write(
            sb.path("claude/long.md"),
            format!("The first line\n\n{lines}The last line"),
        )
        .unwrap();
    });
    me.sees("Payments wait");
    me.says("Tell\nfake: wait gate; show long.md");
    me.goes_to("Home");
    me.sees("1 agent");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees_no("1 agent");
    me.waits(2);
    me.goes_to("Retry payments");
    me.comes_to("the first new line is out of sight", |look| {
        look.answers("The first line") && !look.answers("The last line")
    });
    me.press("Latest");
    me.hears("The last line");
    me.sees_no("Latest");
    me.scrolls(200.);
    me.sees("Latest");
}

everywhere!(what_came_before_a_clear_is_folded, |place| {
    let me = &mut begins_to(place, WORDS, r#"{"commands": ["clear"]}"#);
    me.sees("Payments wait");
    me.types("/clear");
    me.press("/clear");
    me.key("enter");
    me.sees("Fresh start");
    me.sees_no("Payments wait");
    me.press("Show earlier");
    me.sees("Payments wait");
    me.press("Hide earlier");
    me.sees_no("Payments wait");
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("Fresh start");
    me.sees_no("Payments wait");
});

everywhere!(docs_a_turn_made_old_are_told_and_renewed, |place| {
    let words = "Retry payments\nfake: in api; write README.md New; say Payments wait";
    let me = &mut begins_over(place, words, "{}", |sb, api| {
        std::fs::create_dir(api.join("docs")).unwrap();
        let index = "- docs/readme.md \u{2014} README.md \u{2014} read when greeting.\n";
        let page = "---\ncovers: README.md\n---\n# README\n\n## Flow\nHi.\n";
        sb.commit(api, "docs/INDEX.md", index, "index");
        sb.commit(api, "docs/readme.md", page, "page");
        sb.git(api, &["push", "-q"]);
    });
    me.sees("Docs may be out of date");
    me.press("docs/readme.md");
    me.sees("Flow");
    me.press("Update them");
    me.sees("this turn changed files");
});

#[test]
fn find_unfolds_an_answered_question() {
    let me = &mut begins_over(Place::Here, WORDS, "{}", |sb, _| common::step_by_step(sb));
    me.sees("Payments wait");
    me.says("Ask\nfake: question two");
    me.press("Skip all");
    me.sees("answered null");
    me.sees_no("And then?");
    me.key("secondary-f");
    me.types("And then?");
    me.sees("1 of 1");
    me.sees("And then?");
}

#[test]
fn showing_and_hiding_earlier_messages_keeps_the_divider_in_place() {
    let long = |of: &str| {
        let lines = (1..=40).map(|n| format!("{of} paragraph {n}.\n\n"));
        lines.collect::<String>() + of + " bottom"
    };
    let words = "First question\nfake: show early.md";
    let me = &mut begins_over(Place::Here, words, r#"{"commands": ["clear"]}"#, |sb, _| {
        std::fs::write(sb.path("claude/early.md"), long("Early")).unwrap();
        std::fs::write(sb.path("claude/later.md"), long("Later")).unwrap();
    });
    me.hears("Early bottom");
    me.types("/clear");
    me.press("/clear");
    me.key("enter");
    me.sees("Fresh start");
    me.press_field("Message");
    me.says("Second question\nfake: show later.md");
    me.hears("Later bottom");
    me.scrolls(200.);
    let divider = |me: &mut Person| {
        let look = me.stands_still();
        let mut seen = look.things.iter().filter(|e| e.visible());
        let divider = seen.find(|e| e.label().is_some_and(|l| l.contains("Fresh start")));
        divider.map(|e| e.bounds().center().y)
    };
    let before = divider(me).unwrap();
    for (press, offers) in [
        ("Show earlier", "Hide earlier"),
        ("Hide earlier", "Show earlier"),
    ] {
        me.press(press);
        me.sees(offers);
        let now = divider(me);
        assert!(now.is_some_and(|y| (y - before).abs() < px(40.)), "{now:?}");
    }
}

#[test]
fn a_chat_opens_at_unread_on_fast_return_and_stays_put_behind_an_expanded_terminal() {
    let lines = "A line of it.\n\n".repeat(80);
    let me = &mut begins_over(Place::Here, WORDS, "{}", |sb, _| {
        std::fs::write(
            sb.path("claude/long.md"),
            format!("The first line\n\n{lines}The last line"),
        )
        .unwrap();
        std::fs::write(
            sb.path("claude/second.md"),
            format!("Second first line\n\n{lines}Second last line"),
        )
        .unwrap();
    });
    me.sees("Payments wait");
    me.says("Tell\nfake: wait gate; show long.md");
    me.goes_to("Home");
    me.sees("1 agent");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees_no("1 agent");
    // Return at once without waiting a second.
    me.goes_to("Retry payments");
    me.comes_to("the first new line is out of sight", |look| {
        look.answers("The first line") && !look.answers("The last line")
    });
    me.press("Latest");
    me.hears("The last line");
    me.sees_no("Latest");

    // Staying in the chat with the terminal expanded > 1 s must not trigger an unread jump.
    me.press("Terminal");
    me.press("Expand terminal");
    me.press_field("Message");
    me.says("Again\nfake: wait gate2; show second.md");
    me.sees("Working 1");
    std::fs::write(me.sb.path("claude/gate2"), "").unwrap();
    me.sees_no("Working 1");
    me.waits(2);
    me.press("Restore terminal size");
    me.hears("Second last line");
    me.sees_no("Latest");
}
