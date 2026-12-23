use std::time::Duration;

use gpui_kit::base::input::{
    Editor, EditorState, Input, InputBaseState, InputEditorStyle, InputModeKind, InputState,
};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyElement, AppContext, Bounds, Context, Entity, Hsla, IntoElement, ParentElement, Pixels,
    Render, Styled, TestAppContext, VisualTestContext, Window, WindowOptions, div, point, px,
};

use super::{GLIDE, around};

const COLOR: Hsla = Hsla {
    h: 0.9,
    s: 1.,
    l: 0.5,
    a: 1.,
};

type Draw = Box<dyn Fn(&mut Window, &mut Context<Host>) -> AnyElement>;

struct Host(Draw);

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = (self.0)(window, cx);
        div()
            .size_full()
            .font_family("Menlo")
            .text_size(px(14.))
            .line_height(px(20.))
            .child(div().w(px(200.)).h(px(100.)).child(field))
    }
}

fn open<M: InputModeKind, E: IntoElement>(
    cx: &mut TestAppContext,
    state: impl FnOnce(&mut Window, &mut Context<InputBaseState<M>>) -> InputBaseState<M> + 'static,
    element: impl Fn(&Entity<InputBaseState<M>>) -> E + 'static,
) -> (VisualTestContext, Entity<InputBaseState<M>>) {
    cx.update(gpui_kit::init);
    let mut made = None;
    let window = cx.update(|cx| {
        cx.open_window(WindowOptions::default(), |window, cx| {
            let input = cx.new(|cx| state(window, cx));
            made = Some(input.clone());
            cx.new(|_| {
                Host(Box::new(move |window, cx| {
                    let style = InputEditorStyle {
                        caret: COLOR,
                        ..InputEditorStyle::default()
                    };
                    let field = element(&input);
                    around(&input, field, style, GLIDE, window, cx)
                        .size_full()
                        .into_any_element()
                }))
            })
        })
        .unwrap()
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let input = made.unwrap();
    cx.update(|w, cx| {
        w.activate_window();
        input.update(cx, |s, cx| s.focus(w, cx));
    });
    cx.run_until_parked();
    frame(&mut cx);
    (cx, input)
}

fn field(cx: &mut TestAppContext, text: &'static str) -> (VisualTestContext, Entity<InputState>) {
    open(
        cx,
        move |w, cx| InputState::new(w, cx).default_value(text),
        Input::new,
    )
}

fn editor(cx: &mut TestAppContext, text: String) -> (VisualTestContext, Entity<EditorState>) {
    open(
        cx,
        move |w, cx| EditorState::new(w, cx).default_value(text),
        Editor::new,
    )
}

fn frame(cx: &mut VisualTestContext) {
    cx.update(|w, cx| {
        w.simulate_next_frame(cx);
        w.render_frame(cx);
    });
}

fn after(cx: &mut VisualTestContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
    frame(cx);
}

/// A caret of ours and how lit it is.
type Lit = (Bounds<Pixels>, f32);

/// What was painted in the caret's color: the outside kit's carets, then ours.
fn painted(cx: &mut VisualTestContext) -> (Vec<Bounds<Pixels>>, Vec<Lit>) {
    cx.update(|w, _| {
        let scale = w.scale_factor();
        let quads = w.painted_quads().into_iter().filter_map(|q| {
            let c = q
                .background
                .as_solid()
                .filter(|c| c.h == COLOR.h && c.l == COLOR.l)?;
            let ours = q.corner_radii.top_left.as_f32() > 0.;
            Some((ours, q.bounds.map(|v| px(v.as_f32() / scale)), c.a))
        });
        let (ours, own): (Vec<_>, Vec<_>) = quads.partition(|q| q.0);
        (
            own.into_iter().filter(|q| q.2 > 0.).map(|q| q.1).collect(),
            ours.into_iter().map(|q| (q.1, q.2)).collect(),
        )
    })
}

fn ours(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    let ours = painted(cx).1;
    assert_eq!(ours.len(), 1, "{ours:?}");
    ours[0].0
}

/// Ours stands where the outside kit would have drawn its own.
fn in_place(cx: &mut VisualTestContext) {
    let (own, ours) = painted(cx);
    let ([own], [(ours, _)]) = (&own[..], &ours[..]) else {
        panic!("{own:?} {ours:?}");
    };
    let off = ours.origin - own.origin;
    assert!(
        off.x.abs() <= px(1.) && off.y.abs() <= px(1.),
        "{own:?} {ours:?}"
    );
    assert!((ours.size.height - own.size.height).abs() <= px(1.));
}

#[gpui_kit::test]
fn one_caret_glides_to_its_place_in_a_field(cx: &mut TestAppContext) {
    let (mut cx, input) = field(cx, "hello world");
    input.update(&mut cx, |s, cx| s.set_selected_range(0..0, cx));
    after(&mut cx, 200);
    in_place(&mut cx);
    let from = ours(&mut cx).left();
    input.update(&mut cx, |s, cx| s.set_selected_range(11..11, cx));
    frame(&mut cx);
    assert_eq!(ours(&mut cx).left(), from);
    after(&mut cx, 30);
    let half = ours(&mut cx).left();
    after(&mut cx, 90);
    let to = ours(&mut cx).left();
    assert!(from < half && half < to, "{from:?} {half:?} {to:?}");
    in_place(&mut cx);
}

#[gpui_kit::test]
fn fast_typing_leaves_the_caret_less_than_a_letter_behind(cx: &mut TestAppContext) {
    let (mut cx, _) = field(cx, "");
    after(&mut cx, 200);
    let start = ours(&mut cx).left();
    for _ in 0..8 {
        cx.update(|w, cx| w.input("m", cx));
        after(&mut cx, 30);
    }
    let there = ours(&mut cx).left();
    after(&mut cx, 200);
    let end = ours(&mut cx).left();
    assert!(end - there < (end - start) / 8., "{there:?} of {end:?}");
}

#[gpui_kit::test]
fn a_field_that_scrolls_under_typing_does_not_shake_the_caret(cx: &mut TestAppContext) {
    let (mut cx, _) = field(
        cx,
        "a text much longer than the two hundred pixels of its field",
    );
    cx.update(|w, cx| w.press("end", cx));
    after(&mut cx, 200);
    in_place(&mut cx);
    cx.update(|w, cx| w.input("m", cx));
    frame(&mut cx);
    in_place(&mut cx);
}

#[gpui_kit::test]
fn the_caret_stands_in_a_scrolled_editor_and_jumps_from_afar(cx: &mut TestAppContext) {
    let text: String = (0..80).map(|n| format!("line {n}\n")).collect();
    let (mut cx, input) = editor(cx, text.clone());
    input.update(&mut cx, |s, cx| s.set_selected_range(3..3, cx));
    after(&mut cx, 200);
    in_place(&mut cx);
    input.update(&mut cx, |s, cx| {
        s.set_selected_range(text.len()..text.len(), cx)
    });
    frame(&mut cx);
    frame(&mut cx);
    in_place(&mut cx);
    let before = ours(&mut cx).top();
    input.update(&mut cx, |s, cx| {
        let up = s.scroll_offset() + point(px(0.), px(10.));
        s.set_scroll_offset(up, cx);
    });
    frame(&mut cx);
    frame(&mut cx);
    in_place(&mut cx);
    assert!(ours(&mut cx).top() > before);
    input.update(&mut cx, |s, cx| {
        s.set_scroll_offset(point(px(0.), px(0.)), cx)
    });
    after(&mut cx, 200);
    let click = gpui_kit::MouseButton::Left;
    cx.simulate_mouse_down(point(px(30.), px(30.)), click, Default::default());
    frame(&mut cx);
    in_place(&mut cx);
}

#[gpui_kit::test]
fn several_carets_are_all_visible_and_one_is_ours_again(cx: &mut TestAppContext) {
    let (mut cx, input) = editor(cx, "one\ntwo\nthree".into());
    input.update(&mut cx, |s, cx| s.set_selected_range(1..1, cx));
    after(&mut cx, 200);
    in_place(&mut cx);
    let below = match std::env::consts::OS {
        "macos" => "cmd-alt-down",
        "windows" => "ctrl-alt-down",
        _ => "shift-alt-down",
    };
    cx.update(|w, cx| w.press(below, cx));
    frame(&mut cx);
    let (own, ours) = painted(&mut cx);
    assert_eq!((own.len(), ours.len()), (2, 0));
    cx.update(|w, cx| w.input("m", cx));
    frame(&mut cx);
    assert_eq!(painted(&mut cx).0.len(), 2);
    cx.update(|w, cx| w.press("escape", cx));
    after(&mut cx, 200);
    in_place(&mut cx);
}

#[gpui_kit::test]
fn the_caret_rests_lit_then_fades_and_hides_without_focus(cx: &mut TestAppContext) {
    let (mut cx, input) = field(cx, "hello");
    let lit = |cx: &mut VisualTestContext| painted(cx).1.first().map_or(0., |q| q.1);
    after(&mut cx, 400);
    assert_eq!(lit(&mut cx), 1.);
    after(&mut cx, 100);
    after(&mut cx, 75);
    let half = lit(&mut cx);
    assert!(half > 0.2 && half < 0.8, "{half}");
    after(&mut cx, 100);
    assert_eq!(lit(&mut cx), 0.);
    cx.update(|w, cx| w.input("m", cx));
    frame(&mut cx);
    assert_eq!(lit(&mut cx), 1.);
    input.update(&mut cx, |s, cx| s.set_readonly(true, cx));
    frame(&mut cx);
    assert_eq!(lit(&mut cx), 0.);
    input.update(&mut cx, |s, cx| s.set_readonly(false, cx));
    cx.update(|w, cx| w.blur(cx));
    frame(&mut cx);
    assert_eq!(lit(&mut cx), 0.);
}

#[gpui_kit::test]
fn with_reduce_motion_the_caret_goes_at_once(cx: &mut TestAppContext) {
    let (mut cx, input) = field(cx, "hello world");
    cx.update(|_, cx| cx.set_reduce_motion(true));
    input.update(&mut cx, |s, cx| s.set_selected_range(0..0, cx));
    after(&mut cx, 200);
    input.update(&mut cx, |s, cx| s.set_selected_range(11..11, cx));
    frame(&mut cx);
    in_place(&mut cx);
}
