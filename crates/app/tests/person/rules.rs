//! What holds on every screen, at every size, over data like a person's.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write;

use detached_app::pages;
use gpui_kit::base::TestSupportExt;
use gpui_kit::base::test_support::TextSnapshot;
use gpui_kit::test::ElementSnapshot;
use gpui_kit::{
    AppContext, Bounds, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, Role, StatefulInteractiveElement, Styled, TestAppContext, Window, div, point, px,
};

use kit::patterns::{ACTS, YIELDS};

use crate::hand::{Look, Person, pressable};

/// The ids of what is at `path`, without what changes from one run to another.
fn name(path: &[ElementId]) -> String {
    let short = |id: &ElementId| {
        let id = id.to_string();
        let id = id.rsplit("::").next().unwrap_or_default();
        let id = id.split(':').next().unwrap_or_default();
        let of = |c: char| c.is_ascii_hexdigit() || c == '-';
        let id = match id.rsplit_once('.') {
            Some((id, one)) if one.len() > 12 && one.chars().all(of) => id,
            _ => id,
        };
        id.replace(|c: char| c.is_ascii_digit(), "")
    };
    let named = path.iter().filter(|id| !matches!(id, ElementId::View(_)));
    let named: Vec<_> = named.map(short).collect();
    let tail = &named[named.len().saturating_sub(2)..];
    tail.join(" › ")
}

/// The menu or the sheet over the page that `path` is in.
fn layer<'a>(look: &'a Look, path: &[ElementId]) -> &'a [ElementId] {
    let floats = |e: &&ElementSnapshot| {
        matches!(e.role(), Some(Role::Menu | Role::Dialog)) && path.starts_with(e.path())
    };
    let over = look.things.iter().filter(floats).map(|e| e.path());
    over.max_by_key(|path| path.len()).unwrap_or_default()
}

/// The parts of the screen that `path` is in; what floats is not held by what it came from.
fn around<'a>(look: &'a Look, path: &'a [ElementId]) -> impl Iterator<Item = &'a ElementSnapshot> {
    let from = layer(look, path).len();
    let holds = move |e: &&ElementSnapshot| {
        (from..path.len()).contains(&e.path().len()) && path.starts_with(e.path())
    };
    let parts = look.things.iter().filter(holds);
    parts.filter(|e| e.bounds().size.width > px(0.))
}

/// What of `at` is in sight: a list hides what is scrolled out of it.
fn shown(look: &Look, path: &[ElementId], at: Bounds<Pixels>) -> Bounds<Pixels> {
    around(look, path).fold(at, |at, part| at.intersect(&part.bounds()))
}

fn controls(look: &Look) -> Vec<&ElementSnapshot> {
    let seen = |e: &&ElementSnapshot| e.visible() && pressable(e);
    look.things.iter().filter(seen).collect()
}

fn over(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    let both = a.intersect(&b).size;
    both.width > px(3.) && both.height > px(3.)
}

/// A control that sticks out sideways is cut, or lies on its neighbor. In a cell its words stand
/// under the name of the column, its edge beside them.
fn out_of_its_place(look: &Look) -> Vec<String> {
    let out = |e: &ElementSnapshot| {
        let at = e.bounds();
        let past = |part: &ElementSnapshot| {
            let whole = part.bounds();
            at.left() < whole.left() - px(1.) || at.right() > whole.right() + px(1.)
        };
        let cell = |part: &ElementSnapshot| part.role() == Some(Role::Cell);
        let part = around(look, e.path()).find(|part| !cell(part) && past(part));
        let part = part.map(|part| name(part.path()));
        let window = (at.left() < px(-1.) || at.right() > look.window.right() + px(1.))
            .then(|| "the window".into());
        let part = part.or(window)?;
        Some(format!("{} sticks out of {part}", name(e.path())))
    };
    controls(look).into_iter().filter_map(out).collect()
}

/// Words that go past their part are cut without a sign that there is more.
fn cut_off(look: &Look) -> Vec<String> {
    let cut = |t: &TextSnapshot| {
        let past = |part: &ElementSnapshot| t.bounds().right() > part.bounds().right() + px(1.);
        let part = around(look, t.path()).find(|part| past(part))?;
        Some(format!("{:?} is cut by {}", t.text(), name(part.path())))
    };
    let shown = look.texts.iter().filter(|t| t.visible());
    shown.filter_map(cut).collect()
}

fn on_each_other(look: &Look) -> Vec<String> {
    let mut found = vec![];
    let controls = controls(look).into_iter();
    let controls: Vec<_> = controls
        .map(|e| (e.path(), shown(look, e.path(), e.bounds())))
        .collect();
    for (i, (a, at)) in controls.iter().enumerate() {
        for (b, other) in &controls[i + 1..] {
            if layer(look, a) == layer(look, b)
                && !a.starts_with(b)
                && !b.starts_with(a)
                && over(*at, *other)
            {
                found.push(format!("{} lies on {}", name(a), name(b)));
            }
        }
    }
    let said = |t: &&TextSnapshot| t.visible() && !t.text().trim().is_empty();
    let texts: Vec<_> = look.texts.iter().filter(said).collect();
    let within = |t: &TextSnapshot, part: &'static str| {
        t.path().iter().any(|id| *id == ElementId::from(part))
    };
    let turns = |a: &TextSnapshot, b: &TextSnapshot| within(a, ACTS) && within(b, YIELDS);
    let at = |t: &TextSnapshot| shown(look, t.path(), t.bounds());
    for (i, a) in texts.iter().enumerate() {
        for b in &texts[i + 1..] {
            if a.text() != b.text()
                && !turns(a, b)
                && !turns(b, a)
                && over(at(a), at(b))
                && layer(look, a.path()) == layer(look, b.path())
            {
                found.push(format!("{:?} is written over {:?}", a.text(), b.text()));
            }
        }
    }
    found
}

fn nameless(look: &Look) -> Vec<String> {
    let bare = |e: &&ElementSnapshot| {
        let words = look.texts.iter().any(|t| t.path().starts_with(e.path()));
        e.label().is_none() && e.description().is_none() && !words
    };
    let bare = controls(look).into_iter().filter(bare);
    bare.map(|e| format!("{} has no name", name(e.path())))
        .collect()
}

/// A grey control that does not say why.
fn grey(look: &Look) -> Vec<String> {
    let grey = |e: &&ElementSnapshot| e.disabled() == Some(true) && e.description().is_none();
    let grey = controls(look).into_iter().filter(grey);
    grey.map(|e| {
        format!(
            "{} {:?} does not say why it is grey",
            name(e.path()),
            e.label()
        )
    })
    .collect()
}

/// Rows of one list that a person cannot tell from each other.
fn the_same(look: &Look) -> Vec<String> {
    let row = |e: &&ElementSnapshot| {
        let role = e.role();
        matches!(
            role,
            Some(Role::ListItem | Role::MenuItem | Role::ListBoxOption | Role::Row)
        )
    };
    let mut seen = BTreeSet::new();
    let mut found = vec![];
    for e in controls(look).into_iter().filter(row) {
        let words = [look.words(e), e.description().unwrap_or_default().into()].join(" ");
        let list = &e.path()[..e.path().len() - 1];
        if !words.trim().is_empty() && !seen.insert((format!("{list:?}"), words.clone())) {
            found.push(format!("two rows of {} read {words:?}", name(list)));
        }
    }
    found
}

fn faults(look: &Look) -> Vec<String> {
    [
        out_of_its_place(look),
        cut_off(look),
        on_each_other(look),
        nameless(look),
        grey(look),
        the_same(look),
    ]
    .concat()
}

/// The faults found, and on which screens.
#[derive(Default)]
struct Walk {
    found: BTreeMap<String, Vec<String>>,
    screens: usize,
    controls: usize,
    at: Vec<String>,
}

impl Walk {
    fn looks(&mut self, me: &mut Person, at: &str) {
        let look = me.stands_still();
        self.screens += 1;
        self.at.push(at.into());
        self.controls += controls(&look).len();
        for fault in faults(&look) {
            let at_all = self.found.entry(fault).or_default();
            if at_all.last().is_none_or(|last| last != at) {
                at_all.push(at.into());
            }
        }
    }

    #[track_caller]
    fn ends(self, screens: usize, controls: usize) {
        if std::env::var("SEEN").is_ok() {
            eprintln!("{} screens\n{}", self.screens, self.at.join("\n"));
        }
        let mut all = String::new();
        for (fault, at) in &self.found {
            _ = writeln!(all, "{fault}: {}", at.join(", "));
        }
        assert!(self.found.is_empty(), "{} faults\n{all}", self.found.len());
        let seen = (self.screens, self.controls);
        assert!(seen.0 >= screens && seen.1 >= controls, "saw only {seen:?}");
    }
}

const WIDE: (f32, f32) = (1440., 900.);
const SMALL: (f32, f32) = (720., 480.);

const PAGES: [&str; 11] = [
    pages::TODAY,
    pages::REPOSITORIES,
    pages::MACHINES,
    pages::HISTORY,
    pages::USAGE,
    pages::ISSUES,
    pages::MERGE_REQUESTS,
    pages::PIPELINES,
    pages::DOCS,
    pages::PROCESSES,
    pages::PORTS,
];
const TABS: [&str; 5] = [
    "General",
    "Agents",
    "Connections",
    "Repositories",
    "Plugins",
];
const MISSIONS: [&str; 2] = ["Retry payments that failed", "Документация для"];

fn enlarges(me: &mut Person) {
    let was = me.line("menu.edge").at.left();
    (0..4).for_each(|_| me.key("secondary-="));
    me.comes_to("the text did not grow", |look| {
        let mut lines = look.lines().into_iter();
        lines.any(|(name, line)| name == "menu.edge" && line.at.left() != was)
    });
}

#[test]
fn every_screen_keeps_everything_in_its_place() {
    let (mut me, _forge) = Person::with_much();
    let me = &mut me;
    let mut walk = Walk::default();
    let listed = |cx: &mut gpui_kit::App| pages::listed(cx).into_iter().map(|p| p.id);
    let all: Vec<_> = me.cx.update(|_, cx| listed(cx).collect());
    assert_eq!(all, PAGES);
    for (size, large) in [(WIDE, false), (SMALL, false), (WIDE, true)] {
        me.sizes(size.0, size.1);
        if large {
            enlarges(me);
        }
        let size = if large {
            "large text".into()
        } else {
            format!("{size:?}")
        };
        for page in PAGES {
            me.cx.update(|w, cx| pages::open(page, w, cx));
            walk.looks(me, &format!("{page} {size}"));
        }
        me.key("secondary-,");
        for tab in TABS {
            me.press_tab(tab);
            walk.looks(me, &format!("Settings, {tab} {size}"));
        }
        me.key("escape");
    }
    me.key("secondary-0");
    for mission in MISSIONS {
        me.sizes(WIDE.0, WIDE.1);
        me.press(mission);
        walk.looks(me, mission);
        for (of, to) in [("frame", 1240.), ("frame", 420.), ("menu.edge", 120.)] {
            let from = me.line(of).at.center();
            me.drags(from, point(px(to), from.y));
            walk.looks(me, &format!("{mission}, {of} at {to}"));
        }
        let from = me.line("menu.edge").at.center();
        me.drags(from, point(px(250.), from.y));
        me.sizes(SMALL.0, SMALL.1);
        walk.looks(me, &format!("{mission} {SMALL:?}"));
    }
    walk.ends(40, 1000);
}

/// Buttons that open a form or a list and say it without `…`.
const OPENS: [&str; 7] = [
    "Add a task",
    "Add account",
    "Context",
    "Details",
    "Edit",
    "Skills",
    "Start a Council",
];
const SETTINGS_PAGE: &str = "settings.nav.";

/// What opens something and does nothing else: menus, folds, tabs, and names that end in `…`.
#[derive(Clone)]
struct Step {
    path: Vec<ElementId>,
    menu: bool,
    tab: bool,
    name: String,
}

fn steps(look: &Look) -> Vec<Step> {
    let open = |e: &&ElementSnapshot| !layer(look, e.path()).is_empty();
    let over = controls(look).iter().any(open);
    let mut all = vec![];
    for e in controls(look) {
        // What lies under a menu or a sheet cannot be reached.
        if e.disabled() == Some(true) || over && !open(&e) {
            continue;
        }
        let mut add = |menu: bool, name: String| {
            let (path, tab) = (e.path().to_vec(), e.role() == Some(Role::Tab) && !menu);
            all.push(Step {
                path,
                menu,
                tab,
                name,
            })
        };
        let label = e.label().unwrap_or_default();
        let id = match e.role() {
            Some(Role::MenuItem) => label.into(),
            _ => name(e.path()),
        };
        let row = matches!(e.role(), Some(Role::ListItem | Role::Tab | Role::Row));
        if row && !over {
            add(true, format!("the menu of {id}"));
        }
        let other = e.selected() == Some(false)
            && (e.role() == Some(Role::Tab) || id.contains(SETTINGS_PAGE));
        let opens = label.ends_with('…') || OPENS.contains(&label);
        if opens || e.expanded() == Some(false) || other {
            add(false, id);
        }
    }
    all
}

/// Whether both lead to one thing; what is opened again is a new view.
fn same(a: &[ElementId], b: &[ElementId]) -> bool {
    let view = |id: &ElementId| matches!(id, ElementId::View(_));
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a == b || view(a) && view(b))
}

/// Goes the whole way again, as a look at one thing may close another.
fn goes(me: &mut Person, start: &dyn Fn(&mut Person), way: &[Step]) -> Option<Look> {
    (0..3).for_each(|_| me.key("escape"));
    start(me);
    for step in way {
        let place = |look: Look| {
            let e = look.things.iter().find(|e| same(e.path(), &step.path))?;
            let at = shown(&look, e.path(), e.bounds());
            // What is scrolled out of sight cannot be pressed.
            over(at, e.bounds()).then(|| at.center())
        };
        let to = place(me.stands_still_for(50)).or_else(|| place(me.stands_still()))?;
        me.clicks(to, step.menu);
    }
    Some(me.stands_still())
}

/// Opens all that can be opened from each of `from`, three deep, each thing once.
fn crawls(from: &[&str], start: &dyn Fn(&mut Person, &str), large: bool, screens: usize) {
    let (mut me, _forge) = Person::with_much();
    if large {
        enlarges(&mut me);
    }
    let (mut seen, mut walk) = (BTreeSet::new(), Walk::default());
    for at in from {
        // A page comes back at the tab it was left at, so what is behind the tabs goes last.
        let (mut ways, mut tabs) = (VecDeque::from([Vec::<Step>::new()]), VecDeque::new());
        while let Some(way) = ways.pop_front().or_else(|| tabs.pop_front()) {
            let Some(look) = goes(&mut me, &|me| start(me, at), &way) else {
                if std::env::var("SEEN").is_ok() {
                    let way: Vec<_> = way.iter().map(|step| &step.name).collect();
                    eprintln!("LOST {at} {way:?}");
                }
                continue;
            };
            let names = way.iter().map(|step| step.name.as_str());
            let names = std::iter::once(*at).chain(names).collect::<Vec<_>>();
            walk.looks(&mut me, &names.join(" → "));
            if way.is_empty() && std::env::var("SEEN").is_ok() {
                eprintln!("SCREEN {at}{}", look.describe());
            }
            if way.len() == 3 {
                continue;
            }
            for step in steps(&look) {
                if seen.insert(step.name.clone()) {
                    let way: Vec<_> = way.iter().cloned().chain([step]).collect();
                    let tab = way.iter().any(|step| step.tab);
                    if tab { &mut tabs } else { &mut ways }.push_back(way);
                }
            }
        }
    }
    walk.ends(screens, screens * 10);
}

fn crawls_pages(from: &[&'static str], screens: usize) {
    let open = |me: &mut Person, page: &str| {
        me.sizes(SMALL.0, SMALL.1);
        me.cx.update(|w, cx| pages::open(page, w, cx));
    };
    crawls(from, &open, false, screens);
}

#[test]
fn whatever_opens_on_the_first_pages_keeps_everything_in_its_place() {
    crawls_pages(&PAGES[..4], 50);
}

#[test]
fn whatever_opens_on_the_pages_of_a_forge_keeps_everything_in_its_place() {
    crawls_pages(&PAGES[4..8], 12);
}

#[test]
fn whatever_opens_on_the_other_pages_keeps_everything_in_its_place() {
    crawls_pages(&PAGES[8..], 6);
}

#[test]
fn whatever_opens_in_settings_keeps_everything_in_its_place() {
    let open = |me: &mut Person, tab: &str| {
        me.sizes(1000., 2400.);
        me.key("secondary-,");
        me.press_tab(tab);
    };
    crawls(&TABS, &open, false, 35);
}

#[test]
fn whatever_opens_in_a_mission_keeps_everything_in_its_place() {
    let open = |me: &mut Person, mission: &str| {
        // large text grows the panel's thresholds and needs a wider window
        me.sizes(WIDE.0 * 1.4, WIDE.1);
        // Home has cards of the missions too.
        me.cx.update(|w, cx| pages::open(pages::PORTS, w, cx));
        me.press(mission);
        me.press_tab("Mission");
    };
    crawls(&MISSIONS, &open, true, 40);
}

/// One fault for each rule.
struct Faulty;

impl Render for Faulty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let control = |id: &'static str, x: f32| {
            let at = div().id(id).test_support().role(Role::Button).absolute();
            at.left(px(x)).w(px(40.)).h(px(20.))
        };
        let words = |text: &'static str| {
            div()
                .absolute()
                .top(px(60.))
                .left(px(190.))
                .w(px(40.))
                .child(kit::basis::body(text))
        };
        div()
            .id("whole")
            .test_support()
            .relative()
            .w(px(200.))
            .h(px(100.))
            .child(control("bare", 0.))
            .child(control("first", 80.).aria_label("First"))
            .child(control("second", 100.).aria_label("Second"))
            .child(control("far", 180.).aria_label("Far"))
            .child(words("One"))
            .child(words("Two"))
    }
}

#[test]
fn each_rule_finds_its_fault() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| Faulty);
        gpui_kit::base::Root::new(view, window, cx)
    });
    assert_eq!(
        faults(&Look::of(cx)),
        [
            "whole › far sticks out of root › whole",
            "\"One\" is cut by root › whole",
            "\"Two\" is cut by root › whole",
            "whole › first lies on whole › second",
            "\"One\" is written over \"Two\"",
            "whole › bare has no name",
        ]
    );
}
