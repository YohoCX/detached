//! A mission as a whole, so the components are seen together.

use gpui_kit::{
    AnyElement, App, AppContext, Corners, IntoElement, ParentElement, Pixels, Styled, Window, div,
    px,
};

use super::Gallery;
use super::composer::write;
use crate::Tone;
use crate::basis::{Icon, On, body, column, divider, row, scroll, small, tiny};
use crate::code::{card, lines};
use crate::controls::{
    Popover, State, button, counts, dot, icon_button, item, mark, menu, popover, split_button,
};
use crate::frame::{Frame, Ground, Over, Rail, Zones, frame, ground, mist, rail, window_buttons};
use crate::highlight::Language;
use crate::markdown::{Markdown, Options};
use crate::patterns::{
    Background, ListRow, Section, agent, ask, ground_picker, ground_tiles, list_row, section, tab,
    tabs, work,
};
use crate::theme::{colors, colors_of};
use crate::tokens::{ICON_SMALL, height, radius, space, width, window as frame_width};

const FOUND: &str = "\
The index was built again on every key. Now each repository has **its own index**, which changes only \
with the files. In a project of 40,000 files an answer takes 46 ms and not 812.

- The search field no longer keeps its own list of files.
- Deleted files leave the results at once.
";

const CODE: &str = "\
pub fn query(&self, text: &str) -> Vec<Hit> {
    self.index.read().search(text)
}
";

fn job(id: &'static str, state: State, name: &'static str, ago: &'static str) -> ListRow {
    list_row(id, name)
        .on(On::Ground)
        .leading(mark(state))
        .aside(ago)
        .unread(matches!(state, State::Waiting | State::Ready))
        .on_click(|_, _, _| {})
}

fn place(id: &'static str, icon: Icon, name: &'static str) -> ListRow {
    list_row(id, name)
        .on(On::Ground)
        .leading(icon)
        .on_click(|_, _, _| {})
}

fn menu_rail(chooser: Popover, cx: &App) -> Rail {
    let c = colors(cx);
    let logo = row()
        .flex_none()
        .justify_center()
        .size(space::LG + space::XS)
        .rounded(space::ICON)
        .bg(c.pri)
        .text_color(c.onpri)
        .child(tiny("D").strong());
    let top = row()
        .h(height::code_head())
        .mb(space::ICON)
        .pl(space::SM)
        .gap(space::XS)
        .child(logo)
        .child(agent("s.space", "Detached", ""))
        .child(div().flex_1())
        .child(icon_button("s.find", Icon::Search, "Search"))
        .child(icon_button("s.new", Icon::Edit, "New mission").plain());
    let places = column()
        .gap_0()
        .child(place("s.today", Icon::Today, "Today").aside("3"))
        .child(place("s.repos", Icon::Repo, "Repositories"))
        .child(place("s.history", Icon::History, "History"));
    let foot = row()
        .gap(space::XS)
        .child(
            div()
                .flex_1()
                .child(place("s.mac", Icon::Machine, "MacBook")),
        )
        .child(chooser)
        .child(icon_button("s.settings", Icon::Gear, "Settings"));
    rail()
        .corner(icon_button("s.menu", Icon::PanelLeft, "Hide the menu"))
        .top(top)
        .top(places)
        .child(section("s.needs", "Needs you").rows([
            job("s.a", State::Waiting, "Speed up search", "2m").picked(true),
            job("s.b", State::Waiting, "Sign in with passkeys", "9m"),
        ]))
        .child(section("s.works", "Working").rows([
            job("s.c", State::Running, "Import from CSV", "21m"),
            job("s.d", State::Running, "Dark mode for emails", "6m"),
            job("s.e", State::Running, "Rate limits for the API", "3m"),
        ]))
        .child(section("s.ready", "Ready").rows([job(
            "s.f",
            State::Ready,
            "Fix invoice rounding",
            "14m",
        )]))
        .child(section("s.quiet", "Quiet").rows([
            job("s.g", State::Quiet, "Shorter server logs", "3d"),
            job("s.h", State::Quiet, "Upgrade to Postgres 18", "5d"),
        ]))
        .foot(foot)
}

fn answer(id: &'static str, text: &'static str, window: &mut Window, cx: &mut App) -> AnyElement {
    let view = window.use_keyed_state(id, cx, |_, cx| {
        cx.new(|cx| Markdown::new(text, Options::default(), cx))
    });
    view.read(cx).clone().into_any_element()
}

/// A message of mine.
fn said(words: &'static str, cx: &App) -> impl IntoElement + use<> {
    let bubble = div()
        .min_w_0()
        .max_w(width::bubble())
        .px(space::CARD)
        .py(space::ROW)
        .rounded(radius::CARD)
        .bg(colors(cx).bub)
        .child(body(words).wraps());
    row().justify_end().child(bubble)
}

fn chat(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let head = row()
        .flex_none()
        .h(height::head())
        .pl(space::LG + space::XS)
        .pr(space::MD)
        .child(div().flex_none().child(small("Speed up search").strong()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(small("billing-api, web-client").faint()),
        )
        .child(icon_button("s.more", Icon::More, "More"))
        .child(button("s.terminal", "Terminal").icon(Icon::Terminal))
        .child(icon_button("s.panel", Icon::PanelRight, "Hide the panel").plain());
    let waits = ask("s.ask", "Run the benchmark on home server?")
        .why("About a minute, changes nothing.")
        .exactly("cargo bench --bench index")
        .answer(button("s.yes", "Allow once").main())
        .answer(button("s.always", "Always allow"))
        .answer(button("s.no", "Not now").quiet());
    let changed = card("s.code", "query.rs").counts(3, 9).copy(CODE);
    let talk = column()
        .w(width::chat())
        .max_w_full()
        .pt(space::CARD)
        .pb(space::LG)
        .gap(space::LG)
        .child(said(
            "Search is slow in big projects. Find out why and repair it in both repositories.",
            cx,
        ))
        .child(work("s.work", "Worked for 2m 14s", "12 files, 3 commands"))
        .child(answer("s.found", FOUND, window, cx))
        .child(changed.child(lines("s.lines", Language::of_path("query.rs"), CODE)))
        .child(said("Check it on the home server too.", cx))
        .child(waits);
    let message = write(
        "s.message",
        "And ask [tests|Tests worker] to compare it with the last version",
        window,
        cx,
        |m| m,
    );
    let middle = |child: AnyElement| row().justify_center().px(space::MD).child(child);
    column()
        .size_full()
        .gap_0()
        .child(head)
        .child(
            column()
                .flex_1()
                .min_h_0()
                .child(scroll("s.talk", middle(talk.into_any_element()))),
        )
        .child(middle(message).flex_none().pb(space::LG))
}

fn file(
    id: &'static str,
    folder: &'static str,
    name: &'static str,
    added: usize,
    removed: usize,
) -> ListRow {
    list_row(id, name)
        .leading(div().size(ICON_SMALL))
        .folder(folder)
        .trailing(counts(added, removed).columns())
        .on_click(|_, _, _| {})
}

fn check(id: &'static str, name: &'static str, took: &'static str, cx: &App) -> ListRow {
    let good = div().text_color(Tone::Good.color(cx));
    list_row(id, name)
        .leading(good.child(Icon::Check.size(ICON_SMALL)))
        .aside(took)
}

fn next_step(cx: &App) -> impl IntoElement + use<> {
    let c = colors(cx);
    let merge = split_button(
        button("s.merge", "Merge").main().icon(Icon::Merge),
        "How to merge",
        |_| menu().item(item("squash", "Squash and merge")),
    );
    row()
        .flex_none()
        .h(height::head() - space::XS / 2.)
        .pl(space::MD)
        .pr(space::ROW)
        .mb(space::ROW)
        .rounded(radius::CARD)
        .bg(if c.grounded { c.hov } else { c.code })
        .child(
            div()
                .flex_none()
                .text_color(c.good)
                .child(Icon::Mr.into_element()),
        )
        .child(div().flex_none().child(small("!482").strong()))
        .child(div().flex_1().child(small("Checks passed").dim()))
        .child(merge)
}

fn repo(id: &'static str, name: &'static str, files: Vec<ListRow>) -> Section {
    section(id, name)
        .icon(Icon::Repo)
        .count(files.len())
        .rows(files)
}

fn tools(window: &Window, cx: &App) -> impl IntoElement + use<> {
    let views = [
        tab("s.t1", "Mission"),
        tab("s.t2", "Changes").count(5),
        tab("s.t3", "Files"),
    ];
    let head = row()
        .flex_none()
        .h(height::head())
        .child(div().flex_1().child(tabs("s.tools", views).picked(0)))
        .child(icon_button("s.share", Icon::Share, "Share"))
        .children(window_buttons(window, cx));
    let core = "crates/search/src/";
    let changed = column()
        .gap_0()
        .child(repo(
            "s.api",
            "billing-api",
            vec![
                file("s.f1", core, "index.rs", 128, 41),
                file("s.f2", core, "query.rs", 3, 9),
                file("s.f3", core, "watch.rs", 56, 0),
            ],
        ))
        .child(repo(
            "s.web",
            "web-client",
            vec![
                file("s.f4", "src/search/", "SearchBox.tsx", 22, 64),
                file("s.f5", "src/search/", "useSearch.ts", 18, 7),
            ],
        ));
    let service = |id: &'static str, icon: Icon, name: &'static str, port: &'static str| {
        list_row(id, name)
            .leading(icon.size(ICON_SMALL))
            .aside(port)
    };
    column()
        .size_full()
        .gap_0()
        .px(space::WORDS - space::XS / 2.)
        .child(head)
        .child(next_step(cx))
        .child(scroll(
            "s.facts",
            column()
                .gap(space::LG)
                .pb(space::MD)
                .child(changed)
                .child(section("s.checks", "Checks").rows([
                    check("s.k1", "Tests", "2m 10s", cx),
                    check("s.k2", "Lint", "18s", cx),
                    check("s.k3", "Build", "1m 04s", cx),
                ]))
                .child(
                    section("s.team", "Agents").rows([
                        list_row("s.w1", "Tests worker")
                            .leading(dot(Tone::Runs, "Works"))
                            .aside("home server"),
                        list_row("s.w2", "Docs worker")
                            .leading(dot(Tone::Dim, "Done"))
                            .aside("done"),
                    ]),
                )
                .child(section("s.services", "Services").rows([
                    service("s.p1", Icon::Database, "Postgres", "port 5432"),
                    service("s.p2", Icon::Server, "web-client dev", "port 3000"),
                ])),
        ))
}

/// `page` over the ground that is chosen.
fn on_ground(page: Frame, gallery: &Gallery, dark: bool) -> Frame {
    let behind = &gallery.ground;
    if behind.ground == Ground::None {
        return page;
    }
    let zones = Zones {
        menu: frame_width::rail(),
        text: width::chat(),
        panel: frame_width::panel(),
    };
    let all = ground(behind.ground.clone(), dark, behind.motion, zones);
    if let Some(plain) = colors_of(gallery.theme, dark).filter(|_| !behind.behind_chat) {
        return page.ground_beside(all, plain);
    }
    let (none, corner) = (px(0.), radius::PANE);
    let left = corners(corner, none, none, corner);
    let right = corners(none, corner, corner, none);
    page.ground(all, mist(Over::Chat, left), mist(Over::Panel, right))
}

fn corners(
    top_left: Pixels,
    top_right: Pixels,
    bottom_right: Pixels,
    bottom_left: Pixels,
) -> Corners<Pixels> {
    Corners {
        top_left,
        top_right,
        bottom_right,
        bottom_left,
    }
}

pub(super) fn mission(
    gallery: &Gallery,
    bar: Option<AnyElement>,
    change: impl Fn(Background, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let c = colors(cx);
    let now = gallery.ground.clone();
    let button = icon_button("s.ground", Icon::Picture, "Background");
    let chooser = popover(button, move |_, _| {
        ground_picker(ground_tiles(now.clone(), change.clone(), |_, _| {}))
    });
    let page = frame(chat(window, cx))
        .rail(menu_rail(chooser.bare(), cx), |_, _| {})
        .panel(tools(window, cx), frame_width::panel(), |_, _, _| {});
    let page = on_ground(page, gallery, c.dark());
    let bar = bar.map(|bar| column().gap_0().child(bar).child(divider(cx)));
    column()
        .size_full()
        .gap_0()
        .bg(c.bg)
        .text_color(c.t1)
        .font_family(crate::theme(cx).font.clone())
        .children(bar)
        .child(div().flex_1().min_h_0().child(page))
}
