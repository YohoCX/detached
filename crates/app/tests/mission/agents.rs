//! The Agents tool of a mission.

use std::time::Duration;

use detached_core::host::{SendAct, WatchAct};
use gpui_kit::Entity;
use kernel::host::Identity;
use kernel::resource;
use kernel::session::resources::Load;

use super::*;
use crate::remote_states::older_host_pipe;

/// Windows does not tell what a process uses.
fn uses(app: &mut VisualTestContext, times: usize) -> bool {
    let block = row_texts(app, "team.workers").join(" ");
    block.contains("Lead")
        && match cfg!(windows) {
            true => block.contains("CPU and memory not known"),
            false => block.matches("Memory ").count() == times,
        }
}

#[gpui_kit::test]
fn the_agents_say_what_they_use_what_they_wrote_and_wait_for_and_one_is_stopped(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        WorkLimit::NoLimit.save(&sb.state).unwrap();
        let mut topic = topic(sb, &["api"]);
        topic.open_mr(sb, 0, 142, &[("test", Status::Running)]);
        marks::mark_repo(&sb.state, &topic.set.members[0].path).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    app.click(SharedString::from(format!("sessions.row.{}", topic.set.id)));
    wait_until(app, |app| app.find("chat.composer").is_some());
    let repo = topic.set.members[0].path.clone();
    let call = work_act(&repo, "Index the files\nfake: stall");
    send_lead(app, &topic.ws, &topic.set.id, call);
    let worker = |app: &mut VisualTestContext| {
        app.update(|_, cx| inbox::workers(Workspace::get(cx).scope().id(), cx).next())
    };
    let id = |app: &mut VisualTestContext| {
        let worker = worker(app)?;
        app.update(|_, cx| worker.read(cx).id.clone())
    };
    wait_until(app, |app| id(app).is_some());
    let id = id(app).unwrap();

    open(app, &topic.set.id, "team");
    let row = SharedString::from(format!("team.worker.{id}"));
    let told = |app: &mut VisualTestContext, at: ElementId| row_texts(app, at).join(" ");
    // Windows does not tell what a process uses.
    let uses = if cfg!(windows) {
        "Index the files"
    } else {
        "Memory"
    };
    wait_until_or(
        app,
        |app| told(app, row.clone().into()).contains(uses),
        |app| told(app, row.clone().into()),
    );

    app.update(|_, cx| {
        let lead = chat::open(cx).into_iter().find_map(|(.., c)| {
            let c = c.read(cx);
            c.conversation(cx).map(String::from)
        });
        let watch = WatchAct {
            repo: Some(repo.clone()),
            process: None,
            pipeline: None,
        };
        inbox::watch(cx, &id, &Identity::owner(), &watch).unwrap();
        let text = "The index is ready".into();
        let (to, reply_to) = (lead.unwrap(), None);
        inbox::send(cx, &id, &SendAct { to, text, reply_to }).detach();
    });
    wait_until(app, |app| {
        told(app, ("team.message", 0usize).into()).contains("The index is ready")
            && told(app, ("team.watch", 0usize).into()).contains("pipeline")
    });

    app.update(|w, cx| w.hover(row.clone(), cx));
    app.update(|w, cx| w.within(row.clone()).click("stop", cx));
    app.click("team.stop.go");
    wait_until_or(
        app,
        |app| told(app, row.clone().into()).contains("stopped"),
        |app| told(app, row.clone().into()),
    );
}

#[gpui_kit::test]
fn the_lead_says_what_it_uses_and_the_head_the_sum_only_while_it_is_looked_at(
    cx: &mut TestAppContext,
) {
    let mut of = None;
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &fake());
        WorkLimit::NoLimit.save(&sb.state).unwrap();
        let topic = topic(sb, &["api"]);
        marks::mark_repo(&sb.state, &topic.set.members[0].path).unwrap();
        of = Some(topic);
    });
    let topic = of.unwrap();
    let id = topic.set.id.clone();
    app.click(SharedString::from(format!("sessions.row.{id}")));
    wait_until(app, |app| app.find("chat.composer").is_some());
    let call = work_act(&topic.set.members[0].path, "Index the files\nfake: stall");
    send_lead(app, &topic.ws, &id, call);
    open(app, &id, "team");
    let block = |app: &mut VisualTestContext| row_texts(app, "team.workers").join(" ");
    wait_until_or(app, |app| uses(app, 3), block);
    app.executor().advance_clock(Duration::from_secs(3));
    let cpu = |app: &mut VisualTestContext| block(app).matches("CPU ").count() == 3;
    wait_until_or(app, |app| cfg!(windows) || cpu(app), block);

    let read = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            let scope = Workspace::get(cx).scope().id().clone();
            resource::find_named::<Load>(cx, &scope, &format!("load\0{id}")).is_some()
        })
    };
    assert!(read(app));
    app.executor().advance_clock(Duration::from_secs(3));
    app.run_until_parked();
    assert!(read(app));
    open(app, &id, "changes");
    app.executor().advance_clock(Duration::from_secs(6));
    wait_until(app, |app| !read(app));
    open(app, &id, "team");
    wait_until_or(app, |app| uses(app, 3), block);
}

#[gpui_kit::test]
fn a_host_says_what_its_agents_use_and_an_older_one_that_it_is_not_known(cx: &mut TestAppContext) {
    let host = cx.new_app();
    let sb = Sandbox::new();
    let folder = sb.path("repos");
    fs::create_dir_all(&folder).unwrap();
    let folder = folder.display().to_string();
    sb.state.add_folder(None, folder).unwrap();
    claude(&sb, &fake());
    let topic = topic(&sb, &["api"]);
    let (home, id) = (topic.ws.clone(), topic.set.id.clone());
    let Sandbox { dir: _host, state } = sb;
    host.executor().allow_parking();
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let app = &mut open_app(cx);
    let look = |app: &mut VisualTestContext, remote: &Entity<Remote>| {
        wait_until(app, |app| {
            app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
        });
        let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
        app.workspace(|w, cx| w.switch_scope(&scope, cx));
        wait_until(app, |app| {
            app.workspace(|w, cx| w.view(cx).sessions().iter().any(|set| set.id == id))
        });
        open(app, &id, "team");
    };
    let block = |app: &mut VisualTestContext| row_texts(app, "team.workers").join(" ");
    let new = host.read(|server| {
        app.update(|_, cx| Remote::loopback("new".into(), home.clone(), server, cx))
    });
    look(app, &new);
    app.click(SharedString::from(format!("sessions.row.{id}")));
    wait_until(app, |app| app.find("chat.composer").is_some());
    app.click("chat.composer");
    app.input("Hello");
    app.press("enter");
    wait_until(app, |app| shown(app, "said Hello"));
    open(app, &id, "team");
    wait_until_or(app, |app| uses(app, 2), block);

    let (_accept, pipe) = older_host_pipe(&host);
    let old = app.update(|_, cx| Remote::connect("old".into(), home.clone(), pipe, cx));
    look(app, &old);
    let not_known = |app: &mut VisualTestContext| block(app).contains("CPU and memory not known");
    wait_until_or(app, not_known, block);
}
