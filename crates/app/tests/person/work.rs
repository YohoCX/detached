//! From words to merged work.

use std::path::Path;

use detached_core::git::testutil::Sandbox;

use crate::common;
use crate::hand::{Person, Place, everywhere};

pub(crate) const WORK: &str = "Retry failed payments\nfake: in api; write retry.rs pub fn retry() {}; commit Retry; say Payments wait";

/// Gives the work to an agent in one of two repositories.
fn begins(place: Place) -> Person {
    begins_with(place, "{}")
}

fn begins_with(place: Place, agent: &str) -> Person {
    begins_to(place, WORK, agent)
}

/// `agent` is how the agent behaves: the `fake.json` of `fake_claude`.
pub(crate) fn begins_to(place: Place, work: &str, agent: &str) -> Person {
    begins_over(place, work, agent, |_, _| ())
}

/// `more` puts on the disk what else there is, given the repository of the work.
pub(crate) fn begins_over(
    place: Place,
    work: &str,
    agent: &str,
    more: impl FnOnce(&Sandbox, &Path),
) -> Person {
    let mut me = Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        common::pushed(sb, "web");
        std::fs::write(sb.path("claude/fake.json"), agent).unwrap();
        more(sb, &api);
    });
    me.key("secondary-n");
    me.press("api");
    me.key("secondary-n");
    me.types(work);
    me.key("enter");
    me
}

everywhere!(a_mission_goes_from_words_to_the_main_branch, |place| {
    let me = &mut begins(place);
    me.sees("1 file");
    me.press("feature/mission");
    me.press_line("feature/mission");
    me.press_line("Merge into main");
    me.sees("1 commit to push");
    me.press("What to do with the changes");
    me.press("Push");
    me.finishes();
    me.sees("Nothing needs you");
    me.press("History");
    me.press("Retry failed payments");
    me.sees("Payments wait");
    assert_eq!(me.on_server("api", "retry.rs"), "pub fn retry() {}");
});

everywhere!(
    a_mission_closed_while_it_is_prepared_goes_on_by_itself,
    |place| {
        // The agent does not begin before the app is closed, however slow the computer.
        let me = &mut begins_with(place, r#"{"init_wait":"go"}"#);
        me.sees("Retry failed payments");
        let next = me.closes();
        std::fs::write(me.sb.path("claude/go"), "").unwrap();
        me.opens(next);
        me.goes_to("Retry failed payments");
        me.sees("1 file");
    }
);

everywhere!(
    a_mission_closed_before_its_agent_answers_goes_on_by_itself,
    |place| {
        let me = &mut begins_with(place, r#"{"init_wait":"go"}"#);
        me.sees("Starting Claude");
        me.sees_no("What should we work on in");
        let next = me.closes();
        std::fs::write(me.sb.path("claude/go"), "").unwrap();
        me.opens(next);
        me.goes_to("Retry failed payments");
        me.sees("1 file");
    }
);

everywhere!(
    work_waits_while_the_main_branch_has_changes_of_its_own,
    |place| {
        let me = &mut begins(place);
        me.sees("1 file");
        me.writes("api", "mine.txt", "mine");
        me.press("feature/mission");
        me.press_line("feature/mission");
        me.cannot("Merge into main");
        me.sees("main has changes that are not committed");
    }
);

everywhere!(a_menu_stays_open_while_the_agent_commits, |place| {
    let me = &mut begins_to(
        place,
        "Payments wait\nfake: in api; write retry.rs pub fn retry() {}; wait commit; commit Retry",
        "{}",
    );
    me.sees("1 file");
    me.press("What to do with the changes");
    me.sees("Write a commit message");
    std::fs::write(me.sb.path("claude/commit"), "").unwrap();
    me.sees("commit true");
    me.sees("Write a commit message");
    me.comes_to_rest();
    me.sees("Write a commit message");
});

everywhere!(
    a_message_for_what_is_staged_is_written_and_copied,
    |place| {
        let me = &mut begins(place);
        me.sees("1 file");
        me.types("fake: in api; write more.rs fn more() {}; stage; say Staged");
        me.key("enter");
        me.sees("Staged");
        me.press("What to do with the changes");
        me.press("Write a commit message");
        me.sees("Commit message");
        me.press("Copy");
        me.has_copied("fn more() {}");
        me.comes_to_rest();
    }
);

everywhere!(
    a_mission_archived_before_it_could_be_prepared_never_begins,
    |place| {
        let me = &mut begins_over(place, WORK, "{}", |_, api| {
            std::fs::write(api.join(".git/worktrees"), "").unwrap();
        });
        me.sees("Could not prepare api: ");
        me.press("Archive");
        me.sees("is in History");
        let next = me.closes();
        let api = me.sb.path("repos/api");
        std::fs::remove_file(api.join(".git/worktrees")).unwrap();
        me.opens(next);
        me.goes_to("Home");
        me.sees("Nothing needs you");
        me.comes_to_rest();
        let trees = me.sb.git(&api, &["worktree", "list"]);
        assert_eq!(trees.lines().count(), 1, "{trees}");
    }
);

everywhere!(
    a_message_is_not_copied_once_something_else_is_staged,
    |place| {
        let me = &mut begins(place);
        me.sees("1 file");
        me.says("fake: in api; write more.rs fn more() {}; stage; say Staged");
        me.hears("Staged");
        me.press("What to do with the changes");
        me.press("Write a commit message");
        me.press("Copy");
        me.has_copied("fn more() {}");
        let tree = me.tree("feature/mission");
        std::fs::write(tree.join("less.rs"), "fn less() {}").unwrap();
        me.sb.git(&tree, &["add", "less.rs"]);
        me.sees("The staged files have changed since.");
        me.comes_to("the old one can be copied", |look| {
            look.buttons("Copy") == 0
        });
    }
);

everywhere!(last_turn_follows_the_latest_chat_and_empty_turns, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.sizes(1600., 1000.);
    me.goes_to("Home");
    me.press("New chat");
    me.sees("What should we work on");
    me.says("First chat\nfake: in api; write first.rs fn first() {}; say First done");
    me.hears("First done");

    me.goes_to("Home");
    me.press("New chat");
    me.sees("What should we work on");
    me.says("Second chat\nfake: in web; write second.rs fn second() {}; say Second done");
    me.hears("Second done");

    me.shows_the_panel();
    me.press_tab("Changes");
    me.press("Last turn");
    me.sees("second.rs");
    assert_eq!(me.stands_still().times("first.rs"), 0);

    me.press_field("Message");
    me.says("Thanks\nfake: say Welcome");
    me.hears("Welcome");
    me.sees("The last turn changed no files.");
    assert_eq!(me.stands_still().times("second.rs"), 0);
});
