//! What a person sends reaches the agent.

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::work::{begins_over, begins_to};

everywhere!(a_message_that_waits_shows_the_picture_it_carries, |place| {
    let me = &mut begins_to(place, "Look at the page\nfake: say Looking; hang", "{}");
    me.sees("Looking");
    me.types("And at this one");
    me.pastes_a_picture();
    me.key("enter");
    me.sees("Send now");
    me.sees("Image 1");
});

#[test]
fn a_message_that_did_not_reach_the_other_machine_outlives_the_app() {
    let me = &mut begins_to(
        Place::OtherMachine,
        "Greet\nfake: in api; write hello.txt hi",
        "{}",
    );
    me.sees("1 file");
    me.types("fake: say Got it");
    me.pastes_a_picture();
    me.loses_the_line_at("enter");
    me.sees("Put back in the box");
    me.has_the_line_again();
    me.restarts();
    me.goes_to("Greet");
    me.sees("It may not have arrived");
    me.sees("image.png");
    me.press("Try again");
    me.sees("Got it");
    me.sees_no("It may not have arrived");
}

#[test]
fn a_message_that_waits_on_another_machine_comes_back_after_a_restart_and_a_stop() {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    me.types("Refunds too");
    me.key("enter");
    me.sees("Send now");
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("Send now");
    assert_eq!(me.stands_still().times("Not sent"), 0);
    me.press("Stop");
    me.sees("Not sent");
    me.press("Put back in the box");
    me.finds_written("Refunds too");
}

everywhere!(
    a_waiting_message_keeps_its_files_when_it_is_changed,
    |place| {
        let words = "Retry payments\nfake: say Payments wait; wait gate";
        let me = &mut begins_to(place, words, "{}");
        me.sees("Payments wait");
        me.types("Like this");
        me.pastes_a_picture();
        me.sees_no("Reading");
        me.key("enter");
        me.press("Like this");
        me.types(" one");
        me.press("Save");
        me.sees("Like this one");
        me.sees("Image 1");
    }
);

everywhere!(waiting_messages_are_changed_and_moved, |place| {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(place, words, "{}");
    me.sees("Payments wait");
    for words in ["Refunds too", "Say when"] {
        me.types(words);
        me.key("enter");
        me.sees(words);
    }
    me.press("Refunds too");
    me.types(" and fees");
    me.press("Save");
    me.sees("Refunds too and fees");
    me.sees_over("Refunds too and fees", "Say when");
    me.drags_to("Say when", "Refunds too and fees");
    me.sees_over("Say when", "Refunds too and fees");
    me.types("Then rest");
    me.finds_written("Then rest");
    me.press_by("Say when", "Remove");
    me.press("Undo");
    me.sees_no("Removed: Say when");
    me.sees_over("Say when", "Refunds too and fees");
});

#[test]
fn a_changed_message_comes_to_the_box_when_its_agent_is_stopped() {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(Place::Here, words, "{}");
    me.sees("Payments wait");
    me.types("Refunds too");
    me.key("enter");
    me.press("Refunds too");
    me.types(" and fees");
    me.press("Stop");
    me.finds_written("Refunds too and fees");
    me.sees_no("Edit queued message");
}

#[test]
fn a_message_taken_out_comes_to_the_box_when_its_machine_is_away() {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    me.says("Refunds too");
    me.press("Remove");
    me.sees("Undo");
    me.loses_the_line();
    me.types("Next");
    me.press("Undo");
    me.finds_written("Refunds too\nNext");
}

#[test]
fn identical_queued_messages_keep_their_own_files() {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    me.says("Check it");
    me.sees("Send now");
    me.types("Check it");
    me.pastes_a_picture();
    me.sees_no("Reading");
    me.key("enter");
    me.sees("Image 1");
    me.press_by("Image 1", "Remove");
    me.sees("Removed: Check it");
    me.press("Undo");
    me.sees("Image 1");
}

#[test]

fn a_change_that_its_machine_does_not_answer_is_not_put_in_the_box() {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    me.says("Refunds too");
    me.press("Refunds too");
    me.types(" and fees");
    me.answers_are_lost(true);
    me.press("Save");
    me.sees("The host did not confirm the outcome");
    me.sees("Edit queued message");
    me.answers_are_lost(false);
    me.press("Save");
    me.sees_no("Edit queued message");
    me.press("Remove");
    me.sees("Undo");
    me.answers_are_lost(true);
    me.press("Undo");
    me.stands_still();
    me.sees("Undo");
}

#[test]
fn a_changed_message_that_cannot_go_comes_to_the_box_with_its_files() {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    me.types("Look");
    me.pastes_a_picture();
    me.sees_no("Reading");
    me.key("enter");
    me.press("Look");
    me.types(" here");
    me.loses_the_line_at("enter");
    me.finds_written("Look here");
    me.has_the_line_again();
    me.goes_to("Retry payments");
    me.finds_written("Look here");
    me.press("Remove Image 2");
    me.key("secondary-a");
    me.key("backspace");
    me.press("Stop");
    me.sees("Not sent");
    me.sees("You: Look\nimage.png");
}

everywhere!(
    a_message_that_failed_is_sent_again_with_its_files,
    |place| {
        let me = &mut begins_over(place, TALK, "{}", |sb, _| common::step_by_step(sb));
        me.sees("Payments wait");
        me.types("Look\nfake: first death die; parts");
        me.pastes_a_picture();
        me.sees_no("Reading");
        me.key("enter");
        me.press("Restart");
        me.sees_no("Restart");
        me.press("Try again");
        me.hears("text,text,image:image/png");
    }
);

everywhere!(a_message_that_was_sent_is_changed_with_its_files, |place| {
    let me = &mut begins_to(place, TALK, "{}");
    me.sees("Payments wait");
    me.types("Look");
    me.pastes_a_picture();
    me.sees_no("Reading");
    me.key("enter");
    me.sees("Attached: Image 1");
    me.press_by("Look", "Edit");
    me.finds_written("Look");
    me.sees("Image 2");
});

const TALK: &str = "Retry payments\nfake: say Payments wait";

everywhere!(words_not_sent_yet_are_gone_on_with, |place| {
    let me = &mut begins_to(place, TALK, "{}");
    me.sees("Payments wait");
    me.types("Refunds");
    me.key("secondary-n");
    me.types("Mend");
    me.restarts();
    me.key("secondary-n");
    me.finds_written("Mend");
    me.types(" fees");
    me.finds_written("Mend fees");
    me.goes_to("Retry payments");
    me.finds_written("Refunds");
    me.types(" too");
    me.finds_written("Refunds too");
});

everywhere!(
    what_is_typed_in_a_mission_gone_to_is_for_its_agent,
    |place| {
        let me = &mut begins_to(place, TALK, "{}");
        me.sees("Payments wait");
        me.goes_to("Home");
        me.sees("Nothing needs you");
        me.goes_to("Retry payments");
        me.sees("Payments wait");
        me.types("fake: say Refunds go");
        me.key("enter");
        me.sees("Refunds go");
    }
);

everywhere!(
    a_message_to_an_agent_that_dies_at_its_start_comes_back,
    |place| {
        let me = &mut begins_to(place, TALK, r#"{"init_exit":true}"#);
        me.sees("died at initialize");
        std::fs::write(me.sb.path("claude/fake.json"), "{}").unwrap();
        // The box is on this side of the line, the message stays on the other.
        if place == Place::OtherMachine {
            me.sees("Send now");
            me.press("Restart");
        } else {
            me.finds_written("Retry payments");
            me.key("enter");
        }
        me.sees("Payments wait");
    }
);

everywhere!(
    a_message_the_agent_never_heard_waits_after_a_restart,
    |place| {
        // On another machine the agent goes on without the window.
        if place == Place::OtherMachine {
            return;
        }
        let me = &mut begins_to(place, TALK, "{}");
        me.sees("Payments wait");
        me.comes_to_rest();
        me.types("Refunds\nfake: unheard once; say Refunds go");
        me.key("enter");
        me.agent_makes("once");
        me.restarts();
        me.goes_to("Retry payments");
        me.press("Send now");
        me.sees_no("Send now");
        me.comes_to_rest();
        // One that it had heard does not come back.
        me.types("Taxes\nfake: first heard wait later");
        me.key("enter");
        me.agent_makes("heard");
        me.restarts();
        me.goes_to("Retry payments");
        me.sees("The app closed before the agent was done");
        let look = me.stands_still();
        assert_eq!(look.times("Send now"), 0, "{}", look.describe());
    }
);

everywhere!(
    the_first_message_waits_too_when_the_agent_never_heard_it,
    |place| {
        if place == Place::OtherMachine {
            return;
        }
        let words = "Refunds\nfake: unheard once; say Refunds go";
        let me = &mut begins_to(place, words, "{}");
        me.agent_makes("once");
        me.restarts();
        me.goes_to("Refunds");
        me.press("Send now");
        me.sees("Refunds go");
        assert_eq!(me.stands_still().said("Refunds"), 1);
    }
);

everywhere!(
    the_first_message_goes_to_the_next_agent_when_one_dies_with_it,
    |place| {
        let words = "Refunds\nfake: lost once; say Refunds go";
        let me = &mut begins_to(place, words, "{}");
        me.sees("Refunds go");
        assert_eq!(me.stands_still().said("Refunds"), 1);
    }
);

everywhere!(a_message_an_agent_dies_with_goes_to_the_next_one, |place| {
    let me = &mut begins_to(place, TALK, "{}");
    me.sees("Payments wait");
    me.comes_to_rest();
    me.types("Refunds\nfake: lost once; say Refunds go");
    me.key("enter");
    me.sees("Refunds go");
    me.sees_no("Continue where you left off.");
    assert_eq!(me.stands_still().said("Refunds"), 1);
});

everywhere!(
    a_turn_the_servers_did_not_answer_is_tried_again_now_or_not_at_all,
    |place| {
        const FAILS: &str = "Retry payments\nfake: api-error 529 Overloaded";
        let me = &mut begins_to(place, FAILS, "{}");
        me.sees("The turn is tried again at");
        me.sees_no("Thinking");
        me.restarts();
        me.goes_to("Retry payments");
        me.press("Try now");
        me.sees("Went on from where it stopped");
        me.comes_to_rest();
        me.types(FAILS);
        me.key("enter");
        me.press("Stop trying");
        me.sees_no("Stop trying");
        me.sees("Try again");
    }
);

fn picks_codex(me: &mut Person) {
    me.press("Default model");
    me.press("Agent");
    me.press("Codex");
    me.sees("Codex goes on from your next message");
}

everywhere!(another_agent_goes_on_with_a_chat, |place| {
    let me = &mut begins_over(place, TALK, "{}", |sb, _| common::codex(sb));
    me.sees("Payments wait");
    me.comes_to_rest();
    picks_codex(me);
    // Until then nothing has changed.
    me.restarts();
    me.press("Retry payments");
    me.sees("Payments wait");
    picks_codex(me);
    me.types("Who is it?\nacp: say Refunds go; model");
    me.key("enter");
    me.sees("Went on with Codex");
    me.sees("gpt-5.5 ");
    me.comes_to_rest();
    me.types("And now?\nacp: say All; say paid");
    me.key("enter");
    me.sees("Allpaid");
    me.comes_to_rest();
    assert_eq!(me.stands_still().times("Went on with Codex"), 1);
    me.restarts();
    me.press("Retry payments");
    me.sees("Payments wait");
    me.sees("Refunds go");
    me.sees_no("What the mission remembers");
});

everywhere!(the_way_of_working_goes_with_the_chat, |place| {
    let me = &mut begins_over(place, TALK, "{}", |sb, _| common::codex(sb));
    me.sees("Payments wait");
    me.comes_to_rest();
    picks_codex(me);
    me.press("On its own");
    me.sees_no("Plans first");
    me.press("Never asks");
    me.says("Look\nacp: model");
    me.hears("gpt-5.5 agent-full-access");
    me.comes_to_rest();
    me.press("GPT-5.5");
    me.press("Agent");
    me.press("Claude Agent");
    me.sees("Claude goes on from your next message");
    me.press("Never asks");
    me.sees("Plans first");
    me.key("escape");
    me.says("And now?\nfake: model");
    me.hears("default bypassPermissions");
    me.comes_to_rest();
    me.restarts();
    me.goes_to("Retry payments");
    me.press("Never asks");
    me.press("Plans first");
    me.sees_no("Never asks");
    picks_codex(me);
    me.sees("Codex does not offer “Plans first” here. It goes on with “Step by step”.");
    me.says("And you?\nacp: model");
    me.hears("gpt-5.5 read-only");
    me.sees("Step by step");
});

everywhere!(what_is_said_while_the_agent_changes_is_kept, |place| {
    let me = &mut begins_over(place, TALK, "{}", |sb, _| common::codex(sb));
    me.sees("Payments wait");
    me.comes_to_rest();
    picks_codex(me);
    me.types("Who is it?\nfake: say Refunds go\nacp: say Refunds go");
    me.key("enter");
    me.restarts();
    me.goes_to("Retry payments");
    if place != Place::OtherMachine {
        me.press("Send now");
    }
    me.sees("Refunds go");
    assert_eq!(me.stands_still().said("Who is it?"), 1);
});

everywhere!(the_agent_of_a_chat_takes_it_back, |place| {
    let me = &mut begins_over(place, TALK, "{}", |sb, _| common::codex(sb));
    me.sees("Payments wait");
    me.comes_to_rest();
    picks_codex(me);
    me.press("Keep Claude");
    me.types("Go on\nfake: in api; commit Nothing");
    me.key("enter");
    me.sees("commit false");
    me.sees_no("Went on with");
});

everywhere!(a_notice_covers_no_button_of_the_chat, |place| {
    let resets = detached_core::os::now_ms() / 1000 + 5000;
    let words = format!("Mend it\nfake: limited-until {resets}");
    let me = &mut begins_to(place, &words, "{}");
    me.sizes(1300., 900.);
    me.sees("Try now");
    std::fs::rename(me.sb.path("api.git"), me.sb.path("gone.git")).unwrap();
    me.press("Search or run a command");
    me.types("Fetch");
    me.key("enter");
    me.sees("Copy");
    me.press("Try now");
    me.sees_no("Try now");
});

everywhere!(what_is_written_while_a_mission_is_prepared_waits, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        std::fs::write(sb.path("repos/api/.git/worktrees"), "").unwrap();
    });
    me.press("api");
    me.key("secondary-n");
    me.types("Look around\nfake: say Looked");
    me.key("enter");
    me.sees("Could not prepare api: ");
    me.pastes_a_picture();
    me.sees_no("Reading");
    me.types("At this");
    me.key("enter");
    me.sees("You: At this\nImage 1");
    me.types("Then this\nfake: say Seen");
    me.key("enter");
    me.sees("You: Then this");
    std::fs::remove_file(me.sb.path("repos/api/.git/worktrees")).unwrap();
    me.press("Try again");
    me.hears("Seen");
});

#[test]
fn of_two_alike_the_one_that_is_changed_is_changed() {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    for n in ["1", "2"] {
        me.types("Refunds too");
        me.key("enter");
        me.sees(n);
    }
    me.sees_no("Sending…");
    me.press_by("2", "Refunds too");
    me.types(" and fees");
    me.press("Save");
    me.sees("Refunds too and fees");
    me.stands_still();
    me.restarts();
    me.goes_to("Retry payments");
    me.sees("Send now");
    me.press("Stop");
    me.sees("Not sent");
    me.sees_over("You: Refunds too", "You: Refunds too and fees");
}

#[test]
fn a_message_the_agent_has_is_not_sent_again_after_its_machine_restarts() {
    let me = &mut begins_to(Place::OtherMachine, TALK, "{}");
    me.sees("Payments wait");
    me.news_is_late();
    me.goes_to("Retry payments");
    me.answers_are_lost(true);
    me.types("Refunds too\nfake: say They go");
    me.key("enter");
    me.sees("It may not have arrived");
    // Its app may read the answer later than the agent gives it.
    me.over_there(|me| {
        me.goes_to("Retry payments");
        me.hears("They go");
    });
    me.answers_are_lost(false);
    me.starts_anew_there();
    me.goes_to("Retry payments");
    let once = me.stands_still().times("They go");
    me.press("Try again");
    me.sees_no("It may not have arrived");
    me.sees_no("Sending…");
    assert_eq!(me.stands_still().times("They go"), once);
    me.says("fake: say Next");
    me.hears("Next");
}

#[test]
fn a_message_its_machine_lost_in_a_crash_is_sent_again() {
    let words = "Retry payments\nfake: say Payments wait; wait gate";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    me.says("Refunds too");
    me.sees("1");
    me.sees_no("Sending…");
    me.crashes_there_without("chat.queue");
    me.goes_to("Retry payments");
    me.sees("It may not have arrived");
    me.press("Try again");
    me.sees_no("It may not have arrived");
    me.over_there(|me| me.sees("Refunds too"));
}

#[test]
fn a_message_after_one_that_did_not_arrive_stays_in_the_box() {
    let words = "Retry payments\nfake: say Payments wait; wait gate; say They go";
    let me = &mut begins_to(Place::OtherMachine, words, "{}");
    me.sees("Payments wait");
    me.calls_are_lost(true);
    me.says("Refunds too");
    me.sees("Sending…");
    me.says("Then this");
    me.waits(13);
    me.sees("It may not have arrived");
    me.calls_are_lost(false);
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.hears("They go");
    me.stands_still();
    me.finds_written("Then this");
    me.sees_no("You: Then this");
}

everywhere!(
    a_message_removed_twice_can_come_back_as_long_again,
    |place| {
        let words = "Retry payments\nfake: say Payments wait; wait gate";
        let me = &mut begins_to(place, words, "{}");
        me.sees("Payments wait");
        me.says("Refunds too");
        me.press("Remove");
        me.sees("Undo");
        me.waits(6);
        me.press("Undo");
        me.press("Remove");
        me.sees("Undo");
        me.waits(6);
        me.press("Undo");
        me.sees("Refunds too");
    }
);
