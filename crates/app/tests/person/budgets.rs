//! What the app may cost: how often it runs git when nothing happens, an agent works or a page
//! opens.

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
