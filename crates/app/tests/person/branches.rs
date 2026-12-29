//! The branches of a repository.

use detached_core::git::testutil::Sandbox;

use crate::common;
use crate::hand::{Person, everywhere};

/// `api` on main, with `spike` beside it, whose commit the server has as `topic`.
fn seed(sb: &Sandbox) {
    let api = common::pushed(sb, "api");
    sb.git(&api, &["checkout", "-qb", "spike"]);
    sb.commit(&api, "README.md", "spike\n", "Try it out");
    sb.git(&api, &["push", "-q", "origin", "spike:topic"]);
    sb.git(&api, &["fetch", "-q"]);
    sb.git(&api, &["checkout", "-q", "main"]);
}

fn opens(me: &mut Person) {
    me.goes_to("Repositories");
    me.press("api");
}

fn git(me: &Person, args: &[&str]) -> String {
    me.sb.git(&me.sb.path("repos/api"), args)
}

everywhere!(a_branch_is_found_or_made_by_its_name, |place| {
    let me = &mut Person::at(place, seed);
    opens(me);
    me.press("main");
    me.types("retry");
    me.press("New branch “retry”…");
    me.sees("New branch from main");
    me.key("enter");
    me.sees("Checked out retry");
    me.press("retry");
    // The branch one was on stands first.
    me.sees("Recent");
    me.key("enter");
    me.sees("Checked out main");
    me.press("main");
    me.types("topic");
    me.press_line("origin/topic");
    me.sees("Checked out topic");
    assert_eq!(
        git(me, &["rev-parse", "--abbrev-ref", "@{u}"]),
        "origin/topic"
    );
});

everywhere!(branches_are_made_and_deleted_on_their_page, |place| {
    let me = &mut Person::at(place, seed);
    opens(me);
    me.press_tab("Branches");
    me.press("New branch");
    me.types("-D");
    me.key("enter");
    me.sees("invalid name");
    me.key("secondary-a");
    me.types("later");
    me.press("Check it out");
    me.press("Create");
    me.sees("Created branch later");
    me.press_by("later", "Checkout");
    me.sees("Checked out later");
    git(me, &["branch", "outside"]);
    me.sees("outside");
    me.menu_of("outside");
    me.press("Delete");
    me.sees("Deleted branch outside");

    // Its first commit is on the server too.
    let args = ["commit-tree", "spike^{tree}", "-p", "spike", "-m", "Go on"];
    let tip = git(me, &args);
    git(me, &["branch", "-qf", "spike", &tip]);
    me.sees("Go on");
    me.menu_of("spike");
    me.press("Delete");
    me.sees("spike is not fully merged");
    // The keyboard is on Cancel.
    me.key("enter");
    me.sees_no("not fully merged");
    me.menu_of("spike");
    me.press("Delete");
    me.press("Delete anyway");
    me.sees("Deleted branch spike");

    me.menu_of("origin/topic");
    me.press("Delete on the remote…");
    me.sees("Delete topic on origin?");
    me.press("Delete on remote");
    me.sees("origin/topic is not fully merged");
    me.sees("Try it out");
    me.press("Delete anyway");
    me.sees("Deleted origin/topic on the remote");
    let there = git(me, &["ls-remote", "--heads", "origin"]);
    assert!(!there.contains("topic"), "{there}");
});

everywhere!(a_branch_is_told_which_one_it_follows, |place| {
    let me = &mut Person::at(place, seed);
    opens(me);
    me.press_tab("Branches");
    me.menu_of("spike");
    me.press("Set tracking branch…");
    me.press_line("origin/main");
    me.sees("↑1");
    me.menu_of("spike");
    me.press("Unset tracking branch");
    me.sees_no("↑1");
});

#[cfg(unix)]
#[test]
fn a_branch_changes_again_while_git_is_slow() {
    use std::os::unix::fs::PermissionsExt;
    let me = &mut Person::at(crate::hand::Place::Here, seed);
    opens(me);
    me.press_tab("Branches");
    me.menu_of("spike");
    me.press("Set tracking branch…");
    me.sees("origin/main");
    // The status is told only once `held` is gone.
    let (slow, held) = (me.sb.path("slow"), me.sb.path("held"));
    std::fs::write(&held, "").unwrap();
    let script = format!(
        "#!/bin/sh\nwhile [ -e '{}' ]; do sleep 0.05; done\nexit 1\n",
        held.display()
    );
    std::fs::write(&slow, script).unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        me,
        &["config", "core.fsmonitor", &slow.display().to_string()],
    );
    me.press_line("origin/main");
    me.sees("↑1");
    me.menu_of("spike");
    me.press("Unset tracking branch");
    std::fs::remove_file(held).unwrap();
    me.sees_no("↑1");
}

everywhere!(what_is_in_the_way_of_a_checkout_is_put_aside, |place| {
    let me = &mut Person::at(place, seed);
    me.writes("api", "README.md", "mine\n");
    opens(me);
    me.press_tab("Branches");
    me.press_by("spike", "Checkout");
    me.sees("Checked out spike, your changes did not apply cleanly");
    me.sees("1 file has conflicts");
    me.press("Copy");
    me.has_copied("Stash kept: detached: main -> spike");
    me.has_copied("Conflicts:\nREADME.md");
    me.press("Dismiss");
    me.opens_settings("General", "Updates");
    me.press("Open the log");
    me.press("Checked out spike, your changes did not apply cleanly");
    me.press("Copy");
    me.has_copied("Conflicts:\nREADME.md");
    assert!(git(me, &["stash", "list"]).contains("detached: main -> spike"));
});

everywhere!(
    a_linked_worktrees_branches_can_merge_a_missions_branch,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = crate::common::mission::topic(sb, &["api"]);
            let extra = sb.path("extra").display().to_string();
            sb.git(&topic.repos[0], &["worktree", "add", "-qb", "side", &extra]);
            of = Some(topic);
        });
        me.sees("Ready to ship");
        me.goes_to("Repositories");
        me.press("2 worktrees");
        me.press("extra");
        me.press_tab("Branches");
        me.sees("retry");
        me.stands_still();
        me.menu_of("retry");
        me.sees("Merge into main");
    }
);

everywhere!(a_branch_that_stays_says_so_where_one_is_now, |place| {
    let me = &mut Person::at(place, |sb| {
        seed(sb);
        let api = sb.path("repos/api");
        let args = ["commit-tree", "spike^{tree}", "-p", "spike", "-m", "Go on"];
        let tip = sb.git(&api, &args);
        sb.git(&api, &["branch", "-qf", "spike", tip.trim()]);
        // What the server has of `topic` stands on no other branch.
        let args = ["commit-tree", "main^{tree}", "-p", "main", "-m", "Alone"];
        let alone = sb.git(&api, &args);
        let to = format!("{}:refs/heads/topic", alone.trim());
        sb.git(&api, &["push", "-qf", "origin", &to]);
        sb.git(&api, &["fetch", "-q"]);
    });
    for (name, delete, sure) in [
        ("spike", "Delete", None),
        (
            "origin/topic",
            "Delete on the remote…",
            Some("Delete on remote"),
        ),
    ] {
        opens(me);
        me.press_tab("Branches");
        me.menu_of(name);
        let held = match sure {
            Some(sure) => {
                me.press(delete);
                let held = me.work_waits();
                me.press(sure);
                held
            }
            None => {
                let held = me.work_waits();
                me.press(delete);
                held
            }
        };
        me.goes_to("Home");
        drop(held);
        me.sees(&format!("{name} was not deleted: it is not fully merged"));
        me.sees_no("Delete anyway");
    }
    let there = git(me, &["ls-remote", "--heads", "origin"]);
    assert!(there.contains("topic"), "{there}");
});

everywhere!(a_new_branch_goes_from_where_its_sheet_was_opened, |place| {
    let me = &mut Person::at(place, seed);
    opens(me);
    me.press_tab("Branches");
    me.press("New branch");
    me.sees("New branch from main");
    git(me, &["switch", "-q", "spike"]);
    me.types("later");
    me.press("Create");
    me.sees("Checked out later");
    let at = |of: &str| git(me, &["rev-parse", of]);
    assert_eq!(at("later"), at("main"));
});

#[test]
fn cached_branches_show_no_branches_match_after_a_refresh_error() {
    let me = &mut Person::at(crate::hand::Place::Here, seed);
    opens(me);
    me.press_tab("Branches");
    me.sees("spike");

    let mut git = me.sb.path("no-git");
    let mut swap = |me: &mut Person| {
        me.cx.update(|_, cx| {
            let env = &mut kernel::core(cx).env.write().unwrap().git;
            std::mem::swap(env, &mut git);
        });
    };
    swap(me);
    me.cx.update(|_, cx| {
        let w = kernel::workspace::Workspace::get(cx);
        let scope = w.scope().clone();
        let repo = w
            .repos()
            .iter()
            .find(|r| r.name == "api")
            .unwrap()
            .path
            .clone();
        let branches = kernel::repo::branches(cx, &scope, &repo);
        branches.update(cx, |r, cx| r.refresh(cx));
    });
    me.sees("Could not refresh branches");
    me.sees("spike");

    me.goes_into("Find a branch");
    me.types("zzzz-none");
    me.sees("No branches match.");
    assert_eq!(me.stands_still().times("The branches could not be read"), 0);

    swap(me);
    me.press("Try again");
    me.sees_no("Could not refresh branches");
    me.sees("No branches match.");
}
