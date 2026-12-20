//! Popup screen shell: list + detail, sections with counts, filter and pinned footer chips,
//! sharing one fixed key contract across screens and pickers.

mod render;
mod view;

#[cfg(test)]
mod tests;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Global, IntoElement, KeyBinding,
    SharedString, Subscription, Window,
};

use super::Signal;
use super::menu::Menu;
use super::overlay::{self, Kind, Layer};
use view::ScreenView;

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
