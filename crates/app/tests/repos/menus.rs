//! The menu of the Repositories page and what a repository's own menu adds to its page.

use super::*;

fn servers_have(sb: &Sandbox, repo: &Path, branch: &str) -> bool {
    let name = format!("origin/{branch}");
    !sb.git(repo, &["branch", "-r", "--list", &name]).is_empty()
}

#[gpui_kit::test]
fn the_menu_of_the_page_forgets_gone_branches_and_finds_new_repositories(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        for name in ["api", "web"] {
            let at = pushed(sb, name);
            sb.git(&at, &["push", "-q", "origin", "main:old"]);
            sb.git(&at, &["fetch", "-q"]);
            let bare = sb.path(&format!("{name}.git"));
            sb.git(&bare, &["branch", "-D", "old"]);
            assert!(servers_have(sb, &at, "old"));
        }
    });
    open_repositories(cx);
    cx.click("repositories.more");
    cx.click("prune-all");
    says(cx, "Pruned 2 of 2 repositories", false);
    for name in ["api", "web"] {
        let at = cx.sb.path("repos").join(name);
        assert!(!servers_have(&cx.sb, &at, "old"));
    }

    let new = path(repo(&cx.sb, "later"));
    cx.click("repositories.more");
    cx.click("look-again");
    wait_until(cx, |cx| paths(cx).contains(&new));
}

#[gpui_kit::test]
fn a_repository_is_compared_with_its_main_branch_from_its_menu(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let at = pushed(sb, "api");
        sb.git(&at, &["checkout", "-qb", "topic"]);
        sb.commit(&at, "topic.txt", "topic\n", "topic");
    });
    open_repositories(cx);
    let api = path(cx.sb.path("repos/api"));
    let id = row(cx, &api);
    cx.click(id);
    cx.click("repository.tab.changes");
    let from = |cx: &mut VisualTestContext, at: usize| {
        cx.update(|w, _| w.within("changes.from").find(("option", at)).checked()) == Some(true)
    };
    assert!(from(cx, 1), "it begins with what is not committed");

    open_repositories(cx);
    repo_menu(cx, &api);
    cx.click("branch");
    cx.click("compare");
    wait_until(cx, |cx| {
        cx.find("changes.file.0.0")
            .is_some_and(|file| file.label() == Some("topic.txt"))
    });
    assert!(from(cx, 0));

    // The page made anew begins as ever.
    cx.update(|w, cx| {
        pages::forget(pages::REPOSITORY, w, cx);
        w.refresh();
    });
    settle(cx);
    assert!(from(cx, 1), "it was asked once");
}
