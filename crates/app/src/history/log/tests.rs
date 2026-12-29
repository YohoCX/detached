use std::collections::BTreeMap;
use std::sync::Arc;

use detached_core::git::testutil::Sandbox;
use detached_core::types::LogRow;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, TestAppContext, WindowBounds, WindowOptions, px, size};
use kernel::ui_state;

use super::{Log, SCANS};

#[gpui_kit::test]
fn rendering_a_long_log_with_picked_commits_scans_once(cx: &mut TestAppContext) {
    let Sandbox { dir, state } = Sandbox::new();
    let repo = dir.path().display().to_string();
    cx.executor().allow_parking();
    let (window, log) = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        crate::actions::init(cx);
        ui_state::init(dir.path(), cx);
        crate::keymap::bind(&BTreeMap::new(), cx);
        kernel::init(Arc::new(state), cx);
        crate::register(cx);
        crate::appearance::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(800.), px(600.)), cx)),
            ..WindowOptions::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Log::for_repo(window, Some(repo.clone()), cx))
        })
        .unwrap()
    });
    kernel::wait_until(cx, kernel::settings::Settings::ready);
    cx.update(|cx| {
        log.update(cx, |log, _| {
            log.query = None;
            log.loading = false;
            log.fresh = true;
            log.error = None;
            log.filters.repo = Some(repo);
            log.rows = (0..10_000)
                .map(|i| LogRow {
                    sha: format!("{i:040x}"),
                    parents: vec![],
                    author: "Test".into(),
                    email: "test@example.com".into(),
                    time: 1_700_000_000 - i as i64,
                    refs: vec![],
                    subject: format!("commit {i}"),
                    column: 0,
                    color: 0,
                    top: vec![],
                    bottom: vec![],
                })
                .collect();
            log.sel = (0..10).map(|i| format!("{i:040x}")).collect();
            log.anchor = (5, format!("{:040x}", 5));
        });
    });

    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.render_frame(cx))
        .unwrap();
    cx.run_until_parked();

    SCANS.with(|n| n.set(0));
    let drew = cx
        .update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.try_find(("log.row", 0usize)).is_some()
        })
        .unwrap();
    assert!(drew, "log should draw visible rows");
    let scans = SCANS.with(|n| n.get());
    assert_eq!(
        scans, 0,
        "selected anchor should take O(1), scanned {scans} times"
    );

    cx.update(|cx| {
        log.update(cx, |log, _| {
            log.sel.remove(&format!("{:040x}", 5));
        });
    });
    SCANS.with(|n| n.set(0));
    cx.update_window(window, |_, w, cx| w.render_frame(cx))
        .unwrap();
    let scans = SCANS.with(|n| n.get());
    assert_eq!(
        scans, 1,
        "deselected anchor should scan 10,000 rows once per render, scanned {scans} times"
    );
}
