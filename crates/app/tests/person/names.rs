//! Repositories of one name are told apart by their folder wherever one is named.

use detached_core::{api, sessions};

use crate::common::mission::topic;
use crate::hand::{Person, Place};

#[test]
fn two_repositories_of_one_name_are_told_apart() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let mut topic = topic(sb, &["billing/api", "shop/api"]);
        topic.open_mr(sb, 1, 7, &[]);
        of = Some(topic);
    });
    // Two lines that say just their names, and how wide the second is.
    let both = |me: &mut Person| {
        me.comes_to("the two are not told apart", |look| {
            look.answers("billing/api") && look.answers("shop/api")
        });
        let look = me.stands_still();
        let name = look.texts.iter().find(|t| t.text() == "shop/api").unwrap();
        name.bounds().size.width
    };
    let trees = |me: &mut Person, mission: &str| {
        me.menu_of(mission);
        me.press("Remove its worktrees from disk…");
        let wide = both(me);
        me.press("Cancel");
        wide
    };
    let long = "Retry payments that failed at the bank and tell the customer what happened";
    me.sees("api billing");
    me.sees("api shop");
    me.goes_to("Retry payments");
    me.sees("billing/api, shop/api · retry");
    let wide = trees(me, "Retry payments");
    me.menu_of("Retry payments");
    me.press("Rename");
    me.key("secondary-a");
    me.types(long);
    me.key("enter");
    assert_eq!(
        trees(me, long),
        wide,
        "a long name takes the place of the other"
    );
    me.press_field("Message");
    me.types("@api");
    both(me);
    me.key("escape");
    me.menu_of(long);
    me.press("Delete…");
    me.sees("billing/api: the worktree goes");
    me.sees("shop/api: the worktree and the branch retry go, the server has it");
    me.press("Cancel");
    me.key("secondary-p");
    me.types("retry");
    both(me);
    me.key("escape");
    me.key("escape");
    me.orders("Merge requests");
    me.sees("shop/api · !7");
}

#[test]
fn they_are_told_apart_in_a_workspace_that_is_not_open() {
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["billing/api", "shop/api"]);
        sessions::archive(&sb.state, &topic.ws, &topic.set.id).unwrap();
        api::save_workspace(&sb.state, "Other".into(), None).unwrap();
    });
    me.key("secondary-o");
    me.press_line("Other");
    me.sees("Add a repository");
    me.restarts();
    me.goes_to("History");
    for act in ["Remove worktrees…", "Delete…"] {
        me.press_by("Retry payments", "More");
        me.press(act);
        // Its line in the list and the one in the sheet.
        me.comes_to("the sheet has another name", |look| {
            look.times("shop/api") == 2
        });
        me.press("Cancel");
    }
}
