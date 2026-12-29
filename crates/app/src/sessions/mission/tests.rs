use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::adapters::{BLOCK, CLAUDE, Config, PROVIDERS};
use detached_core::git::testutil::Sandbox;
use detached_core::sessions::{self, Workset};
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext, TestAppContext, VisualTestContext};
use kernel::calls::Pipe;
use kernel::remote::{LinkState, Remote};
use kernel::workset::acceptance::{self, Draft};
use kernel::workspace::Workspace;

use super::Mission;

fn seed_staged_mission(with_claude: bool) -> (Sandbox, String, Workset, String) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    let ws = sb.state.save_workspace("Office".into(), None).unwrap();
    sb.state
        .add_folder(Some(ws.clone()), repo.display().to_string())
        .unwrap();
    let tree = sb.path("retry");
    let checkout = tree.display().to_string();
    sb.git(&repo, &["worktree", "add", "-qb", "retry", &checkout]);
    fs::write(tree.join("change.txt"), "hello\n").unwrap();
    sb.git(&tree, &["add", "change.txt"]);
    let set = sessions::adopt(
        &sb.state,
        &ws,
        "Retry payments",
        std::slice::from_ref(&checkout),
    )
    .unwrap();
    if with_claude {
        let cli = detached_core::testutil::claude::fake()
            .display()
            .to_string();
        let mut all = PROVIDERS.map(|p| (p.id.into(), "/nowhere/agent".into()));
        all[0].1 = cli;
        let config = Config {
            cli: all.into(),
            ..Config::default()
        };
        sb.state.set_block(BLOCK, config).unwrap();
        let dir = sb.path("claude");
        fs::create_dir_all(&dir).unwrap();
        let mut env = sb.state.env.write().unwrap();
        env.vars
            .push(("CLAUDE_CONFIG_DIR".into(), dir.display().to_string()));
        for key in CLAUDE.env {
            if !env.vars.iter().any(|(name, _)| name == key) {
                env.vars.push((key.to_string(), String::new()));
            }
        }
    }
    (sb, ws, set, checkout)
}

fn boot(cx: &mut TestAppContext, state: detached_core::state::AppState) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        crate::actions::init(cx);
        kernel::ui_state::install(Default::default(), cx);
        cx.set_global(kernel::plugins::CatalogSource {
            url: String::new(),
            key: String::new(),
        });
        kernel::init(Arc::new(state), cx);
        crate::register(cx);
    });
    kernel::wait_until(cx, |cx| {
        kernel::settings::Settings::global(cx)
            .read(cx)
            .revision()
            .is_some()
            && !kernel::invalidate::rescanning(cx)
    });
}

fn wait_window(cx: &mut VisualTestContext, done: impl Fn(&App) -> bool) {
    let started = Instant::now();
    loop {
        if cx.read(&done) {
            return;
        }
        cx.run_until_parked();
        if cx.read(&done) {
            return;
        }
        assert!(
            started.elapsed() < detached_core::testutil::scaled(Duration::from_secs(30)),
            "timed out waiting for mission view"
        );
        let tick = cx.executor().timer(Duration::from_millis(10));
        cx.foreground_executor().block_test(tick);
    }
}

#[gpui_kit::test]
fn mission_redraws_when_a_commit_message_draft_finishes_or_stops(cx: &mut TestAppContext) {
    let (sb, _ws, set, checkout) = seed_staged_mission(true);
    let Sandbox { dir: _dir, state } = sb;
    boot(cx, state);

    let mission = cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(&set.id, cx));
        cx.new(Mission::new)
    });
    kernel::wait_until(cx, |cx| {
        mission
            .read(cx)
            .facts
            .read(cx)
            .row(&checkout, cx)
            .is_some_and(|r| matches!(&r.staged, Ok(Some(_))) && r.selection().is_some())
    });
    cx.run_until_parked();

    let hits = Rc::new(Cell::new(0usize));
    let count = hits.clone();
    let _obs = cx.update(|cx| cx.observe(&mission, move |_, _| count.set(count.get() + 1)));
    let (scope, selection, staged) = cx.read(|cx| {
        let row = mission.read(cx).facts.read(cx).row(&checkout, cx).unwrap();
        let staged = row.staged.as_ref().unwrap().clone().unwrap();
        (
            Workspace::get(cx).scope().clone(),
            row.selection().unwrap(),
            staged,
        )
    });

    hits.set(0);
    let done = cx.update(|cx| scope.draft_commit_message(cx, set.id.clone(), selection, staged));
    cx.foreground_executor().block_test(done).unwrap();
    cx.run_until_parked();
    assert!(
        cx.read(|cx| matches!(
            acceptance::peek(cx, scope.id(), &set.id).and_then(|r| r.drafts.get(&checkout)),
            Some(Draft::Ready(_))
        )),
        "draft did not finish"
    );
    assert!(
        hits.get() > 0,
        "Mission did not redraw when commit message draft finished"
    );

    cx.update(|cx| {
        acceptance::run(cx, scope.id(), &set.id).update(cx, |run, cx| {
            run.drafts.insert(checkout.clone(), Draft::Running(999));
            cx.notify();
        });
    });
    cx.run_until_parked();
    hits.set(0);
    let stop = cx.update(|cx| scope.cancel_commit_draft(cx, set.id.clone(), checkout.clone(), 999));
    cx.foreground_executor().block_test(stop).unwrap();
    cx.run_until_parked();
    assert!(
        hits.get() > 0,
        "Mission did not redraw when commit message draft stopped"
    );
    cx.update(kernel::end);
}

#[gpui_kit::test]
fn remote_write_message_shows_loading_while_request_is_in_flight(cx: &mut TestAppContext) {
    let (host_sb, host_ws, set, checkout) = seed_staged_mission(false);
    let mut host = cx.new_app();
    let Sandbox {
        dir: _host_dir,
        state: host_state,
    } = host_sb;
    host.executor().allow_parking();
    host.update(|cx| kernel::init(Arc::new(host_state), cx));
    kernel::wait_until(&mut host, |cx| {
        kernel::settings::Settings::global(cx)
            .read(cx)
            .revision()
            .is_some()
            && !kernel::invalidate::rescanning(cx)
    });

    let hold_draft = Rc::new(Cell::new(false));
    let held_pipes = Rc::new(RefCell::new(Vec::<Pipe>::new()));
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let hold = hold_draft.clone();
    let kept = held_pipes.clone();
    let _serve = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(mut pipe) = rx.next().await {
                if hold.get() {
                    let Some(first) = pipe.rx.next().await else {
                        continue;
                    };
                    if first
                        .get(4..)
                        .and_then(|b| std::str::from_utf8(b).ok())
                        .is_some_and(|s| s.contains("draftAcceptance"))
                    {
                        kept.borrow_mut().push(pipe);
                        continue;
                    }
                    let (mut fwd_tx, fwd_rx) = mpsc::channel::<Vec<u8>>(8);
                    let rest = std::mem::replace(&mut pipe.rx, fwd_rx);
                    cx.spawn(async move |_| {
                        _ = fwd_tx.send(first).await;
                        _ = rest.map(Ok).forward(fwd_tx).await;
                    })
                    .detach();
                }
                cx.update(|cx| kernel::calls::serve_local(cx, pipe))
                    .detach();
            }
        })
    });

    let Sandbox {
        dir: _client_dir,
        state: client_state,
    } = Sandbox::new();
    boot(cx, client_state);
    let remote = cx.update(|cx| {
        let tx = tx.clone();
        Remote::connect(
            "home".into(),
            host_ws.clone(),
            move || {
                let (client, server) = Pipe::pair();
                tx.unbounded_send(server).unwrap();
                std::future::ready(Ok(client))
            },
            cx,
        )
    });
    kernel::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    cx.update(|cx| {
        let scope = remote.read(cx).scope().id().clone();
        Workspace::global(cx).update(cx, |w, cx| {
            w.switch_scope(&scope, cx);
            w.switch_session(&set.id, cx);
        });
    });

    let (base, cx) = cx.add_window_view(|window, cx| {
        let mission = cx.new(Mission::new);
        gpui_kit::base::Root::new(mission, window, cx)
    });
    let mission = cx.update(|_, cx| base.read(cx).view().clone().downcast::<Mission>().unwrap());
    wait_window(cx, |cx| {
        mission
            .read(cx)
            .facts
            .read(cx)
            .row(&checkout, cx)
            .is_some_and(|r| matches!(&r.staged, Ok(Some(_))) && r.selection().is_some())
    });

    hold_draft.set(true);
    mission.update(cx, |m, cx| m.write_message(false, cx));
    cx.run_until_parked();
    let shown: Vec<String> = cx.update(|w, cx| {
        w.refresh();
        w.render_frame(cx);
        texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_owned())
            .collect()
    });
    assert!(
        shown
            .iter()
            .any(|t| t.contains("Reading the staged files…")),
        "expected loading message while remote draft is in flight, saw {shown:?}"
    );
    assert!(
        !shown.iter().any(|t| t.contains("Nothing was written.")),
        "showed empty state while remote draft is in flight: {shown:?}"
    );

    held_pipes.borrow_mut().clear();
    cx.update(|_, cx| kernel::end(cx));
    host.update(kernel::end);
}
