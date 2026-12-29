use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use detached_core::error::Error;
use detached_core::git::testutil::Sandbox;
use detached_core::state::AppState;
use futures::{SinkExt, StreamExt, channel::mpsc};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext, WindowOptions};
use kernel::calls::{Pipe, Scope};
use kernel::doc::Location;
use kernel::nav;
use kernel::own::own;
use kernel::ui_state;
use kernel::workspace::Workspace;

use super::items::mr_number;
use super::row::{checkout_detail, split};
use super::{Mode, Palette, Search, close, open};

#[test]
fn parses_exact_mr_numbers() {
    assert_eq!(mr_number(" !123 "), Some(123));
    assert_eq!(mr_number("#123"), Some(123));
    for query in ["123", "!0", "#", "!+123", "#123 fix", "!１２３"] {
        assert_eq!(mr_number(query), None, "{query}");
    }
}

#[test]
fn checkout_detail_strips_repeated_name_and_shortens_home() {
    let home = Some(Path::new("/Users/me"));
    assert_eq!(
        checkout_detail(
            "catalog/api",
            "/Users/me/dev/code/javascript/catalog/api",
            home,
        ),
        "~/dev/code/javascript"
    );
    assert_eq!(checkout_detail("detached", "/Users/me/detached", home), "~");
    assert_eq!(
        checkout_detail("catalog/api", "/Users/me/worktrees/catalog/api/feat", home),
        "~/worktrees/catalog/api/feat"
    );
    assert_eq!(
        checkout_detail("catalog/api", "/srv/work/catalog/api", None),
        "/srv/work"
    );
    assert_eq!(
        checkout_detail("catalog/api", r"C:\Users\me\dev\catalog\api", None),
        r"C:\Users\me\dev"
    );
    assert_eq!(
        checkout_detail("catalog/api", r"C:\catalog\api", None),
        r"C:\"
    );
    assert_eq!(
        checkout_detail("catalog/api", r"\\files\share\work\catalog\api", None),
        r"\\files\share\work"
    );
    assert_eq!(
        checkout_detail(
            "catalog/api",
            r"C:\Users\me\dev\catalog\api",
            Some(Path::new(r"C:\Users\me")),
        ),
        "~/dev"
    );
}

#[test]
fn split_maps_char_indices_to_the_name_and_the_folder() {
    assert_eq!(
        split("src/comp-07.ts", &[0, 4, 5, 13]),
        [("comp-07.ts", vec![0, 1, 9]), ("src/", vec![0])]
    );
    assert_eq!(split("a.ts", &[0]), [("a.ts", vec![0]), ("", vec![])]);
    // Indices count chars, not bytes.
    assert_eq!(
        split("é/ü/ö.ts", &[0, 2, 4, 5]),
        [("ö.ts", vec![0, 1]), ("é/ü/", vec![0, 2])]
    );
}

fn wait(cx: &mut TestAppContext, what: &str, mut ready: impl FnMut(&mut TestAppContext) -> bool) {
    let start = cx.executor().now();
    while !ready(cx) {
        assert!(
            cx.executor().now() - start < Duration::from_secs(10),
            "{what}"
        );
        cx.run_until_parked();
        let tick = cx.executor().timer(Duration::from_millis(5));
        cx.foreground_executor().block_test(tick);
    }
}

struct Stand {
    window: AnyWindowHandle,
    palette: Entity<Palette>,
    hold: Rc<Cell<bool>>,
    held: Rc<RefCell<Vec<Pipe>>>,
}

impl Stand {
    fn open(cx: &mut TestAppContext, state: AppState, dir: &Path) -> Self {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::actions::init(cx);
            ui_state::init(dir, cx);
            crate::keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
            crate::appearance::init(cx);
        });
        wait(cx, "local repos did not load", |cx| {
            cx.read(|cx| !Workspace::get(cx).repos().is_empty())
        });

        let hold = Rc::new(Cell::new(false));
        let held = Rc::new(RefCell::new(Vec::new()));
        let (window, palette) = cx.update(|cx| {
            let (ws, repos) = {
                let w = Workspace::get(cx);
                (w.local_id().workspace.clone(), w.repos().to_vec())
            };
            let (tx, mut rx) = mpsc::channel(8);
            let (hold_rx, held_rx) = (hold.clone(), held.clone());
            kernel::spawn(cx, async move |cx| {
                while let Some(pipe) = rx.next().await {
                    if hold_rx.get() {
                        held_rx.borrow_mut().push(pipe);
                    } else {
                        cx.update(|cx| kernel::calls::serve_local(cx, pipe))
                            .detach();
                    }
                }
            })
            .detach();
            let scope = Scope::remote("test".into(), ws, move || {
                let mut tx = tx.clone();
                async move {
                    let (client, host) = Pipe::pair();
                    tx.send(host)
                        .await
                        .map_err(|_| Error::Other("closed".into()))?;
                    Ok(client)
                }
            });
            let remote = scope.id().clone();
            Workspace::global(cx).update(cx, |w, cx| {
                w.project(scope, repos, HashMap::new(), vec![], cx);
                w.switch_scope(&remote, cx);
            });
            own::<Search>(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
                w.activate_window();
                cx.new(|cx| Palette::new(w, cx))
            })
            .unwrap()
        });
        Self {
            window,
            palette,
            hold,
            held,
        }
    }

    fn draw(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn set_query(&self, cx: &mut TestAppContext, text: &str) {
        let input = cx.read(|cx| self.palette.read(cx).input.clone());
        cx.update_window(self.window, |_, w, cx| {
            input.update(cx, |s, cx| {
                s.focus(w, cx);
                s.select_all(w, cx);
            });
            w.input(text, cx);
        })
        .unwrap();
        self.draw(cx);
    }

    fn empty(&self, cx: &mut TestAppContext) -> Option<String> {
        cx.update_window(self.window, |_, w, _| {
            w.find("palette.empty").label().map(str::to_owned)
        })
        .unwrap()
    }

    fn release(&self, cx: &mut TestAppContext) {
        self.hold.set(false);
        cx.update(|cx| {
            for pipe in self.held.borrow_mut().drain(..) {
                kernel::calls::serve_local(cx, pipe).detach();
            }
        });
    }
}

#[gpui_kit::test]
fn typing_a_new_query_filters_stale_files_immediately(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let repos_dir = sb.path("repos");
    fs::create_dir(&repos_dir).unwrap();
    let api = repos_dir.join("api");
    fs::create_dir(&api).unwrap();
    sb.git(&api, &["init", "-q"]);
    sb.commit(&api, "Retry.rs", "fn retry() {}\n", "Retry");
    sb.state
        .add_folder(None, repos_dir.display().to_string())
        .unwrap();
    let Sandbox { dir, state } = sb;
    let stand = Stand::open(cx, state, dir.path());

    for mode in [Mode::File, Mode::Everywhere] {
        stand.hold.set(false);
        cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.set_shown(None, cx));
            open(mode, cx);
        });
        stand.draw(cx);
        stand.set_query(cx, "Retry");
        wait(cx, "quick_open did not return Retry.rs", |cx| {
            cx.read(|cx| !stand.palette.read(cx).files.is_empty())
        });
        // Hold subsequent quick_open calls in flight while the query changes.
        stand.hold.set(true);
        stand.set_query(cx, "Ry");
        assert!(
            cx.read(|cx| !stand.palette.read(cx).files.is_empty()),
            "{mode:?} dropped matching file"
        );
        stand.set_query(cx, "zzz");
        assert_eq!(stand.empty(cx).as_deref(), Some("Searching…"), "{mode:?}");
        cx.update_window(stand.window, |_, w, cx| w.press("enter", cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| Workspace::get(cx).shown().cloned()),
            None,
            "{mode:?} opened stale file on Enter"
        );
        stand.release(cx);
        wait(cx, "search did not settle", |cx| {
            cx.read(|cx| {
                let p = stand.palette.read(cx);
                p.file_load.is_none() && p.ext_docs_load.is_none()
            })
        });
        stand.draw(cx);
        assert_eq!(
            stand.empty(cx).as_deref(),
            Some("Nothing found"),
            "{mode:?}"
        );
        cx.update(close);
        stand.draw(cx);
    }

    // Hold recent-file availability checks in flight so Recent shows Loading… until settled.
    let repo = cx.read(|cx| Workspace::get(cx).repos()[0].path.clone());
    stand.hold.set(true);
    cx.update(|cx| {
        nav::visit(
            cx,
            &Location {
                repo,
                rev: None,
                path: "../gone.rs".into(),
                line: None,
                doc: None,
            },
        );
        open(Mode::Recent, cx);
    });
    stand.draw(cx);
    assert_eq!(stand.empty(cx).as_deref(), Some("Loading…"));
    stand.release(cx);
    wait(cx, "recent_load did not settle", |cx| {
        cx.read(|cx| stand.palette.read(cx).recent_load.is_none())
    });
    stand.draw(cx);
    assert_eq!(stand.empty(cx).as_deref(), Some("No recent files"));
    cx.update(close);
    stand.draw(cx);
}
