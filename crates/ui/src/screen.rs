//! Popup screen shell: list + detail, sections with counts, filter and pinned footer chips,
//! sharing one fixed key contract across screens and pickers.

use std::rc::Rc;

use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{
    Enter as InputEnter, InputEvent, InputState, MoveDown as InputMoveDown,
    MoveLeft as InputMoveLeft, MoveRight as InputMoveRight, MoveUp as InputMoveUp,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    Global, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, Keystroke, ParentElement,
    Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder, relative, uniform_list,
};

use super::key_hints::HintClick;
use super::menu::{Menu, list_anchor};
use super::overlay::{self, Kind, Layer};
use super::theme::{self, control, mono, radius, space, text, theme as active_theme};
use super::{
    Icon, Signal, fuzzy, highlighted, icon_button, kbd, list_row, placeholder, quiet_button,
    signal_dot, titled,
};

gpui_kit::actions!(
    screen,
    [
        MoveDown,
        MoveUp,
        Enter,
        OpenTab,
        Primary,
        QuickLook,
        Drill,
        DrillKey,
        Back,
        NextSection,
        PrevSection,
        StartFilter,
        RowMenu,
    ]
);

#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = screen, no_json)]
struct Pick(usize);

struct Bindings;
impl Global for Bindings {}

/// Installs the popup screen key bindings once.
pub fn init(cx: &mut App) {
    if cx.has_global::<Bindings>() {
        return;
    }
    cx.set_global(Bindings);
    let mac = cx.platform_info().is_mac();
    let primary = if mac { "cmd-enter" } else { "ctrl-enter" };
    let mut keys = vec![
        KeyBinding::new("j", MoveDown, Some("ScreenList")),
        KeyBinding::new("k", MoveUp, Some("ScreenList")),
        KeyBinding::new("down", MoveDown, Some("ScreenList")),
        KeyBinding::new("up", MoveUp, Some("ScreenList")),
        KeyBinding::new("l", DrillKey, Some("Screen && !Input")),
        KeyBinding::new("right", Drill, Some("Screen && !Input")),
        KeyBinding::new("h", Back, Some("Screen && !Input")),
        KeyBinding::new("left", Back, Some("Screen && !Input")),
        KeyBinding::new("/", StartFilter, Some("Screen && !Input")),
        KeyBinding::new("enter", Enter, Some("ScreenList")),
        KeyBinding::new("space", QuickLook, Some("ScreenList")),
        KeyBinding::new("ctrl-n", MoveDown, Some("Screen && !Input")),
        KeyBinding::new("ctrl-p", MoveUp, Some("Screen && !Input")),
        KeyBinding::new("ctrl-n", MoveDown, Some("ScreenFilter > Input")),
        KeyBinding::new("ctrl-p", MoveUp, Some("ScreenFilter > Input")),
        KeyBinding::new("shift-enter", OpenTab, Some("Screen && !Input")),
        KeyBinding::new("shift-enter", OpenTab, Some("ScreenFilter > Input")),
        KeyBinding::new(primary, Primary, Some("Screen")),
        KeyBinding::new(primary, Primary, Some("Screen > Input")),
        KeyBinding::new("shift-f10", RowMenu, Some("Screen && !Input")),
        KeyBinding::new("shift-f10", RowMenu, Some("ScreenFilter > Input")),
        KeyBinding::new("menu", RowMenu, Some("Screen && !Input")),
        KeyBinding::new("menu", RowMenu, Some("ScreenFilter > Input")),
        KeyBinding::new("tab", NextSection, Some("Screen && Sections && !Input")),
        KeyBinding::new(
            "shift-tab",
            PrevSection,
            Some("Screen && Sections && !Input"),
        ),
        KeyBinding::new(
            "tab",
            NextSection,
            Some("Screen && Sections > ScreenFilter > Input"),
        ),
        KeyBinding::new(
            "shift-tab",
            PrevSection,
            Some("Screen && Sections > ScreenFilter > Input"),
        ),
    ];
    const DIGITS: [(&str, &str, &str); 9] = [
        ("1", "cmd-1", "ctrl-1"),
        ("2", "cmd-2", "ctrl-2"),
        ("3", "cmd-3", "ctrl-3"),
        ("4", "cmd-4", "ctrl-4"),
        ("5", "cmd-5", "ctrl-5"),
        ("6", "cmd-6", "ctrl-6"),
        ("7", "cmd-7", "ctrl-7"),
        ("8", "cmd-8", "ctrl-8"),
        ("9", "cmd-9", "ctrl-9"),
    ];
    for (i, (digit, mac_chord, linux_chord)) in DIGITS.into_iter().enumerate() {
        let chord = if mac { mac_chord } else { linux_chord };
        keys.push(KeyBinding::new(digit, Pick(i), Some("Screen && !Input")));
        keys.push(KeyBinding::new(chord, Pick(i), Some("Screen && Picker")));
        keys.push(KeyBinding::new(
            chord,
            Pick(i),
            Some("Screen && Picker > Input"),
        ));
    }
    cx.bind_keys(keys);
}

pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;
pub type RowAction = Rc<dyn Fn(Option<&Row>, &mut Window, &mut App)>;
pub type OpenTabAction = Rc<dyn Fn(usize, Option<&Row>, &mut Window, &mut App)>;
pub type RowDrill = Rc<dyn Fn(&mut Window, &mut App) -> Screen>;
pub type RowDetail = Rc<dyn Fn(&Row, &mut Window, &mut App) -> AnyElement>;
pub type RowBadge = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
pub type EmptyDetail = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
pub type HeaderExtra = Rc<dyn Fn(&FocusHandle, &mut Window, &mut App) -> AnyElement>;
pub type RowMenuFn = Rc<dyn Fn(&mut App) -> Menu>;
pub type SectionRows = Rc<dyn Fn(&App) -> Vec<Row>>;
type Watch = Rc<dyn Fn(&mut Context<ScreenView>) -> Subscription>;

pub struct Row {
    pub id: SharedString,
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub badge: Option<RowBadge>,
    pub meta: Option<SharedString>,
    pub chord: Option<SharedString>,
    pub search: Option<SharedString>,
    pub signal: Option<Signal>,
    pub signal_label: Option<SharedString>,
    pub group: Option<bool>,
    pub disabled: bool,
    pub open: Option<Action>,
    pub peek: Option<Action>,
    pub drill: Option<RowDrill>,
    pub menu: Option<RowMenuFn>,
}

impl Row {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            id: SharedString::default(),
            label: label.into(),
            detail: None,
            badge: None,
            meta: None,
            chord: None,
            search: None,
            signal: None,
            signal_label: None,
            group: None,
            disabled: false,
            open: None,
            peek: None,
            drill: None,
            menu: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn id(mut self, id: impl Into<SharedString>) -> Self {
        self.id = id.into();
        self
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn badge(
        mut self,
        f: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.badge = Some(Rc::new(f));
        self
    }

    pub fn meta(mut self, meta: impl Into<SharedString>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    pub fn chord(mut self, chord: impl Into<SharedString>) -> Self {
        self.chord = Some(chord.into());
        self
    }

    pub fn search(mut self, search: impl Into<SharedString>) -> Self {
        self.search = Some(search.into());
        self
    }

    pub fn signal(mut self, signal: Signal) -> Self {
        self.signal = Some(signal);
        self
    }

    pub fn signal_label(mut self, label: impl Into<SharedString>) -> Self {
        self.signal_label = Some(label.into());
        self
    }

    /// Renders as a collapsible group header row.
    pub fn group(mut self, expanded: bool) -> Self {
        self.group = Some(expanded);
        self
    }

    pub fn open(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.open = Some(Rc::new(f));
        self
    }

    pub fn peek(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.peek = Some(Rc::new(f));
        self
    }

    pub fn drill(mut self, f: impl Fn(&mut Window, &mut App) -> Screen + 'static) -> Self {
        self.drill = Some(Rc::new(f));
        self
    }

    pub fn menu(mut self, f: impl Fn(&mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(f));
        self
    }
}

pub struct Section {
    pub title: SharedString,
    pub rows: SectionRows,
}

impl Section {
    pub fn new(title: impl Into<SharedString>, rows: impl Fn(&App) -> Vec<Row> + 'static) -> Self {
        Self {
            title: title.into(),
            rows: Rc::new(rows),
        }
    }
}

pub struct ScreenKey {
    pub key: &'static str,
    pub label: &'static str,
    pub needs_row: bool,
    pub section: Option<usize>,
    pub hidden: bool,
    pub run: RowAction,
}

pub struct Screen {
    pub id: &'static str,
    pub title: SharedString,
    pub action: Option<&'static str>,
    pub family: Option<&'static str>,
    pub picker: bool,
    pub list_first: bool,
    pub initial_section: usize,
    pub initial_selected: usize,
    pub initial_query: String,
    pub empty: SharedString,
    pub sections: Vec<Section>,
    pub search_rows: Option<SectionRows>,
    pub header_extra: Option<HeaderExtra>,
    pub detail: Option<RowDetail>,
    pub detail_empty: Option<EmptyDetail>,
    pub detail_fixed: bool,
    pub keys: Vec<ScreenKey>,
    pub open_label: Option<&'static str>,
    pub open_tab: Option<(&'static str, OpenTabAction)>,
    pub primary: Option<(&'static str, Action)>,
    watches: Vec<Watch>,
}

impl Screen {
    pub fn new(id: &'static str, title: impl Into<SharedString>) -> Self {
        Self {
            id,
            title: title.into(),
            action: None,
            family: None,
            picker: false,
            list_first: false,
            initial_section: 0,
            initial_selected: 0,
            initial_query: String::new(),
            empty: "Nothing to show.".into(),
            sections: vec![],
            search_rows: None,
            header_extra: None,
            detail: None,
            detail_empty: None,
            detail_fixed: false,
            keys: vec![],
            open_label: None,
            open_tab: None,
            primary: None,
            watches: vec![],
        }
    }

    pub fn picker(mut self) -> Self {
        self.picker = true;
        self
    }

    pub fn list_first(mut self) -> Self {
        self.list_first = true;
        self
    }

    pub fn initial_section(mut self, index: usize) -> Self {
        self.initial_section = index;
        self
    }

    pub fn selected(mut self, index: usize) -> Self {
        self.initial_selected = index;
        self
    }

    pub fn header_extra(
        mut self,
        f: impl Fn(&FocusHandle, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.header_extra = Some(Rc::new(f));
        self
    }

    pub fn query(mut self, query: impl Into<String>) -> Self {
        self.initial_query = query.into();
        self
    }

    pub fn search_rows(mut self, rows: impl Fn(&App) -> Vec<Row> + 'static) -> Self {
        self.search_rows = Some(Rc::new(rows));
        self
    }

    pub fn action(mut self, id: &'static str) -> Self {
        self.action = Some(id);
        self
    }

    pub fn family(mut self, family: &'static str) -> Self {
        self.family = Some(family);
        self
    }

    pub fn empty(mut self, text: impl Into<SharedString>) -> Self {
        self.empty = text.into();
        self
    }

    pub fn section(
        mut self,
        title: impl Into<SharedString>,
        rows: impl Fn(&App) -> Vec<Row> + 'static,
    ) -> Self {
        self.sections.push(Section::new(title, rows));
        self
    }

    pub fn detail(
        mut self,
        f: impl Fn(&Row, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.detail = Some(Rc::new(f));
        self
    }

    pub fn detail_empty(
        mut self,
        f: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.detail_empty = Some(Rc::new(f));
        self
    }

    pub fn detail_fixed(mut self) -> Self {
        self.detail_fixed = true;
        self
    }

    pub fn key(
        mut self,
        key: &'static str,
        label: &'static str,
        run: impl Fn(&Row, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.keys.push(ScreenKey {
            key,
            label,
            needs_row: true,
            section: None,
            hidden: false,
            run: Rc::new(move |row, window, cx| {
                if let Some(row) = row {
                    run(row, window, cx);
                }
            }),
        });
        self
    }

    pub fn key_hidden(
        mut self,
        key: &'static str,
        run: impl Fn(&Row, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.keys.push(ScreenKey {
            key,
            label: "",
            needs_row: true,
            section: None,
            hidden: true,
            run: Rc::new(move |row, window, cx| {
                if let Some(row) = row {
                    run(row, window, cx);
                }
            }),
        });
        self
    }

    pub fn section_key(
        mut self,
        section: usize,
        key: &'static str,
        label: &'static str,
        run: impl Fn(&Row, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.keys.push(ScreenKey {
            key,
            label,
            needs_row: true,
            section: Some(section),
            hidden: false,
            run: Rc::new(move |row, window, cx| {
                if let Some(row) = row {
                    run(row, window, cx);
                }
            }),
        });
        self
    }

    pub fn screen_key(
        mut self,
        key: &'static str,
        label: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.keys.push(ScreenKey {
            key,
            label,
            needs_row: false,
            section: None,
            hidden: false,
            run: Rc::new(move |_, window, cx| run(window, cx)),
        });
        self
    }

    pub fn open_label(mut self, label: &'static str) -> Self {
        self.open_label = Some(label);
        self
    }

    pub fn open_tab(
        mut self,
        label: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.open_tab = Some((label, Rc::new(move |_, _, w, cx| run(w, cx))));
        self
    }

    pub fn open_tab_with(
        mut self,
        label: &'static str,
        run: impl Fn(usize, Option<&Row>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.open_tab = Some((label, Rc::new(run)));
        self
    }

    pub fn primary(
        mut self,
        label: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.primary = Some((label, Rc::new(run)));
        self
    }

    pub fn watch<T: 'static>(mut self, entity: &Entity<T>) -> Self {
        let entity = entity.clone();
        self.watches.push(Rc::new(move |cx| {
            cx.observe(&entity, |_, _, cx| cx.notify())
        }));
        self
    }
}

fn layer_for(screen: Screen, window: &mut Window, cx: &mut App) -> Layer {
    init(cx);
    let id = screen.id;
    let title = screen.title.clone();
    let kind = if screen.picker {
        Kind::picker()
    } else {
        Kind::screen()
    };
    let family = screen.family;
    let trigger = screen
        .action
        .and_then(|action| super::keystroke_for(action, cx));
    let view = cx.new(|cx| ScreenView::new(screen, window, cx));
    let focus_view = view.clone();
    let body = view;
    let mut layer = Layer::new(id, title, kind, move |_, _| body.clone().into_any_element())
        .fixed()
        .focus_with(move |cx| focus_view.read(cx).initial_focus(cx));
    if let Some(family) = family {
        layer = layer.family(family);
    }
    if let Some(trigger) = trigger {
        layer = layer.trigger_key(trigger);
    }
    layer
}

/// Toggles `screen` on the window's overlay: closes if already open, replaces same-family
/// siblings, or opens it.
pub fn toggle(screen: Screen, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let layer = layer_for(screen, window, cx);
    overlay.update(cx, |o, cx| o.toggle(layer, window, cx));
}

/// Toggles a screen lazily, closing `id` when already active without building it.
pub fn toggle_with(
    id: &'static str,
    build: impl FnOnce(&mut App) -> Screen,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    if overlay.read(cx).active() == Some(id) {
        overlay.update(cx, |o, cx| o.close(window, cx));
        return;
    }
    let layer = layer_for(build(cx), window, cx);
    overlay.update(cx, |o, cx| o.toggle(layer, window, cx));
}

/// Pushes a child `screen` onto the window's overlay so Back returns to the parent screen.
pub fn open(screen: Screen, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    let layer = layer_for(screen, window, cx);
    overlay.update(cx, |o, cx| o.open(layer, window, cx));
}

/// Opens a stack of screens bottom-to-top so Back steps through earlier levels.
pub fn open_stack(screens: Vec<Screen>, window: &mut Window, cx: &mut App) {
    let Some(overlay) = overlay::of(window, cx) else {
        return;
    };
    for screen in screens {
        let layer = layer_for(screen, window, cx);
        overlay.update(cx, |o, cx| o.open(layer, window, cx));
    }
}

struct ScreenView {
    screen: Screen,
    section: usize,
    selected: usize,
    touched: bool,
    filter: Entity<InputState>,
    list_focus: FocusHandle,
    scroll: UniformListScrollHandle,
    last_query: String,
    _subs: Vec<Subscription>,
}

struct Filtered {
    row: Row,
    indices: Vec<usize>,
}

fn haystack(row: &Row) -> String {
    let mut s = row.label.to_string();
    for extra in [&row.detail, &row.chord, &row.search].into_iter().flatten() {
        s.push(' ');
        s.push_str(extra);
    }
    s
}

fn filter_rows(rows: Vec<Row>, query: &str) -> Vec<Filtered> {
    if query.trim().is_empty() {
        return rows
            .into_iter()
            .map(|row| Filtered {
                row,
                indices: vec![],
            })
            .collect();
    }
    let keyed: Vec<(usize, Row, String)> = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            let text = haystack(&row);
            (i, row, text)
        })
        .collect();
    let order: Vec<(usize, Vec<usize>)> = fuzzy::filter(&keyed, query, |(_, _, text)| text)
        .into_iter()
        .map(|hit| {
            let label_len = hit.item.1.label.chars().count();
            let indices = hit.indices.into_iter().filter(|&i| i < label_len).collect();
            (hit.item.0, indices)
        })
        .collect();
    let mut slots: Vec<Option<Row>> = keyed.into_iter().map(|(_, r, _)| Some(r)).collect();
    order
        .into_iter()
        .filter_map(|(i, indices)| {
            Some(Filtered {
                row: slots.get_mut(i)?.take()?,
                indices,
            })
        })
        .collect()
}

fn printable_char(k: &Keystroke) -> Option<String> {
    let m = &k.modifiers;
    if m.control || m.alt || m.platform || m.function || k.key == "space" {
        return None;
    }
    if let Some(ch) = k.key_char.as_deref()
        && !ch.trim().is_empty()
        && ch.chars().all(|c| !c.is_control())
    {
        return Some(ch.to_owned());
    }
    if k.key.chars().count() == 1
        && !k.key.trim().is_empty()
        && !k.key.chars().any(char::is_control)
    {
        return Some(if m.shift {
            k.key.to_uppercase()
        } else {
            k.key.clone()
        });
    }
    None
}

impl ScreenView {
    fn new(screen: Screen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        init(cx);
        let initial_query = screen.initial_query.clone();
        let filter = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("Filter…");
            if initial_query.is_empty() {
                input
            } else {
                input.default_value(initial_query.clone())
            }
        });
        if !initial_query.is_empty() {
            let end = initial_query.len();
            filter.update(cx, |f, cx| f.set_selected_range(end..end, cx));
        }
        let sub = cx.subscribe_in(
            &filter,
            window,
            |this, filter, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    let now = filter.read(cx).value().to_string();
                    let cleared = !this.last_query.is_empty() && now.is_empty();
                    this.last_query = now;
                    this.selected = 0;
                    this.touched = false;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    if cleared && this.list_mode() && this.filter_focused(window, cx) {
                        window.focus(&this.list_focus, cx);
                    }
                    cx.notify();
                }
            },
        );
        let mut subs = vec![sub];
        for watch in &screen.watches {
            subs.push(watch(cx));
        }
        let section = screen
            .initial_section
            .min(screen.sections.len().saturating_sub(1));
        let selected = screen.initial_selected;
        let scroll = UniformListScrollHandle::new();
        if selected > 0 {
            scroll.scroll_to_item(selected, ScrollStrategy::Nearest);
        }
        Self {
            screen,
            section,
            selected,
            touched: false,
            filter,
            list_focus: cx.focus_handle(),
            scroll,
            last_query: initial_query,
            _subs: subs,
        }
    }

    fn list_mode(&self) -> bool {
        !self.screen.picker || self.screen.list_first
    }

    fn initial_focus(&self, cx: &App) -> FocusHandle {
        if self.list_mode() && self.query(cx).is_empty() {
            self.list_focus.clone()
        } else {
            self.filter.read(cx).focus_handle(cx)
        }
    }

    fn filter_focused(&self, window: &Window, cx: &App) -> bool {
        self.filter.read(cx).focus_handle(cx).is_focused(window)
    }

    fn query(&self, cx: &App) -> String {
        self.filter.read(cx).value().to_string()
    }

    fn section_rows(&self, index: usize, query: &str, cx: &App) -> Vec<Filtered> {
        let Some(section) = self.screen.sections.get(index) else {
            return vec![];
        };
        let rows = if !query.trim().is_empty()
            && let Some(search) = &self.screen.search_rows
        {
            search(cx)
        } else {
            (section.rows)(cx)
        };
        filter_rows(rows, query)
    }

    fn current_rows(&self, cx: &App) -> Vec<Filtered> {
        let query = self.query(cx);
        self.section_rows(self.section, &query, cx)
    }

    fn move_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.current_rows(cx).len();
        if len == 0 {
            return;
        }
        let cur = self.selected.min(len - 1);
        let next = if delta < 0 {
            cur.saturating_sub(delta.unsigned_abs())
        } else {
            (cur + delta as usize).min(len - 1)
        };
        self.selected = next;
        self.touched = true;
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn set_section(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.screen.sections.len() {
            self.section = index;
            self.selected = 0;
            self.touched = false;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn step_section(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.screen.sections.len();
        if count <= 1 {
            return;
        }
        let next = (self.section as isize + delta).rem_euclid(count as isize) as usize;
        self.set_section(next, cx);
    }

    fn run_open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.current_rows(cx);
        let Some(item) = rows.get(index) else {
            return;
        };
        self.selected = index;
        self.touched = true;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        if !item.row.disabled
            && let Some(open) = &item.row.open
        {
            open(window, cx);
        }
        cx.notify();
    }

    fn run_peek(&self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.current_rows(cx);
        let Some(item) = rows.get(self.selected.min(rows.len().saturating_sub(1))) else {
            return;
        };
        if let Some(peek) = &item.row.peek {
            peek(window, cx);
        }
    }

    fn run_drill(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let rows = self.current_rows(cx);
        let Some(item) = rows.get(self.selected.min(rows.len().saturating_sub(1))) else {
            return false;
        };
        if !item.row.disabled
            && let Some(drill) = &item.row.drill
        {
            let child = drill(window, cx);
            open(child, window, cx);
            return true;
        }
        false
    }

    fn run_screen_key(&self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.query(cx).is_empty() {
            return false;
        }
        let Some(sk) = self
            .screen
            .keys
            .iter()
            .find(|k| k.key == key && k.section.is_none_or(|s| s == self.section))
        else {
            return false;
        };
        let run = sk.run.clone();
        let needs_row = sk.needs_row;
        let rows = self.current_rows(cx);
        let row = rows
            .get(self.selected.min(rows.len().saturating_sub(1)))
            .map(|item| &item.row);
        if !needs_row || row.is_some() {
            run(row, window, cx);
        }
        true
    }

    fn run_row_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.current_rows(cx);
        if rows.is_empty() {
            return;
        }
        let index = self.selected.min(rows.len() - 1);
        let Some(build) = &rows[index].row.menu else {
            return;
        };
        let at = list_anchor(&self.scroll, index, theme::screen::row());
        build(cx).show(at, window, cx);
    }

    fn start_filter(
        &mut self,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filter.update(cx, |f, cx| {
            if let Some(ch) = initial {
                let mut value = f.value().to_string();
                value.push_str(&ch);
                let end = value.len();
                f.set_value(value, window, cx);
                f.set_selected_range(end..end, cx);
            }
            f.focus(window, cx);
        });
        cx.notify();
    }

    fn context_str(&self) -> &'static str {
        match (self.screen.picker, self.screen.sections.len() > 1) {
            (false, false) => "Screen",
            (false, true) => "Screen Sections",
            (true, false) => "Screen Picker",
            (true, true) => "Screen Picker Sections",
        }
    }
}

fn footer_chip(
    id: SharedString,
    key_label: SharedString,
    label: &'static str,
    dimmed: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = active_theme(cx);
    quiet_button(id, "", cx)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .px(space::SM)
        .gap(space::XS)
        .when(dimmed, |b| b.opacity(0.45))
        .on_hint_click(move |_, window, cx| on_click(window, cx))
        .child(kbd(key_label, cx))
        .child(
            div()
                .text_size(text::small())
                .text_color(if dimmed { t.muted } else { t.fg })
                .child(label),
        )
        .into_any_element()
}

impl Render for ScreenView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = active_theme(cx);
        let id = self.screen.id;
        let query = self.query(cx);
        let filter_focused = self.filter_focused(window, cx);
        let list_focused = self.list_focus.is_focused(window);
        let mac = cx.platform_info().is_mac();

        let mut counts = Vec::with_capacity(self.screen.sections.len());
        let mut active_rows = Vec::new();
        for i in 0..self.screen.sections.len() {
            let filtered = self.section_rows(i, &query, cx);
            counts.push(filtered.len());
            if i == self.section {
                active_rows = filtered;
            }
        }
        if active_rows.is_empty() {
            self.selected = 0;
        } else if self.selected >= active_rows.len() {
            self.selected = active_rows.len() - 1;
        }
        if !self.touched
            && active_rows
                .get(self.selected)
                .is_some_and(|r| r.row.group.is_some())
            && let Some(first) = active_rows.iter().position(|r| r.row.group.is_none())
        {
            self.selected = first;
        }
        let selected_ix = self.selected;
        let selected_row = active_rows.get(selected_ix).map(|f| &f.row);

        let can_back = overlay::of(window, cx).is_some_and(|o| o.read(cx).can_back());
        let back = can_back.then(|| {
            quiet_button("overlay.back", "← Back", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Back")
                .on_hint_click(|_, window, cx| overlay::back(window, cx))
        });
        let close = titled(
            icon_button("overlay.close", Icon::Close.size(control::ICON), cx),
            "Close",
        )
        .test_support()
        .on_hint_click(|_, window, cx| overlay::close(window, cx));

        let sections_bar = (self.screen.sections.len() > 1).then(|| {
            let section_prefix = SharedString::from(format!("{id}.section"));
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::XS)
                .children(self.screen.sections.iter().enumerate().map(|(i, sec)| {
                    let active = i == self.section;
                    let count = counts.get(i).copied().unwrap_or(0);
                    let title = sec.title.clone();
                    div()
                        .id((section_prefix.clone(), i))
                        .test_support()
                        .role(Role::Tab)
                        .aria_label(title.clone())
                        .aria_selected(active)
                        .tab_index(0)
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .px(space::MD)
                        .py(space::XS)
                        .rounded(radius::ITEM)
                        .text_size(text::small())
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .bg(if active { t.active_bg } else { t.card })
                        .text_color(if active { t.fg } else { t.muted })
                        .hover(|s| s.bg(t.hover).text_color(t.fg))
                        .on_hint_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.set_section(i, cx);
                            let focus = this.initial_focus(cx);
                            window.focus(&focus, cx);
                        }))
                        .child(title)
                        .child(
                            div()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(count.to_string()),
                        )
                }))
        });

        let refocus = self.initial_focus(cx);
        let header_extra = self
            .screen
            .header_extra
            .as_ref()
            .map(|f| f(&refocus, window, cx));
        let filter_id = SharedString::from(format!("{id}.filter"));
        let header = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(space::SM)
            .px(space::XL)
            .py(space::MD)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::MD)
                            .children(back)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(self.screen.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(space::SM)
                            .children(header_extra)
                            .child(
                                div()
                                    .key_context("ScreenFilter")
                                    .w(theme::screen::filter_w())
                                    .child(super::input(&self.filter, cx).id(filter_id)),
                            )
                            .child(close),
                    ),
            )
            .children(sections_bar)
            .child(super::anchor(id));

        let has_detail = !self.screen.picker
            && (self.screen.detail.is_some() || self.screen.detail_empty.is_some());
        let detail_fixed = self.screen.detail_fixed;
        let detail_el = has_detail.then(|| {
            let content = match (selected_row, &self.screen.detail, &self.screen.detail_empty) {
                (Some(row), Some(render_detail), _) => render_detail(row, window, cx),
                (_, _, Some(render_empty)) => render_empty(window, cx),
                _ => placeholder(self.screen.empty.clone(), cx).into_any_element(),
            };
            let pane = div()
                .id(SharedString::from(format!("{id}.detail")))
                .test_support()
                .flex_1()
                .min_w_0()
                .min_h_0();
            if detail_fixed {
                pane.flex().flex_col().overflow_hidden().child(content)
            } else {
                pane.overflow_y_scroll().p(space::XL).child(content)
            }
        });

        let rows_rc = Rc::new(active_rows);
        let row_count = rows_rc.len();
        let row_prefix = SharedString::from(format!("{id}.row"));
        let is_picker = self.screen.picker;
        let row_h = theme::screen::row();
        let list_rows = rows_rc.clone();
        let list_body: AnyElement = if row_count == 0 {
            let msg = if query.trim().is_empty() {
                self.screen.empty.clone()
            } else {
                SharedString::from(format!("No matches for \"{query}\"."))
            };
            placeholder(msg, cx).into_any_element()
        } else {
            uniform_list(
                SharedString::from(format!("{id}.list")),
                row_count,
                cx.processor(move |_this, range: std::ops::Range<usize>, window, cx| {
                    let t = active_theme(cx);
                    range
                        .map(|i| {
                            let item = &list_rows[i];
                            let row = &item.row;
                            let sel = i == selected_ix;
                            let menu_fn = row.menu.clone();
                            let disabled = row.disabled;
                            let group = row.group;
                            let is_group = group.is_some();
                            let fg = if disabled { t.muted } else { t.fg };
                            let (label_size, label_weight) = if is_group {
                                (text::small(), FontWeight::SEMIBOLD)
                            } else {
                                (text::body(), FontWeight::MEDIUM)
                            };
                            let label_el: AnyElement = if item.indices.is_empty() {
                                div()
                                    .truncate()
                                    .text_size(label_size)
                                    .font_weight(label_weight)
                                    .text_color(fg)
                                    .child(row.label.clone())
                                    .into_any_element()
                            } else {
                                div()
                                    .truncate()
                                    .text_size(label_size)
                                    .font_weight(label_weight)
                                    .text_color(fg)
                                    .child(highlighted(row.label.clone(), &item.indices, cx))
                                    .into_any_element()
                            };
                            let el = list_row(
                                (row_prefix.clone(), i),
                                sel,
                                list_focused || filter_focused,
                                cx,
                            )
                            .role(Role::ListItem)
                            .aria_label(row.label.clone())
                            .when_some(group, |el, expanded| el.aria_expanded(expanded))
                            .when_some(row.detail.clone(), |el, d| el.aria_description(d))
                            .when_some(
                                row.signal.and_then(|_| row.signal_label.clone()),
                                |el, tip| {
                                    el.tooltip(move |window, cx| {
                                        let tip = tip.clone();
                                        Tooltip::element(move |_, _| {
                                            tip.clone().test_text(tip.clone())
                                        })
                                        .build(window, cx)
                                    })
                                },
                            )
                            .aria_selected(sel)
                            .h(row_h)
                            .mx(space::SM)
                            .when(disabled, |el| el.opacity(0.6))
                            .on_hint_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                this.touched = true;
                                if is_picker
                                    || is_group
                                    || (this.selected == i && e.click_count() >= 2)
                                {
                                    this.run_open(i, window, cx);
                                } else {
                                    this.selected = i;
                                    window.focus(&this.list_focus, cx);
                                    cx.notify();
                                }
                            }))
                            .when_some(menu_fn, |el, build| {
                                el.on_aux_click(move |e, window, cx| {
                                    if e.is_secondary() {
                                        build(cx).show(e.position(), window, cx);
                                    }
                                })
                            })
                            .children(group.map(super::tree::chevron))
                            .children(row.signal.map(|s| {
                                let dot = signal_dot(s, cx);
                                match row.signal_label.clone() {
                                    Some(label) => div()
                                        .id("signal")
                                        .test_support()
                                        .role(Role::Label)
                                        .aria_label(label)
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .child(dot)
                                        .into_any_element(),
                                    None => dot.into_any_element(),
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(space::SM)
                                    .overflow_hidden()
                                    .child(label_el)
                                    .when_some(row.badge.clone(), |d, badge| {
                                        d.child(badge(i, window, cx))
                                    })
                                    .when_some(row.detail.clone(), |d, detail| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::small())
                                                .text_color(t.muted)
                                                .child(detail),
                                        )
                                    }),
                            )
                            .when_some(row.chord.clone(), |d, chord| d.child(kbd(chord, cx)))
                            .when_some(row.meta.clone(), |d, meta| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .font_family(mono(cx))
                                        .text_size(text::label())
                                        .text_color(t.muted)
                                        .child(meta.clone().test_text(meta)),
                                )
                            })
                            .when(
                                row.drill.is_some() && !disabled,
                                |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .text_color(t.muted)
                                            .child(Icon::Chevron.size(control::CHEVRON)),
                                    )
                                },
                            );
                            super::disabled(el, disabled).test_support()
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .py(space::XS)
            .into_any_element()
        };

        let list_pane = div()
            .id(SharedString::from(format!("{id}.listPane")))
            .key_context("ScreenList")
            .track_focus(&self.list_focus)
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .map(|d| {
                if has_detail {
                    d.w(relative(theme::screen::LIST_FRAC))
                        .border_r_1()
                        .border_color(t.line)
                } else {
                    d.flex_1()
                }
            })
            .child(list_body);

        let body = div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(list_pane)
            .children(detail_el);

        let mut chips: Vec<AnyElement> = Vec::new();
        let this = cx.weak_entity();
        if let Some(item) = rows_rc.get(selected_ix) {
            if !item.row.disabled && item.row.open.is_some() {
                let open_label = match item.row.group {
                    Some(true) => "Collapse",
                    Some(false) => "Expand",
                    None => self.screen.open_label.unwrap_or("Open"),
                };
                let me = this.clone();
                chips.push(footer_chip(
                    SharedString::from(format!("{id}.key.enter")),
                    "↵".into(),
                    open_label,
                    false,
                    move |window, cx| {
                        let _ = me.update(cx, |v, cx| v.run_open(selected_ix, window, cx));
                    },
                    cx,
                ));
            }
            if item.row.peek.is_some() {
                let me = this.clone();
                chips.push(footer_chip(
                    SharedString::from(format!("{id}.key.space")),
                    "Space".into(),
                    "Peek",
                    filter_focused,
                    move |window, cx| {
                        let _ = me.update(cx, |v, cx| v.run_peek(window, cx));
                    },
                    cx,
                ));
            }
            if !item.row.disabled && item.row.drill.is_some() {
                let me = this.clone();
                chips.push(footer_chip(
                    SharedString::from(format!("{id}.key.drill")),
                    "→".into(),
                    "Inspect",
                    false,
                    move |window, cx| {
                        let _ = me.update(cx, |v, cx| v.run_drill(window, cx));
                    },
                    cx,
                ));
            }
        }
        let active_section = self.section;
        for sk in &self.screen.keys {
            if sk.hidden || sk.section.is_some_and(|s| s != active_section) {
                continue;
            }
            let run = sk.run.clone();
            let rows = rows_rc.clone();
            let key = sk.key;
            let needs_row = sk.needs_row;
            let dimmed = filter_focused || (needs_row && rows_rc.get(selected_ix).is_none());
            chips.push(footer_chip(
                SharedString::from(format!("{id}.key.{key}")),
                key.into(),
                sk.label,
                dimmed,
                move |window, cx| {
                    let row = rows.get(selected_ix).map(|item| &item.row);
                    if !needs_row || row.is_some() {
                        run(row, window, cx);
                    }
                },
                cx,
            ));
        }
        if let Some((label, run)) = &self.screen.open_tab {
            let run = run.clone();
            let rows = rows_rc.clone();
            let chord = if mac { "⇧↵" } else { "Shift+Enter" };
            chips.push(footer_chip(
                SharedString::from(format!("{id}.key.openTab")),
                chord.into(),
                label,
                false,
                move |window, cx| {
                    let row = rows.get(selected_ix).map(|item| &item.row);
                    run(active_section, row, window, cx);
                },
                cx,
            ));
        }
        if let Some((label, run)) = &self.screen.primary {
            let run = run.clone();
            let chord = if mac { "⌘↵" } else { "Ctrl+Enter" };
            chips.push(footer_chip(
                SharedString::from(format!("{id}.key.primary")),
                chord.into(),
                label,
                false,
                move |window, cx| run(window, cx),
                cx,
            ));
        }

        let footer = div()
            .id(SharedString::from(format!("{id}.footer")))
            .test_support()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .px(space::XL)
            .py(space::SM)
            .border_t_1()
            .border_color(t.line)
            .children(chips);

        div()
            .id(id)
            .test_support()
            .role(Role::Dialog)
            .aria_label(self.screen.title.clone())
            .key_context(self.context_str())
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_by(1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_by(-1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &Enter, window, cx| {
                this.run_open(this.selected, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, pick: &Pick, window, cx| {
                this.run_open(pick.0, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &QuickLook, window, cx| {
                this.run_peek(window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &Drill, window, cx| {
                this.run_drill(window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &DrillKey, window, cx| {
                if !this.run_screen_key("l", window, cx) && !this.run_drill(window, cx) {
                    this.start_filter(Some("l".into()), window, cx);
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|_, _: &Back, window, cx| {
                overlay::back(window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &NextSection, _, cx| {
                this.step_section(1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &PrevSection, _, cx| {
                this.step_section(-1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &StartFilter, window, cx| {
                this.start_filter(None, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &OpenTab, window, cx| {
                if let Some((_, run)) = &this.screen.open_tab {
                    let run = run.clone();
                    let rows = this.current_rows(cx);
                    let row = rows
                        .get(this.selected.min(rows.len().saturating_sub(1)))
                        .map(|item| &item.row);
                    run(this.section, row, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &Primary, window, cx| {
                if let Some((_, run)) = &this.screen.primary {
                    let run = run.clone();
                    run(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &RowMenu, window, cx| {
                this.run_row_menu(window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveDown, window, cx| {
                if this.filter_focused(window, cx) {
                    this.move_by(1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputMoveUp, window, cx| {
                if this.filter_focused(window, cx) {
                    this.move_by(-1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputEnter, window, cx| {
                if this.filter_focused(window, cx) {
                    this.run_open(this.selected, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputMoveRight, window, cx| {
                if this.filter_focused(window, cx) {
                    let f = this.filter.read(cx);
                    if f.cursor() >= f.value().len() {
                        this.run_drill(window, cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .capture_action(cx.listener(|this, _: &InputMoveLeft, window, cx| {
                if this.filter_focused(window, cx) && this.filter.read(cx).cursor() == 0 {
                    overlay::back(window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "backspace"
                    && !e.keystroke.modifiers.modified()
                    && this.filter_focused(window, cx)
                    && this.filter.read(cx).value().is_empty()
                {
                    if this.list_mode() {
                        window.focus(&this.list_focus, cx);
                    } else {
                        overlay::back(window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let in_input = window.context_stack().iter().any(|c| c.contains("Input"));
                if in_input
                    || overlay::of(window, cx)
                        .is_some_and(|o| o.read(cx).matches_trigger(&e.keystroke, cx))
                {
                    return;
                }
                if !e.keystroke.modifiers.modified()
                    && this.run_screen_key(&e.keystroke.key, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if let Some(ch) = printable_char(&e.keystroke) {
                    this.start_filter(Some(ch), window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .child(body)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext, Entity, FocusHandle, TestAppContext, VisualTestContext, WindowBounds,
        WindowOptions, px, size as win_size,
    };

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
    fn bare_trigger_key_types_in_filter_and_section_click_restores_list_focus(
        cx: &mut TestAppContext,
    ) {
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
}
