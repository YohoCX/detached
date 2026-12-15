//! Context menus: drawn by the OS on macOS and Windows, by the kit elsewhere. Items run closures.
//! The OS menu does not open in the headless tests, so they pick an item with `pick`.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, ClipboardItem, Element, Global, KeyDownEvent, Modifiers,
    ParentElement, Pixels, Point, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, canvas,
};
use kernel::activity::Activity;

use super::space;

pub fn is_trigger(event: &KeyDownEvent) -> bool {
    let key = &event.keystroke;
    (key.key == "f10" && key.modifiers == Modifiers::shift())
        || (key.key == "menu" && !key.modifiers.modified())
}

pub fn list_anchor(
    scroll: &UniformListScrollHandle,
    index: usize,
    row_height: Pixels,
) -> Point<Pixels> {
    let scroll = scroll.0.borrow();
    let bounds = scroll.base_handle.bounds();
    let center = bounds.top() + scroll.base_handle.offset().y + row_height * (index as f32 + 0.5);
    Point {
        x: bounds.left() + space::MD,
        y: center.clamp(bounds.top(), bounds.bottom()),
    }
}

pub fn scroll_anchor(scroll: &ScrollHandle, index: usize) -> Point<Pixels> {
    let b = scroll
        .bounds_for_item(index)
        .unwrap_or_else(|| scroll.bounds());
    Point {
        x: b.left() + space::MD,
        y: b.bottom(),
    }
}

pub trait ContextMenu: Element + StatefulInteractiveElement + ParentElement {
    fn on_context_menu(self, build: impl Fn(&mut App) -> Menu + 'static) -> Self {
        let build = Rc::new(build);
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let record = bounds.clone();
        let mouse = build.clone();
        self.on_aux_click(move |e, window, cx| {
            if e.is_secondary() {
                mouse(cx).show(e.position(), window, cx);
            }
        })
        .on_key_down(move |e, window, cx| {
            if is_trigger(e) {
                let b = bounds.get();
                let at = Point {
                    x: b.left() + space::MD,
                    y: b.bottom(),
                };
                build(cx).show(at, window, cx);
                cx.stop_propagation();
            }
        })
        .child(
            canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
    }
}

impl<E: Element + StatefulInteractiveElement + ParentElement> ContextMenu for E {}

/// Git entries use slash-separated names. Keep the checkout owner's path syntax in Remote.
pub fn checkout_path(repo: &str, path: &str) -> String {
    if path.is_empty() {
        return repo.to_owned();
    }
    if repo.starts_with('\\') || repo.as_bytes().get(1..3) == Some(b":\\") {
        format!(
            "{}\\{}",
            repo.trim_end_matches('\\'),
            path.replace('/', "\\")
        )
    } else {
        format!("{}/{}", repo.trim_end_matches('/'), path)
    }
}

pub fn copy_path(path: &str) -> impl Fn(&mut Window, &mut App) + 'static {
    let path = path.to_string();
    move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        let said = format!("Copied {path}");
        Activity::global(cx).update(cx, |a, cx| a.say(said, false, cx));
    }
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

struct Entry {
    label: SharedString,
    enabled: bool,
    run: Run,
}

enum Item {
    Separator,
    Entry(Entry),
}

#[derive(Default)]
pub struct Menu {
    items: Vec<Item>,
}

/// What the shown menu's item `n` dispatches.
#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = detached, no_json)]
struct Pick(usize);

/// The open menu's items; showing another menu replaces them.
struct Picks {
    window: AnyWindowHandle,
    entries: Vec<Entry>,
}

impl Global for Picks {}

impl Menu {
    pub fn item(
        self,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.item_if(true, label, run)
    }

    /// An item that shows disabled unless `enabled`.
    pub fn item_if(
        mut self,
        enabled: bool,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.items.push(Item::Entry(Entry {
            label: label.into(),
            enabled,
            run: Rc::new(run),
        }));
        self
    }

    pub fn separator(mut self) -> Self {
        self.items.push(Item::Separator);
        self
    }

    /// Opens at `position` in the window, usually the right click's. Call it on the click, not the
    /// mouse down: a focusable parent takes the kit-drawn menu's focus on mouse down.
    pub fn show(self, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        if !cx.has_global::<Picks>() {
            cx.on_action(|p: &Pick, cx| {
                let picks = cx.global::<Picks>();
                let Some(run) = picks.entries.get(p.0).map(|e| e.run.clone()) else {
                    return;
                };
                let window = picks.window;
                // The window is still dispatching the pick: run once it is free.
                cx.defer(move |cx| {
                    window.update(cx, |_, window, cx| run(window, cx)).ok();
                });
            });
        }
        let mut entries = vec![];
        let mut menu = NativeMenu::new();
        for item in self.items {
            menu = match item {
                Item::Separator => menu.separator(),
                Item::Entry(e) => {
                    let pick = Box::new(Pick(entries.len()));
                    let menu = menu.menu_with_disabled(e.label.clone(), !e.enabled, pick);
                    entries.push(e);
                    menu
                }
            };
        }
        cx.set_global(Picks {
            window: window.window_handle(),
            entries,
        });
        menu.show(position, window, cx);
    }
}

/// Runs the shown menu's enabled item `label` as a click on it does; false when there is none.
pub fn pick(label: &str, window: &mut Window, cx: &mut App) -> bool {
    let entries = cx
        .try_global::<Picks>()
        .map_or(&[][..], |p| p.entries.as_slice());
    let Some(e) = entries.iter().find(|e| e.enabled && e.label == label) else {
        return false;
    };
    let run = e.run.clone();
    // The kit draws the menu in the window here, focused, and a click on an item closes it.
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx);
    run(window, cx);
    true
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::{
        AppContext, Context, IntoElement, Render, TestAppContext, VisualTestContext, div, point, px,
    };

    use super::*;

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn a_picked_item_runs_its_closure(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (window, _) = cx
            .update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Blank)))
            .unwrap();
        let cx = &mut VisualTestContext::from_window(window, cx);
        let ran = Rc::new(RefCell::new(vec![]));
        let item = |n: u32| {
            let ran = ran.clone();
            move |_: &mut Window, _: &mut App| ran.borrow_mut().push(n)
        };
        cx.update(|window, cx| {
            Menu::default()
                .item("One", item(1))
                .separator()
                .item("Two", item(2))
                .item_if(false, "Three", item(3))
                .show(point(px(10.), px(10.)), window, cx)
        });
        cx.dispatch_action(Pick(1));
        cx.dispatch_action(Pick(0));
        cx.run_until_parked();
        assert_eq!(*ran.borrow(), [2, 1]);
        let picked = ["Two", "Three", "Four"].map(|l| cx.update(|w, cx| pick(l, w, cx)));
        assert_eq!(
            picked,
            [true, false, false],
            "only an enabled item by its label"
        );
        assert_eq!(*ran.borrow(), [2, 1, 2]);
    }
}
