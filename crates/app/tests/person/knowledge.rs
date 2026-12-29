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
        common::pushed(sb, "docs");
    });
    me.goes_to("Repositories");
    me.menu_of("docs");
    me.press("Read only");
    me.press("docs");
    me.sees_no("New mission here");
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
});

#[test]
fn cited_places_in_a_doc_are_opened_with_the_keyboard() {
    let me = &mut Person::at(Place::Here, docs);
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Docs");
    me.press("docs · src");
    me.sees("src/w.rs:3");
    let mut tabs = 0;
    while !me
        .stands_still_for(0)
        .called("src/w.rs:3")
        .first()
        .is_some_and(|e| e.focused() == Some(true))
    {
        me.key("tab");
        tabs += 1;
        assert!(tabs < 80, "Tab does not come to the cited place");
    }
    me.key("enter");
    me.finds_written("the third line");
}
