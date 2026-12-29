//! What the app may cost: how often it runs git when nothing happens, an agent works or a page
//! opens.

use detached_core::sessions;

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::work::begins_to;

/// Does it and waits for the end; git may run `most` times.
#[track_caller]
fn costs(me: &mut Person, most: usize, does: impl FnOnce(&mut Person)) {
    let before = me.gits().len();
    does(me);
    me.stands_still_for(1500);
    let ran = me.gits().split_off(before);
    let all = ran.join("\n");
    assert!(ran.len() <= most, "{} of {most}:\n{all}", ran.len());
}

everywhere!(git_runs_no_more_often_than_it_has_to, |place| {
    let me = &mut begins_to(place, "Mend it\nfake: say Mended", "{}");
    me.sees("Mended");
    me.comes_to_rest();
    me.waits(60);
    me.stands_still_for(1500);
    // The other machine has a window of its own; its Home asks for merge requests each minute, and
    // for the ones of its two branches each five.
    let asks = if place == Place::OtherMachine { 12 } else { 0 };
    costs(me, asks, |me| me.waits(60));
    // 35, and a round more on a machine that stands still between two writes.
    costs(me, 65, |me| {
        me.types("fake: write a.txt a; commit A; say Done");
        me.key("enter");
        me.sees("Done");
    });
    costs(me, 8, |me| {
        me.goes_to("Repositories");
        me.sees("web");
        me.goes_to("Home");
        me.goes_to("Repositories");
        me.sees("web");
    });
});

#[test]
fn the_palette_waits_for_a_pause_before_asking_for_files() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.git(&api, &["checkout", "-qb", "api-next"]);
        sb.commit(&api, "next.txt", "only here\n", "Go on");
        sb.git(&api, &["checkout", "-q", "main"]);
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("Working tree");
    me.press_line("api-next");
    me.sees("next.txt");
    me.comes_to_rest();
    me.key("secondary-p");
    me.key("secondary-p");
    costs(me, 0, |me| {
        me.types("n");
        me.key("backspace");
    });
    me.types("next");
    me.sees("next.txt");
}

#[test]
fn a_save_with_twelve_missions_stays_within_budget() {
    let me = &mut Person::at(Place::Here, |sb| {
        let lines = |line: usize, words: &str| {
            (1..=20)
                .map(|n| match n == line {
                    true => format!("{words}\n"),
                    false => format!("line {n}\n"),
                })
                .collect::<String>()
        };
        let api = common::repo(sb, "api");
        sb.commit(&api, "shared.txt", &lines(0, ""), "base");
        let ws = common::mission::workspace(sb);
        for i in 0..12 {
            let name = format!("M{i:02}");
            let tree = sb.path(&name);
            let at = tree.display().to_string();
            sb.git(&api, &["worktree", "add", "-qb", &name, &at]);
            if i < 2 {
                sb.commit(&tree, "shared.txt", &lines(2, &name), &name);
            } else {
                sb.commit(&tree, &format!("peer-{i}.txt"), &name, &name);
            }
            sessions::adopt(&sb.state, &ws, &name, &[at]).unwrap();
        }
    });
    me.goes_to("M00");
    me.sees("What should we work on");
    me.sees("1 conflict in api");
    me.comes_to_rest();
    let before = me.gits().len();
    me.types("fake: in api; write a.txt a; say Done");
    me.key("enter");
    me.sees("Done");
    me.stands_still_for(1500);
    let ran = me.gits().split_off(before);
    let merges = ran.iter().filter(|c| c.contains("merge-tree")).count();
    let all = ran.join("\n");
    assert!(merges <= 4, "{merges} merge-tree runs:\n{all}");
    assert!(ran.len() <= 110, "{} of 110:\n{all}", ran.len());
}

#[test]
fn editing_an_unrelated_file_does_not_reload_open_file_or_diff_tabs() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(&api, "a.txt", "alpha\n", "add a");
        sb.commit(&api, "b.txt", "beta\n", "add b");
        std::fs::write(api.join("a.txt"), "alpha edited\n").unwrap();
        std::fs::write(api.join("b.txt"), "beta edited\n").unwrap();
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("a.txt");
    me.finds_written("alpha edited");
    me.key("secondary-d");
    me.sees("a.txt (diff)");
    me.comes_to_rest();

    let before = me.gits().len();
    me.writes("api", "b.txt", "beta edited again\n");
    let trace = me.sb.path("git.trace");
    me.comes_to("git ran after b.txt edit", |_| {
        std::fs::read_to_string(&trace).is_ok_and(|t| t.matches("built-in: ").count() > before)
    });
    me.comes_to_rest();
    let ran = me.gits().split_off(before);
    let all = ran.join("\n");
    assert!(
        ran.iter().any(|c| c.contains("status")) && !ran.iter().any(|c| c.contains("a.txt")),
        "editing b.txt should run status without reloading a.txt or its diff:\n{all}"
    );
    assert!(
        !ran.iter().any(|c| c.contains("for-each-ref")),
        "editing b.txt should not reload branches:\n{all}"
    );
}
