//! What the app may cost: how often it runs git when nothing happens, an agent works or a page
//! opens.

use detached_core::sessions;
use detached_forge_fake::Kind;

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

#[test]
fn adding_a_repository_checks_only_the_picked_repo_without_git_status() {
    let me = &mut Person::at(Place::Here, |sb| {
        let api = common::pushed(sb, "api");
        let web = common::pushed(sb, "web");
        let ui = common::pushed(sb, "ui");
        let docs = common::pushed(sb, "docs");
        let ws = common::mission::workspace(sb);
        let add = |repo: &std::path::Path, dir: &str, branch: &str| {
            let at = sb.path(dir).display().to_string();
            sb.git(repo, &["worktree", "add", "-qb", branch, &at]);
            at
        };
        let work = add(&api, "work-api", "feat");
        sessions::adopt(&sb.state, &ws, "Work", &[work]).unwrap();
        let other = add(&api, "other-api", "other");
        sessions::adopt(&sb.state, &ws, "Other", &[other]).unwrap();
        add(&web, "web-feat", "feat");
        add(&ui, "ui-extra", "extra");
        add(&docs, "docs-extra", "extra");
    });
    me.press("Work");
    me.sees("What should we work on");
    me.comes_to_rest();
    let before = me.gits().len();
    me.menu_of("Work");
    me.press("Add a repository…");
    me.press("web");
    me.sees("Use the worktree at");
    me.stands_still_for(500);
    let ran = me.gits().split_off(before);
    let all = ran.join("\n");
    let statuses = ran.iter().filter(|c| c.starts_with("git status")).count();
    let worktrees = ran.iter().filter(|c| c.starts_with("git worktree")).count();
    assert_eq!(statuses, 0, "Add a repository ran git status:\n{all}");
    assert!(
        worktrees <= 2,
        "{worktrees} worktree calls for 1 picked repo:\n{all}"
    );
}

#[test]
fn connecting_to_another_machine_does_not_fetch_council_history_until_shown() {
    let mut of = None;
    let me = &mut Person::at(Place::OtherMachine, |sb| {
        of = Some(common::mission::topic(sb, &["api"]));
        common::pushed(sb, "web");
    });
    let _topic = of;
    me.sees("Retry payments");
    me.comes_to_rest();
    let has = |cx: &gpui_kit::App, name: &str| {
        kernel::workspace::Workspace::get(cx)
            .repos()
            .iter()
            .find(|r| r.name == name)
            .and_then(|r| kernel::council::loaded_rounds(cx, &r.path))
            .is_some()
    };
    let loaded = me.cx.update(|_, cx| has(cx, "api") || has(cx, "web"));
    assert!(!loaded, "council history loaded before Councils was shown");
    me.press("Retry payments");
    me.shows_the_panel();
    me.press_tab("Mission");
    common::wait_until(&mut me.cx, |cx| cx.update(|_, cx| has(cx, "api")));
    assert!(
        !me.cx.update(|_, cx| has(cx, "web")),
        "unshown repository loaded council history"
    );
}

/// The words of a poll that finds nothing cost the server less often.
#[test]
fn home_asks_quiet_repositories_every_five_minutes() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let (forge, mut seed) = common::make_forge(sb, &sb.path("repos"));
        seed.projects[0].mrs[0].author = "maria".into();
        seed.projects[1].mrs.clear();
        forge.reset(seed);
        forge.ask_review(Kind::Gitlab, "group/app", 1, "tester");
        of = Some(forge);
    });
    let forge = of.unwrap();
    let asked = |path: &str| {
        let all = forge.requests();
        all.iter().filter(|r| r.path == path).count()
    };
    let (busy, quiet) = ("/gitlab/api/graphql", "/ghe/api/graphql");
    me.sees("Add feature");
    me.comes_to("the quiet one is not asked", |_| asked(quiet) > 0);
    me.stands_still();
    let (first, before) = (asked(busy), asked(quiet));
    for minute in 1..=4 {
        me.waits(60);
        me.comes_to("no poll in a minute", |_| asked(busy) >= first + minute);
    }
    me.stands_still();
    assert_eq!(asked(quiet), before);
    me.waits(61);
    me.comes_to("no poll in five minutes", |_| asked(quiet) > before);

    me.goes_to("History");
    me.waits(31);
    let before = asked(quiet);
    me.goes_to("Home");
    me.comes_to("Home shows what is old", |_| asked(quiet) > before);
}
