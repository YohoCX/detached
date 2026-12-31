//! Choosing what is behind the window's content.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::base::{Radio, RadioGroup, TestSupportExt};
use gpui_kit::{
    App, Context, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    relative, white,
};

use crate::basis::{
    Ground, Icon, KEYS, body, column, divider, panel, ring, row, small, still, target, tiny,
};
use crate::controls::{Toggle, button, toggle};
use crate::theme::{Colors, colors};
use crate::tokens::{HAIR, RING, grounds, height, radius, space};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Background {
    pub ground: Ground,
    /// The person's own, also while another ground is picked.
    pub picture: Option<Arc<Path>>,
    pub motion: bool,
    /// Off, the chat and the panel are solid.
    pub behind_chat: bool,
}

impl Default for Background {
    fn default() -> Self {
        Self {
            ground: Ground::default(),
            picture: None,
            motion: true,
            behind_chat: true,
        }
    }
}

type Change = Rc<dyn Fn(Background, &mut Window, &mut App)>;
type Act = Rc<dyn Fn(&mut Window, &mut App)>;

/// The grounds side by side, for a page of settings or the picker.
#[derive(IntoElement)]
pub struct GroundTiles {
    now: Background,
    change: Change,
    choose: Act,
}

/// `choose` asks the person for a picture: there is none yet, or its tile is pressed again.
pub fn ground_tiles(
    now: Background,
    change: impl Fn(Background, &mut Window, &mut App) + 'static,
    choose: impl Fn(&mut Window, &mut App) + 'static,
) -> GroundTiles {
    GroundTiles {
        now,
        change: Rc::new(change),
        choose: Rc::new(choose),
    }
}

#[derive(IntoElement)]
pub struct GroundPicker {
    tiles: GroundTiles,
    offer: Option<(Act, Act)>,
}

/// The tiles and the switches as a popover; the one who shows it takes it away.
pub fn ground_picker(tiles: GroundTiles) -> GroundPicker {
    GroundPicker { tiles, offer: None }
}

impl GroundPicker {
    /// Offers Snow once, with actions to turn it on or turn it down.
    pub fn offer(
        mut self,
        accept: impl Fn(&mut Window, &mut App) + 'static,
        dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.offer = Some((Rc::new(accept), Rc::new(dismiss)));
        self
    }
}

/// The Motion switch for `now`: off and greyed while the background does not move.
pub fn motion_toggle(
    id: impl Into<ElementId>,
    now: &Background,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Toggle {
    let still = !now.ground.moves();
    toggle(id, "Motion")
        .on(now.motion && !still)
        .disabled(still)
        .when(still, |t| t.tip("This background does not move"))
        .on_change(on_change)
}

const COLUMNS: usize = 3;
const TILES: usize = 7;

/// The person's own picture is the last, and `Night` is there in a dark theme alone.
fn tiles(now: &Background, dark: bool) -> Vec<(Ground, &'static str)> {
    let own = now.picture.clone().map_or(Ground::None, Ground::Picture);
    let named = |ground: Ground| {
        let name = ground.name();
        (ground, name)
    };
    let mut all = vec![
        named(Ground::None),
        named(Ground::Depth),
        named(Ground::Aurora),
        named(Ground::Sunset),
        named(Ground::Snow),
    ];
    all.extend(dark.then(|| named(Ground::Night)));
    all.push((own, "Your picture"));
    all
}

/// The tile the arrows are at.
struct Walk {
    at: usize,
    focus: [FocusHandle; TILES],
}

impl Walk {
    fn go(&mut self, to: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = to {
            self.at = to;
            self.focus[to].focus(window, cx);
            cx.notify();
        }
    }
}

/// Stars of the snow's tile: how far across, how far down, how clear.
const STARS: [(f32, f32, f32); 10] = [
    (0.17, 0.21, 1.),
    (0.38, 0.40, 1.),
    (0.57, 0.25, 0.7),
    (0.79, 0.50, 1.),
    (0.26, 0.71, 0.7),
    (0.67, 0.79, 1.),
    (0.88, 0.85, 0.7),
    (0.45, 0.88, 0.6),
    (0.93, 0.29, 0.6),
    (0.06, 0.54, 0.6),
];

fn picture(ground: &Ground, own: bool, c: Colors) -> Div {
    let empty = own && *ground == Ground::None;
    let edge = div()
        .absolute()
        .inset_0()
        .rounded(radius::TILE)
        .border(HAIR)
        .border_color(c.ring);
    let stars = STARS.map(|(x, y, clear)| {
        div()
            .absolute()
            .left(relative(x))
            .top(relative(y))
            .size(grounds::FLAKE)
            .rounded_full()
            .bg(white().opacity(clear))
    });
    div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .h(grounds::TILE)
        .text_color(c.t3)
        .when(!empty, |d| {
            d.child(still(ground.clone(), c.dark()).corners(radius::TILE))
        })
        .when(ground.snows(), |d| d.children(stars))
        .when(empty, |d| d.child(Icon::Plus))
        .child(edge)
}

impl RenderOnce for GroundTiles {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let all = tiles(&self.now, c.dark());
        let own = all.len() - 1;
        let picked = match &self.now.ground {
            Ground::Picture(_) => own,
            Ground::Night if !c.dark() => own - 1,
            ground => all.iter().position(|(g, _)| g == ground).unwrap_or(0),
        };
        let walk = window.use_keyed_state("walk", cx, |_, cx| Walk {
            at: picked,
            focus: std::array::from_fn(|_| cx.focus_handle()),
        });
        let (at, focus) = (walk.read(cx).at.min(own), walk.read(cx).focus.clone());
        let tile = |n: usize, (ground, name): (Ground, &'static str)| {
            let picked = n == picked;
            let drawn = picture(&ground, n == own, c).when(picked, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset(-2. * RING)
                        .rounded(radius::TILE + 2. * RING)
                        .border(RING)
                        .border_color(c.pri),
                )
            });
            let (now, change, choose) =
                (self.now.clone(), self.change.clone(), self.choose.clone());
            let walk = walk.clone();
            let press = move |window: &mut Window, cx: &mut App| {
                walk.update(cx, |w, cx| w.go(Some(n), window, cx));
                if n == own && (picked || ground == Ground::None) {
                    choose(window, cx);
                } else if !picked {
                    let ground = ground.clone();
                    change(
                        Background {
                            ground,
                            ..now.clone()
                        },
                        window,
                        cx,
                    );
                }
            };
            // A picked radio takes no presses, and the person's picture can be changed for another.
            Radio::new(("ground", n))
                .accessibility_label(name)
                .checked(picked)
                .set_position(n + 1, own + 1)
                .tab_stop(n == at)
                .track_focus(&focus[n])
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .flex_1()
                .min_w_0()
                .gap(space::ICON)
                .rounded(radius::TILE)
                .cursor_pointer()
                .text_color(if picked { c.t1 } else { c.t2 })
                .hover(|s| s.text_color(c.t1))
                .children(ring(&focus[n], radius::TILE, window, cx))
                .child(target(None, Some(name.into())))
                .child(drawn)
                .child(tiny(name))
                .on_click(move |_, window, cx| press(window, cx))
        };
        let mut drawn = all.into_iter().enumerate().map(|(n, t)| tile(n, t));
        let rows: Vec<_> = std::iter::from_fn(|| {
            let of: Vec<_> = drawn.by_ref().take(COLUMNS).collect();
            (!of.is_empty()).then(|| row().w_full().children(of))
        })
        .collect();
        let go = |to: Option<usize>| {
            let walk = walk.clone();
            move |window: &mut Window, cx: &mut App| walk.update(cx, |w, cx| w.go(to, window, cx))
        };
        let (left, right) = (go(at.checked_sub(1)), go(Some((at + 1).min(own))));
        let (up, down) = (
            go(at.checked_sub(COLUMNS)),
            go(Some((at + COLUMNS).min(own))),
        );
        RadioGroup::new("grounds")
            .aria_label("Background")
            .key_context(KEYS)
            .on_action(move |_: &SelectLeft, window, cx| left(window, cx))
            .on_action(move |_: &SelectRight, window, cx| right(window, cx))
            .on_action(move |_: &SelectUp, window, cx| up(window, cx))
            .on_action(move |_: &SelectDown, window, cx| down(window, cx))
            .flex()
            .flex_col()
            .w_full()
            .gap(space::WORDS)
            .children(rows)
    }
}

impl RenderOnce for GroundPicker {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let GroundTiles { now, change, .. } = &self.tiles;
        let set = |set: fn(&mut Background, bool)| {
            let (now, change) = (now.clone(), change.clone());
            move |on, window: &mut Window, cx: &mut App| {
                let mut to = now.clone();
                set(&mut to, on);
                change(to, window, cx);
            }
        };
        let line = |words: Div| {
            row()
                .flex_none()
                .h(height::send())
                .px(space::XS)
                .child(words)
        };
        let name = |name| div().flex_1().child(body(name));
        let still = !now.ground.moves();
        let motion = line(name("Motion").when(still, |d| d.opacity(0.4))).child(motion_toggle(
            "motion",
            now,
            set(|b, on| b.motion = on),
        ));
        let behind = line(name("Behind the chat")).child(
            toggle("behind", "Behind the chat")
                .on(now.behind_chat)
                .on_change(set(|b, on| b.behind_chat = on)),
        );
        let offer = self.offer.map(|(accept, dismiss)| {
            column()
                .id("ground.offer")
                .test_support()
                .gap(space::SM)
                .mt(space::SM)
                .child(divider(cx))
                .child(
                    div()
                        .px(space::XS)
                        .child(small("Try Snow for the New Year?").wraps()),
                )
                .child(
                    row()
                        .px(space::XS)
                        .gap(space::XS)
                        .child(
                            button("ground.offer.yes", "Try Snow")
                                .main()
                                .on_click(move |_, w, cx| accept(w, cx)),
                        )
                        .child(
                            button("ground.offer.no", "Not now")
                                .quiet()
                                .on_click(move |_, w, cx| dismiss(w, cx)),
                        ),
                )
        });
        panel(cx)
            .id("background")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Background")
            .occlude()
            .w(grounds::width())
            .p(space::MD)
            .rounded(radius::POPOVER)
            .text_color(c.t1)
            .child(
                div()
                    .px(space::XS)
                    .pb(space::WORDS)
                    .child(body("Background").strong()),
            )
            .child(self.tiles)
            .child(
                column()
                    .gap_0()
                    .mt(space::MD)
                    .child(divider(cx))
                    .child(motion.mt(space::ICON))
                    .child(behind),
            )
            .children(offer)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Role, TestAppContext, VisualTestContext};

    use super::*;
    use crate::stage::{press, settle, stage};

    struct Shown {
        now: Rc<RefCell<Background>>,
        asked: Rc<Cell<usize>>,
        cx: VisualTestContext,
    }

    fn shown(cx: &mut TestAppContext) -> Shown {
        let now = Rc::new(RefCell::new(Background::default()));
        let asked = Rc::new(Cell::new(0));
        let (to, asks) = (now.clone(), asked.clone());
        let cx = stage(cx, move |_, _| {
            let (set, asks) = (to.clone(), asks.clone());
            let change = move |b, window: &mut Window, _: &mut App| {
                *set.borrow_mut() = b;
                window.refresh();
            };
            let choose = move |_: &mut Window, _: &mut App| asks.set(asks.get() + 1);
            ground_picker(ground_tiles(to.borrow().clone(), change, choose))
        });
        Shown { now, asked, cx }
    }

    #[gpui_kit::test]
    fn arrows_walk_the_tiles_and_enter_picks_one(cx: &mut TestAppContext) {
        let Shown { now, asked, mut cx } = shown(cx);
        cx.update(|w, cx| w.click(("ground", 1_usize), cx));
        settle(&mut cx);
        assert_eq!(now.borrow().ground, Ground::Depth);
        press(&mut cx, &["down", "left"]);
        assert_eq!(now.borrow().ground, Ground::Depth);
        press(&mut cx, &["enter"]);
        assert_eq!(now.borrow().ground, Ground::Sunset);
        press(&mut cx, &["right", "down", "right", "space"]);
        assert_eq!((asked.get(), &now.borrow().ground), (1, &Ground::Sunset));
        cx.update(|w, cx| {
            let own = w.find(("ground", tiles(&now.borrow(), colors(cx).dark()).len() - 1));
            assert_eq!(own.focused(), Some(true));
            assert_eq!(own.role(), Some(Role::RadioButton));
            assert_eq!(own.label(), Some("Your picture"));
        });
    }

    #[test]
    fn snow_on_black_is_offered_in_the_dark_alone() {
        let names = |dark| tiles(&Background::default(), dark).into_iter().map(|t| t.1);
        assert!(names(true).any(|n| n == "Night snow"));
        assert!(names(false).all(|n| n != "Night snow"));
    }

    #[gpui_kit::test]
    fn the_own_picture_comes_back_and_can_be_changed(cx: &mut TestAppContext) {
        let Shown { now, asked, mut cx } = shown(cx);
        let path: Arc<Path> = Path::new("gone.png").into();
        now.borrow_mut().picture = Some(path.clone());
        cx.update(|w, _| w.refresh());
        for asks in [0, 1] {
            settle(&mut cx);
            cx.update(|w, cx| {
                let own = tiles(&now.borrow(), colors(cx).dark()).len() - 1;
                w.click(("ground", own), cx);
            });
            assert_eq!(now.borrow().ground, Ground::Picture(path.clone()));
            assert_eq!(asked.get(), asks);
        }
    }

    #[gpui_kit::test]
    fn motion_is_off_for_what_does_not_move(cx: &mut TestAppContext) {
        let Shown { now, mut cx, .. } = shown(cx);
        cx.update(|w, cx| {
            assert_eq!(w.find("motion").checked(), Some(false));
            w.click("motion", cx);
            w.click("behind", cx);
        });
        assert!(now.borrow().motion && !now.borrow().behind_chat);
        now.borrow_mut().ground = Ground::Aurora;
        cx.update(|w, _| w.refresh());
        settle(&mut cx);
        cx.update(|w, cx| {
            assert_eq!(w.find("motion").checked(), Some(true));
            w.click("motion", cx);
        });
        assert!(!now.borrow().motion);
    }

    #[gpui_kit::test]
    fn the_snow_offer_shows_and_answers_both_buttons(cx: &mut TestAppContext) {
        let answered = Rc::new(Cell::new((0usize, 0usize)));
        let counts = answered.clone();
        let mut cx = stage(cx, move |_, _| {
            let yes = counts.clone();
            let no = counts.clone();
            let tiles = ground_tiles(Background::default(), |_, _, _| {}, |_, _| {});
            ground_picker(tiles).offer(
                move |_, _| yes.set((yes.get().0 + 1, yes.get().1)),
                move |_, _| no.set((no.get().0, no.get().1 + 1)),
            )
        });
        settle(&mut cx);
        cx.update(|w, cx| {
            w.click("ground.offer.yes", cx);
            w.click("ground.offer.no", cx);
        });
        assert_eq!(answered.get(), (1, 1));
    }
}
