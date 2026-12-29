//! The repositories themselves: their branches, history and files.

use std::path::{Path, PathBuf};

use detached_app::remote;
use detached_core::api;
use detached_core::git::testutil::Sandbox;
use kernel::doc::Doc;
use kernel::remote::Remote;
use kernel::workspace::Workspace;

use crate::common;
use crate::hand::{Person, Place, everywhere};
use crate::work::{WORK, begins_to};

everywhere!(what_is_behind_is_pulled_past_changes_of_ones_own, |place| {
    let me = &mut Person::at(place, |sb| {
        for name in ["api", "web"] {
            common::behind(sb, name);
            std::fs::write(sb.path(&format!("repos/{name}/mine.txt")), "mine").unwrap();
        }
    });
    me.goes_to("Repositories");
    me.sees("1 to pull, 1 file not committed");
    me.press("Pull 2");
    me.sees("Pulled 2 of 2 repositories");
    me.sees_no("1 to pull");
    me.sees("1 file not committed");
});

everywhere!(the_log_shows_a_commit_as_it_is_made, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.goes_to("Repositories");
    me.press("api");
    me.press("Log");
    let api = me.sb.path("repos/api");
    me.sb.commit(&api, "a.txt", "a", "Add a page");
    me.sees("Add a page");
});

everywhere!(a_page_one_reads_goes_with_the_disk, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        sb.commit(
            &api,
            "README.md",
            "# Payments\n\nThey wait.\n",
            "Say what it is",
        );
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press("README.md");
    me.sees("They wait.");
    me.writes("api", "README.md", "# Payments\n\nThey go.\n");
    me.sees("They go.");
});

everywhere!(what_was_seen_is_not_once_it_changes, |place| {
    let words = "Mend it\nfake: in api; write a.txt one; say Mended";
    let me = &mut begins_to(place, words, "{}");
    me.sees("Mended");
    me.shows_the_panel();
    me.press_tab("Changes");
    me.press("Mark as seen");
    // Beside the file and under the answer.
    me.comes_to("its lines are not counted", |look| look.times("+1") == 2);
    me.sees("Mark as not seen");
    let tree = me.tree("feature/mission");
    std::fs::write(tree.join("a.txt"), "one\ntwo\n").unwrap();
    me.sees("Mark as seen");
});

/// `git` that is to stop in the middle.
fn stops(sb: &Sandbox, repo: &Path, args: &[&str]) {
    let env = sb.state.env();
    let mut git = std::process::Command::new(&env.git);
    let vars = env.vars.iter().map(|(k, v)| (k, v));
    let done = git.current_dir(repo).envs(vars).args(args).output();
    assert!(!done.unwrap().status.success(), "git {args:?} went through");
}

fn ahead(sb: &Sandbox, name: &str) -> PathBuf {
    let at = common::pushed(sb, name);
    sb.commit(&at, "mine.txt", "mine\n", "Mine");
    at
}

fn worktree(sb: &Sandbox, repo: &Path, name: &str) -> PathBuf {
    let at = sb.path(name);
    let to = at.display().to_string();
    sb.git(repo, &["worktree", "add", "-qb", name, &to]);
    at
}

everywhere!(every_repository_says_how_it_stands, |place| {
    let me = &mut Person::at(place, |sb| {
        common::behind(sb, "acme/api");
        ahead(sb, "acme/web");
        let lib = common::repo(sb, "beta/api");
        std::fs::write(lib.join("new.txt"), "new").unwrap();
        let infra = common::repo(sb, "beta/infra");
        sb.git(&infra, &["checkout", "-q", "--detach"]);
        let docs = common::repo(sb, "beta/docs");
        for name in ["quiet", "stuck"] {
            worktree(sb, &docs, name);
        }
        sb.commit(&docs, "README.md", "main\n", "Main");
        sb.commit(&sb.path("stuck"), "README.md", "stuck\n", "Stuck");
        stops(sb, &sb.path("stuck"), &["merge", "main"]);
    });
    me.goes_to("Repositories");
    for says in [
        "1 to pull",
        "1 to push",
        "1 file not committed",
        "no branch",
    ] {
        me.sees(says);
    }
    // What is stuck shows by itself.
    me.sees("a merge is not finished, 1 file has conflicts");
    me.press("Needs a hand 2");
    me.sees_no("1 to push");
    me.sees("infra");
    me.press("Needs a hand 2");
    me.sees("1 to push");
    me.press("2 worktrees");
    me.sees_no("quiet");
    me.press("acme");
    me.sees_no("1 to pull");
    me.restarts();
    me.goes_to("Repositories");
    me.sees("no branch");
    me.sees_no("1 to pull");
    me.press("acme");
    me.sees("1 to pull");
});

everywhere!(
    all_are_fetched_and_pulled_and_each_says_how_it_went,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::behind(sb, "api");
            common::behind(sb, "web");
            sb.commit(&sb.path("repos/web"), "mine.txt", "mine\n", "Mine");
            let lost = common::repo(sb, "lost");
            let nowhere = sb.path("nowhere.git").display().to_string();
            sb.git(&lost, &["remote", "add", "origin", &nowhere]);
        });
        me.goes_to("Repositories");
        me.press("Pull 1");
        me.sees("Pulled 1 of 1 repositories");
        me.sees("1 to pull, 1 to push");
        me.press("Fetch");
        me.sees("Fetched 2 of 3 repositories");
        me.sees("the remote is unreachable");
        me.menu_of("web");
        me.press_by("Branches", "Pull");
        me.sees("Diverged (↑1 ↓1), not updated");
    }
);

everywhere!(a_failed_sync_clears_once_mended, |place| {
    let me = &mut Person::at(place, |sb| {
        common::behind(sb, "web");
        sb.commit(&sb.path("repos/web"), "mine.txt", "mine\n", "Mine");
        let lost = common::repo(sb, "lost");
        let nowhere = sb.path("nowhere.git").display().to_string();
        sb.git(&lost, &["remote", "add", "origin", &nowhere]);
    });
    me.goes_to("Repositories");
    me.press("Fetch");
    me.sees("the remote is unreachable");
    me.sees("Needs a hand 1");
    me.menu_of("web");
    me.press_by("Branches", "Pull");
    me.sees("Diverged (↑1 ↓1), not updated");
    me.sees("Needs a hand 2");
    let web = me.sb.path("repos/web");
    me.sb.git(&web, &["reset", "--hard", "origin/main"]);
    me.sees("Needs a hand 1");
    let lost = me.sb.path("repos/lost");
    let origin = me.sb.path("web.git").display().to_string();
    me.sb.git(&lost, &["remote", "set-url", "origin", &origin]);
    me.menu_of("lost");
    me.press_by("Branches", "Fetch");
    me.sees_no("Needs a hand 1");
    me.press("Needs a hand");
    me.sees("Nothing needs a hand.");
});

everywhere!(a_fetch_that_hangs_is_seen_and_stopped, |place| {
    // Takes connections and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let me = &mut Person::at(place, |sb| {
        common::repo(sb, "api");
        let web = common::repo(sb, "web");
        let url = format!("http://{}/web.git", silent.local_addr().unwrap());
        sb.git(&web, &["remote", "add", "origin", &url]);
        sb.git(&web, &["config", "remote.origin.proxy", ""]);
    });
    me.goes_to("Repositories");
    me.press("Fetch");
    me.sees("Fetching 1 of 2");
    me.press_by("Fetch web", "Stop");
    me.sees("Fetched 1 of 2 repositories");
    me.sees_no("Fetching");
});

everywhere!(a_pull_asked_for_during_a_fetch_says_why_not, |place| {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let me = &mut Person::at(place, |sb| {
        common::behind(sb, "api");
        let web = common::repo(sb, "web");
        let url = format!("http://{}/web.git", silent.local_addr().unwrap());
        sb.git(&web, &["remote", "add", "origin", &url]);
        sb.git(&web, &["config", "remote.origin.proxy", ""]);
    });
    me.goes_to("Repositories");
    me.press("Fetch");
    me.sees("Fetching 1 of 2");
    me.orders("Pull all repositories");
    me.sees("Fetch all is still running");
});

everywhere!(branches_gone_from_the_servers_are_forgotten, |place| {
    let me = &mut Person::at(place, |sb| {
        for name in ["api", "web"] {
            let at = common::pushed(sb, name);
            sb.git(&at, &["push", "-q", "origin", "main:old"]);
            sb.git(&at, &["fetch", "-q"]);
            sb.git(&sb.path(&format!("{name}.git")), &["branch", "-D", "old"]);
        }
    });
    me.goes_to("Repositories");
    me.press_by("Add", "More");
    me.press("Forget branches gone from the servers");
    me.sees("Pruned 2 of 2 repositories");
    common::repo(&me.sb, "later");
    me.press_by("Add", "More");
    me.press("Look for repositories again");
    me.press("api");
    me.press_tab("Branches");
    me.sees("origin/main");
    me.sees_no("origin/old");
    me.goes_to("Repositories");
    me.press("later");
    me.sees("Pick a file");
});

everywhere!(repositories_come_from_a_folder_or_a_link, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        for name in ["docs", "notes"] {
            let at = sb.path("more").join(name);
            std::fs::create_dir_all(&at).unwrap();
            sb.git(&at, &["init", "-q"]);
        }
    });
    let more = me.sb.path("more").display().to_string();
    me.goes_to("Repositories");
    me.press("Add");
    me.types(&format!("{more}-not"));
    me.key("enter");
    me.sees("There is no folder");
    me.key("secondary-a");
    me.types(&more);
    me.key("enter");
    me.sees("Add 2");
    me.press("notes");
    me.press("Read only");
    me.press("Add 1");
    me.press("Removed");
    me.sees("Put back");
    me.menu_of("docs");
    me.sees("Compare with the main branch");
    me.sees_no("New mission here");
    me.key("escape");

    let link = me.sb.path("api.git").display().to_string();
    let link = format!("file://{link}");
    me.press("Add");
    me.press("A link");
    me.press_field("Link");
    me.types(&link);
    me.press("Clone");
    me.sees("is there already");
    me.comes_to_rest();
    std::fs::remove_dir_all(me.sb.path("repos/api")).unwrap();
    me.press("Clone");
    me.sees("Pick a file");
});

everywhere!(
    editing_the_folder_in_add_hides_stale_repositories,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            for path in ["first/docs", "first/notes", "second/tools"] {
                let at = sb.path(path);
                std::fs::create_dir_all(&at).unwrap();
                sb.git(&at, &["init", "-q"]);
            }
        });
        let first = me.sb.path("first").display().to_string();
        let second = me.sb.path("second").display().to_string();
        me.goes_to("Repositories");
        me.press("Add");
        me.types(&first);
        me.key("enter");
        me.sees("docs");
        me.sees("Add 2");

        me.key("secondary-a");
        me.types(&second);
        me.sees_no("docs");
        me.sees_no("notes");
        me.cannot_as("Add", "Look in this folder first");

        me.press("Look here");
        me.sees("tools");
        me.sees("Add 1");
    }
);

/// Lets `git` clone only once the file it gives is gone.
#[cfg(unix)]
fn clones_late(sb: &Sandbox) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let (late, held) = (sb.path("late-git"), sb.path("held"));
    std::fs::write(&held, "").unwrap();
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *' clone '*) while [ -e '{}' ]; do sleep 0.05; done;; esac\nexec '{}' \"$@\"\n",
        held.display(),
        sb.state.env().git.display(),
    );
    std::fs::write(&late, script).unwrap();
    std::fs::set_permissions(&late, std::fs::Permissions::from_mode(0o755)).unwrap();
    api::set_git_path(&sb.state, Some(late.display().to_string())).unwrap();
    held
}

fn begins_to_clone(me: &mut Person, name: &str) {
    let link = me.sb.path(name).display().to_string();
    me.goes_to("Repositories");
    me.press("Add");
    me.press("A link");
    me.press_field("Link");
    me.types(&format!("file://{link}"));
}

#[cfg(unix)]
everywhere!(a_clone_goes_on_in_another_workspace, |place| {
    let mut held = None;
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        std::fs::remove_dir_all(common::pushed(sb, "later")).unwrap();
        held = Some(clones_late(sb));
    });
    begins_to_clone(me, "later.git");
    me.press("Clone");
    me.sees("It goes on when this window is closed.");
    me.key("escape");
    me.key("secondary-o");
    me.press("New workspace");
    me.types("Family");
    me.key("enter");
    me.sees("Add a repository");
    std::fs::remove_file(held.unwrap()).unwrap();
    let made = me.sb.path("repos/later/README.md");
    me.comes_to("it is not cloned", |_| made.exists());
    me.stands_still();
    me.sees("Add a repository");
});

everywhere!(
    a_clone_that_failed_is_told_once_its_sheet_is_closed,
    |place| {
        let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
        begins_to_clone(me, "nowhere.git");
        me.press_and_at_once("Clone", &["escape"]);
        me.sees("nowhere.git");
        me.press("Dismiss");
        me.press("Add");
        me.sees("nowhere.git");
    }
);

everywhere!(a_repository_leaves_the_list_and_comes_back, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        common::pushed(sb, "web");
        let ws = common::mission::workspace(sb);
        api::add_folder(&sb.state, Some(ws), api.display().to_string()).unwrap();
    });
    me.goes_to("Repositories");
    me.menu_of("api");
    me.press("Remove from the list");
    me.sees("api is off the list");
    assert!(me.stands_still().called("api").is_empty());
    me.press("Undo");
    me.press("api");
    me.sees("Pick a file");
    me.goes_to("Repositories");
    me.menu_of("api");
    me.press("Remove from the list");
    me.press("Removed");
    me.press("Put back");
    me.sees_no("Removed");
    me.press("api");
    me.sees("Pick a file");
    me.press_by("New mission here", "More");
    me.press("Read only");
    me.sees_no("New mission here");
    me.goes_to("Repositories");
    me.menu_of("api");
    me.press("Remove from the list");
    me.press("Put back");
    me.sees_no("Removed");
    me.menu_of("api");
    me.sees("Compare with the main branch");
    me.sees_no("New mission here");
});

everywhere!(a_folder_whose_repository_is_gone_says_so, |place| {
    let mut alone = std::path::PathBuf::new();
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        alone = sb.clone_pair("alone");
        let ws = common::mission::workspace(sb);
        api::add_folder(&sb.state, Some(ws), alone.display().to_string()).unwrap();
    });
    me.goes_to("Repositories");
    me.sees("alone");
    me.comes_to_rest();
    me.sees_no("There is no repository in this folder now");
    std::fs::remove_dir_all(&alone).unwrap();
    me.sees("There is no repository in this folder now");
    me.press("Remove from the list");
    me.sees_no("alone");
});

everywhere!(a_repository_off_the_list_is_put_back_in_settings, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.goes_to("Repositories");
    me.menu_of("api");
    me.press("Remove from the list");
    me.opens_settings("Repositories", "Workspaces");
    me.press("Put back");
    me.sees_no("Taken off the list");
    me.key("escape");
    me.goes_to("Repositories");
    me.press("api");
    me.sees("Pick a file");
});

everywhere!(the_menu_of_a_row_stays_when_one_over_it_goes, |place| {
    let me = &mut begins_to(place, WORK, "{}");
    me.sees("1 file");
    me.comes_to_rest();
    me.goes_to("Repositories");
    me.press_by("api", "1 worktree");
    me.menu_of("web");
    me.sees("Remove from the list");
    std::fs::remove_dir_all(me.tree("feature/mission")).unwrap();
    me.sees_no("1 worktree");
    me.sees("Remove from the list");
});

everywhere!(a_workspace_one_gave_up_does_not_open, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.key("secondary-o");
    me.press("New workspace");
    me.types("Family");
    me.keys_at_once(&["enter", "enter", "escape"]);
    me.key("secondary-o");
    me.sees("Family");
    me.stands_still();
    me.sees_no("already exists");
    me.key("escape");
    me.goes_to("Repositories");
    me.sees("api");
});

everywhere!(a_repository_is_compared_with_its_main_branch, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        sb.git(&api, &["checkout", "-qb", "topic"]);
        sb.commit(&api, "topic.txt", "topic\n", "Topic");
        std::fs::write(api.join("new.txt"), "new\n").unwrap();
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Changes");
    me.sees("new.txt");
    me.sees_no("topic.txt");
    me.goes_to("Repositories");
    me.menu_of("api");
    me.press("Branches");
    me.press("Compare with the main branch");
    me.sees("topic.txt");
});

everywhere!(
    worktrees_whose_work_is_merged_are_removed_together,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            for name in ["one", "two", "three", "new"] {
                worktree(sb, &api, name);
            }
            for name in ["one", "two"] {
                sb.commit(&sb.path(name), name, "done\n", name);
                sb.git(&api, &["merge", "-q", "--no-edit", name]);
            }
            sb.commit(&sb.path("three"), "wip.txt", "wip\n", "Not merged");
        });
        me.goes_to("Repositories");
        me.sees("2 worktrees are merged and clean");
        me.press("Review…");
        me.sees("Remove 2");
        me.press("two");
        me.press("Remove 1");
        me.sees("1 worktree is merged and clean");
        let there = |name| me.sb.path(name).exists();
        assert_eq!(
            [there("one"), there("two"), there("three")],
            [false, true, true]
        );
        me.press("3 worktrees");
        me.sees("no commits of its own");
    }
);

everywhere!(a_workspace_is_made_renamed_and_deleted, |place| {
    let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
    me.key("secondary-o");
    me.press("New workspace");
    me.types("Default");
    me.key("enter");
    me.sees("Workspace Default already exists");
    me.key("secondary-a");
    me.types("Family");
    me.key("enter");
    me.press("Add a repository");
    me.types(&me.sb.path("repos").display().to_string());
    me.key("enter");
    me.press("Add 1");
    me.sees("api");
    me.key("secondary-o");
    me.press("More for Family");
    me.press("Rename…");
    me.types("Friends");
    me.key("enter");
    me.sees_no("Family");
    me.key("secondary-o");
    me.press("More for Friends");
    me.press("Delete…");
    me.sees("Delete Friends?");
    me.press("Delete");
    me.sees_no("Friends");
    assert!(me.sb.path("repos/api/README.md").exists());
});

everywhere!(a_mission_begins_from_a_repository, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    let picked = |me: &mut Person, name: &str| {
        me.comes_to(&format!("{name} alone is not picked"), |look| {
            let on = look.things.iter().filter(|e| e.checked() == Some(true));
            on.filter_map(|e| e.label()).eq([name])
        });
    };
    me.goes_to("Repositories");
    me.menu_of("web");
    me.press("New mission here");
    picked(me, "web");
    me.goes_to("Repositories");
    me.press("api");
    me.press("New mission here");
    picked(me, "api");
});

everywhere!(
    one_of_two_repositories_with_the_same_name_is_told,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::repo(sb, "acme/api");
            let beta = common::repo(sb, "beta/api");
            sb.git(&beta, &["checkout", "-qb", "spike"]);
        });
        me.goes_to("Repositories");
        me.press_by("spike", "api");
        me.press("spike");
        me.sees("beta/api");
        me.press("beta/api");
        me.press("acme/api");
        me.press_line("New branch…");
        me.types("later");
        me.key("enter");
        me.sees("Checked out later");
        let on = |name| {
            let at = me.sb.path(name);
            me.sb.git(&at, &["branch", "--show-current"])
        };
        assert_eq!(
            [on("repos/acme/api"), on("repos/beta/api")],
            ["later", "spike"]
        );
    }
);

everywhere!(
    one_goes_by_name_to_a_workspace_a_mission_or_a_repository,
    |place| {
        let me = &mut Person::at(place, |sb| {
            crate::past::mission(sb, "api");
            common::pushed(sb, "web");
            detached_core::api::save_workspace(&sb.state, "Family".into(), None).unwrap();
        });
        me.key("secondary-o");
        me.press("Family");
        me.sees_no("api work");
        me.key("secondary-o");
        me.types("api work");
        me.key("enter");
        me.sees("What should we work on in api work?");
        me.key("secondary-o");
        me.key("right");
        me.types("web");
        me.key("enter");
        me.sees_no("api work?");
        me.press_tab("Files");
        me.press("README.md");
        me.sees("web");
    }
);

#[test]
fn the_keyboard_walks_the_requests() {
    let (me, _forge, _) = &mut crate::reviews::servers(Place::Here, |seed| {
        for n in 2..=40 {
            let mut mr = seed.projects[0].mrs[0].clone();
            (mr.number, mr.title) = (n, format!("Change {n}"));
            seed.projects[0].mrs.push(mr);
        }
    });
    me.press("Search or run a command");
    me.types("Merge requests");
    me.key("enter");
    me.press("github");
    me.press("gitlab");
    me.sees("Change 40");
    me.sees_no("Add feature");
    for _ in 0..40 {
        me.key("down");
    }
    me.sees("Add feature");
    me.key("enter");
    me.sees("Adds the feature.");
}

everywhere!(a_stopped_sync_is_not_a_failure, |place| {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let me = &mut Person::at(place, |sb| {
        common::behind(sb, "api");
        common::behind(sb, "web");
        let web = sb.path("repos/web");
        let url = format!("http://{}/web.git", silent.local_addr().unwrap());
        sb.git(&web, &["remote", "set-url", "origin", &url]);
        sb.git(&web, &["config", "remote.origin.proxy", ""]);
    });
    let batch_stopped = |me: &mut Person, verb: &str| {
        let line = format!("{verb} 1 of 2 repositories, 1 stopped");
        let look = me.stands_still();
        assert!(look.times(&line) > 0, "{}", look.describe());
        assert_eq!(look.times("cancelled"), 0, "{}", look.describe());
        assert_eq!(look.buttons("Copy"), 0, "{}", look.describe());
        assert!(
            look.called("Needs a hand 1").is_empty(),
            "{}",
            look.describe()
        );
        me.waits(11);
        me.sees_no("1 stopped");
    };
    me.goes_to("Repositories");

    me.press("Fetch");
    me.sees("Fetching 1 of 2");
    me.press_by("Fetch web", "Stop");
    me.sees("Fetched 1 of 2 repositories");
    me.sees_no("Fetching");
    batch_stopped(me, "Fetched");

    me.press("Pull 2");
    me.sees("Pulling 1 of 2");
    me.press_by("Pull web", "Stop");
    me.sees("Pulled 1 of 2 repositories");
    me.sees_no("Pulling");
    batch_stopped(me, "Pulled");

    for (item, op) in [("Fetch", "Fetch web"), ("Pull", "Pull web")] {
        me.menu_of("web");
        me.press_item(item);
        me.press_by(op, "Stop");
        me.sees_no(op);
        let look = me.stands_still();
        assert_eq!(look.times("failed"), 0, "{}", look.describe());
        assert_eq!(look.times("cancelled"), 0, "{}", look.describe());
        assert!(
            look.called("Needs a hand 1").is_empty(),
            "{}",
            look.describe()
        );
    }

    me.menu_of("web");
    me.press("Branches");
    me.press("Forget branches gone from the server");
    me.press_by("Prune web", "Stop");
    me.sees_no("Prune web");
    let look = me.stands_still();
    assert_eq!(look.times("Prune failed"), 0, "{}", look.describe());
    assert_eq!(look.times("cancelled"), 0, "{}", look.describe());

    me.press_by("Add", "More");
    me.press("Forget branches gone from the servers");
    me.press_by("Prune web", "Stop");
    me.sees("Pruned 1 of 2 repositories");
    batch_stopped(me, "Pruned");
});

everywhere!(
    a_repository_that_could_not_be_read_is_tried_again,
    |place| {
        let me = &mut Person::at(place, |sb| _ = common::pushed(sb, "api"));
        me.goes_to("Repositories");
        me.press("api");
        me.sees("Pick a file");
        let (api, none) = (me.sb.path("repos/api"), me.sb.path("no-git"));
        let there = |me: &mut Person, does: &mut dyn FnMut(&mut Person)| match place {
            Place::OtherMachine => me.over_there(does),
            _ => does(me),
        };
        let mut git = none;
        let mut swap = |me: &mut Person| {
            me.cx.update(|_, cx| {
                let env = &mut kernel::core(cx).env.write().unwrap().git;
                std::mem::swap(env, &mut git);
            });
        };
        there(me, &mut |me| {
            swap(me);
            let api = api.display().to_string();
            me.cx
                .update(|_, cx| kernel::invalidate::status(cx, &api).detach());
            common::settle(&me.cx);
        });
        me.sees("Try again");
        there(me, &mut swap);
        me.press("Try again");
        me.sees("Pick a file");
    }
);

everywhere!(a_terminal_opens_in_a_repository_from_its_menu, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        common::pushed(sb, "web");
    });
    me.goes_to("Repositories");
    me.menu_of("web");
    me.press_item("Open in");
    me.press_item("Terminal");
    me.sees("Close web");
    me.types("echo ok > from-menu.txt");
    me.key("enter");
    let made = me.sb.path("repos/web/from-menu.txt");
    me.comes_to("the shell did not run in web", |_| made.exists());
});

everywhere!(
    fetch_runs_once_per_repo_family_in_a_worktree_only_workspace,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let bare = sb.path("api.git");
            let main = sb.path("outside/api");
            std::fs::create_dir_all(&main).unwrap();
            sb.git(&main, &["init", "-q", "-b", "main"]);
            sb.commit(&main, "README.md", "one\n", "Begin");
            let bare_s = bare.display().to_string();
            sb.git(
                sb.dir.path(),
                &[
                    "clone",
                    "-q",
                    "--bare",
                    &main.display().to_string(),
                    &bare_s,
                ],
            );
            sb.git(&main, &["remote", "add", "origin", &bare_s]);
            sb.git(&main, &["fetch", "-q"]);
            for name in ["wt-a", "wt-b"] {
                let at = sb.path(&format!("repos/{name}"));
                sb.git(
                    &main,
                    &["worktree", "add", "-qb", name, &at.display().to_string()],
                );
                sb.git(&at, &["branch", "-q", "--set-upstream-to", "origin/main"]);
            }
            let other = sb.path("outside/other");
            sb.git(
                sb.dir.path(),
                &["clone", "-q", &bare_s, &other.display().to_string()],
            );
            sb.commit(&other, "late.txt", "late\n", "Late");
            sb.git(&other, &["push", "-q"]);
        });
        me.goes_to("Repositories");
        me.sees("wt-a");
        me.sees("wt-b");
        me.press("Fetch");
        me.sees("Fetched 1 of 1 repositories");
        me.sees("1 to pull");
    }
);

everywhere!(
    an_added_folder_with_subfolders_is_marked_read_only_and_removed,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            for rel in [
                "bundle/g1/alpha",
                "bundle/g1/beta",
                "bundle/g2/gamma",
                "bundle/g2/delta",
                "single/lone",
            ] {
                let at = sb.path(rel);
                std::fs::create_dir_all(&at).unwrap();
                sb.git(&at, &["init", "-q", "-b", "main"]);
                sb.commit(&at, "README.md", "hi\n", "init");
            }
            let ws = common::mission::workspace(sb);
            for dir in ["bundle", "single"] {
                let at = sb.path(dir).display().to_string();
                api::add_folder(&sb.state, Some(ws.clone()), at).unwrap();
            }
        });
        me.goes_to("Repositories");
        me.sees("alpha");
        me.sees("lone");
        me.sees_no("There is no repository in this folder now");
        me.press_by("bundle", "More");
        me.press("Read only");
        me.press("alpha");
        me.sees("Pick a file");
        me.sees_no("New mission here");
        me.goes_to("Repositories");
        me.press_by("bundle", "More");
        me.press("Remove the folder from the list");
        me.sees("bundle is off the list");
        me.sees_no("alpha");
        me.sees_no("gamma");
        me.press_by("single", "More");
        me.press("Remove the folder from the list");
        me.sees("single is off the list");
        me.sees_no("lone");
        me.sees("api");
    }
);

everywhere!(
    pull_all_counts_only_updated_repositories_and_says_why_others_stayed,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::behind(sb, "api");
            common::repo(sb, "local");

            let gone = common::pushed(sb, "gone");
            sb.git(&gone, &["checkout", "-qb", "old"]);
            sb.commit(&gone, "old.txt", "old\n", "Old");
            sb.git(&gone, &["push", "-qu", "origin", "old"]);
            let gone_bare = sb.path("gone.git");
            sb.git(&gone_bare, &["branch", "-D", "old"]);
            sb.git(&gone, &["fetch", "-q", "--prune"]);

            let detached = common::pushed(sb, "detached");
            sb.git(&detached, &["checkout", "-q", "--detach"]);

            let rebasing = common::pushed(sb, "rebasing");
            sb.git(&rebasing, &["checkout", "-qb", "side"]);
            sb.commit(&rebasing, "README.md", "side\n", "Side");
            sb.git(&rebasing, &["checkout", "-q", "main"]);
            sb.commit(&rebasing, "README.md", "main\n", "Main");
            stops(sb, &rebasing, &["rebase", "side"]);
        });
        me.goes_to("Repositories");
        for name in ["api", "local", "gone", "detached", "rebasing"] {
            me.sees(name);
        }
        me.orders("Pull all repositories");
        me.sees("Pulled 2 of 5 repositories");
        me.sees("gone: its branch is gone from the server");
        me.sees("detached: not on a branch");
        me.sees("rebasing: a rebase is not finished");
    }
);

#[test]
fn empty_workspace_menus_give_honest_reasons() {
    let me = &mut Person::at(Place::Here, |_| {});
    me.goes_to("Repositories");
    me.press_by("Add", "More");
    me.cannot_as("Forget branches gone from the servers", "no repositories");
    me.key("escape");
    me.opens_settings("Repositories", "Repositories");
    me.cannot_as("Add an exception…", "No repositories in this workspace");
}

#[test]
fn first_repositories_on_a_fresh_machine_keep_their_workspace() {
    let me = &mut Person::at(Place::Here, |sb| _ = common::pushed(sb, "api"));
    let pair_fresh = |me: &mut Person,
                      id: &str,
                      name: &str,
                      seed: &dyn Fn(&Sandbox)|
     -> (Sandbox, gpui_kit::VisualTestContext, common::Line) {
        let sb = Sandbox::new();
        seed(&sb);
        let mut host = common::boot_app(&mut me.cx.new_app(), &sb);
        let line = common::Line::to(&mut host);
        let dial = line.dial();
        let (id, name) = (id.to_owned(), name.to_owned());
        let (remote, scope) = me.cx.update(|_, cx| {
            let open = move || std::future::ready(dial());
            let remote = Remote::connect(id, String::new(), open, cx);
            remote::register_host(name, remote.clone(), cx);
            let scope = remote.read(cx).scope().id().clone();
            (remote, scope)
        });
        common::wait_until(&mut me.cx, |cx| common::linked(cx, &scope));
        me.cx.update(|_, cx| remote::switch_to_host(remote, cx));
        common::settle(&me.cx);
        (sb, host, line)
    };

    let (sb_a, host_a, _line_a) = pair_fresh(me, "fresh-a", "Alpha", &|sb| {
        for name in ["docs", "notes"] {
            let at = sb.path("more").join(name);
            std::fs::create_dir_all(&at).unwrap();
            sb.git(&at, &["init", "-q"]);
            sb.commit(&at, "README.md", "hi\n", "init");
        }
    });
    let more = sb_a.path("more").display().to_string();
    me.goes_to("Repositories");
    me.press("Add");
    me.types(&more);
    me.key("enter");
    me.sees("Add 2");
    me.press("notes");
    me.press("Add 1");
    me.sees("docs");
    me.sees("Removed");
    assert!(
        !me.cx
            .read(|cx| Workspace::get(cx).scope().id().workspace.is_empty())
    );

    let (sb_b, host_b, _line_b) = pair_fresh(me, "fresh-b", "Beta", &|sb| {
        sb.clone_pair("cloned");
        std::fs::create_dir_all(sb.path("parent")).unwrap();
    });
    let link = format!("file://{}", sb_b.path("origin.git").display());
    let parent = sb_b.path("parent").display().to_string();
    me.goes_to("Repositories");
    me.press("Add");
    me.press("A link");
    me.press_field("Link");
    me.types(&link);
    me.press_field("Where to clone");
    me.key("secondary-a");
    me.types(&parent);
    me.press("Clone");
    me.sees("Pick a file");
    assert!(
        !me.cx
            .read(|cx| Workspace::get(cx).scope().id().workspace.is_empty())
    );

    let (sb_c, host_c, _line_c) = pair_fresh(me, "fresh-c", "Gamma", &|sb| {
        let outside = sb.path("outside");
        std::fs::create_dir(&outside).unwrap();
        sb.git(&outside, &["init", "-q"]);
        sb.commit(&outside, "in.txt", "in a repository\n", "init");
    });
    let file = sb_c.path("outside/in.txt").display().to_string();
    me.cx.update(|_, cx| {
        Workspace::global(cx).update(cx, |w, cx| w.show(Doc::Loose(file), cx));
    });
    me.sees("Add outside");
    me.press("Add outside");
    me.sees_no("Add outside");
    me.finds_written("in a repository");
    assert!(
        !me.cx
            .read(|cx| Workspace::get(cx).scope().id().workspace.is_empty())
    );
    me.goes_to("Repositories");
    me.sees("outside");

    host_a.quit();
    host_b.quit();
    host_c.quit();
}

everywhere!(
    removed_repository_prunes_with_folder_and_says_when_off_disk,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            common::pushed(sb, "web");
            for name in ["docs", "notes"] {
                let at = sb.path("more").join(name);
                std::fs::create_dir_all(&at).unwrap();
                sb.git(&at, &["init", "-q"]);
            }
            let ws = common::mission::workspace(sb);
            api::add_folder(
                &sb.state,
                Some(ws.clone()),
                sb.path("more").display().to_string(),
            )
            .unwrap();
            api::exclude_repo(&sb.state, ws, sb.path("more/notes").display().to_string()).unwrap();
        });
        me.goes_to("Repositories");
        me.sees("Removed");
        me.press_by("more", "More");
        me.press("Remove the folder from the list");
        me.sees_no("Removed");

        me.menu_of("web");
        me.press("Remove from the list");
        me.press("Removed");
        me.sees("Put back");
        std::fs::remove_dir_all(me.sb.path("repos/web")).unwrap();
        me.press_by("Add", "More");
        me.press("Look for repositories again");
        me.sees("Not on disk");
        me.sees("Forget");
        me.sees_no("Put back");

        me.opens_settings("Repositories", "Workspaces");
        me.sees("Not on disk");
        me.sees("Forget");
        me.sees_no("Put back");
        me.press("Forget");
        me.sees_no("Taken off the list");
    }
);

everywhere!(
    a_worktree_whose_main_cannot_answer_is_not_asked_again_until_it_changes,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let main = sb.path("outside/api");
            std::fs::create_dir_all(&main).unwrap();
            sb.git(&main, &["init", "-q", "-b", "main"]);
            sb.commit(&main, "README.md", "one\n", "Begin");
            let wt = sb.path("repos/wt");
            sb.git(
                &main,
                &["worktree", "add", "-qb", "feat", &wt.display().to_string()],
            );
            sb.commit(&wt, "work.txt", "work\n", "Work");
            common::pushed(sb, "other");
            std::fs::write(main.join(".git/HEAD"), "broken\n").unwrap();
        });
        let checks = |me: &Person| {
            // Broken main fails before git branch is traced; log -g runs in the worktree.
            me.gits()
                .into_iter()
                .filter(|c| c.starts_with("git log -g "))
                .count()
        };
        me.goes_to("Repositories");
        me.sees("wt");
        me.sees("other");
        me.comes_to_rest();
        let look = me.stands_still();
        assert_eq!(
            look.times("no commits of its own"),
            0,
            "{}",
            look.describe()
        );
        assert_eq!(look.times("merged and clean"), 0, "{}", look.describe());
        let before = checks(me);
        assert!(before >= 1, "expected initial merge check");

        me.writes("other", "note.txt", "change\n");
        me.sees("1 file not committed");
        me.comes_to_rest();
        assert_eq!(
            checks(me),
            before,
            "failed merge check ran again without a change to the worktree"
        );

        let main = me.sb.path("outside/api");
        let wt = me.sb.path("repos/wt");
        std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        me.sb.git(&main, &["merge", "-q", "--no-edit", "feat"]);
        me.sb.commit(&main, "done.txt", "done\n", "Done");
        me.sb.git(&wt, &["merge", "-q", "--ff-only", "main"]);
        me.sees("1 worktree is merged and clean");
    }
);

everywhere!(
    folder_fetch_and_prune_all_deduplicate_worktrees_and_coordinate_with_bulk_sync,
    |place| {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            common::pushed(sb, "web");
            sb.git(&api, &["checkout", "-qb", "stale"]);
            sb.commit(&api, "stale.txt", "stale\n", "Stale");
            sb.git(&api, &["push", "-qu", "origin", "stale"]);
            sb.git(&api, &["checkout", "-q", "main"]);
            sb.git(&api, &["branch", "-D", "stale"]);
            let bare = sb.path("api.git");
            sb.git(&bare, &["branch", "-D", "stale"]);

            let wt = sb.path("repos/wt");
            sb.git(
                &api,
                &["worktree", "add", "-qb", "wt", &wt.display().to_string()],
            );
            let bare_s = bare.display().to_string();
            let other = sb.path("outside/other");
            let other_s = other.display().to_string();
            sb.git(sb.dir.path(), &["clone", "-q", &bare_s, &other_s]);
            sb.commit(&other, "late.txt", "late\n", "Late");
            sb.git(&other, &["push", "-q"]);
        });
        let fetches = |me: &Person| {
            me.gits()
                .into_iter()
                .filter(|c| c.starts_with("git fetch"))
                .count()
        };
        me.goes_to("Repositories");
        me.sees("api");
        me.sees("web");
        me.comes_to_rest();

        let before = fetches(me);
        me.press_by("repos", "More");
        me.press_item("Fetch all here");
        me.sees("Fetched 2 of 2 repositories");
        me.sees("1 to pull");
        me.comes_to_rest();
        assert_eq!(fetches(me) - before, 2);

        let before = fetches(me);
        me.press_by("Add", "More");
        me.press_item("Forget branches gone from the servers");
        me.sees("Pruned 2 of 2 repositories");
        me.comes_to_rest();
        assert_eq!(fetches(me) - before, 2);
        let remotes = me.sb.git(&me.sb.path("repos/api"), &["branch", "-r"]);
        assert!(!remotes.contains("origin/stale"), "{remotes}");

        let api = me.sb.path("repos/api");
        let url = format!("http://{}/api.git", silent.local_addr().unwrap());
        me.sb.git(&api, &["remote", "set-url", "origin", &url]);
        me.sb.git(&api, &["config", "remote.origin.proxy", ""]);
        me.press_by("Add", "More");
        me.press_item("Forget branches gone from the servers");
        me.sees("Prune api");
        me.cannot("Fetch");
        me.orders("Fetch all repositories");
        me.sees("Prune all is still running");
        me.press_by("Prune api", "Stop");
        me.sees("Pruned 1 of 2 repositories, 1 stopped");
    }
);

everywhere!(merged_worktrees_show_after_fetch_without_pulling, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        let wt_main = worktree(sb, &api, "wt-main");
        sb.commit(&wt_main, "done.txt", "done\n", "Done");
        sb.git(&wt_main, &["push", "-q", "origin", "wt-main"]);
        let bare_api = sb.path("api.git").display().to_string();
        let clone_api = sb.path("server/api");
        sb.git(
            sb.dir.path(),
            &["clone", "-q", &bare_api, &clone_api.display().to_string()],
        );
        sb.git(&clone_api, &["merge", "-q", "--ff-only", "origin/wt-main"]);
        sb.git(&clone_api, &["push", "-q", "origin", "main"]);

        let web = common::pushed(sb, "web");
        sb.git(&web, &["switch", "-qc", "dev"]);
        sb.git(&web, &["push", "-qu", "origin", "dev"]);
        sb.git(&web, &["switch", "-qc", "other"]);
        let wt_dev = worktree(sb, &web, "wt-dev");
        sb.commit(&wt_dev, "dev.txt", "dev\n", "Dev work");
        sb.git(&wt_dev, &["push", "-q", "origin", "wt-dev"]);
        let bare_web = sb.path("web.git").display().to_string();
        let clone_web = sb.path("server/web");
        sb.git(
            sb.dir.path(),
            &["clone", "-q", &bare_web, &clone_web.display().to_string()],
        );
        sb.git(&clone_web, &["checkout", "-q", "-B", "dev", "origin/dev"]);
        sb.git(&clone_web, &["merge", "-q", "--ff-only", "origin/wt-dev"]);
        sb.git(&clone_web, &["push", "-q", "origin", "dev"]);
    });
    me.goes_to("Repositories");
    me.sees("api");
    me.sees("web");
    assert_eq!(me.stands_still().times("merged and clean"), 0);
    me.press("Fetch");
    me.sees("Fetched 2 of 2 repositories");
    me.sees("2 worktrees are merged and clean");
    me.sees("1 to pull");
});

everywhere!(
    stopping_a_bulk_fetch_or_prune_stops_the_whole_batch,
    |place| {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let me = &mut Person::at(place, |sb| {
            let url = format!("http://{}/repo.git", silent.local_addr().unwrap());
            for name in ["r1", "r2", "r3", "r4", "r5", "r6"] {
                let repo = common::repo(sb, name);
                sb.git(&repo, &["remote", "add", "origin", &url]);
                sb.git(&repo, &["config", "remote.origin.proxy", ""]);
            }
        });
        me.goes_to("Repositories");
        me.sees("r6");

        me.press("Fetch");
        me.sees("Fetching 0 of 6");
        me.press("Stop");
        me.sees("Fetched 0 of 6 repositories, 6 stopped");
        me.sees_no("Fetching");
        me.sees_no("Stop");

        me.press_by("Add", "More");
        me.press("Forget branches gone from the servers");
        me.sees("Prune r");
        me.press("Stop");
        me.sees("Pruned 0 of 6 repositories, 6 stopped");
        me.sees_no("Stop");
    }
);

everywhere!(
    repository_page_shows_no_branch_only_when_detached,
    |place| {
        let me = &mut Person::at(place, |sb| {
            common::pushed(sb, "api");
            let detached = common::pushed(sb, "detached");
            sb.git(&detached, &["checkout", "-q", "--detach"]);
        });
        me.goes_to("Repositories");
        me.press("api");
        me.sees("main");

        let api = me
            .cx
            .read(|cx| Workspace::get(cx).current().unwrap().to_owned());
        me.cx.update(|_, cx| {
            kernel::repo::Repo::update(cx, &api, |r, cx| {
                r.status = None;
                cx.notify();
            });
        });
        me.comes_to("main stayed after clearing status", |l| {
            l.buttons("main") == 0
        });
        let look = me.stands_still();
        assert!(!look.says("No branch"), "{}", look.describe());

        let there = |me: &mut Person, does: &mut dyn FnMut(&mut Person)| match place {
            Place::OtherMachine => me.over_there(does),
            _ => does(me),
        };
        let mut git = me.sb.path("no-git");
        let mut swap = |me: &mut Person| {
            me.cx.update(|_, cx| {
                let env = &mut kernel::core(cx).env.write().unwrap().git;
                std::mem::swap(env, &mut git);
            });
        };
        there(me, &mut |me| {
            swap(me);
            me.cx
                .update(|_, cx| kernel::invalidate::status(cx, &api).detach());
            common::settle(&me.cx);
        });
        me.sees("Try again");
        let look = me.stands_still();
        assert!(!look.says("No branch"), "{}", look.describe());
        there(me, &mut swap);
        me.press("Try again");
        me.sees("main");

        me.goes_to("Repositories");
        me.press("detached");
        me.sees("No branch");
    }
);
