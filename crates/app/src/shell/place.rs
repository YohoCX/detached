//! Where a window was: its display, bounds and mode, saved once it rests.

use std::time::Duration;

use gpui_kit::{
    App, Bounds, Context, DisplayId, Pixels, Size, Subscription, Task, Window, WindowBounds, point,
    px,
};
use kernel::{ui_state, workspace};
use kit::tokens::height;
use serde::{Deserialize, Serialize};

use super::{MIN_SIZE, SIZE};
use crate::window;

const KEY: &str = "window.place";
/// Window systems count in 16 bits.
const LIMIT: Pixels = px(32_767.);
/// By then a window that opens in full screen has got there.
const OPENING: Duration = Duration::from_secs(2);
const REST: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Mode {
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    /// The display's uuid.
    display: String,
    /// The display's own bounds.
    screen: Bounds<Pixels>,
    /// Those to return to when the window is maximized or in full screen.
    bounds: Bounds<Pixels>,
    mode: Mode,
}

struct Display {
    id: DisplayId,
    uuid: String,
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
}

impl Place {
    fn sane(&self) -> bool {
        let Bounds { origin, size } = self.bounds;
        [origin.x, origin.y].iter().all(|v| v.abs() <= LIMIT)
            && [size.width, size.height]
                .iter()
                .all(|v| *v > px(0.) && *v <= LIMIT)
    }

    /// Window systems round to whole pixels.
    fn same(&self, other: &Place) -> bool {
        let edges = |b: Bounds<Pixels>| [b.origin.x, b.origin.y, b.size.width, b.size.height];
        let mut pairs = edges(self.bounds).into_iter().zip(edges(other.bounds));
        (&self.display, self.screen, self.mode) == (&other.display, other.screen, other.mode)
            && pairs.all(|(a, b)| (a - b).abs() < px(1.))
    }
}

fn clamp(bounds: Bounds<Pixels>, area: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = bounds.size.min(&area.size);
    let last = area.bottom_right() - point(size.width, size.height);
    Bounds::new(bounds.origin.min(&last).max(&area.origin), size)
}

/// The saved place on `displays`, whose first is the primary one.
fn fit(saved: Place, displays: &[Display], min: Size<Pixels>) -> Option<(Place, DisplayId)> {
    let own = displays.iter().find(|d| d.uuid == saved.display);
    let d = own.or(displays.first())?;
    let area = d.visible;
    let size = saved.bounds.size.max(&min).min(&area.size);
    let bounds = if own.is_none() {
        Bounds::centered_at(area.center(), size)
    } else if d.bounds == saved.screen
        && size == saved.bounds.size
        && area.contains(&saved.bounds.center())
    {
        saved.bounds
    } else {
        let origin = saved.bounds.origin + d.bounds.origin - saved.screen.origin;
        clamp(Bounds::new(origin, size), area)
    };
    let place = Place {
        display: d.uuid.clone(),
        screen: d.bounds,
        bounds,
        mode: saved.mode,
    };
    Some((place, d.id))
}

fn displays(cx: &App) -> Vec<Display> {
    let primary = cx.primary_display().map(|d| d.id());
    let mut all: Vec<_> = cx
        .displays()
        .iter()
        .map(|d| Display {
            id: d.id(),
            uuid: d.uuid().unwrap_or_default().to_string(),
            bounds: d.bounds(),
            visible: d.visible_bounds(),
        })
        .collect();
    all.sort_by_key(|d| Some(d.id) != primary);
    all
}

fn opening(key: &str, cx: &App) -> (Place, Option<DisplayId>) {
    let displays = displays(cx);
    let saved = ui_state::get::<Place>(key, cx).filter(Place::sane);
    if let Some((place, id)) = saved.and_then(|p| fit(p, &displays, MIN_SIZE)) {
        return (place, Some(id));
    }
    let first = displays.first();
    let place = Place {
        display: first.map(|d| d.uuid.clone()).unwrap_or_default(),
        screen: first.map(|d| d.bounds).unwrap_or_default(),
        bounds: Bounds::centered(None, SIZE, cx),
        mode: Mode::Windowed,
    };
    (place, None)
}

/// Beside the window in front, so that a new one does not hide it.
fn beside(cx: &mut App) -> Option<(WindowBounds, Option<DisplayId>)> {
    let front = window::mains(cx).into_iter().next()?;
    front
        .update(cx, |_, window, cx| {
            let screen = window.display(cx)?;
            let mut bounds = window.window_bounds().get_bounds();
            bounds.origin += point(height::bar(), height::bar());
            let bounds = clamp(bounds, screen.visible_bounds());
            Some((WindowBounds::Windowed(bounds), Some(screen.id())))
        })
        .ok()?
}

/// The bounds and the display to open the next window with.
pub(super) fn window_bounds(cx: &mut App) -> (WindowBounds, Option<DisplayId>) {
    let key = workspace::key_of_next(KEY, cx);
    if ui_state::value(&key, cx).is_none()
        && let Some(beside) = beside(cx)
    {
        return beside;
    }
    let (place, display) = opening(&key, cx);
    let bounds = match place.mode {
        Mode::Windowed => WindowBounds::Windowed(place.bounds),
        Mode::Maximized => WindowBounds::Maximized(place.bounds),
        Mode::Fullscreen => WindowBounds::Fullscreen(place.bounds),
    };
    (bounds, display)
}

/// Saves the window's place half a second after its last move, and when it closes.
pub(super) struct Keeper {
    key: String,
    /// The display of the saved place.
    saved: String,
    last: Place,
    now: Option<Place>,
    opened: bool,
    rest: Task<()>,
    _subscriptions: [Subscription; 4],
}

impl Keeper {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let key = workspace::own_key(KEY, cx);
        let last = opening(&key, cx).0;
        Self {
            saved: last.display.clone(),
            last,
            key,
            now: None,
            opened: false,
            rest: Self::rest(OPENING, window, cx),
            _subscriptions: [
                cx.observe_window_bounds(window, Self::moved),
                // The bounds of another display come before its id.
                cx.observe_window_display(window, Self::moved),
                cx.on_release(|this, cx| this.save(cx)),
                cx.on_app_quit(|this, cx| {
                    this.save(cx);
                    std::future::ready(())
                }),
            ],
        }
    }

    fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.read(window, cx);
        // Opening into fullscreen briefly reports windowed bounds before it settles.
        let settling = !self.opened
            && self.last.mode != Mode::Windowed
            && now.as_ref().is_some_and(|p| p.mode == Mode::Windowed);
        if !settling {
            self.now = now;
        }
        if self.opened {
            self.rest = Self::rest(REST, window, cx);
        }
    }

    fn rest(after: Duration, window: &Window, cx: &Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(after).await;
            this.update_in(cx, |this, window, cx| {
                this.opened = true;
                this.now = this.read(window, cx);
                this.save(cx);
            })
            .ok();
        })
    }

    fn read(&self, window: &Window, cx: &App) -> Option<Place> {
        let display = window.display(cx)?;
        let mode = if window.is_fullscreen() {
            Mode::Fullscreen
        } else if window.is_maximized() {
            Mode::Maximized
        } else {
            Mode::Windowed
        };
        // A minimized window calls itself windowed.
        if mode == Mode::Windowed
            && self.last.mode != Mode::Windowed
            && !window.visibility().is_visible()
        {
            return None;
        }
        let mut bounds = window.window_bounds().get_bounds();
        if mode != Mode::Windowed && bounds == window.bounds() {
            // X11, and macOS when maximized, know no bounds to return to.
            bounds = self.last.bounds;
        } else if cx.compositor_name() == "X11" {
            // GPUI opens an X11 window 2 device pixels to the right of where it was asked to.
            bounds.origin.x -= px(2. / window.scale_factor());
        }
        Some(Place {
            display: display.uuid().unwrap_or_default().to_string(),
            screen: display.bounds(),
            bounds,
            mode,
        })
    }

    fn save(&mut self, cx: &mut App) {
        let Some(now) = self.now.take().filter(|now| !now.same(&self.last)) else {
            return;
        };
        // The system moves a window off a display that is gone; the saved place waits for it.
        if displays(cx).iter().any(|d| d.uuid == self.saved) {
            ui_state::set(&self.key, &now, cx);
            self.saved = now.display.clone();
        }
        self.last = now;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::{
        AppContext, IntoElement, Render, TestAppContext, WindowOptions, bounds, div, size,
    };

    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        bounds(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// A display with a 30 px bar at its top.
    fn display(id: u64, uuid: &str, all: Bounds<Pixels>) -> Display {
        let bar = px(30.);
        Display {
            id: DisplayId::new(id),
            uuid: uuid.into(),
            bounds: all,
            visible: Bounds::new(
                all.origin + point(px(0.), bar),
                size(all.size.width, all.size.height - bar),
            ),
        }
    }

    /// A laptop and, right of it in global coordinates, a larger monitor.
    fn desk() -> [Display; 2] {
        [
            display(1, "laptop", rect(0., 0., 1440., 900.)),
            display(2, "monitor", rect(1440., -200., 2560., 1440.)),
        ]
    }

    fn on(d: &Display, bounds: Bounds<Pixels>) -> Place {
        Place {
            display: d.uuid.clone(),
            screen: d.bounds,
            bounds,
            mode: Mode::Windowed,
        }
    }

    fn fitted(saved: &Place, displays: &[Display]) -> (Bounds<Pixels>, DisplayId) {
        let (place, id) = fit(saved.clone(), displays, MIN_SIZE).unwrap();
        (place.bounds, id)
    }

    #[test]
    fn a_place_comes_back_exactly_ten_times() {
        let desk = desk();
        for mode in [Mode::Windowed, Mode::Maximized, Mode::Fullscreen] {
            // 1.5 scale gives thirds; the second hangs over the monitor's edge.
            for b in [
                rect(1700.3333, 12.6667, 1203.3333, 777.),
                rect(3300., 100., 1000., 700.),
            ] {
                let saved = Place {
                    mode,
                    ..on(&desk[1], b)
                };
                let mut place = saved.clone();
                for _ in 0..10 {
                    let json = serde_json::to_string(&place).unwrap();
                    let read = serde_json::from_str(&json).unwrap();
                    let id;
                    (place, id) = fit(read, &desk, MIN_SIZE).unwrap();
                    assert_eq!(id, desk[1].id);
                }
                assert_eq!(place, saved);
            }
        }
    }

    #[test]
    fn a_gone_display_gives_the_middle_of_the_primary_one() {
        let desk = desk();
        let laptop = &desk[..1];
        let small = on(&desk[1], rect(1700., 0., 1000., 700.));
        assert_eq!(
            fitted(&small, laptop),
            (rect(220., 115., 1000., 700.), desk[0].id)
        );
        let large = on(&desk[1], rect(1500., -100., 2400., 1300.));
        assert_eq!(fitted(&large, laptop), (desk[0].visible, desk[0].id));
        assert_eq!(fitted(&large, &desk), (large.bounds, desk[1].id));
        assert!(fit(small, &[], MIN_SIZE).is_none());
    }

    #[test]
    fn a_changed_display_keeps_the_window_in_view() {
        let desk = desk();
        let saved = on(&desk[1], rect(2900., 300., 1000., 900.));
        let smaller = display(2, "monitor", rect(1440., 0., 1280., 720.));
        assert_eq!(
            fitted(&saved, &[smaller]),
            (rect(1720., 30., 1000., 690.), desk[1].id)
        );
        // Moved to the laptop's left, the monitor takes the window along.
        let left = display(2, "monitor", rect(-2560., 0., 2560., 1440.));
        assert_eq!(fitted(&saved, &[left]).0, rect(-1100., 500., 1000., 900.));
    }

    #[test]
    fn a_window_is_neither_too_small_nor_larger_than_its_display() {
        let desk = desk();
        let small = on(&desk[0], rect(100., 100., 300., 200.));
        assert_eq!(fitted(&small, &desk).0, rect(100., 100., 800., 600.));
        let large = on(&desk[0], rect(-50., 0., 1600., 1000.));
        assert_eq!(fitted(&large, &desk).0, desk[0].visible);
        let lost = on(&desk[0], rect(9000., 9000., 1000., 700.));
        assert_eq!(fitted(&lost, &desk).0, rect(440., 200., 1000., 700.));
    }

    #[test]
    fn senseless_bounds_are_ignored() {
        let desk = desk();
        let sane = |b| on(&desk[0], b).sane();
        assert!(sane(rect(-1920., 0., 1000., 700.)));
        for b in [
            rect(0., 0., 0., 700.),
            rect(0., 0., 1000., -700.),
            rect(0., 0., 1e9, 700.),
            rect(f32::NAN, 0., 1000., 700.),
            rect(0., f32::INFINITY, 1000., 700.),
            rect(0., 0., f32::NAN, 700.),
        ] {
            assert!(!sane(b), "{b:?}");
        }
    }

    #[gpui_kit::test]
    fn beside_keeps_a_window_inside_the_display(cx: &mut TestAppContext) {
        struct Blank;
        impl Render for Blank {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        let Sandbox { dir, state } = Sandbox::new();
        cx.executor().allow_parking();
        cx.update(|cx| {
            ui_state::init(dir.path(), cx);
            kernel::init(Arc::new(state), cx);
            let visible = cx.primary_display().unwrap().visible_bounds();
            for front in [rect(0., 0., 2200., 1300.), rect(-100., -100., 1000., 700.)] {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(front)),
                    ..WindowOptions::default()
                };
                let mut id = None;
                let window = cx
                    .open_window(options, |window, cx| {
                        let wid = window.window_handle().window_id();
                        id = Some(wid);
                        workspace::attach(wid, cx);
                        cx.new(|_| Blank)
                    })
                    .unwrap();
                let (WindowBounds::Windowed(got), _) = beside(cx).unwrap() else {
                    panic!("beside should open windowed");
                };
                assert!(
                    got.origin.x >= visible.origin.x
                        && got.origin.y >= visible.origin.y
                        && got.bottom_right().x <= visible.bottom_right().x
                        && got.bottom_right().y <= visible.bottom_right().y
                        && got.size.width <= visible.size.width
                        && got.size.height <= visible.size.height,
                    "{front:?} -> {got:?} outside {visible:?}"
                );
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .unwrap();
                workspace::closed(id.unwrap(), cx);
            }
        });
    }

    #[gpui_kit::test]
    fn the_saved_place_waits_for_its_display_through_any_number_of_moves(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            ui_state::init(dir.path(), cx);
            let there = displays(cx).remove(0).uuid;
            let on = |display: &str, width| Place {
                display: display.into(),
                screen: rect(0., 0., 1920., 1080.),
                bounds: rect(0., 0., width, 700.),
                mode: Mode::Windowed,
            };
            let mut keeper = Keeper {
                key: KEY.into(),
                saved: "unplugged".into(),
                last: on("unplugged", 900.),
                now: None,
                opened: true,
                rest: Task::ready(()),
                _subscriptions: std::array::from_fn(|_| Subscription::new(|| ())),
            };
            for width in [1000., 1100.] {
                keeper.now = Some(on(&there, width));
                keeper.save(cx);
                assert!(ui_state::value(KEY, cx).is_none());
            }
        });
    }
}
