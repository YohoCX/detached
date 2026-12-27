//! What the app may cost: how often it runs git when nothing happens, an agent works or a page
//! opens.

use crate::hand::{Person, everywhere};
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
