//! Context menus: drawn by the OS on macOS and Windows, by the kit elsewhere. Items run closures.
//! The OS menu does not open in the headless tests, so they pick an item with `pick`.

use std::rc::Rc;

use detached_core::types::Side;
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{App, ClipboardItem, Global, Pixels, Point, SharedString, Window};

use crate::util::Status;
use kernel::activity::Activity;
use kernel::doc::{DiffDoc, Doc, Location};

/// Git entries use slash-separated names. Keep the checkout owner's path syntax in Remote.
pub(crate) fn checkout_path(repo: &str, path: &str) -> String {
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

pub(crate) fn copy_path(path: &str) -> impl Fn(&mut Window, &mut App) + 'static {
    let path = path.to_string();
    move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        let said = format!("Copied {path}");
        Activity::global(cx).update(cx, |a, cx| a.say(said, false, cx));
    }
}

pub(crate) fn change_menu(doc: DiffDoc, status: Status) -> Menu {
    let abs = checkout_path(&doc.repo, &doc.path);
    let rel = doc.path.clone();
    let rev = match &doc.right {
        Side::Worktree | Side::Index => None,
        Side::Head => Some("HEAD".into()),
        Side::Rev { rev } => Some(rev.clone()),
    };
    let loc = Location {
        repo: doc.repo.clone(),
        rev,
        path: doc.path.clone(),
        line: None,
        doc: None,
    };
    let (hist_repo, hist_path) = (doc.repo.clone(), doc.path.clone());
    Menu::default()
        .item("Show Diff", move |w, cx| {
            crate::dock::open_doc(Doc::Diff(doc.clone()), true, w, cx);
        })
        .item_if(status != Status::Deleted, "Open File", move |w, cx| {
            crate::dock::open_doc(Doc::File(loc.clone()), true, w, cx);
        })
        .item("File History", move |w, cx| {
            crate::history::open_file_history(hist_repo.clone(), hist_path.clone(), w, cx);
        })
        .separator()
        .item("Copy Relative Path", copy_path(&rel))
        .item("Copy Absolute Path", copy_path(&abs))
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
struct Picks(Vec<Entry>);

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
                let Some(run) = cx.global::<Picks>().0.get(p.0).map(|e| e.run.clone()) else {
                    return;
                };
                let Some(window) = crate::shell::main_window(cx) else {
                    return;
                };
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
        cx.set_global(Picks(entries));
        menu.show(position, window, cx);
    }
}

/// Runs the shown menu's enabled item `label` as a click on it does; false when there is none.
pub fn pick(label: &str, window: &mut Window, cx: &mut App) -> bool {
    let entries = cx.try_global::<Picks>().map_or(&[][..], |p| &p.0);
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
