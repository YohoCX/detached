//! What stands around the work: the menu, the keys, the log and the limits.

use std::fs;

use detached_app::files::REVEAL_LABEL;
use detached_core::adapters::CLAUDE;
use detached_core::limits::{self, Limit};
use detached_core::logger;

use crate::common::{self, mission::topic};
use crate::hand::{Person, Place, everywhere};

#[gpui_kit::test]
fn the_menu_stays_as_one_arranged_it() {
    let me = &mut Person::at(Place::Here, |_| {});
    me.press("More");
    me.press("Customize menu");
    me.press_by("Machines", "Move to More");
    me.drags_to("History", "Repositories");
    me.sees_over("History", "Repositories");
    me.press("Done");
    me.restarts();
    me.sees_over("History", "Repositories");
    me.sees_over("Usage", "Machines");
}

#[gpui_kit::test]
fn customizing_the_menu_keeps_alt_arrows_from_switching_missions() {
    let me = &mut Person::at(Place::Here, |sb| {
        crate::past::mission(sb, "api");
        crate::past::mission(sb, "web");
    });
    me.goes_to("Home");
    me.sees("Nothing needs you");
    me.press("More");
    me.press("Customize menu");
    me.sees("Done");
    for key in ["alt-down", "alt-up"] {
        me.key(key);
        let look = me.stands_still();
        assert!(look.says("Nothing needs you"), "{key}{}", look.describe());
        assert_eq!(look.buttons("Done"), 1, "{key}{}", look.describe());
    }
    me.press_by("Machines", "Move to More");
    me.key("alt-down");
    let look = me.stands_still();
    assert!(look.says("Nothing needs you"), "{}", look.describe());
    assert_eq!(look.buttons("Done"), 1, "{}", look.describe());
    me.press("Done");
}

everywhere!(what_went_wrong_is_in_the_log, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        sb.git(
            &api,
            &["remote", "set-url", "origin", "https://localhost:1/api.git"],
        );
    });
    let log = |me: &mut Person| {
        me.press("Settings");
        me.press("Updates");
        me.press("Open the log");
    };
    me.press("Repositories");
    me.press("Fetch");
    log(me);
    me.press_by("Clear", "Fetched 0 of 1 repositories");
    me.sees("transport 'https' not allowed");
    me.restarts();
    log(me);
    me.press("Clear");
    me.sees("Nothing has gone wrong.");
});

everywhere!(
    the_log_file_is_found_on_the_machine_that_wrote_it,
    |place| {
        let me = &mut Person::at(place, |sb| drop(common::pushed(sb, "api")));
        me.opens_settings("General", "Updates");
        me.sees("Log file");
        let file = logger::path(&me.sb.state.data_dir);
        me.sees(&file.display().to_string());
        if place == Place::OtherMachine {
            me.sees_no(REVEAL_LABEL);
        } else {
            me.press(REVEAL_LABEL);
            me.finder_shows("logs/detached.log");
        }
    }
);

everywhere!(the_menu_says_when_a_limit_is_near, |place| {
    let me = &mut Person::at(place, |sb| {
        let now = detached_core::os::now() as u64 * 1000;
        let week = Limit {
            name: "Week".into(),
            used: 90.,
            resets: Some(now + 3_600_000),
            read_at: now,
            of: vec![],
            disabled: false,
        };
        limits::record(&sb.state, CLAUDE.id, None, &[week]).unwrap();
    });
    me.sees("Claude 10% left");
    me.press("Claude 10% left");
    me.sees("No agent worked in this period.");
});

everywhere!(long_lists_are_narrowed_by_typed_words, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        for n in 0..20 {
            fs::write(topic.trees[0].join(format!("src/part_{n}.rs")), "// new\n").unwrap();
        }
        of = Some(topic);
        for n in 0..14 {
            let repo = sb.path("more").join(format!("service-{n}"));
            fs::create_dir_all(&repo).unwrap();
            sb.git(&repo, &["init", "-q"]);
        }
    });
    let topic = of.unwrap();
    me.sizes(1600., 1000.);
    me.press("Repositories");
    me.press("Add");
    let more = topic.repos[0].ancestors().nth(2).unwrap().join("more");
    me.types(&more.display().to_string());
    me.key("enter");
    me.sees("Add 14");
    me.press_field("Find a repository");
    me.types("ice-13");
    me.sees_no("service-9");
    me.sees("Add 14, 13 not in sight");
    me.press("service-13");
    me.sees("Add 13, 13 not in sight");
    me.press_field("Find a repository");
    me.types("0");
    me.sees("No repository has this in its name.");
    me.key("escape");
    me.press("Retry payments");
    me.press_tab("Changes");
    me.sees("part_12.rs");
    me.press_field("Find a file");
    me.types("PART 7");
    me.sees_no("part_12.rs");
    me.press("part_7.rs");
    me.press_tab("Mission");
    me.press("All changes");
    me.sees("part_12.rs");
});

everywhere!(docs_and_history_open_and_are_searched_by_keys, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::repo(sb, "api");
        fs::create_dir_all(api.join("docs/decisions")).unwrap();
        sb.commit(
            &api,
            "docs/INDEX.md",
            "- docs/arch.md — arch — read when working on arch.\n",
            "Index",
        );
        sb.commit(&api, "docs/arch.md", "# Arch\n\nHello.\n", "Arch");
        sb.commit(
            &api,
            "docs/decisions/2026-01-01-choice.md",
            "# Choice\n\nDecided.\n",
            "Choice",
        );
        for name in ["one", "two"] {
            crate::past::past(sb, name);
        }
        crate::past::mission(sb, "live");
    });
    me.press("live work");
    me.sees("live · topic-live");
    me.key("secondary-shift-space");
    me.key("d");
    me.press("live");
    me.press("api");
    me.sees("Arch");
    me.types("choice");
    me.sees_no("Arch");
    me.key("enter");
    me.sees("Decided.");
    me.key("secondary-shift-space");
    me.key("a");
    me.sees("one work");
    me.types("two");
    me.sees_no("one work");
    me.key("enter");
    me.press("Bring back");
});
