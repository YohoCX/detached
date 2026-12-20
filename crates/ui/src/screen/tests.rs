use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::InputState;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, Keystroke,
    ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window, WindowBounds,
    WindowOptions, div, px, size as win_size,
};

use super::view::printable_char;
use super::*;
use crate::Overlay;

struct Host {
    trigger: FocusHandle,
    overlay: Entity<Overlay>,
}

impl Host {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            trigger: cx.focus_handle(),
            overlay: cx.new(Overlay::new),
        }
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("host.trigger")
                    .test_support()
                    .track_focus(&self.trigger)
                    .size(px(40.)),
            )
            .child(self.overlay.clone())
    }
}

fn setup(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Host>, Entity<Overlay>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let options = cx.update(|cx| WindowOptions {
        window_bounds: Some(WindowBounds::centered(win_size(px(1400.), px(900.)), cx)),
        ..WindowOptions::default()
    });
    let (window, host) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(Host::new)))
        .unwrap();
    let overlay = cx.update(|cx| host.read(cx).overlay.clone());
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.update(|w, cx| {
        overlay::bind_window(w, &overlay, cx);
        let f = host.read(cx).trigger.clone();
        w.focus(&f, cx);
        w.render_frame(cx);
    });
    (vcx, host, overlay)
}

#[gpui_kit::test]
fn family_siblings_replace_without_back_history_and_picker_keeps_fixed_height(
    cx: &mut TestAppContext,
) {
    let (mut cx, _host, overlay) = setup(cx);
    cx.update(|w, cx| {
        let a = Screen::new("room.a", "Alpha")
            .family("room")
            .section("All", |_| vec![Row::new("one"), Row::new("two")]);
        toggle(a, w, cx);
        w.render_frame(cx);
        assert!(w.try_find("room.a").is_some());
        assert!(!overlay.read(cx).can_back());

        let b = Screen::new("room.b", "Beta")
            .family("room")
            .section("All", |_| vec![Row::new("three")]);
        toggle(b, w, cx);
        w.render_frame(cx);
        assert!(w.try_find("room.a").is_none());
        assert!(w.try_find("room.b").is_some());
        assert!(
            !overlay.read(cx).can_back(),
            "same-family sibling must replace without pushing Back history"
        );

        // Toggle same id closes it.
        let b_again = Screen::new("room.b", "Beta").family("room");
        toggle(b_again, w, cx);
        w.render_frame(cx);
        assert!(w.try_find("room.b").is_none());

        // Picker uses sheet width and fixed screen height.
        let picker = Screen::new("pick", "Pick").picker().section("All", |_| {
            vec![Row::new("alpha"), Row::new("beta"), Row::new("gamma")]
        });
        toggle(picker, w, cx);
        w.render_frame(cx);
        let before = w.find("overlay.panel").bounds();
        assert_eq!(before.size.width, overlay::size::SHEET);
        assert_eq!(before.size.height, overlay::size::SCREEN_H);
        w.input("alpha", cx);
        w.render_frame(cx);
        let after = w.find("overlay.panel").bounds();
        assert_eq!(
            before, after,
            "picker bounds must not change while filtering"
        );
    });
}

#[gpui_kit::test]
fn picker_mod_digit_picks_row_and_empty_backspace_goes_back(cx: &mut TestAppContext) {
    use std::cell::RefCell;

    let (mut cx, _host, overlay) = setup(cx);
    let picked: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(vec![]));
    let picked_a = picked.clone();
    let picked_b = picked.clone();

    cx.update(|w, cx| {
        let parent = Screen::new("parent", "Parent").section("All", |_| vec![Row::new("root")]);
        open(parent, w, cx);
        let picker = Screen::new("pick", "Pick")
            .picker()
            .section("All", move |_| {
                let p1 = picked_a.clone();
                let p2 = picked_b.clone();
                vec![
                    Row::new("alpha").open(move |_, _| p1.borrow_mut().push("alpha")),
                    Row::new("beta").open(move |_, _| p2.borrow_mut().push("beta")),
                ]
            });
        open(picker, w, cx);
        w.render_frame(cx);
        assert!(w.try_find("pick").is_some());

        // Mod+2 picks the 2nd visible row even with the picker's filter focused.
        w.press("secondary-2", cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(*picked.borrow(), vec!["beta"]);

    // Typing into the filter and pressing Backspace clears the query without leaving the picker;
    // a second Backspace on the empty filter goes Back to the parent screen.
    cx.update(|w, cx| {
        w.input("a", cx);
        w.render_frame(cx);
        assert_eq!(w.find("pick.filter").value(), Some("a"));
        w.press("backspace", cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
        Some("pick".into())
    );
    assert_eq!(
        cx.update(|w, _| w.find("pick.filter").value().map(str::to_string)),
        Some(String::new())
    );

    cx.update(|w, cx| {
        w.press("backspace", cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
        Some("parent".into())
    );
}

#[gpui_kit::test]
fn bare_trigger_key_types_in_filter_and_section_click_restores_list_focus(cx: &mut TestAppContext) {
    use std::cell::Cell;

    let (mut cx, _host, overlay) = setup(cx);
    let opened = Rc::new(Cell::new(0u32));
    let peeked = Rc::new(Cell::new(0u32));
    let opened_row = opened.clone();
    let peeked_row = peeked.clone();

    cx.update(|w, cx| {
        let screen = Screen::new("demo", "Demo")
            .section("First", |_| vec![Row::new("one")])
            .section("Second", move |_| {
                let o = opened_row.clone();
                let p = peeked_row.clone();
                vec![
                    Row::new("alpha"),
                    Row::new("beta")
                        .open(move |_, _| o.set(o.get() + 1))
                        .peek(move |_, _| p.set(p.get() + 1)),
                ]
            });
        let layer = layer_for(screen, w, cx).trigger_key("e");
        overlay.update(cx, |o, cx| o.open(layer, w, cx));
        w.render_frame(cx);

        // Clicking a section tab restores list focus so j + Enter and Space work on row 1.
        w.click(("demo.section", 1usize), cx);
        w.render_frame(cx);
        w.press("j", cx);
        w.render_frame(cx);
        w.press("enter", cx);
        w.render_frame(cx);
        w.press("space", cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(opened.get(), 1, "Enter must run row 1 after section click");
    assert_eq!(peeked.get(), 1, "Space must peek rather than start filter");
    assert_eq!(
        cx.update(|w, _| w.find("demo.filter").value().map(str::to_string)),
        Some(String::new())
    );

    // Typing a bare trigger key ("e") inside the filter types into the filter instead of closing.
    cx.update(|w, cx| {
        w.press("/", cx);
        w.render_frame(cx);
        w.press("e", cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
        Some("demo".into())
    );
    assert_eq!(
        cx.update(|w, _| w.find("demo.filter").value().map(str::to_string)),
        Some("e".into())
    );

    // Backspace returns to list mode, where the bare trigger key closes the screen.
    cx.update(|w, cx| {
        w.press("backspace", cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        w.press("e", cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
    assert!(cx.update(|_, cx| overlay.read(cx).active().is_none()));

    // Space and whitespace never count as printable filter triggers.
    let space = Keystroke::parse("space").unwrap();
    assert!(printable_char(&space).is_none());
    let shift_space = Keystroke::parse("shift-space").unwrap();
    assert!(printable_char(&shift_space).is_none());
}

#[gpui_kit::test]
fn filter_bindings_stay_scoped_to_filter_input_and_section_keys_stay_scoped_to_section(
    cx: &mut TestAppContext,
) {
    use std::cell::Cell;

    let (mut cx, _host, _overlay) = setup(cx);
    let opened_tab = Rc::new(Cell::new(0u32));
    let ran_s = Rc::new(Cell::new(0u32));
    let opened_tab_cb = opened_tab.clone();
    let ran_s_cb = ran_s.clone();

    cx.update(|w, cx| {
        let detail_input = cx.new(|cx| InputState::new(w, cx));
        let detail_focus = detail_input.clone();
        let screen = Screen::new("scoped", "Scoped")
            .section("First", |_| vec![Row::new("one"), Row::new("two")])
            .section("Second", |_| vec![Row::new("src"), Row::new("lib")])
            .detail(move |_, _, cx| {
                crate::input(&detail_input, cx)
                    .id("scoped.detailInput")
                    .into_any_element()
            })
            .section_key(0, "s", "Run S", move |_, _, _| {
                ran_s_cb.set(ran_s_cb.get() + 1);
            })
            .open_tab("Tab", move |_, _| {
                opened_tab_cb.set(opened_tab_cb.get() + 1);
            });
        toggle(screen, w, cx);
        w.render_frame(cx);

        // Focus the non-filter detail input: ctrl-n, shift-enter and tab must not drive screen actions.
        detail_focus.update(cx, |i, cx| i.focus(w, cx));
        w.render_frame(cx);
        w.press("ctrl-n", cx);
        w.press("shift-enter", cx);
        w.press("tab", cx);
        w.render_frame(cx);
        assert_eq!(w.find(("scoped.row", 0usize)).selected(), Some(true));
        assert_eq!(w.find(("scoped.section", 0usize)).selected(), Some(true));
        assert_eq!(opened_tab.get(), 0);

        // In the screen filter input, ctrl-n, tab and shift-enter still drive screen actions.
        w.click(("scoped.section", 0usize), cx);
        w.render_frame(cx);
        w.press("/", cx);
        w.render_frame(cx);
        w.press("ctrl-n", cx);
        w.render_frame(cx);
        assert_eq!(w.find(("scoped.row", 1usize)).selected(), Some(true));
        w.press("tab", cx);
        w.render_frame(cx);
        assert_eq!(w.find(("scoped.section", 1usize)).selected(), Some(true));
        w.press("shift-enter", cx);
        w.render_frame(cx);
        assert_eq!(opened_tab.get(), 1);

        // Section 0 key "s" is omitted in section 1 and starts filter instead of running.
        w.click(("scoped.section", 1usize), cx);
        w.render_frame(cx);
        assert!(w.try_find("scoped.key.s").is_none());
        w.press("s", cx);
        w.render_frame(cx);
        assert_eq!(ran_s.get(), 0);
        assert_eq!(w.find("scoped.filter").value(), Some("s"));
    });
}

#[gpui_kit::test]
fn returning_from_drill_with_active_filter_keeps_filter_focused_and_blocks_screen_keys(
    cx: &mut TestAppContext,
) {
    use std::cell::Cell;

    let (mut cx, _host, overlay) = setup(cx);
    let ran_n = Rc::new(Cell::new(0u32));
    let ran_n_cb = ran_n.clone();

    cx.update(|w, cx| {
        let root = Screen::new("places", "Places")
            .picker()
            .list_first()
            .section("Machines", |_| {
                vec![
                    Row::new("Local"),
                    Row::new("Studio").drill(|_, _| {
                        Screen::new("places", "Studio")
                            .picker()
                            .list_first()
                            .section("Workspaces", |_| vec![Row::new("Default")])
                    }),
                ]
            })
            .screen_key("n", "New", move |_, _| ran_n_cb.set(ran_n_cb.get() + 1));
        toggle(root, w, cx);
        w.render_frame(cx);

        w.press("/", cx);
        w.input("Studio", cx);
        w.render_frame(cx);
        w.press("right", cx);
        w.render_frame(cx);
        assert!(overlay.read(cx).can_back());

        w.press("left", cx);
        w.render_frame(cx);
        assert!(!overlay.read(cx).can_back());
        assert_eq!(w.find("places.filter").focused(), Some(true));

        w.press("backspace", cx);
        w.press("n", cx);
        w.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| overlay.read(cx).active().map(str::to_string)),
        Some("places".into())
    );
    assert_eq!(
        cx.update(|w, _| w.find("places.filter").value().map(str::to_string)),
        Some("Studin".into())
    );
    assert_eq!(ran_n.get(), 0);
}

#[gpui_kit::test]
fn signal_label_sets_dot_aria_label_without_altering_row_label(cx: &mut TestAppContext) {
    let (mut cx, _host, _overlay) = setup(cx);
    cx.update(|w, cx| {
        let screen = Screen::new("sig", "Branches")
            .picker()
            .list_first()
            .section("Local", |_| {
                vec![
                    Row::new("main")
                        .signal(Signal::Ready)
                        .signal_label("Current branch"),
                    Row::new("other"),
                ]
            });
        toggle(screen, w, cx);
        w.render_frame(cx);
        assert_eq!(w.find(("sig.row", 0usize)).label(), Some("main"));
        assert_eq!(
            w.within(("sig.row", 0usize)).find("signal").label(),
            Some("Current branch")
        );
        assert!(w.within(("sig.row", 1usize)).try_find("signal").is_none());
    });
}
