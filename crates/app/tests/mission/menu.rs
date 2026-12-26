//! The row of a mission in the menu and what its own menu does.

use super::*;

fn at(place: &str, set: &str) -> SharedString {
    SharedString::from(format!("sessions.{place}.{set}"))
}

fn members(app: &mut VisualTestContext, set: &str) -> Vec<String> {
    app.workspace(|w, cx| {
        let set = w.view(cx).sessions().iter().find(|s| s.id == set).unwrap();
        set.members.iter().map(|m| m.repo.clone()).collect()
    })
}

#[gpui_kit::test]
fn a_mission_tells_its_tasks_and_repositories_leave_it_from_its_menu(cx: &mut TestAppContext) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        let topic = topic(sb, &["api", "web", "docs"]);
        topic.add_task(sb, "Back off", Step::Done);
        topic.add_task(sb, "Tell the person", Step::Later);
        fs::remove_dir_all(&topic.trees[2]).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    let id = topic.set.id.clone();
    let row = at("row", &id);
    wait_until(app, |app| {
        label(app, at("about", &id)).is_some_and(|about| about.contains("1 of 2 tasks done"))
    });

    let [api, web, docs] = ["api", "web", "docs"].map(|name| {
        let mut all = topic.set.members.iter().map(|m| m.repo.clone());
        all.find(|repo| Path::new(repo).ends_with(name)).unwrap()
    });
    app.update(|w, cx| w.right_click(row.clone(), cx));
    app.click("without");
    app.click(SharedString::from(format!("without-{web}")));
    wait_until(app, |app| app.find("trees.keep").is_some());
    app.click("trees.keep");
    wait_until(app, |app| members(app, &id) == [api.clone(), docs.clone()]);
    assert!(topic.trees[1].exists(), "its worktree stays");

    wait_until(app, |app| {
        app.workspace(|w, cx| {
            let set = w.view(cx).sessions().iter().find(|s| s.id == id).unwrap();
            !set.members[1].state.usable()
        })
    });
    app.update(|w, cx| w.right_click(row.clone(), cx));
    app.click("drop");
    wait_until(app, |app| members(app, &id) == [api.clone()]);
}
