//! What a repository tells its people and agents: docs, skills, and whether it is only read.

use std::fs;
use std::path::Path;

use detached_core::git::testutil::Sandbox;

use crate::common;
use crate::hand::{Person, Place, everywhere};

fn docs(sb: &Sandbox) {
    let api = common::pushed(sb, "api");
    let src = "---\ncovers:\n  - src\n---\n# src\n\n## Purpose\nWatches.\n\n## Flow\nDebounced in `src/w.rs:3`.\n";
    common::write(
        &api,
        [
            (
                "docs/INDEX.md",
                "- docs/src.md — src — read when the watcher misses events.\n",
            ),
            ("docs/src.md", src),
            ("src/w.rs", "1\n2\nthe third line\n"),
            ("docs/plans/A.md", "# Plan A\n\n## Steps\nOne.\n"),
            ("docs/decisions/2026-01-01-old.md", "# The old one\n"),
            ("docs/decisions/2026-02-01-new.md", "# The new one\n"),
            ("docs/KEYMAP.md", "# Keys\n\n| a | b |\n"),
        ],
    );
    sb.git(&api, &["add", "."]);
    sb.git(&api, &["commit", "-qm", "docs"]);
    sb.commit(&api, "src/w.rs", "1\n2\nthe third line\n4\n", "w moved");
    common::pushed(sb, "web");
}

everywhere!(docs_are_read_by_their_sections, |place| {
    let me = &mut Person::at(place, docs);
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Docs");
    me.sees("Read when the watcher misses events.");
    me.sees("stale");
    me.sees_over("The new one", "The old one");
    me.press("docs · src");
    me.press("docs/src.md:10 Flow");
    me.finds_written("Watches.");
    me.press_tab("Docs");
    me.press("src/w.rs:3");
    me.finds_written("the third line");
    me.press_tab("Docs");
    me.press("docs · Keys");
    me.sees("| a | b |");
});

#[test]
fn docs_of_another_machine_are_checked_there() {
    let me = &mut Person::at(Place::OtherMachine, docs);
    let none = me.sb.path("no-git");
    me.cx
        .update(|_, cx| kernel::core(cx).env.write().unwrap().git = none);
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Docs");
    me.sees("stale");
}

everywhere!(an_index_of_docs_is_asked_of_an_agent, |place| {
    let me = &mut Person::at(place, docs);
    me.goes_to("Repositories");
    me.press("web");
    me.press_tab("Docs");
    me.press("Create index…");
    me.sees("This repo has no docs/INDEX.md. Write its docs");
    me.press("Cancel");
    me.press("Create index…");
    me.press("Start");
    me.sees("said This repo has no docs/INDEX.md.");
});

everywhere!(docs_the_index_does_not_name_are_listed, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        common::write(
            &api,
            [
                ("docs/INDEX.md", "- [Layers](a.md)\n- [Deploy](deploy.md)\n"),
                ("docs/deploy.md", "# Deployment\n"),
            ],
        );
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Docs");
    me.sees("2 lines of docs/INDEX.md were not understood.");
    me.sees("Not in the index");
    me.sees("Deployment");
});

fn skill(dir: &Path, text: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("SKILL.md"), text).unwrap();
}

everywhere!(skills_are_listed_and_turned_off, |place| {
    let me = &mut Person::at(place, |sb| {
        let api = common::pushed(sb, "api");
        skill(&api.join(".detached/skills/team"), "team");
        skill(&sb.path("claude/skills/lint"), "Lints.");
        skill(&sb.path("home/.agents/skills/lint"), "Lints too.");
    });
    me.press("Settings");
    me.press_tab("Repositories");
    me.press("Skills");
    me.sees("~/.agents, the one of ~/.claude is used");
    me.press("Read ~/.agents/skills");
    me.sees_no("~/.agents, the one of ~/.claude is used");
    me.press("Agents get lint");
    me.sees("~/.claude, off");
    me.key("escape");
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Sharing");
    me.press("Look");
    me.press("Accept this version");
    me.sees("Accepted");
});

everywhere!(a_repository_that_is_only_read_takes_no_work, |place| {
    let me = &mut Person::at(place, |sb| {
        common::pushed(sb, "api");
        let docs = common::pushed(sb, "docs");
        let tree = sb.path("repos/typos").display().to_string();
        sb.git(&docs, &["worktree", "add", "-qb", "typos", &tree]);
    });
    me.goes_to("Repositories");
    me.menu_of("docs");
    me.press("Read only");
    me.press("docs");
    me.sees_no("New mission here");
    me.press_tab("Log");
    me.menu_of("initial");
    me.sees("Copy hash");
    me.sees_no("New branch from here…");
    me.sees_no("Checkout");
    me.key("escape");
    me.goes_to("Repositories");
    me.press("1 worktree");
    me.menu_of("typos");
    me.sees("Fetch");
    me.sees_no("New mission here");
    me.key("escape");
    me.press("docs");
    me.press_tab("Files");
    me.press("README.md");
    me.sees("Read only");
    me.sees_no("Edit");
    me.key("secondary-n");
    me.sees("New branch from main");
    me.sees_no("docs");
    me.types("Look\nfake: argv");
    me.key("enter");
    me.sees("Knowledge base, read only: docs");
    me.goes_to("Repositories");
    me.press("docs");
    me.press_tab("Settings");
    me.press("Read only");
    me.sees("New mission here");
    me.goes_to("Repositories");
    me.menu_of("typos");
    me.press("New mission here");
    me.comes_to("docs alone is not picked", |look| {
        let on = look.things.iter().filter(|e| e.checked() == Some(true));
        on.filter_map(|e| e.label()).eq(["docs"])
    });
});

#[test]
fn read_only_and_empty_workspace_guards_hold_in_search_and_vcs() {
    let empty = &mut Person::at(Place::Here, |_| ());
    empty.key("secondary-shift-p");
    empty.types("Log");
    empty.sees("Unavailable in this view");
    empty.key("secondary-a");
    empty.types("Run pipeline");
    empty.sees("Unavailable in this view");
    empty.key("escape");

    let me = &mut Person::at(Place::Here, |sb| {
        for name in ["api", "docs"] {
            let repo = common::pushed(sb, name);
            sb.git(&repo, &["checkout", "-qb", &format!("{name}-next")]);
            sb.commit(&repo, "next.txt", "next\n", "next");
            sb.git(&repo, &["checkout", "-q", "main"]);
        }
    });
    me.goes_to("Repositories");
    me.menu_of("docs");
    me.press("Read only");

    me.key("secondary-shift-g");
    me.sees("Sync");
    me.sees_no("Move Jira card left");
    me.sees_no("Move Jira card right");
    me.key("escape");

    me.taps_shift_twice();
    me.types("next");
    me.sees("api-next");
    assert!(me.stands_still().called("docs-next").is_empty());
    me.key("escape");

    me.press("docs");
    me.press_tab("Files");
    me.press("README.md");
    me.sees("Read only");
    me.key("secondary-b");
    me.sees("api-next");
    me.sees_no("docs-next");
    me.key("escape");

    me.key("secondary-shift-p");
    me.types("Prune remote branches");
    me.key("enter");
    me.sees("api: pruned stale remote branches");
    me.sees_no("docs: pruned stale remote branches");

    let docs_path = me.cx.update(|_, cx| {
        kernel::workspace::Workspace::get(cx)
            .repos()
            .iter()
            .find(|r| r.name == "docs")
            .unwrap()
            .path
            .clone()
    });
    me.cx.update(|_, cx| {
        detached_app::repos::checkout(
            cx,
            &docs_path,
            detached_core::types::CheckoutTarget::Local {
                name: "docs-next".into(),
            },
        )
        .detach();
    });
    me.comes_to_rest();
    assert_eq!(
        me.sb
            .git(&me.sb.path("repos/docs"), &["branch", "--show-current"]),
        "main"
    );
}

#[test]
fn cited_places_in_a_doc_are_opened_with_the_keyboard() {
    let me = &mut Person::at(Place::Here, docs);
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Docs");
    me.press("docs · src");
    me.sees("src/w.rs:3");
    me.walks_to("tab", "src/w.rs:3");
    me.key("enter");
    me.finds_written("the third line");
}

everywhere!(
    an_unreadable_index_is_shown_as_unreadable_not_missing,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let api = common::pushed(sb, "api");
            fs::create_dir_all(api.join("docs")).unwrap();
            fs::write(api.join("docs/INDEX.md"), [0xff, 0xfe]).unwrap();
        });
        me.goes_to("Repositories");
        me.press("api");
        me.press_tab("Docs");
        me.sees("INDEX.md");
        me.sees("unreadable");
        let look = me.stands_still();
        assert_eq!(look.buttons("Create index…"), 0, "{}", look.describe());
        assert_eq!(look.times("has no index"), 0, "{}", look.describe());
    }
);
