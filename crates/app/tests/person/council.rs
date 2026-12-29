//! What a Council says of itself while it goes on.

use std::path::Path;

use detached_core::council;
use detached_core::git::testutil::Sandbox;
use gpui_kit::Role;
use gpui_kit::test::ElementSnapshot;

use crate::common;
use crate::common::mission::{Topic, topic};
use crate::hand::{Person, Place, everywhere};

everywhere!(a_reviewer_that_waits_for_a_limit_says_until_when, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        common::mark_trusted(sb, &topic.repos[0]);
        common::live_mode(sb, "limited-until 4102444800", "say Yes");
        of = Some(topic);
    });
    me.press("Retry payments");
    me.press("Start a Council");
    me.press("Start");
    me.sees("Goes on by itself");
    me.sees("waits until ");
    me.sees_no("running");
});

everywhere!(who_is_chosen_for_everyone_is_so_for_each, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        common::mark_trusted(sb, &topic.repos[0]);
        common::live_mode(sb, "say Yes", "say Yes");
        common::codex(sb);
        of = Some(topic);
    });
    me.press("Retry payments");
    me.press("Start a Council");
    me.press("Opus");
    me.press("Agent");
    me.press("Codex");
    me.sees_no("Opus");
    me.press("As usual");
    me.press("Agent");
    me.press("Claude Agent");
    me.sees("Opus");
});

everywhere!(
    a_council_is_over_the_branch_of_the_repository_one_picks,
    |place| {
        let me = &mut Person::at(place, |sb| {
            let topic = topic(sb, &["api", "web"]);
            sb.git(&topic.trees[1], &["checkout", "-qb", "sums"]);
        });
        me.press("Retry payments");
        // The sheet starts with the first repository that is known to have changes.
        me.sees("2 repositories, 2 files");
        me.press("Start a Council");
        me.press_by("What to review", "api");
        // The page behind has a control called "web" too.
        let menu = |e: &ElementSnapshot| e.role() == Some(Role::Menu);
        me.comes_to("no menu opens", |look| look.things.iter().any(menu));
        me.press_by("api", "web");
        me.comes_to("the branch stayed", |look| look.buttons("sums") == 1);
    }
);

everywhere!(
    a_council_compares_with_the_main_branch_of_the_repository,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            let mut topic = topic(sb, &["api"]);
            for step in [
                "branch -qm main trunk",
                "update-ref refs/remotes/origin/trunk trunk",
                "remote set-head origin trunk",
            ] {
                sb.git(&topic.repos[0], &step.split(' ').collect::<Vec<_>>());
            }
            topic.seed.projects[0].default_branch = "trunk".into();
            topic.forge.reset(topic.seed.clone());
            of = Some(topic);
        });
        me.press("Retry payments");
        me.press("Add a tool");
        me.press("Council");
        me.press("Start");
        me.comes_to("trunk was not found", |look| look.buttons("trunk") == 1);
        me.sees_no("Not a valid object name");
    }
);

everywhere!(what_a_council_found_waits_at_home, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        let topic = topic(sb, &["api"]);
        common::mark_trusted(sb, &topic.repos[0]);
        let finding = r#"act {"action": "report_finding", "args": {"severity": "major", "class": "correctness", "title": "It never ends", "body": "Six is too much", "file": "src/retry.rs", "line": 2, "quote": "100 << attempt.min(6)", "lenses": ["bugs"]}}"#;
        let verdict = r#"act {"action": "report_verdict", "args": {"finding": "f1-1", "verdict": "confirmed", "quote": "100 << attempt.min(6)"}}"#;
        let done = r#"act {"action": "done", "args": {"nothing_found": false}}"#;
        let [find, check] = [finding, verdict].map(|act| format!("{act}; {done}"));
        common::live_mode(sb, &find, &check);
        of = Some(topic);
    });
    me.press("Retry payments");
    me.press("Start a Council");
    me.press("Start");
    me.goes_to("Home");
    me.sees("Council found 1 finding");
    me.comes_to_rest();
    me.press("Open");
    me.sees("It never ends");
});

everywhere!(
    open_findings_stay_after_a_cancelled_round_while_debate_facts_do_not_wait,
    |place| {
        let (me, _topic) = &mut finds(place);
        me.looks_away();
        me.press("Start a Council");
        me.press("Start");
        me.sees("new · open");

        role(&me.sb, "f1", &format!("wait never; {DONE}"));
        me.press("Add a tool");
        me.press("Council");
        me.press("retry · 1 round");
        me.press("Next round");
        me.sees("0/1 reported");
        me.press("Cancel");
        me.sees("Cancelled");

        me.press_tab("Mission");
        me.sees("It never ends");
        me.goes_to("Home");
        me.sees("Council found 1 finding");

        me.press("Open");
        me.sees("It never ends");
        me.cx.update(|w, _| w.activate_window());
        me.goes_to("Home");
        me.sees("Nothing needs you");

        me.looks_away();
        role(&me.sb, "thesis", &format!("{FINDING}; {DONE}"));
        for name in ["antithesis", "rebuttal"] {
            role(&me.sb, name, DONE);
        }
        let synth = r#"act {"action": "report_synthesis", "args": {"recommendation": "Keep it", "why": "Works."}}"#;
        role(&me.sb, "judge", &format!("{synth}; {DONE}"));
        me.goes_to("Retry payments");
        me.press_tab("Mission");
        me.press("Start a Council");
        me.press("What to review");
        me.press("Question");
        me.goes_into("Your question");
        me.types("Should it stay?");
        me.press_by("Cancel", "Start");
        me.sees("Recommended: Keep it");
        me.goes_to("Home");
        me.sees("Nothing needs you");
        assert_eq!(me.stands_still().times("Council found"), 0);
    }
);

const FINDING: &str = r#"act {"action": "report_finding", "args": {"severity": "major", "class": "correctness", "title": "It never ends", "body": "Six is too much", "file": "src/retry.rs", "line": 2, "quote": "100 << attempt.min(6)", "lenses": ["bugs"]}}"#;
const VERDICT: &str = r#"act {"action": "report_verdict", "args": {"finding": "f1-1", "verdict": "confirmed", "quote": "100 << attempt.min(6)", "same_as": "e1"}}"#;
const DONE: &str = r#"act {"action": "done", "args": {"nothing_found": false}}"#;

fn role(sb: &Sandbox, name: &str, does: &str) {
    let text = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: {does}\n");
    common::write(
        &sb.state.config_dir.join("roles"),
        [(format!("{name}.md"), text)],
    );
}

/// Reviewers who find that a retry never ends, until `f1` is told otherwise.
fn looks(sb: &Sandbox) {
    common::live_mode(
        sb,
        &format!("{FINDING}; {DONE}"),
        &format!("{VERDICT}; {DONE}"),
    );
    let modes = sb.state.config_dir.join("modes");
    std::fs::copy(modes.join("review.md"), modes.join("gate.md")).unwrap();
    let again = "+++\ngraph = [\"find\", \"verify\", \"gate\"]\nverifiers = [\"sonnet\"]\nblock = [\"critical\", \"major\"]\n[[seat]]\nrole = \"bugs\"\nmodel = \"opus\"\n+++\nLook again.\n";
    common::write(&modes, [("recheck.md", again)]);
    role(sb, "bugs", DONE);
}

/// A mission over two repositories whose Council finds that a retry never ends.
pub(crate) fn finds(place: Place) -> (Person, Topic) {
    let mut of = None;
    let mut me = Person::at(place, |sb| {
        of = Some(topic(sb, &["api", "web"]));
        looks(sb);
    });
    me.press("Retry payments");
    me.sees("2 repositories, 2 files");
    (me, of.unwrap())
}

#[test]
fn a_council_one_began_tells_that_it_ended_wherever_one_is() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        let topic = topic(sb, &["api"]);
        common::mark_trusted(sb, &topic.repos[0]);
        common::live_mode(sb, &format!("wait gate; {DONE}"), DONE);
        sb.state.save_workspace("Other".into(), None).unwrap();
        of = Some(topic);
    });
    me.press("Retry payments");
    me.press("Start a Council");
    me.press("Start");
    me.sees("1 reviewer at work");
    me.key("secondary-o");
    me.press_line("Other");
    me.sees("Add a repository");
    common::start_alerts(&mut me.cx, false);
    me.looks_away();
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    common::wait_until(&mut me.cx, |cx| {
        let told = cx.shown_system_notifications();
        told.iter().any(|n| n.title.contains("ended"))
    });
    me.cx.update(|w, _| w.activate_window());
    me.press("Open Council");
    me.sees("Nothing found in this round.");
}

#[test]
fn findings_nobody_has_seen_wait_at_home() {
    let (me, _topic) = &mut finds(Place::Here);
    me.press("Start a Council");
    me.press("Start");
    me.looks_away();
    me.sees("new · open");
    me.comes_to_rest();
    me.goes_to("Home");
    me.sees("1 mission needs you");
    me.press("Open");
    me.sees("new · open");
    me.cx.update(|w, _| w.activate_window());
    me.goes_to("Home");
    me.sees("Nothing needs you");
}

everywhere!(what_a_council_found_is_put_off_and_dismissed, |place| {
    let (me, _topic) = &mut finds(place);
    me.press("Start a Council");
    me.press("Start");
    me.sees("new · open");
    me.press("Defer");
    me.sees("new · deferred");
    me.press("Copy for TECHDEBT.md");
    me.has_copied("| It never ends | `src/retry.rs:2` | Six is too much");
    me.press("Reopen");
    me.sees("new · open");
    me.press("Add a tool");
    me.press("Council");
    me.press("retry · 1 round");
    me.sees("1 major or critical still open");
    me.press("Next round");
    me.sees("still open · open");
    me.press_by("Defer", "Dismiss");
    me.types("The caller counts them");
    me.press_by("Cancel", "Dismiss");
    me.sees("still open · dismissed: The caller counts them");
    me.press_tab("Review · retry");
    me.restarts();
    me.press("Retry payments");
    me.press_tab("Council");
    me.press("retry · 2 rounds");
    me.sees("No major or critical finding is open");
    me.press_tab("Review · retry");
    me.press("Reopen");
    me.sees("new · open");
});

everywhere!(a_next_round_pressed_twice_begins_once, |place| {
    let (me, topic) = &mut finds(place);
    me.press("Start a Council");
    me.press("Start");
    me.sees("new · open");
    me.press("Add a tool");
    me.press("Council");
    me.press("retry · 1 round");
    me.press_again_at_once("Next round");
    me.sees("Against the round before");
    me.comes_to_rest();
    let round = council::run::dir(&me.sb.state, &topic.trees[0], "retry", "any").unwrap();
    let rounds = std::fs::read_dir(round.parent().unwrap()).unwrap();
    assert_eq!(rounds.count(), 2);
});

everywhere!(a_finding_leads_to_its_code, |place| {
    let (me, topic) = &mut finds(place);
    let shows = "Six is too much ![chart](https://pictures.example/a.png)";
    let finding = FINDING.replace("Six is too much", shows);
    role(&me.sb, "f1", &format!("{finding}; {DONE}"));
    me.press("Start a Council");
    me.press("Start");
    me.sees("new · open");
    me.sees("chart");
    let file = topic.trees[0].join("src/retry.rs");
    std::fs::write(&file, "pub fn later() {}\n").unwrap();
    me.sees("100 << attempt.min(6)");
    me.press("major · confirmed · It never ends");
    me.sees_no("Six is too much");
    me.press("major · confirmed · It never ends");
    me.press("retry.rs:2");
    me.finds_written("pub fn later() {}");
});

everywhere!(what_a_council_found_is_mended_by_an_agent, |place| {
    let (me, topic) = &mut finds(place);
    me.press("Start a Council");
    me.press("Let agents work on this branch");
    me.sees("you allowed this branch");
    me.press("Start");
    me.sees("Six is too much");
    role(&me.sb, "f1", DONE);
    me.press_by("Defer", "Fix it");
    me.press("Change what it is told");
    me.types("\nfake: write src/retry.rs mended; commit Mend it; write src/retry.md why; commit Tell why\n");
    me.press("Start");
    me.sees("re-check passed: fix ready");
    me.sees("Take it");
    me.press("Tell why");
    me.sees("retry.md");
    me.goes_to("Home");
    me.press("Throw away");
    me.press("Cancel");
    let text = |me: &Person| me.sb.git(&topic.repos[0], &["show", "retry:src/retry.rs"]);
    assert_ne!(text(me), "mended", "nobody has taken it");
    me.press("Take it");
    me.sees_no("Take this fix?");
    me.press("Retry payments");
    me.press_tab("Review · retry");
    me.sees("fix ready · merged");
    assert_eq!(text(me), "mended");
    me.press("Throw away");
    me.press_by("Cancel", "Throw away");
    me.sees_no("fix ready · merged");
    let hook = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "x"}]}]}}"#;
    let tree = &topic.trees[0];
    std::fs::create_dir_all(tree.join(".claude")).unwrap();
    me.sb.commit(tree, ".claude/settings.json", hook, "Hook");
    me.press("Let agents work here");
    me.sees_no("Agents may not work on its branch");
    me.press_by("Defer", "Fix it");
    me.press("Accept these settings");
    me.sees("Change what it is told");
});

everywhere!(a_fix_that_did_not_help_is_taken_only_after_a_yes, |place| {
    let (me, topic) = &mut finds(place);
    me.press("Start a Council");
    me.press("Let agents work on this branch");
    me.sees("you allowed this branch");
    me.press("Start");
    me.sees("Six is too much");
    me.press_by("Defer", "Fix it");
    me.press("Change what it is told");
    me.types("\nfake: write b.txt two; commit Add two\n");
    let mode = me.sb.state.config_dir.join("modes/recheck.md");
    let good = std::fs::read(&mode).unwrap();
    std::fs::write(&mode, "+++\nnonsense").unwrap();
    me.press("Start");
    me.sees("the re-check could not start");
    std::fs::write(&mode, good).unwrap();
    me.press("Re-check again");
    me.sees("re-check failed: 1 finding");
    let tip = |me: &Person| {
        me.sb
            .git(&topic.repos[0], &["log", "-1", "--format=%s", "retry"])
    };
    me.press("Take it anyway");
    me.press("Cancel");
    me.sees("Add two");
    assert_eq!(tip(me), "Back off twice as long");
    me.press("Take it anyway");
    me.press_by("Cancel", "Take it anyway");
    me.sees("merged");
    assert_ne!(tip(me), "Back off twice as long");
});

everywhere!(a_council_cut_off_in_the_middle_says_so, |place| {
    let (me, _topic) = &mut finds(place);
    role(&me.sb, "f1", &format!("wait never; {DONE}"));
    me.press("Start a Council");
    me.press("Start");
    me.sees("0/1 reported");
    me.restarts();
    if matches!(place, Place::OtherMachine) {
        me.sees("Council 0 of 1");
        std::fs::write(me.sb.path("claude/never"), "").unwrap();
        me.sees_no("Council 0 of 1");
        return;
    }
    me.sees("Interrupted: the app went away mid-run.");
    me.sees("The round did not finish.");
    me.press("Add a tool");
    me.press("Council");
    me.comes_to_rest();
    me.press("retry · 1 round");
    me.sees("The latest round did not finish");
    std::fs::write(me.sb.path("claude/never"), "").unwrap();
    me.press("Next round");
    me.sees("1/1 reported");
});

everywhere!(a_question_is_argued_by_several, |place| {
    let (me, _topic) = &mut finds(place);
    for (name, note) in [
        ("thesis", "for it"),
        ("antithesis", "against it"),
        ("rebuttal", "not so"),
    ] {
        role(
            &me.sb,
            name,
            &DONE.replace("false}", &format!("false, \"note\": \"{note}\"}}")),
        );
    }
    let verdict = r#"act {"action": "report_synthesis", "args": {"recommendation": "Keep it", "why": "The case against holds.\nCHANGED_MIND: antithesis: it is fast\nOPEN_DISAGREEMENT: The cap is left to the owner"}}"#;
    role(&me.sb, "judge", &format!("{verdict}; {DONE}"));
    me.press("Add a tool");
    me.press("Council");
    me.press("Start");
    me.press("What to review");
    me.press("Question");
    me.sees("Enter your question");
    me.goes_into("Your question");
    me.types("Should it stay?");
    me.key("escape");
    me.press("Start");
    me.finds_written("Should it stay?");
    me.sees("Let agents work on this branch");
    me.press_by("Cancel", "Start");
    me.sees("Recommended: Keep it");
    me.sees("against it");
    me.sees("not so");
    me.sees("The cap is left to the owner");
    me.press("Council");
    me.sees("Should it stay? · 1 round");
});

everywhere!(ideas_for_a_question_are_ranked, |place| {
    let (me, _topic) = &mut finds(place);
    let idea = |title| {
        format!(
            r#"act {{"action": "report_idea", "args": {{"title": "{title}", "body": "How"}}}}; {DONE}"#
        )
    };
    for (name, title) in [
        ("smallest", "Do less"),
        ("user", "Ask the user"),
        ("bold", "Rewrite"),
        ("prior-art", "Copy it"),
    ] {
        role(&me.sb, name, &idea(title));
    }
    let group = r#"act {"action": "report_group", "args": {"ids": ["user-1", "smallest-1"]}}"#;
    role(&me.sb, "cluster", &format!("{group}; {DONE}"));
    let rank = |id, value, cost| {
        format!(
            r#"act {{"action": "report_rank", "args": {{"idea": "{id}", "value": {value}, "cost": {cost}, "reason": "Because"}}}}"#
        )
    };
    let ranks = [
        rank("bold-1", 3, 5),
        rank("user-1", 4, 1),
        rank("prior-art-1", 1, 5),
    ];
    role(&me.sb, "ranker", &format!("{}; {DONE}", ranks.join("; ")));
    me.press("Start a Council");
    me.press("What to review");
    me.press("Question");
    me.press("Brainstorm");
    me.goes_into("Your question");
    me.types("What next?");
    me.key("escape");
    me.press("Start a Council");
    me.finds_written("What next?");
    me.sees("they only read");
    me.press("Start");
    me.sees("1. Ask the user · value 4, cost 1");
    me.sees("3 of 3 ideas ranked");
});

everywhere!(a_self_check_shows_its_answer, |place| {
    let (me, _topic) = &mut finds(place);
    let answer = "Retry backs off to 6400 ms and stops at six.";
    let done = format!(
        r#"act {{"action": "done", "args": {{"nothing_found": true, "note": "{answer}"}}}}"#
    );
    role(&me.sb, "facts", &done);
    me.press("Start a Council");
    me.press("What to review");
    me.press("Question");
    me.press("Self-check");
    me.goes_into("Your question");
    me.types("How far does retry back off?");
    me.press("Start");
    me.sees("1/1 reported");
    let look = me.stands_still();
    let shown = look.times(answer) > 0
        || look
            .things
            .iter()
            .any(|e| e.visible() && e.label().is_some_and(|l| l.contains(answer)));
    assert!(shown, "{answer:?} never showed{}", look.describe());
});

everywhere!(who_takes_part_is_kept_for_the_next_council, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        of = Some(topic(sb, &["api"]));
        looks(sb);
        common::codex(sb);
    });
    me.press("Retry payments");
    me.press("Start a Council");
    me.press("Opus");
    me.press("Agent");
    me.press("Codex");
    me.goes_into("Budget");
    me.types("lots");
    me.sees("Budget: a number of tokens, like 500000, 50k or 1.5m");
    me.cannot("Start");
    me.cannot_as("Start", "a number of tokens");
    me.press("Cancel");
    me.press("Start a Council");
    me.sees_no("Opus");
    me.sees("Let agents work on this branch");
    me.press("Start");
    me.sees("requested codex");
    me.press_tab("Mission");
    me.press("Start a Council");
    me.sees_no("Opus");
    me.press("Back to usual");
    me.sees("Opus");
    me.sees("Sonnet");
});

/// A mission with a request that a Council can read.
fn asked(sb: &Sandbox) -> Topic {
    let mut topic = topic(sb, &["api"]);
    topic.open_mr(sb, 0, 7, &[]);
    let bare = sb.path("api.git");
    let tip = sb.git(&topic.trees[0], &["rev-parse", "HEAD"]);
    sb.git(&bare, &["update-ref", "refs/merge-requests/7/head", &tip]);
    sb.git(&bare, &["update-server-info"]);
    looks(sb);
    topic
}

everywhere!(
    a_council_over_a_request_leaves_its_branch_to_the_owner,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            of = Some(asked(sb));
        });
        me.goes_to("More");
        me.goes_to("Merge requests");
        me.sees("!7");
        me.press_by("Create", "Retry payments");
        me.press("Council");
        me.press("Review");
        me.press("Let agents work here");
        me.sees("Agents may work here");
        me.press("Start");
        me.sees("Six is too much");
        role(&me.sb, "f1", DONE);
        me.press_by("Defer", "Fix it");
        me.press("Change what it is told");
        me.types("\nfake: write src/retry.rs mended; commit Mend it\n");
        me.press_by("Cancel", "Start");
        me.sees("re-check passed: fix ready");
        me.goes_to("Home");
        me.sees("Its branch is kept for you to push.");
        me.goes_to("Repositories");
        me.menu_of("api");
        me.press("Read only");
        me.goes_to("Merge requests");
        me.press_by("Create", "Retry payments");
        me.sees("Merge…");
        me.sees_no("Council");
    }
);

everywhere!(a_plan_is_read_by_a_council, |place| {
    let (me, topic) = &mut finds(place);
    let modes = me.sb.state.config_dir.join("modes");
    std::fs::copy(modes.join("review.md"), modes.join("plan-review.md")).unwrap();
    let on_plan = |act: &str| {
        let act = act.replace("100 << attempt.min(6)", "# Plan");
        act.replace(
            r#""src/retry.rs", "line": 2"#,
            r##""PLAN.md", "line": 1, "fix": "# A plan""##,
        )
    };
    role(&me.sb, "f1", &format!("{}; {DONE}", on_plan(FINDING)));
    role(&me.sb, "verifier", &format!("{}; {DONE}", on_plan(VERDICT)));
    me.sb
        .commit(&topic.trees[0], "PLAN.md", "# Plan\n", "Plan it");
    me.press_tab("Files");
    me.press("PLAN.md");
    me.press("Council");
    me.finds_written("PLAN.md");
    me.sees("they only read");
    me.press("Start");
    me.sees("PLAN.md:1");
    me.sees("Suggested fix");
    me.sees("Edits to PLAN.md (1)");
});

everywhere!(a_council_at_its_budget_waits_for_a_word, |place| {
    let (me, _topic) = &mut finds(place);
    me.press("Start a Council");
    me.goes_into("Budget");
    me.types("50");
    me.press("Start");
    me.sees("Paused until you press Go on");
    me.press_by("Cancel", "Go on");
    me.sees("2/2 reported");
});

everywhere!(a_council_an_agent_starts_takes_no_screen, |place| {
    let (me, topic) = &mut finds(place);
    me.goes_into("Message");
    me.types(&r#"Ask them
fake: wait gate; act {"action": "council", "args": {"mode": "review", "over": {"branch": {"branch": "retry", "base": "main"}}, "repo": "TREE", "intent": "Is it safe", "focus": "Bugs"}}; say Asked"#.replace(r#""TREE""#, &format!("{:?}", topic.trees[0])));
    me.key("enter");
    me.sees("Ask them");
    me.press_tab("Changes");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.sees("Asked");
    me.sees_no("Review · retry");
    me.press_tab("Mission");
    me.press("Review retry · 1 major");
    me.sees("Six is too much");
});

everywhere!(
    what_a_reviewer_left_behind_is_taken_or_thrown_away,
    |place| {
        let (me, topic) = &mut finds(place);
        let two = "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n[[seat]]\nrole = \"bugs\"\nmodel = \"opus\"\n+++\nReview it.\n";
        common::write(&me.sb.state.config_dir.join("modes"), [("review.md", two)]);
        role(
            &me.sb,
            "f1",
            &format!("write a.txt one; commit Mend it; {DONE}"),
        );
        role(&me.sb, "bugs", "fail It broke");
        me.press("Start a Council");
        me.press("Let agents work on this branch");
        me.sees("you allowed this branch");
        me.press("Start");
        me.sees("1/2 reported");
        me.sees("Nothing found, but not every reviewer reported.");
        if matches!(place, Place::OtherMachine) {
            me.sees("f1 kept detached-run/");
        } else {
            me.press("Throw away");
            me.sees("The branch and its commits are deleted for good.");
            me.press("Cancel");
            me.press("Take it");
            me.sees_no("f1 kept");
            assert_eq!(
                me.sb.git(&topic.trees[0], &["log", "-1", "--format=%s"]),
                "Mend it"
            );
        }
        me.comes_to("what is over is not tried again", |l| {
            l.called("Retry").iter().all(|e| e.label() != Some("Retry"))
        });
    }
);

everywhere!(a_request_is_weighed_before_it_is_taken, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        of = Some(asked(sb));
    });
    for name in ["facts", "thesis", "antithesis", "cost"] {
        let note = format!("false, \"note\": \"The words of {name}\"}}}}");
        role(&me.sb, name, &DONE.replace("false}}", &note));
    }
    let outcome = r#"act {"action": "report_outcome", "args": {"recommend": "ask_author", "accept": "It works", "decline": "It is late", "defer": "It can wait", "ask_author": "Why six", "split": "It is small", "duplicate": "None"}}"#;
    role(&me.sb, "synthesizer", &format!("{outcome}; {DONE}"));
    me.goes_to("More");
    me.goes_to("Merge requests");
    me.sees("!7");
    me.press_by("Create", "Retry payments");
    me.press("Council");
    me.press("Triage");
    me.press("Start");
    me.sees("Recommended: Ask the author");
    me.sees("Why six");
    me.sees("It can wait");
    me.sees("The words of thesis");
});

/// Copies rounds kept among the fixtures of the core.
fn kept(from: &str, to: &Path) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core/tests/fixtures")
        .join(from);
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let to = to.join(entry.file_name());
        match entry.path().is_dir() {
            true => kept(entry.path().to_str().unwrap(), &to),
            false => drop(std::fs::copy(entry.path(), to).unwrap()),
        }
    }
}

everywhere!(the_rounds_of_each_repository_are_read_again, |place| {
    let (me, topic) = &mut finds(place);
    let web = &topic.repos[1];
    kept("council/feat", &web.join(".git/detached/council/feat"));
    kept(
        "revmux/thread-history",
        &topic.trees[0].join(".revmux/tasks/thread-history"),
    );
    me.press("Add a tool");
    me.press("Council");
    me.press("thread-history · 4 rounds");
    me.press("04 · review");
    me.sees("→ still open");
    me.press("01 · review");
    me.sees("returned in 04");
    me.press_by("03 · review", "Open");
    me.sees("Refresh leaves stale counts visible");
    me.press_tab("Council");
    let tasks = topic.trees[0].join(".revmux/tasks");
    std::fs::rename(&tasks, tasks.with_file_name("gone")).unwrap();
    std::fs::write(&tasks, "").unwrap();
    me.press("Refresh rounds");
    me.sees("(os error");
    me.sees("thread-history");
    me.press("api");
    me.press_by("Refresh rounds", "web");
    me.sees_no("thread-history · 4 rounds");
    me.press("Statistics of roles");
    me.press("bugs · 2 raised");
    me.sees("Most frequent dismissal reason: the name is the API's");
    me.press("Close");
    me.press("feat · 2 rounds");
    me.sees("No major or critical finding is open");
    me.press_by("review-1", "Open");
    me.sees("a.rs:10");
    me.press("Which findings");
    me.press("Open");
    me.sees("No matching findings");
    me.press("Set aside (1)");
    me.sees("typo");
    me.press("Which findings");
    me.press("All");
    me.press("Wide");
    me.press("Flow");
    me.sees("4 found → 4 merged → 3 confirmed · 1 rejected");
    me.press("naming · minor · refined");
    me.sees("new · dismissed: the name is the API's");
    me.press("minor · confirmed · stale doc");
    me.sees("new · deferred");
    me.key("k");
    me.sees("new · dismissed");
});

#[test]
fn a_council_beyond_a_lost_line_is_told_as_old() {
    let (me, _topic) = &mut finds(Place::OtherMachine);
    role(&me.sb, "f1", &format!("wait gate; {DONE}"));
    me.press("Start a Council");
    me.press("Start");
    me.sees("1 reviewer at work");
    me.loses_the_line();
    me.sees("· stale");
    std::fs::write(me.sb.path("claude/gate"), "").unwrap();
    me.has_the_line_again();
    me.sees("Nothing found in this round.");
}

everywhere!(
    a_fix_cut_off_waits_and_an_answer_without_commits_is_kept,
    |place| {
        let (me, _topic) = &mut finds(place);
        me.press("Start a Council");
        me.press("Let agents work on this branch");
        me.sees("you allowed this branch");
        me.press("Start");
        me.sees("Six is too much");
        role(&me.sb, "f1", DONE);
        me.press_by("Defer", "Fix it");
        me.press("Change what it is told");
        me.types("\nfake: write src/retry.rs mended; commit Mend it; write src/wip.txt partial; limited-until 4102444800\n");
        me.press("Start");
        me.sees("cut off");
        me.sees("not committed");
        me.sees_no("re-check passed");
        me.sees_no("re-check running");
        me.press("Re-check");
        me.sees("re-check passed: fix ready");
        me.press("Throw away");
        me.press_by("Cancel", "Throw away");
        me.sees_no("re-check passed");
        me.press_by("Defer", "Fix it");
        me.press("Change what it is told");
        me.types("\nfake: say The caller already caps retries at six.\n");
        me.press("Start");
        me.sees("The caller already caps retries at six.");
    }
);

everywhere!(a_question_stays_when_its_council_cannot_start, |place| {
    let (me, topic) = &mut finds(place);
    me.press("Start a Council");
    me.press("What to review");
    me.press("Question");
    me.press("Brainstorm");
    me.goes_into("Your question");
    me.types("What next?");
    me.goes_into("Budget");
    me.types("50k");
    me.sees("they only read");
    me.sb.commit(&topic.trees[0], "late.txt", "late", "Late");
    me.press("Start");
    me.sees("moved since you looked");
    me.press_tab("Mission");
    me.press("Start a Council");
    me.finds_written("What next?");
    me.finds_written("50k");
});

everywhere!(a_form_left_and_opened_again_is_checked_again, |place| {
    let (me, topic) = &mut finds(place);
    me.press("Start a Council");
    me.goes_into("Budget");
    me.types("0.5");
    me.cannot_as("Start", "a number of tokens");
    me.key("secondary-a");
    me.types("50k");
    me.press_by("What to review", "main");
    me.press_line("origin/main");
    me.sees("they only read");
    me.key("escape");
    me.sb.commit(&topic.trees[0], "late.txt", "late", "Late");
    me.press("Start a Council");
    me.press("Start");
    me.sees("Six is too much");
});

everywhere!(
    a_fix_over_a_branch_that_moved_starts_with_its_words,
    |place| {
        let (me, topic) = &mut finds(place);
        me.press("Start a Council");
        me.press("Let agents work on this branch");
        me.sees("you allowed this branch");
        me.press("Start");
        me.sees("Six is too much");
        me.press_by("Defer", "Fix it");
        me.press("Change what it is told");
        me.types("\nfake: write b.txt two; commit Add two\n");
        me.sb.commit(&topic.trees[0], "late.txt", "late", "Late");
        me.press("Start");
        me.sees("moved since");
        me.press("Retry");
        me.sees_no("moved since");
        me.finds_written("commit Add two");
        me.press("Start");
        me.sees("Add two");
    }
);

everywhere!(what_a_fix_asks_waits_under_its_mission, |place| {
    let (me, _topic) = &mut finds(place);
    me.press("Start a Council");
    me.press("Let agents work on this branch");
    me.sees("you allowed this branch");
    me.press("Start");
    me.sees("Six is too much");
    role(&me.sb, "f1", DONE);
    me.press_by("Defer", "Fix it");
    me.press("Change what it is told");
    me.types("\nfake: question multi; write src/retry.rs mended; commit Mend it\n");
    me.press("Start");
    me.goes_to("Home");
    me.sees("Which one?");
    me.sees("Needs you 1");
    me.sees_no("All repositories");
    me.press("Left");
    me.press("Send answer");
    me.sees("Take this fix?");
    me.sees("Needs you 1");
    me.sees_no("All repositories");
});

everywhere!(a_council_at_work_opens_in_its_own_mission, |place| {
    let mut of = None;
    let me = &mut Person::at(place, |sb| {
        of = Some(topic(sb, &["api"]));
        looks(sb);
        crate::past::mission(sb, "docs");
    });
    let _topic = of.unwrap();
    let waits = format!("wait councilgate; {FINDING}; {DONE}");
    role(&me.sb, "f1", &waits);
    me.goes_to("Retry payments");
    me.sees("api · retry");
    me.press("Start a Council");
    me.press("Let agents work on this branch");
    me.sees("you allowed this branch");
    me.press("Start");
    me.sees("0/1 reported");
    me.goes_to("docs work");
    me.sees("docs · topic-docs");
    me.goes_to("Home");
    me.sees("Working now");
    // The menu has a row of that name too.
    me.key("secondary-2");
    me.press("Retry payments");
    me.sees("Review · retry");
    me.sees("api · retry");
    std::fs::write(me.sb.path("claude/councilgate"), "").unwrap();
    me.sees("Six is too much");
});

everywhere!(
    what_the_verifier_wrote_is_shown_and_told_to_the_fix,
    |place| {
        let (me, _topic) = &mut finds(place);
        let refined = VERDICT.replace("confirmed", "refined").replace(
            r#""same_as": "e1""#,
            r#""body": "Only when attempt is negative""#,
        );
        role(&me.sb, "verifier", &format!("{refined}; {DONE}"));
        me.press("Start a Council");
        me.press("Let agents work on this branch");
        me.sees("you allowed this branch");
        me.press("Start");
        me.sees("Six is too much");
        me.sees("Only when attempt is negative");
        me.press_by("Defer", "Fix it");
        me.press("Change what it is told");
        me.finds_written("Only when attempt is negative");
        me.press("Cancel");
        me.press("Wide");
        me.press("Flow");
        me.sees("refined: Only when attempt is negative");
    }
);

#[test]
fn a_dismissed_finding_does_not_block_a_gate_or_mark_the_list_bad() {
    let (me, _topic) = &mut finds(Place::Here);
    let gate = "+++\ngraph = [\"find\", \"verify\", \"gate\"]\nverifiers = [\"sonnet\"]\nblock = [\"critical\", \"major\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nCheck it.\n";
    common::write(&me.sb.state.config_dir.join("modes"), [("gate.md", gate)]);
    me.press("Start a Council");
    me.press("Start");
    me.sees("new · open");
    me.press_by("Defer", "Dismiss");
    me.types("Intended");
    me.press_by("Cancel", "Dismiss");
    me.sees("new · dismissed: Intended");

    me.press("Add a tool");
    me.press("Council");
    me.sees("retry · 1 round");
    me.sees("No critical or major findings");
    me.sees_no("Critical or major findings");
    me.press("Start");
    me.press("Gate");
    me.press_by("Cancel", "Start");
    me.sees("Ship");
    me.sees_no("Do not ship");
}

everywhere!(
    non_review_councils_show_their_answer_instead_of_nothing_found,
    |place| {
        let mut of = None;
        let me = &mut Person::at(place, |sb| {
            of = Some(asked(sb));
        });
        let idea = |title| {
            format!(
                r#"act {{"action": "report_idea", "args": {{"title": "{title}", "body": "How"}}}}; {DONE}"#
            )
        };
        for (name, title) in [
            ("smallest", "Do less"),
            ("user", "Ask the user"),
            ("bold", "Rewrite"),
            ("prior-art", "Copy it"),
        ] {
            role(&me.sb, name, &idea(title));
        }
        let group = r#"act {"action": "report_group", "args": {"ids": ["user-1", "smallest-1"]}}"#;
        role(&me.sb, "cluster", &format!("{group}; {DONE}"));
        let rank = |id, value, cost| {
            format!(
                r#"act {{"action": "report_rank", "args": {{"idea": "{id}", "value": {value}, "cost": {cost}, "reason": "Because"}}}}"#
            )
        };
        let ranks = [
            rank("bold-1", 3, 5),
            rank("user-1", 4, 1),
            rank("prior-art-1", 1, 5),
        ];
        role(&me.sb, "ranker", &format!("{}; {DONE}", ranks.join("; ")));
        for name in ["facts", "thesis", "antithesis", "cost"] {
            role(&me.sb, name, DONE);
        }
        let rebuttal = DONE.replace("false}", r#"false, "note": "not so"}"#);
        role(&me.sb, "rebuttal", &rebuttal);
        let synth = r#"act {"action": "report_synthesis", "args": {"recommendation": "Keep it", "why": "The case holds."}}"#;
        role(&me.sb, "judge", &format!("{synth}; {DONE}"));
        let outcome = r#"act {"action": "report_outcome", "args": {"recommend": "ask_author", "accept": "It works", "decline": "It is late", "defer": "It can wait", "ask_author": "Why six", "split": "It is small", "duplicate": "None"}}"#;
        role(&me.sb, "synthesizer", &format!("{outcome}; {DONE}"));

        me.goes_to("Retry payments");
        me.press("Start a Council");
        me.press("What to review");
        me.press("Question");
        me.press("Brainstorm");
        me.goes_into("Your question");
        me.types("What next?");
        me.press("Start");
        me.sees("3 of 3 ideas ranked");
        me.sees_no("nothing found");
        me.press_tab("Mission");
        me.sees("3 ideas");
        me.sees_no("nothing found");
        me.sees_no("No critical or major findings");
        me.press("Add a tool");
        me.press("Council");
        me.sees("What next? · 1 round · 3 ideas");
        me.sees_no("nothing found");
        me.sees_no("No critical or major findings");
        me.press("What next? · 1 round");
        me.sees("3 ideas");
        me.sees_no("nothing found");

        me.press_tab("Council");
        me.press("Start");
        me.press("What to review");
        me.press("Question");
        me.goes_into("Your question");
        me.types("Should it stay?");
        me.press_by("Cancel", "Start");
        me.sees("Recommended: Keep it");
        me.sees_no("nothing found");
        me.press_tab("Mission");
        me.sees("Recommended: Keep it");
        me.sees_no("nothing found");
        me.sees_no("No critical or major findings");
        me.press_tab("Council");
        me.sees("Should it stay? · 1 round · Recommended: Keep it");
        me.sees_no("nothing found");
        me.sees_no("No critical or major findings");
        me.press("Should it stay? · 1 round");
        me.sees("Recommended: Keep it");
        me.sees_no("nothing found");

        me.goes_to("More");
        me.goes_to("Merge requests");
        me.sees("!7");
        me.press_by("Create", "Retry payments");
        me.press("Council");
        me.press("Triage");
        me.press("Start");
        me.sees("Recommended: Ask the author");
        me.sees_no("nothing found");
        me.goes_to("Retry payments");
        me.sizes(2000., 1000.);
        me.press_tab("Council");
        me.press("Refresh rounds");
        me.sees("Recommended: Ask the author");
        me.sees_no("nothing found");
        me.sees_no("No critical or major findings");
        me.press("Recommended: Ask the author");
        me.sees("Recommended: Ask the author");
        me.sees_no("nothing found");
    }
);

#[test]
fn a_council_can_be_cancelled_while_preparing() {
    let (me, _topic) = &mut finds(Place::Here);
    let root = council::root::root(&me.sb.state);
    let held = council::root::lock(&root, &|| false).unwrap();
    me.press("Start a Council");
    me.press("Start");
    me.sees("Preparing…");
    me.press("Cancel");
    me.sees("Cancelled before it started");
    drop(held);
}

#[test]
fn a_paused_council_does_not_hide_a_chats_limit_or_next_agent_banner() {
    let mut of = None;
    let me = &mut Person::at(Place::Here, |sb| {
        of = Some(topic(sb, &["api", "web"]));
        looks(sb);
        common::codex(sb);
    });
    let _topic = of.unwrap();
    me.press("Retry payments");
    me.sees("2 repositories, 2 files");
    me.press("Start a Council");
    me.goes_into("Budget");
    me.types("50");
    me.press("Start");
    me.sees("The budget of 50 tokens is reached");
    // Hide the round tab so the paused notice on screen belongs to the chat's standing banners.
    me.press_tab("Mission");
    me.sees("The budget of 50 tokens is reached");

    me.goes_into("Message");
    me.types("Check\nfake: say Checked");
    me.key("enter");
    me.hears("Checked");
    me.sees_no("Working 1");

    me.press("Default model");
    me.press("Agent");
    me.press("Codex");
    me.sees("Codex goes on from your next message");
    me.sees("Keep Claude");
    me.sees("The budget of 50 tokens is reached");

    me.press("Keep Claude");
    me.sees_no("Codex goes on from your next message");
    me.sees("The budget of 50 tokens is reached");

    me.goes_into("Message");
    me.types("Again\nfake: limited-until 4070908800");
    me.key("enter");
    me.sees("Claude's limit is out until ");
    me.sees("Try now");
    me.sees("Go on with Codex");
    me.sees("The budget of 50 tokens is reached");
}

everywhere!(
    a_council_round_shows_its_question_and_document_in_header_and_tab,
    |place| {
        let (me, topic) = &mut finds(place);
        let modes = me.sb.state.config_dir.join("modes");
        std::fs::copy(modes.join("review.md"), modes.join("plan-review.md")).unwrap();
        let done =
            r#"act {"action": "done", "args": {"nothing_found": true, "note": "Six retries."}}"#;
        role(&me.sb, "facts", done);
        me.sb
            .commit(&topic.trees[0], "docs/PLAN.md", "# Plan\n", "Plan it");

        me.press("Start a Council");
        me.press("What to review");
        me.press("Question");
        me.press("Self-check");
        me.goes_into("Your question");
        me.types("Why six retries?");
        me.press("Start");
        me.sees("1/1 reported");
        me.sees("Why six retries?");
        me.press_tab("Self check · Why six retries?");

        me.press_tab("Files");
        me.press("docs");
        me.press("PLAN.md");
        me.sees_no("Reading the file…");
        me.press("Council");
        me.press("Start");
        me.sees("2/2 reported");
        me.sees("docs/PLAN.md");
        me.press_tab("Plan review · PLAN.md");
    }
);

everywhere!(
    a_paused_council_and_fix_recheck_say_paused_and_offer_go_on,
    |place| {
        let (me, _topic) = &mut finds(place);
        me.press("Start a Council");
        me.press("Let agents work on this branch");
        me.sees("you allowed this branch");
        me.goes_into("Budget");
        me.types("50");
        me.press("Start");
        me.sees("Paused until you press Go on");

        me.press("Add a tool");
        me.press("Council");
        me.sees("Paused · 1 round");
        me.sees_no("Running · 1 round");

        me.press_tab("Review · retry");
        me.press_by("Cancel", "Go on");
        me.sees("Six is too much");

        role(
            &me.sb,
            "f1",
            &format!("limited-until 4102444800\nfake-resume: {DONE}"),
        );
        me.press_by("Defer", "Fix it");
        me.press("Change what it is told");
        me.types("\nfake: write src/retry.rs mended; commit Mend it\n");
        me.press_by("Cancel", "Start");
        me.sees("Fix: re-check paused");
        me.sees_no("re-check running");
        me.press_by("See the re-check", "Go on");
        me.sees("re-check passed: fix ready");
    }
);

#[test]
fn accepting_fix_settings_does_not_steal_focus_from_chat() {
    let (me, topic) = &mut finds(Place::Here);
    me.sizes(1600., 1000.);
    me.press("Start a Council");
    me.press("Let agents work on this branch");
    me.sees("you allowed this branch");
    me.press("Start");
    me.sees("Six is too much");
    let hook = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "x"}]}]}}"#;
    let tree = &topic.trees[0];
    std::fs::create_dir_all(tree.join(".claude")).unwrap();
    me.sb.commit(tree, ".claude/settings.json", hook, "Hook");
    me.press_by("Defer", "Fix it");
    me.sees("Accept these settings");
    let held = me.work_waits();
    me.press("Accept these settings");
    me.press_field("Message");
    me.types("still ");
    drop(held);
    me.sees("Change what it is told");
    me.types("in chat");
    me.finds_written("still in chat");
}

#[test]
fn a_late_fix_diff_from_home_does_not_steal_another_page() {
    let (me, _topic) = &mut finds(Place::Here);
    me.press("Start a Council");
    me.press("Let agents work on this branch");
    me.sees("you allowed this branch");
    me.press("Start");
    me.sees("Six is too much");
    role(&me.sb, "f1", DONE);
    me.press_by("Defer", "Fix it");
    me.press("Change what it is told");
    me.types("\nfake: write src/retry.rs mended; commit Mend it\n");
    me.press("Start");
    me.sees("re-check passed: fix ready");
    me.goes_to("Home");
    me.sees("Take this fix?");

    let held = me.work_waits();
    me.press_by("Take this fix?", "Open");
    me.goes_to("History");
    drop(held);
    me.sees("1 mission ");
    let look = me.stands_still();
    assert!(look.says("1 mission "), "{}", look.describe());
    assert_eq!(look.times("retry.rs"), 0, "{}", look.describe());

    me.goes_to("Home");
    me.sees("Take this fix?");
    me.press_by("Take this fix?", "Open");
    me.sees("retry.rs");
}
