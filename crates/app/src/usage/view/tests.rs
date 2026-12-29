use std::sync::Arc;
use std::time::{Duration, Instant};

use detached_core::git::testutil::Sandbox;
use gpui_kit::{TestAppContext, VisualTestContext};

use super::*;

fn wait(cx: &mut VisualTestContext, mut ready: impl FnMut(&App) -> bool) {
    let started = Instant::now();
    while !cx.read(&mut ready) {
        assert!(
            started.elapsed() < detached_core::testutil::scaled(Duration::from_secs(15)),
            "timed out waiting for usage report"
        );
        let tick = cx.executor().timer(Duration::from_millis(10));
        cx.foreground_executor().block_test(tick);
    }
}

#[gpui_kit::test]
fn switching_local_workspaces_keeps_usage_target_and_report(cx: &mut TestAppContext) {
    let sb = Sandbox::new();
    let ws1 = sb.state.save_workspace("First".into(), None).unwrap();
    let ws2 = sb.state.save_workspace("Second".into(), None).unwrap();
    let Sandbox { dir: _dir, state } = sb;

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
        Settings::global(cx).read(cx).revision().is_some() && !kernel::invalidate::rescanning(cx)
    });

    let local = |ws: &str| Machine {
        name: crate::util::LOCAL_NAME.into(),
        scope: Scope::local(ws.to_owned()),
    };
    let first = local(&ws1);
    let (base, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| UsageView::new(vec![first.clone()], window, cx));
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = cx.update(|_, cx| {
        base.read(cx)
            .view()
            .clone()
            .downcast::<UsageView>()
            .unwrap()
    });
    wait(cx, |cx| view.read(cx).report.is_some());

    view.update(cx, |v, _| v.target = Target::One(CallMachine::Local));
    let (gen_before, report_before) = cx.read(|cx| {
        let v = view.read(cx);
        (v.generation, v.report.clone().unwrap())
    });

    view.update(cx, |v, cx| v.set_machines(vec![local(&ws2)], cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let v = view.read(cx);
        assert!(v.target == Target::One(CallMachine::Local));
        assert_eq!(v.generation, gen_before);
        assert!(Rc::ptr_eq(v.report.as_ref().unwrap(), &report_before));
        assert_eq!(v.machines[0].scope.id().workspace, ws2);
    });
    cx.update(|_, cx| kernel::end(cx));
}
