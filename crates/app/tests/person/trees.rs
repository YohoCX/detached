//! The worktrees: the ones made, the ones that can go, and the ones that are gone.

use std::fs;

use detached_core::git::worktree::RECIPE;
use detached_core::store::{Kind, RepoStore};
use detached_core::{api, sessions};
use kernel::workspace::Workspace;

use crate::common::{self, mission::topic};
use crate::hand::{HOME, Person, Place, everywhere, own};
use crate::work::{WORK, begins_to};

everywhere!(only_worktrees_that_can_go_are_counted, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let mut trees = ["free", "locked", "theirs"].map(|name| {
            let at = sb.path(name).display().to_string();
            sb.git(&api, &["worktree", "add", "-qb", name, &at]);
            at
        });
        for name in ["free", "locked", "theirs"] {
            sb.commit(&sb.path(name), name, "done\n", name);
            sb.git(&api, &["merge", "-q", "--no-edit", name]);
        }
        sb.git(&api, &["worktree", "lock", &trees[1]]);
        // Another workspace over the same repository has a mission in the third.
        let other = api::save_workspace(&sb.state, "Another".into(), None).unwrap();
        let repos = sb.path("repos").display().to_string();
        api::add_folder(&sb.state, Some(other.clone()), repos).unwrap();
        let theirs = [std::mem::take(&mut trees[2])];
        sessions::adopt(&sb.state, &other, "Their work", &theirs).unwrap();
    });
    me.press("Repositories");
    me.sees("1 worktree is merged and clean");
    me.press("Review…");
    me.press("Remove");
    me.sees_no("merged and clean");
});

everywhere!(a_worktree_that_is_gone_is_made_again_at_once, |place| {
    let me = &mut begins_to(place, WORK, "{}");
    me.sees("1 file");
    me.comes_to_rest();
    std::fs::remove_dir_all(me.tree("feature/mission")).unwrap();
    me.sees("api: worktree removed");
    me.press("Make it again");
    me.sees_no("api: worktree removed");
    me.sees("1 file");
});

everywhere!(
    a_worktree_is_made_again_over_what_was_left_in_its_folder,
    |place| {
        let me = &mut begins_to(place, WORK, "{}");
        me.sees("1 file");
        me.comes_to_rest();
        let tree = me.tree("feature/mission");
        fs::remove_dir_all(&tree).unwrap();
        me.sees("api: worktree removed");
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join("draft.txt"), "wip").unwrap();
        me.press("Make it again");
        me.comes_to("the worktree is not made", |_| tree.join(".git").exists());
        let mut left = tree.clone().into_os_string();
        left.push(".left");
        let left = std::path::PathBuf::from(left);
        assert_eq!(fs::read_to_string(left.join("draft.txt")).unwrap(), "wip");
        assert!(!tree.join("draft.txt").exists());
    }
);

everywhere!(
    a_mission_goes_on_without_what_is_gone_and_keeps_the_rest,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web"]);
            fs::remove_dir_all(&topic.trees[0]).unwrap();
            let kept = sb.state.data_dir.join("workspaces").join(&topic.ws);
            let kept = kept.join("sessions").join(&topic.set.id);
            let mut set = serde_json::to_value(&topic.set).unwrap();
            set["members"][1]["stage"] = "install".into();
            fs::write(kept.join("manifest.json"), set.to_string()).unwrap();
            of = Some(topic);
        });
        me.press("Retry payments");
        me.shows_the_panel();
        me.sees("api: worktree removed");
        me.sees("web: install incomplete");
        me.sees("Repair…");
        me.press("Go on without it");
        me.sees_no("api: worktree removed");
        me.sees("web: install incomplete");
        assert!(of.unwrap().trees[1].exists());
    }
);

everywhere!(
    a_worktree_that_could_not_be_made_says_so_and_offers_only_what_helps,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web"]);
            let kept = sb.state.data_dir.join("workspaces").join(&topic.ws);
            let kept = kept.join("sessions").join(&topic.set.id);
            let mut set = serde_json::to_value(&topic.set).unwrap();
            set["members"][1]["stage"] = "pending".into();
            set["members"][1]["state"] = "provisioning".into();
            set["members"][1]["error"] = "The branch is taken".into();
            fs::write(kept.join("manifest.json"), set.to_string()).unwrap();
            let api = topic.repos[0].display().to_string();
            sb.state.exclude_repo(topic.ws.clone(), api).unwrap();
            of = Some(topic);
        });
        me.press("Retry payments");
        me.shows_the_panel();
        me.sees("api: unavailable; web: worktree not created");
        me.press("Repair…");
        me.sees("The branch is taken");
        me.comes_to("web cannot be made", |look| look.buttons("Create") == 1);
        me.comes_to("api is offered again", |look| {
            look.buttons("Create it again") == 0
        });
    }
);

everywhere!(
    a_worktree_is_made_and_removed_on_the_page_of_its_repository,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::repo(sb, "api");
            let web = common::repo(sb, "web");
            sb.commit(&web, ".gitignore", ".env\n*.log\n", "Leave these");
            fs::write(web.join(".env"), "KEY=1\n").unwrap();
            let recipe = b"copies = [\".env\"]\ninstall = \"echo one > made.log\"\n";
            let files = [(std::path::PathBuf::new(), recipe.to_vec())].into();
            let store = RepoStore::open(&sb.state, &web).unwrap();
            store
                .write(&sb.state, Kind::Recipes, RECIPE, &files)
                .unwrap();
        });
        me.press("Repositories");
        me.press("api");
        me.press_tab("Worktrees");
        me.press("Repositories");
        me.press("web");
        me.press_tab("Worktrees");
        me.press_field("Branch");
        me.types("feat");
        me.press("New worktree");
        let tree = me.sb.path("repos/worktrees/web/feat");
        me.sees("Created ");
        assert!(tree.join(".env").exists() && tree.join("made.log").exists());
        fs::write(tree.join("draft.txt"), "wip").unwrap();
        me.press("Remove…");
        me.sees("1 untracked file");
        me.press_by("Cancel", "Remove…");
        me.sees("This cannot be undone.");
        me.press("Discard and remove");
        me.sees_no("This cannot be undone.");
        me.sees_no("feat");
        assert!(!tree.exists());
    }
);

everywhere!(
    a_worktree_that_is_not_made_is_told_on_another_page,
    |place| {
        let me = &mut Person::at(place, |sb| _ = common::repo(sb, "api"));
        me.press("Repositories");
        me.press("api");
        me.press_tab("Worktrees");
        me.press_field("Branch");
        me.types("no good");
        me.press_and_at_once("New worktree", HOME);
        me.sees("no good");
        me.press("Dismiss");
        me.press("Repositories");
        me.press("api");
        me.sees("no good");
    }
);

everywhere!(a_repository_leaves_with_its_worktree_or_without, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| of = Some(topic(sb, &["api", "web", "ui"])));
    let topic = of.unwrap();
    let out = |me: &mut Person, name: &str| {
        me.press("Retry payments");
        me.menu_of("Retry payments");
        me.press("Take a repository out of the mission");
        me.press(name);
        me.sees("Its branch stays.");
    };
    out(me, "web");
    me.press("Keep the worktree, take it out of the mission");
    me.sees("2 repos");
    assert!(topic.trees[1].exists());
    out(me, "ui");
    me.press("Remove the worktree");
    me.sees("1 repo");
    assert!(!topic.trees[2].exists() && topic.trees[0].exists());
    me.press("Repositories");
    me.press("api");
    me.press_tab("Worktrees");
    me.press("Remove…");
    me.press("Remove the worktree");
    me.sees_no(&own("trees/api"));
    me.goes_to("Retry payments");
    me.sees("api: worktree removed");
});

everywhere!(a_worktree_of_another_workspace_says_whose_it_is, |place| {
    let mut tree = std::path::PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        let api = common::repo(sb, "api");
        tree = sb.path("theirs");
        let at = tree.display().to_string();
        sb.git(&api, &["worktree", "add", "-qb", "theirs", &at]);
        let other = api::save_workspace(&sb.state, "Another".into(), None).unwrap();
        let repos = sb.path("repos").display().to_string();
        api::add_folder(&sb.state, Some(other.clone()), repos).unwrap();
        sessions::adopt(&sb.state, &other, "Their work", &[at]).unwrap();
    });
    me.press("Repositories");
    me.press("api");
    me.press_tab("Worktrees");
    me.press("Remove…");
    me.sees("belongs to the mission Their work.");
    assert!(tree.exists());
});

everywhere!(a_folder_that_is_no_repository_any_more_is_let_go, |place| {
    let mut web = std::path::PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        common::repo(sb, "api");
        web = common::repo(sb, "web");
    });
    me.press("Repositories");
    me.sees("web");
    me.comes_to_rest();
    fs::write(web.join(".git/HEAD"), "garbage").unwrap();
    me.press("web");
    me.press("Remove from the list");
    me.sees("api");
    me.sees_no("web");
});

everywhere!(each_repository_shares_what_is_its_own, |place| {
    let me = &mut Person::at(place, |sb| {
        common::repo(sb, "api");
        let web = common::repo(sb, "web");
        let role = web.join(".detached/roles");
        fs::create_dir_all(&role).unwrap();
        fs::write(role.join("tester.md"), "Tests it").unwrap();
    });
    me.press("Repositories");
    me.press("web");
    me.press_tab("Sharing");
    me.press("Look");
    me.press("Accept this version");
    me.press("Keep only here");
    me.press("Share");
    me.sees("Keep only here");
    let shares = |me: &mut Person, on: bool| {
        me.comes_to("not so for new roles", |l| {
            let switch = l.called("Share new council roles");
            switch.first().is_some_and(|s| s.checked() == Some(on))
        });
    };
    me.press("Share new council roles");
    shares(me, true);
    me.press("Repositories");
    me.press("api");
    me.press_tab("Sharing");
    shares(me, false);
    me.sees_no("Keep only here");
});

everywhere!(a_broken_store_item_leaves_sharing_readable, |place| {
    let me = &mut Person::at(place, |sb| {
        let web = common::repo(sb, "web");
        let outside = sb.path("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.md"), "outside").unwrap();
        let roles = web.join(".detached/roles");
        fs::create_dir_all(&roles).unwrap();
        fs::write(roles.join("tester.md"), "Tests it").unwrap();
        detached_core::testutil::symlink_file(outside.join("secret.md"), roles.join("link.md"))
            .unwrap();
        detached_core::testutil::symlink_dir(&outside, web.join(".detached/modes")).unwrap();
    });
    me.press("Repositories");
    me.press("web");
    me.press_tab("Sharing");
    me.sees("tester.md");
    me.sees("link.md");
    me.sees("Council roles, shared — Storage paths cannot contain symlinks");
    me.sees("shared — Storage paths cannot contain symlinks");
    me.sees("Share new council roles");
    me.press("Look");
    me.press("Accept this version");
    me.sees("Keep only here");
});

everywhere!(an_orphan_worktree_that_is_merged_is_removed, |place| {
    let mut tree = std::path::PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let outside = sb.clone_pair("outside");
        tree = sb.path("repos/orphan");
        let at = tree.display().to_string();
        sb.git(&outside, &["worktree", "add", "-qb", "orphan", &at]);
        sb.commit(&tree, "done.txt", "done\n", "orphan work");
        sb.git(&outside, &["merge", "-q", "--no-edit", "orphan"]);
    });
    me.goes_to("Repositories");
    me.sees("1 worktree is merged and clean");
    me.press("Review…");
    me.press("Remove the worktree");
    me.sees_no("merged and clean");
    assert!(!tree.exists());
});

everywhere!(
    worktree_removal_sheet_stays_open_for_blocked_and_ticked_trees,
    |place| {
        let mut trees = vec![];
        let me = &mut Person::at(place, |sb| {
            trees = ["clean", "dirty", "locked", "detached"]
                .map(|name| crate::past::past(sb, name).1)
                .into();
            fs::write(trees[1].join("draft.txt"), "keep").unwrap();
            let locked_repo = sb.path("repos/locked");
            let locked_at = trees[2].display().to_string();
            sb.git(&locked_repo, &["worktree", "lock", &locked_at]);
            sb.git(&trees[3], &["checkout", "-q", "--detach"]);
        });
        me.goes_to("History");
        me.press_by("Repository", "More");
        me.press("Remove worktrees of archived…");
        me.sees("1 untracked file");
        me.sees("Locked. git worktree unlock frees it.");
        me.sees("Detached HEAD. Check out a branch before removing it.");
        me.sees_no("Looking for changes…");
        me.comes_to("only the clean one is picked", |look| {
            look.buttons("Remove 1") == 1
        });
        me.press("Remove…");
        me.press("Discard and remove");
        me.sees("Removed 1 worktree");
        assert!(!trees[1].exists());
        assert_eq!(me.stands_still().buttons("Remove 1"), 1);
        me.press("Remove 1");
        me.sees_no("Remove 1");
        let look = me.stands_still();
        assert!(
            look.says("Locked. git worktree unlock frees it.")
                && look.says("Detached HEAD. Check out a branch before removing it."),
            "{}",
            look.describe()
        );
        assert!(!trees[0].exists() && trees[2].exists() && trees[3].exists());
        me.press("Cancel");
    }
);

#[test]
fn failed_worktree_recovery_in_another_workspace_tells_instead_of_popping_over_it() {
    let mut of = None;
    let mut other_id = String::new();
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        let recipe = b"install = \"exit 1\"\n";
        let files = [(std::path::PathBuf::new(), recipe.to_vec())].into();
        let store = RepoStore::open(&sb.state, &topic.repos[0]).unwrap();
        store
            .write(&sb.state, Kind::Recipes, RECIPE, &files)
            .unwrap();
        fs::remove_dir_all(&topic.trees[0]).unwrap();
        let web = sb.clone_pair("web");
        other_id = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        api::add_folder(&sb.state, Some(other_id.clone()), web.display().to_string()).unwrap();
        of = Some(topic);
    });
    let default_id = of.unwrap().ws;
    me.press("Retry payments");
    me.shows_the_panel();
    me.sees("api: worktree removed");
    let held = me.work_waits();
    me.press("Make it again");
    me.key("secondary-o");
    me.press_line("Other");
    common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| Workspace::get(cx).id() == Some(other_id.as_str()))
    });
    drop(held);
    me.sees("Could not make worktrees for Retry payments");
    let look = me.stands_still();
    assert_eq!(
        look.buttons("Archive the mission"),
        0,
        "{}",
        look.describe()
    );
    assert_eq!(look.buttons("Retry install"), 0, "{}", look.describe());
    me.key("secondary-o");
    me.press_line("Default");
    common::wait_until(&mut me.cx, |cx| {
        cx.read(|cx| Workspace::get(cx).id() == Some(default_id.as_str()))
    });
    me.goes_to("Retry payments");
    me.sees("api: install incomplete");
    me.sees("Repair…");
    assert_eq!(me.stands_still().buttons("Archive the mission"), 0);
}

#[test]
fn worktrees_tab_reports_loading_and_recipe_errors_and_creates_on_enter() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::repo(sb, "api"));
    me.goes_to("Repositories");
    me.press("api");
    let held = me.has_no_free_thread();
    me.press_tab("Worktrees");
    me.sees("Reading the recipe…");
    assert_eq!(me.stands_still().times("No worktree.toml"), 0);
    drop(held);
    me.sees("No worktree.toml");

    me.press_field("Branch");
    me.types("by-enter");
    me.key("enter");
    me.sees("Created ");

    // Windows calls a path through a file missing, not broken.
    if cfg!(windows) {
        return;
    }
    let api = me.sb.path("repos/api");
    fs::create_dir_all(api.join(".detached")).unwrap();
    fs::write(api.join(".detached/recipes"), "not a directory").unwrap();
    me.restarts();
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Worktrees");
    me.sees("Could not read worktree.toml");
    assert_eq!(me.stands_still().times("No worktree.toml"), 0);
}
