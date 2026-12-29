//! A window around a component, for tests.

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, TestAppContext, VisualTestContext, Window,
    WindowOptions, div,
};

use crate::TestSupportExt;
use crate::theme::Theme;

pub const FIND: &str = match cfg!(target_os = "macos") {
    true => "cmd-f",
    false => "ctrl-f",
};

type Draw = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

struct Stage(Draw);

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child((self.0)(window, cx))
    }
}

/// The kit with a theme.
pub fn dress(cx: &mut App) {
    gpui_kit::init(cx);
    crate::init(cx);
    cx.bind_keys([gpui_kit::KeyBinding::new(
        FIND,
        crate::find::Search,
        Some(crate::find::CONTEXT),
    )]);
    Theme::default().install(cx);
}

pub fn stage<E: IntoElement>(
    cx: &mut TestAppContext,
    draw: impl Fn(&mut Window, &mut App) -> E + 'static,
) -> VisualTestContext {
    let window = cx.update(|cx| {
        dress(cx);
        let draw: Draw = Box::new(move |w, cx| draw(w, cx).into_any_element());
        let opened = gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|_| Stage(draw))
        });
        opened.unwrap().0
    });
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.update(|w, cx| {
        w.activate_window();
        w.render_frame(cx);
    });
    cx
}

struct Shell {
    focus: FocusHandle,
    _lost: Subscription,
}

/// The ground of a window that takes a lost keyboard to itself, as the app's does.
pub fn shell(window: &mut Window, cx: &mut App) -> impl ParentElement + IntoElement + use<> {
    let shell = window.use_keyed_state("shell", cx, |window, cx: &mut Context<Shell>| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let lost = cx.on_focus_lost(window, |s, window, cx| s.focus.focus(window, cx));
        Shell { focus, _lost: lost }
    });
    let ground = div().id("shell").test_support().size_full();
    ground.track_focus(&shell.read(cx).focus)
}

/// Lets what has changed show.
pub fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| w.render_frame(cx));
}

pub fn press(cx: &mut VisualTestContext, keys: &[&str]) {
    for key in keys {
        cx.update(|w, cx| w.press(key, cx));
        settle(cx);
    }
}

/// Presses the one button of a stage that has the keyboard: a press alone leaves it where it is.
pub fn click_held(cx: &mut VisualTestContext, id: &'static str) {
    cx.update(|w, cx| {
        w.focus_next(cx);
        w.render_frame(cx);
        assert_eq!(w.find(id).focused(), Some(true));
        w.click(id, cx);
    });
    settle(cx);
}
