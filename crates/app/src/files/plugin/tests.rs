use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::git::testutil::Sandbox;
use detached_core::plugins::Scope as PluginScope;
use detached_core::plugins::files::{Card, Keep, Mark, ReadResult, Taker, Variable, VariableState};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Task,
    TestAppContext, VisualTestContext, Window, div,
};
use kernel::calls::Scope;
use kernel::resource::{self, Interest, Policy};
use kit::code::EditorState;
use tempfile::TempDir;

use super::{File, PluginFile, marks_of};
use crate::files::form::{FillEvent, Filled};
use crate::files::result::MarkId;

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui_kit::Empty
    }
}

fn read_with(first: u32, second: u32, missing: bool) -> ReadResult {
    let lacks = if missing {
        vec!["token".into()]
    } else {
        vec![]
    };
    let var = Variable {
        name: "token".into(),
        state: if missing {
            VariableState::Missing
        } else {
            VariableState::Value
        },
        text: (!missing).then(|| "abc".into()),
        source: None,
        place: String::new(),
        from: None,
    };
    ReadResult {
        marks: vec![
            Mark {
                line: first,
                title: "First".into(),
            },
            Mark {
                line: second,
                title: "Second".into(),
            },
        ],
        environments: true,
        cards: vec![
            Card {
                line: first,
                title: "First".into(),
                lacks: Some(vec![]),
                ..Card::default()
            },
            Card {
                line: second,
                title: "Second".into(),
                lacks: Some(lacks),
                ..Card::default()
            },
        ],
        variables: vec![var],
        ..ReadResult::default()
    }
}

fn taker() -> Taker {
    Taker {
        scope: PluginScope::Global,
        id: "demo".into(),
        name: "Demo".into(),
        private: None,
    }
}

fn wait_until(cx: &mut TestAppContext, mut ready: impl FnMut(&mut gpui_kit::App) -> bool) {
    let start = Instant::now();
    loop {
        if cx.update(&mut ready) {
            return;
        }
        assert!(
            start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)),
            "timed out waiting for plugin state"
        );
        let tick = cx.executor().timer(Duration::from_millis(10));
        cx.foreground_executor().block_test(tick);
    }
}

fn boot_plugin(
    cx: &mut TestAppContext,
) -> (
    TempDir,
    VisualTestContext,
    Entity<PluginFile>,
    String,
    String,
) {
    let Sandbox { dir, state } = Sandbox::new();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let path = repo.join("flow.demo").display().to_string();
    let repo_str = repo.display().to_string();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        kernel::ui_state::init(dir.path(), cx);
        kernel::init(Arc::new(state), cx);
    });
    let handle = cx.add_window(|_, _| Blank);
    let mut window = VisualTestContext::from_window(handle.into(), cx);
    let plugin = window.update(|window, cx| {
        let editor = cx.new(|cx| EditorState::new(window, cx));
        cx.new(|cx| PluginFile::new(editor, window, cx))
    });
    (dir, window, plugin, path, repo_str)
}

fn queue_then(
    plugin: &Entity<PluginFile>,
    path: &str,
    repo: &str,
    window: &mut VisualTestContext,
    cx: &mut TestAppContext,
) {
    let initial = Rc::new(read_with(1, 4, true));
    window.update(|window, cx| {
        let fill = plugin.update(cx, |p, cx| {
            p.cancel_run(cx);
            p.file = Some(File {
                scope: Scope::local("ws".into()),
                path: path.to_owned(),
                repo: Some(repo.to_owned()),
            });
            // Keep chosen None during keep so keep's trailing read() is a no-op.
            p.chosen = None;
            p.selected_env = Some("dev".into());
            p.wants_env = true;
            p.fresh = true;
            p.show_read(initial, cx);
            p.run_line(4, Bounds::default(), window, cx);
            p.fill.as_ref().expect("fill opens").0.clone()
        });
        fill.update(cx, |_, cx| {
            cx.emit(FillEvent::Keep(vec![Filled {
                name: "token".into(),
                value: "abc".into(),
                to: Keep::Once,
            }]));
        });
    });
    wait_until(cx, |cx| plugin.read(cx).fill.is_none());
    window.update(|_, cx| plugin.update(cx, |p, _| p.chosen = Some(taker())));
}

#[gpui_kit::test]
fn a_waiting_run_does_not_fire_after_env_or_text_changes_or_line_shift(cx: &mut TestAppContext) {
    let (_dir, mut window, plugin, path, repo) = boot_plugin(cx);

    // 1. Changing environment drops a pending run; a subsequent read must not send to prod.
    queue_then(&plugin, &path, &repo, &mut window, cx);
    window.update(|_, cx| {
        plugin.update(cx, |p, cx| {
            p.pick_env(Some("prod".into()), cx);
            p.read_task = Task::ready(());
            p.show_read(Rc::new(read_with(1, 4, false)), cx);
            assert!(!p.is_running(), "env change must drop pending run");
        });
    });

    // 2. Editing text drops a pending run; a subsequent read must not fire it.
    queue_then(&plugin, &path, &repo, &mut window, cx);
    window.update(|_, cx| {
        plugin.update(cx, |p, cx| {
            p.text_changed(cx);
            p.read_task = Task::ready(());
            p.show_read(Rc::new(read_with(1, 4, false)), cx);
            assert!(!p.is_running(), "text edit must drop pending run");
        });
    });

    // 3. When lines shift while Fill is open, still_lacks must track MarkId, not run First on line 4.
    window.update(|window, cx| {
        plugin.update(cx, |p, cx| {
            p.cancel_run(cx);
            p.chosen = Some(taker());
            p.selected_env = Some("dev".into());
            p.fresh = true;
            p.show_read(Rc::new(read_with(1, 4, true)), cx);
            p.run_line(4, Bounds::default(), window, cx);
            p.show_read(Rc::new(read_with(4, 6, true)), cx);
            assert!(
                !p.is_running(),
                "line shift must not run another mark sitting on the old line"
            );
            assert!(p.fill.is_some());
            p.fill = None;
        });
    });

    // 4. When lines shift while waiting after Keep, the saved mark runs on its new line, not First.
    queue_then(&plugin, &path, &repo, &mut window, cx);
    window.update(|_, cx| {
        plugin.update(cx, |p, cx| {
            let shifted = Rc::new(read_with(4, 6, false));
            let want = MarkId::at(&marks_of(&shifted), 6);
            p.show_read(shifted, cx);
            assert!(p.is_running());
            assert_eq!(
                p.asked, want,
                "pending run must follow its MarkId, not raw line 4"
            );
            p.cancel_run(cx);
        });
    });

    // 5. Picking an environment inside an open Fill that provides the missing value still runs it.
    window.update(|window, cx| {
        let fill = plugin.update(cx, |p, cx| {
            p.cancel_run(cx);
            p.chosen = Some(taker());
            p.selected_env = Some("dev".into());
            p.fresh = true;
            p.show_read(Rc::new(read_with(1, 4, true)), cx);
            p.run_line(4, Bounds::default(), window, cx);
            p.fill.as_ref().expect("fill opens").0.clone()
        });
        fill.update(cx, |_, cx| cx.emit(FillEvent::Pick("prod".into())));
        plugin.update(cx, |p, cx| {
            p.read_task = Task::ready(());
            let ready = Rc::new(read_with(1, 4, false));
            let want = MarkId::at(&marks_of(&ready), 4);
            p.show_read(ready, cx);
            assert!(
                p.is_running(),
                "FillEvent::Pick must keep the request being filled in"
            );
            assert_eq!(p.asked, want);
            p.cancel_run(cx);
        });
    });
}

#[gpui_kit::test]
fn environment_select_tip_shows_read_error_or_reading_instead_of_empty_hint(
    cx: &mut TestAppContext,
) {
    struct Controls(Entity<PluginFile>);
    impl Render for Controls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .children(PluginFile::head_controls(&self.0, cx))
        }
    }

    let (_dir, _window, plugin, _path, _repo) = boot_plugin(cx);
    cx.update(kit::init);
    let handle = cx.add_window(|_, _| Controls(plugin.clone()));
    let mut view = VisualTestContext::from_window(handle.into(), cx);

    let tip = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            w.refresh();
            w.render_frame(cx);
            w.find("plugin.env").description().map(str::to_owned)
        })
    };

    let err = "The env store cannot access the system credential store.";
    view.update(|_, cx| {
        plugin.update(cx, |p, cx| {
            p.wants_env = true;
            p.environments = Err(err.into());
            cx.notify();
        });
    });
    assert_eq!(tip(&mut view).as_deref(), Some(err));

    view.update(|_, cx| {
        let pending = resource::named_for_view(
            cx,
            Scope::local("ws".into()),
            "test.envs.reading".into(),
            Policy {
                fresh_for: None,
                poll: None,
            },
            vec![],
            |_, cx| cx.spawn(async move |_| futures::future::pending().await),
        );
        plugin.update(cx, |p, cx| {
            p.environments = Ok(Vec::new());
            p.envs = Some(Interest::new(pending, cx));
            cx.notify();
        });
    });
    assert_eq!(tip(&mut view).as_deref(), Some("Reading environments…"));

    view.update(|_, cx| {
        plugin.update(cx, |p, cx| {
            p.envs = None;
            p.environments = Ok(Vec::new());
            cx.notify();
        });
    });
    assert_eq!(
        tip(&mut view).as_deref(),
        Some("Add an environment in Settings or http-client.env.json")
    );
}

#[gpui_kit::test]
fn late_plugin_reads_stop_after_ten_retries(cx: &mut TestAppContext) {
    let (_dir, mut window, plugin, path, repo) = boot_plugin(cx);
    let late = ReadResult {
        late: true,
        ..ReadResult::default()
    };
    window.update(|_, cx| {
        plugin.update(cx, |p, cx| {
            p.file = Some(File {
                scope: Scope::local("ws".into()),
                path: path.clone(),
                repo: Some(repo.clone()),
            });
            p.chosen = Some(taker());
            for i in 0..10 {
                p.read_task = Task::ready(());
                p.take_read(Ok(late.clone()), p.edits, cx);
                assert!(
                    !p.read_task.is_ready(),
                    "late read {} should schedule a retry",
                    i + 1
                );
            }
            p.read_task = Task::ready(());
            p.take_read(Ok(late.clone()), p.edits, cx);
            assert!(
                p.read_task.is_ready(),
                "late reads past the cap must not keep polling"
            );

            p.take_read(Ok(ReadResult::default()), p.edits, cx);
            p.read_task = Task::ready(());
            p.take_read(Ok(late), p.edits, cx);
            assert!(
                !p.read_task.is_ready(),
                "a non-late read should reset the retry budget"
            );
            p.read_task = Task::ready(());
        });
    });
}
