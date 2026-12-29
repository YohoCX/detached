//! Finding words in a text: a bar over its corner, the keys, and the search off the UI thread.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Context, Div, Entity, EntityId, FocusHandle,
    Focusable, Global, Hsla, InteractiveElement, IntoElement, KeyBinding, ParentElement, Styled,
    Subscription, Task, WeakEntity, Window, actions,
    base::input::{Escape, Search},
    div,
    prelude::FluentBuilder,
};
pub use regex::Regex;
use regex::RegexBuilder;

use crate::basis::{Icon, column, panel, row, tiny};
use crate::controls::{Button, FieldEvent, FieldState, field, icon_button};
use crate::theme::theme;
use crate::tokens::{radius, space, width};

actions!(kit_find, [Next, Previous]);

/// A place is shown with so many lines around it, also to keep it off the bar.
pub(crate) const AROUND: usize = 3;

const CONTEXT: &str = "KitFind";
/// Observer-driven re-searches coalesce while text streams.
const RECHECK: Duration = Duration::from_millis(250);

pub(crate) fn init(cx: &mut App) {
    let on = Some(CONTEXT);
    let [open, next, previous] = match cfg!(target_os = "macos") {
        true => ["cmd-f", "cmd-g", "cmd-shift-g"],
        false => ["ctrl-f", "ctrl-g", "ctrl-shift-g"],
    };
    cx.bind_keys([
        KeyBinding::new(open, Search, on),
        KeyBinding::new(next, Next, on),
        KeyBinding::new(previous, Previous, on),
        KeyBinding::new("escape", Escape, on),
    ]);
}

/// What holds a text that can be searched.
pub trait Searched: Focusable + Sized {
    /// The text as it is now, quick to clone and to compare.
    type Text: Clone + Send + 'static;
    type Place: Clone + Send + 'static;

    fn searched(&self, cx: &App) -> Self::Text;
    /// Updates `prev` with the current text; default rebuilds it whole.
    fn refresh_searched(&self, _prev: &Self::Text, cx: &App) -> Self::Text {
        self.searched(cx)
    }
    /// Cheap check before building `searched`: whether `text` still matches `self`.
    fn is_current(&self, text: &Self::Text, cx: &App) -> bool;
    /// Every place of `words`, in order. It may take long.
    fn places(text: &Self::Text, words: &Regex) -> Vec<Self::Place>;
    fn selected_words(&self, cx: &App) -> String;
    /// Whether `place` comes after where the reader is, which can be `last`; `past` leaves out the
    /// place the reader is at.
    fn is_ahead(&self, place: &Self::Place, last: Option<&Self::Place>, past: bool) -> bool;
    fn go_to(&mut self, place: &Self::Place, cx: &mut Context<Self>);
}

pub struct Find<S: Searched> {
    state: Entity<S>,
    words: Entity<FieldState>,
    is_open: bool,
    /// Whether capitals matter.
    exact: bool,
    /// The text that was searched last, and whether its places are still to come.
    text: Option<S::Text>,
    is_searching: bool,
    /// None while nothing is looked for.
    places: Option<Rc<Vec<S::Place>>>,
    at: usize,
    rechecked_at: Option<Instant>,
    recheck_pending: bool,
    _recheck: Task<()>,
    _search: Task<()>,
    _watch: [Subscription; 2],
}

impl<S: Searched> Find<S> {
    pub fn new(state: &Entity<S>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words = cx.new(|cx| FieldState::new(window, cx).placeholder("Find"));
        let typed = cx.subscribe(&words, |find, _, event: &FieldEvent, cx| match event {
            FieldEvent::Change => find.search(true, cx),
            FieldEvent::PressEnter { shift, .. } => find.step(*shift, cx),
            _ => {}
        });
        let changed = cx.observe(state, |find, _, cx| {
            if find.is_open && !find.is_current(cx) && find.pattern(cx).is_some() {
                find.recheck(cx);
            }
        });
        Self {
            state: state.clone(),
            words,
            is_open: false,
            exact: false,
            text: None,
            is_searching: false,
            places: None,
            at: 0,
            rechecked_at: None,
            recheck_pending: false,
            _recheck: Task::ready(()),
            _search: Task::ready(()),
            _watch: [typed, changed],
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// The places found, unless the bar is closed, and which of them is the present one.
    pub fn found(&self) -> Option<(&Rc<Vec<S::Place>>, usize)> {
        let places = self.places.as_ref().filter(|_| self.is_open)?;
        Some((places, self.at))
    }

    fn is_current(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        self.text.as_ref().is_some_and(|t| state.is_current(t, cx))
    }

    /// The same, unless the text has changed since they were found.
    pub fn fresh(&self, cx: &App) -> Option<(&Rc<Vec<S::Place>>, usize)> {
        self.found()
            .filter(|_| self.is_current(cx) && !self.is_searching)
    }

    pub fn present(&self, cx: &App) -> Option<S::Place> {
        let (places, at) = self.fresh(cx)?;
        places.get(at).cloned()
    }

    /// What is looked for, None for nothing.
    pub fn pattern(&self, cx: &App) -> Option<Regex> {
        let words = self.words.read(cx).value();
        let mut pattern = RegexBuilder::new(&regex::escape(&words));
        let pattern = pattern.case_insensitive(!self.exact).build().ok();
        pattern.filter(|_| !words.is_empty())
    }

    /// Shows the bar, for the words selected in the text if there are some.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let selected = state.selected_words(cx);
        let from_text = state.focus_handle(cx).is_focused(window)
            && !selected.is_empty()
            && !selected.contains('\n');
        self.show(from_text.then_some(selected), window, cx);
        self.words.update(cx, |words, cx| {
            words.focus(window, cx);
            words.select_all(window, cx);
        });
    }

    /// Shows the bar and leaves the keyboard where it is.
    pub fn show(&mut self, words: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(words) = words {
            self.words
                .update(cx, |state, cx| state.set_value(words, window, cx));
        }
        self.is_open = true;
        self.search(false, cx);
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_open = false;
        self.is_searching = false;
        self.rechecked_at = None;
        self.recheck_pending = false;
        self._recheck = Task::ready(());
        self._search = Task::ready(());
        self.state.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn recheck(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let wait = self
            .rechecked_at
            .map(|at| RECHECK.saturating_sub(now.saturating_duration_since(at)))
            .unwrap_or_default();
        if wait.is_zero() {
            self.run_search(false, cx);
            self.rechecked_at = Some(now);
            return;
        }
        if self.recheck_pending {
            return;
        }
        self.recheck_pending = true;
        self._recheck = cx.spawn(async move |find, cx| {
            cx.background_executor().timer(wait).await;
            let _ = find.update(cx, |find, cx| {
                find.recheck_pending = false;
                if find.is_open && !find.is_current(cx) && find.pattern(cx).is_some() {
                    find.run_search(false, cx);
                    find.rechecked_at = Some(cx.background_executor().now());
                }
            });
        });
    }

    /// Looks through the text again, and then goes to the nearest place if `goes`.
    pub fn search(&mut self, goes: bool, cx: &mut Context<Self>) {
        self.rechecked_at = None;
        self.run_search(goes, cx);
    }

    fn run_search(&mut self, goes: bool, cx: &mut Context<Self>) {
        self.recheck_pending = false;
        self._recheck = Task::ready(());
        let pattern = self.pattern(cx);
        self.is_searching = pattern.is_some();
        let Some(pattern) = pattern else {
            self.places = None;
            self._search = Task::ready(());
            cx.notify();
            return;
        };
        let current = self
            .text
            .as_ref()
            .filter(|prev| self.state.read(cx).is_current(prev, cx))
            .cloned();
        let text = match current {
            Some(text) => text,
            None => {
                let text = match &self.text {
                    Some(prev) => self.state.read(cx).refresh_searched(prev, cx),
                    None => self.state.read(cx).searched(cx),
                };
                self.text = Some(text.clone());
                text
            }
        };
        cx.notify();
        let places = cx.background_spawn(async move { S::places(&text, &pattern) });
        self._search = cx.spawn(async move |find, cx| {
            let places = places.await;
            let _ = find.update(cx, |find, cx| {
                let near = find.nearest(&places, false, cx);
                find.is_searching = false;
                find.places = Some(places.into());
                find.at = near;
                if goes {
                    find.go(cx);
                }
                cx.notify();
            });
        });
    }

    /// The first of `places` ahead of the reader, or the first of all when none is.
    fn nearest(&self, places: &[S::Place], past: bool, cx: &App) -> usize {
        let last = self.places.as_ref().and_then(|places| places.get(self.at));
        let state = self.state.read(cx);
        let near = places.partition_point(|place| !state.is_ahead(place, last, past));
        if near < places.len() { near } else { 0 }
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(places) = self.places.clone().filter(|places| !places.is_empty()) else {
            return;
        };
        let near = self.nearest(&places, !back, cx);
        self.at = match back {
            true => near.checked_sub(1).unwrap_or(places.len() - 1),
            false => near,
        };
        self.go(cx);
    }

    fn go(&mut self, cx: &mut Context<Self>) {
        let place = self.places.as_ref().and_then(|places| places.get(self.at));
        if let Some(place) = place.cloned() {
            self.state.update(cx, |state, cx| state.go_to(&place, cx));
        }
        cx.notify();
    }

    fn count(&self) -> Option<String> {
        let places = self.places.as_ref()?.len();
        Some(match places {
            0 => "Not found".into(),
            _ => format!("{} of {places}", self.at + 1),
        })
    }
}

type Open = Rc<dyn Fn(&mut Window, &mut App)>;

/// A text on screen: it lives while it is drawn.
struct Text {
    window: AnyWindowHandle,
    at: Box<dyn Fn(&App) -> FocusHandle>,
    open: Open,
}

/// In the order they came on screen.
#[derive(Default)]
struct Texts(Vec<WeakEntity<Text>>);

impl Global for Texts {}

/// Notes that the text `id` is drawn. `at` gives what takes its keyboard, `open` shows its bar.
pub fn drawn(
    id: EntityId,
    at: impl Fn(&App) -> FocusHandle + 'static,
    open: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window.use_keyed_state(("text", id), cx, |window, cx| {
        let text = cx.weak_entity();
        let all = &mut cx.default_global::<Texts>().0;
        all.retain(|other| other.upgrade().is_some());
        all.push(text);
        Text {
            window: window.window_handle(),
            at: Box::new(at),
            open: Rc::new(open),
        }
    });
}

/// The text that stands in what has the keyboard, else the one that came on screen last.
fn in_sight(window: &Window, cx: &App) -> Option<Entity<Text>> {
    let all = cx.try_global::<Texts>()?.0.iter().rev();
    let all = all.filter_map(WeakEntity::upgrade);
    let all: Vec<_> = all
        .filter(|text| text.read(cx).window == window.window_handle())
        .collect();
    let focused = window.focused(cx);
    let inside = |text: &&Entity<Text>| {
        let at = (text.read(cx).at)(cx);
        focused.as_ref().is_some_and(|f| f.contains(&at, window))
    };
    all.iter().find(inside).or(all.first()).cloned()
}

pub fn can_open(window: &Window, cx: &App) -> bool {
    in_sight(window, cx).is_some()
}

/// Opens the bar over the text that has the keyboard, else over the one in sight.
pub fn open(window: &mut Window, cx: &mut App) {
    let is_over = window.context_stack().iter().any(|c| c.contains(CONTEXT));
    // At once: the menu that asks may be gone by the next frame, and the keyboard with it.
    if is_over && let Some(at) = window.focused(cx) {
        at.dispatch_action(&Search, window, cx);
    } else if let Some(text) = in_sight(window, cx) {
        let open = text.read(cx).open.clone();
        open(window, cx);
    }
}

/// Calls `then` once what now changes is drawn.
pub fn when_drawn(window: &mut Window, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    // A frame calls back before it is drawn.
    window.on_next_frame(move |window, _| window.on_next_frame(then));
}

/// Opens the bar over the text that takes the keyboard by `at`, also over one not drawn yet.
pub fn open_at(at: FocusHandle, window: &mut Window, cx: &mut App) {
    at.focus(window, cx);
    when_drawn(window, move |window, cx| {
        at.dispatch_action(&Search, window, cx)
    });
}

/// Behind a place found.
pub fn mark(color: Hsla, is_present: bool) -> Hsla {
    color.opacity(if is_present { 0.4 } else { 0.2 })
}

/// `view` of the text with the bar over its corner, when it is open. The bar has `lead` before the
/// words and `under` below them.
pub fn findable<S: Searched>(
    find: &Entity<Find<S>>,
    view: impl IntoElement,
    lead: Option<AnyElement>,
    under: Option<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let is_open = find.read(cx).is_open;
    let (state, of) = (find.read(cx).state.clone(), find.clone());
    let at = move |cx: &App| state.focus_handle(cx);
    let open = move |window: &mut Window, cx: &mut App| {
        of.update(cx, |find, cx| find.open(window, cx));
    };
    drawn(find.entity_id(), at, open, window, cx);
    div()
        .relative()
        .size_full()
        .key_context(CONTEXT)
        .on_action(window.listener_for(find, |find, _: &Search, window, cx| find.open(window, cx)))
        .when(is_open, |this| {
            this.on_action(window.listener_for(find, |find, _: &Next, _, cx| find.step(false, cx)))
                .on_action(
                    window.listener_for(find, |find, _: &Previous, _, cx| find.step(true, cx)),
                )
                .on_action(
                    window
                        .listener_for(find, |find, _: &Escape, window, cx| find.close(window, cx)),
                )
        })
        .child(view)
        .children(is_open.then(|| bar(find, lead, under, window, cx)))
}

fn bar<S: Searched>(
    find: &Entity<Find<S>>,
    lead: Option<AnyElement>,
    under: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let state = find.read(cx);
    let none = state.places.as_ref().is_none_or(|places| places.is_empty());
    let count = state.count().map(|count| tiny(count).dim());
    let words = field("find.words", &state.words, "Find").bare();
    let case = icon_button("find.case", Icon::Case, "Match case")
        .picked(state.exact)
        .on_click(window.listener_for(find, |find, _, _, cx| {
            find.exact = !find.exact;
            find.search(true, cx);
        }));
    let previous = icon_button("find.previous", Icon::Up, "Previous match")
        .disabled(none)
        .on_click(window.listener_for(find, |find, _, _, cx| find.step(true, cx)));
    let next = icon_button("find.next", Icon::Next, "Next match")
        .disabled(none)
        .on_click(window.listener_for(find, |find, _, _, cx| find.step(false, cx)));
    let close = icon_button("find.close", Icon::Close, "Close")
        .on_click(window.listener_for(find, |find, _, window, cx| find.close(window, cx)));
    let count = count.map(IntoElement::into_any_element);
    let bar = find_bar(words, count, [case, previous, next, close], lead, under, cx);
    over_corner(bar, cx)
}

/// The bar alone, for a text that finds words in its own way: `lead` stands before the words and
/// `under` below them.
pub fn find_bar(
    words: impl IntoElement,
    count: Option<AnyElement>,
    acts: impl IntoIterator<Item = Button>,
    lead: Option<AnyElement>,
    under: Option<AnyElement>,
    cx: &App,
) -> Div {
    let line = row()
        .gap(space::XS)
        .children(lead)
        .child(div().flex_1().min_w_0().px(space::XS).child(words))
        .children(count.map(|count| div().flex_none().child(count)))
        .children(acts);
    panel(cx)
        .occlude()
        .w(width::find())
        .p(space::XS)
        .rounded(radius::CARD)
        .child(column().gap(space::XS).child(line).children(under))
}

/// `bar` over the top right corner of the text it finds words in.
pub fn over_corner(bar: impl IntoElement, cx: &App) -> Div {
    div()
        .absolute()
        .top(space::SM)
        .left(space::SM)
        // Beside the scrollbar.
        .right(space::LG)
        .flex()
        .justify_end()
        .font_family(theme(cx).font.clone())
        .child(bar)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::{Render, TestAppContext, VisualTestContext, WindowOptions};

    use super::*;

    struct Doc {
        focus: FocusHandle,
        rev: usize,
        text: String,
        builds: Rc<Cell<usize>>,
    }

    impl Focusable for Doc {
        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.focus.clone()
        }
    }

    impl Searched for Doc {
        type Text = (usize, String);
        type Place = usize;

        fn searched(&self, _: &App) -> Self::Text {
            self.builds.set(self.builds.get() + 1);
            (self.rev, self.text.clone())
        }

        fn is_current(&self, text: &Self::Text, _: &App) -> bool {
            text.0 == self.rev
        }

        fn places(text: &Self::Text, words: &Regex) -> Vec<Self::Place> {
            words.find_iter(&text.1).map(|m| m.start()).collect()
        }

        fn selected_words(&self, _: &App) -> String {
            String::new()
        }

        fn is_ahead(&self, _: &Self::Place, _: Option<&Self::Place>, _: bool) -> bool {
            true
        }

        fn go_to(&mut self, _: &Self::Place, _: &mut Context<Self>) {}
    }

    struct Host(Entity<Find<Doc>>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn unchanged_text_is_not_rebuilt_for_find(cx: &mut TestAppContext) {
        cx.update(crate::stage::dress);
        let builds = Rc::new(Cell::new(0usize));
        let doc = cx.new(|cx| Doc {
            focus: cx.focus_handle(),
            rev: 1,
            text: "one two one".into(),
            builds: builds.clone(),
        });
        let doc_ref = doc.clone();
        let window = cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let find = cx.new(|cx| Find::new(&doc_ref, window, cx));
                cx.new(|_| Host(find))
            })
            .unwrap()
        });
        let host = window.root(cx).unwrap();
        let find = cx.read(|cx| host.read(cx).0.clone());
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| find.update(cx, |f, cx| f.show(Some("one".into()), window, cx)));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| find.read(cx).fresh(cx).unwrap().0.len()),
            2
        );

        builds.set(0);
        assert_eq!(
            cx.update(|_, cx| find.read(cx).fresh(cx).unwrap().0.len()),
            2
        );
        assert_eq!(builds.get(), 0, "fresh() rebuilt unchanged text");

        cx.update(|_, cx| doc.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        assert_eq!(builds.get(), 0, "observer rebuilt unchanged text");

        cx.update(|window, cx| find.update(cx, |f, cx| f.show(Some("two".into()), window, cx)));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| find.read(cx).fresh(cx).unwrap().0.len()),
            1
        );
        assert_eq!(builds.get(), 0, "query change rebuilt unchanged text");

        cx.update(|_, cx| {
            doc.update(cx, |d, cx| {
                d.rev = 2;
                d.text.push_str(" two");
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| find.read(cx).fresh(cx).unwrap().0.len()),
            2
        );
        assert_eq!(builds.get(), 1, "document change should rebuild text once");

        // Rapid streaming bursts coalesce behind RECHECK and flush on the trailing edge.
        for rev in 3..=7 {
            cx.update(|_, cx| {
                doc.update(cx, |d, cx| {
                    d.rev = rev;
                    d.text.push_str(" two");
                    cx.notify();
                });
            });
            cx.run_until_parked();
        }
        assert_eq!(
            builds.get(),
            1,
            "streaming burst should throttle re-searches"
        );
        cx.executor().advance_clock(RECHECK);
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| find.read(cx).fresh(cx).unwrap().0.len()),
            7
        );
        assert_eq!(
            builds.get(),
            2,
            "trailing throttle should catch final state"
        );

        // Empty query never builds searched() even as the document changes.
        builds.set(0);
        cx.update(|window, cx| find.update(cx, |f, cx| f.show(Some(String::new()), window, cx)));
        cx.update(|_, cx| {
            doc.update(cx, |d, cx| {
                d.rev = 8;
                d.text.push_str(" two");
                cx.notify();
            });
        });
        cx.executor().advance_clock(RECHECK);
        cx.run_until_parked();
        assert_eq!(
            builds.get(),
            0,
            "empty find query should not build searched text"
        );
    }
}
