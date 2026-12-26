//! The branch over the field, and the sheet that changes it.

use super::*;

/// `api` with a branch of its own to go from, `web` without a server.
fn two(cx: &mut TestAppContext) -> TestApp {
    let app = open(cx, &["api", "web"]);
    let api = app.sb.path("repos/api");
    app.sb.git(&api, &["branch", "develop"]);
    app
}

fn line(app: &mut VisualTestContext) -> String {
    label(app, "today.branch").unwrap_or_default()
}

fn members(app: &mut TestApp) -> Vec<(Option<String>, String)> {
    let made = |app: &mut VisualTestContext| {
        app.workspace(|w, cx| {
            let w = w.view(cx);
            let set = w.sessions().iter().find(|s| s.id == w.session_id())?;
            let ready = set.members.iter().all(|m| m.state.usable());
            (ready && !set.members.is_empty()).then(|| {
                let of = set.members.iter();
                of.map(|m| (m.branch.clone(), m.base_sha.clone())).collect()
            })
        })
    };
    wait_until(app, |app| made(app).is_some());
    made(app).unwrap()
}

#[gpui_kit::test]
fn the_field_says_the_branch_and_what_it_goes_from_and_a_press_changes_both(
    cx: &mut TestAppContext,
) {
    let app = &mut two(cx);
    let api = app.sb.path("repos/api");
    app.sb.git(&api, &["switch", "-q", "develop"]);
    let develop = app.sb.commit(&api, "late", "late\n", "late");
    app.sb.git(&api, &["switch", "-q", "main"]);
    wait_until(app, |app| app.find("today.repo.web").is_some());
    assert!(off(app, "today.branch"), "nothing is picked yet");

    app.click("today.repo.api");
    wait_until(app, |app| line(app) == "New branch from main");
    app.press("secondary-n");
    app.input("say Faster search");
    wait_until(app, |app| {
        line(app) == "feature/say-faster-search from main"
    });
    app.click("today.repo.web");

    app.click("today.branch");
    let named = text_in(app, "today.branch.name").unwrap();
    assert_eq!(named.value(), Some("feature/say-faster-search"));
    app.click(("today.base", 0usize));
    app.input("develop");
    pick_branch(app, "develop");
    wait_until(app, |app| {
        label(app, ("today.base", 0usize)).as_deref() == Some("develop")
    });
    let field = text_in(app, "today.branch.name").unwrap().bounds();
    app.simulate_click(field.center(), gpui_kit::Modifiers::default());
    app.press("secondary-a");
    app.input("two words");
    wait_until(app, |app| {
        label(app, "today.branch.wrong").is_some_and(|why| why.contains("Git takes no spaces"))
    });
    app.press("escape");
    assert!(app.find("today.wrong").is_some() && off(app, "today.start"));

    app.click("today.branch");
    let field = text_in(app, "today.branch.name").unwrap();
    assert_eq!(field.value(), Some("two words"), "what was typed stays");
    app.press("secondary-a");
    app.input("fix/search");
    app.click("today.branch.done");
    wait_until(app, |app| line(app) == "fix/search from develop and main");
    assert!(app.find("today.wrong").is_none());

    app.click("today.start");
    let made = members(app);
    assert!(made.iter().all(|(b, _)| b.as_deref() == Some("fix/search")));
    assert_eq!(made[0].1, develop);
    assert_ne!(made[1].1, develop);
    app.press("secondary-n");
    app.click("today.repo.api");
    wait_until(app, |app| line(app) == "New branch from main");
}

#[gpui_kit::test]
fn an_untouched_branch_gets_a_free_name_and_a_wrong_base_is_told_before_the_start(
    cx: &mut TestAppContext,
) {
    let app = &mut two(cx);
    let api = app.sb.path("repos/api");
    app.sb.git(&api, &["branch", "feature/say-hi"]);
    wait_until(app, |app| app.find("today.repo.api").is_some());
    app.click("today.repo.api");
    app.press("secondary-n");
    app.input("say hi");
    wait_until(app, |app| line(app) == "feature/say-hi-2 from main");

    app.click("today.branch");
    app.click(("today.base", 0usize));
    app.input("nowhere");
    pick_branch(app, "Use “nowhere”");
    let wrong = "There is no nowhere here";
    wait_until(app, |app| {
        label(app, ("today.base.wrong", 0usize)).as_deref() == Some(wrong)
    });
    app.press("escape");
    assert_eq!(label(app, "today.wrong").as_deref(), Some(wrong));
    app.click("today.branch");
    app.click(("today.base", 0usize));
    pick_branch(app, "As in settings");
    app.press("escape");
    wait_until(app, |app| app.find("today.wrong").is_none());
    app.click("today.start");
    let branch = members(app).remove(0).0;
    assert_eq!(branch.as_deref(), Some("feature/say-hi-2"));
}

#[gpui_kit::test]
fn a_repository_without_commits_says_so_before_the_start(cx: &mut TestAppContext) {
    let app = &mut two(cx);
    let api = app.sb.path("repos/api");
    app.sb.git(&api, &["switch", "-q", "--orphan", "empty"]);
    wait_until(app, |app| app.find("today.repo.api").is_some());
    app.click("today.repo.api");
    app.press("secondary-n");
    app.input("say hi");
    let wrong = "api has no commits to start from yet";
    wait_until(app, |app| {
        label(app, "today.wrong").as_deref() == Some(wrong)
    });
    assert!(off(app, "today.start"));
}
