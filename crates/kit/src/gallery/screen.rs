//! A mission as a whole, so the components are seen together.

use gpui_kit::{AnyElement, App, AppContext, IntoElement, ParentElement, Styled, Window, div};

use super::composer::write;
use crate::Tone;
use crate::basis::{
    Icon, On, body, code, column, divider, heading, lifted, row, scroll, small, sunk, surface, tiny,
};
use crate::controls::{button, dot, icon_button, tag};
use crate::diff::{File, Mode, State, diff};
use crate::frame::{Rail, frame, rail, split};
use crate::highlight::Language;
use crate::markdown::{Markdown, Options};
use crate::patterns::{ListRow, ask, list_row, meter, section, tab, tabs};
use crate::theme::colors;
use crate::tokens::{height, radius, space, width};

const FOUND: &str = "\
Every keystroke rebuilt the whole index. I now keep **one index per repo** and rebuild it only when \
files change.

```rust
pub fn query(&self, text: &str) -> Vec<Hit> {
    self.index.read().search(text)
}
```
";

const LEFT: &str = "\
The tests pass in both repos. One thing is left: a benchmark, so the merge request can show the \
difference.";

const REPLY: &str = "Have [astra|Astra] review it and run the benchmark on the [home|home server]";

const PATCH: &str = "\
@@ -41,6 +41,5 @@
 impl Search {
-    pub fn query(&self, text: &str) -> Vec<Hit> {
-        let index = Index::build(&self.files);
-        index.search(text)
+    pub fn query(&self, text: &str) -> Vec<Hit> {
+        self.index.read().search(text)
     }
 }
@@ -88,2 +87,6 @@
 impl Watch {
+    /// Only the files that changed are read again.
+    pub fn changed(&self, paths: &[PathBuf]) {
+        self.index.write().update(paths);
+    }
     pub fn stop(self) {}
";

fn job(
    id: &'static str,
    tone: Tone,
    name: &'static str,
    now: &'static str,
    ago: &'static str,
) -> ListRow {
    list_row(id, name)
        .on(On::Ground)
        .under(now)
        .leading(dot(tone, now))
        .trailing(tiny(ago).dim())
        .on_click(|_, _, _| {})
}

fn place(id: &'static str, icon: Icon, name: &'static str) -> ListRow {
    list_row(id, name)
        .on(On::Ground)
        .leading(icon)
        .on_click(|_, _, _| {})
}

fn menu() -> Rail {
    let top = row()
        .pl(space::SM)
        .child(div().flex_1().child(heading("Detached")))
        .child(icon_button("s.find", Icon::Search, "Search"))
        .child(button("s.new", "New").icon(Icon::Plus));
    let places = column()
        .gap_0()
        .child(place("s.today", Icon::Today, "Today").trailing(tag("3").tone(Tone::Waits)))
        .child(place("s.repos", Icon::Branch, "Repositories"))
        .child(place("s.history", Icon::History, "History"));
    let foot = column()
        .gap(space::SM)
        .px(space::SM)
        .child(meter("s.week", "74% of a week", 0.74))
        .child(
            row()
                .child(Icon::Machine)
                .child(div().flex_1().child(small("MacBook, Default")))
                .child(icon_button("s.settings", Icon::Gear, "Settings")),
        );
    rail()
        .top(top)
        .top(places)
        .child(
            section("s.needs", "Needs you").rows([
                job(
                    "s.a",
                    Tone::Waits,
                    "Speed up search",
                    "Asks to run a benchmark",
                    "2m",
                )
                .picked(true),
                job(
                    "s.b",
                    Tone::Waits,
                    "Sign in with passkeys",
                    "Asks about old passwords",
                    "9m",
                )
                .unread(true),
            ]),
        )
        .child(section("s.ready", "Ready to ship").rows([job(
            "s.c",
            Tone::Good,
            "Fix invoice rounding",
            "Checks passed",
            "14m",
        )]))
        .child(section("s.works", "Working").rows([
            job(
                "s.d",
                Tone::Bad,
                "Import from CSV",
                "A check failed, fixing it",
                "21m",
            ),
            job(
                "s.e",
                Tone::Runs,
                "Dark mode for emails",
                "Testing in 6 mail clients",
                "6m",
            ),
            job(
                "s.f",
                Tone::Runs,
                "Update dependencies",
                "On the home server",
                "3m",
            ),
        ]))
        .child(section("s.quiet", "Quiet").rows([
            job(
                "s.g",
                Tone::Dim,
                "Quiet push notifications",
                "Merged yesterday",
                "1d",
            ),
            job("s.h", Tone::Dim, "Shorter server logs", "Paused", "3d"),
        ]))
        .foot(foot)
}

fn answer(id: &'static str, text: &'static str, window: &mut Window, cx: &mut App) -> AnyElement {
    let view = window.use_keyed_state(id, cx, |_, cx| {
        cx.new(|cx| Markdown::new(text, Options::default(), cx))
    });
    view.read(cx).clone().into_any_element()
}

fn did(words: &'static str) -> impl IntoElement {
    row()
        .gap(space::XS)
        .child(small(words).dim())
        .child(small("\u{203a}").dim())
}

fn chat(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let c = colors(cx);
    let head = row()
        .h(height::bar() + space::SM)
        .px(space::LG)
        .child(heading("Speed up search"))
        .child(tag("web-client"))
        .child(tag("billing-api"))
        .child(div().flex_1())
        .child(icon_button("s.more", Icon::More, "More"))
        .child(icon_button("s.panel", Icon::PanelRight, "Hide the panel").picked(true));
    let asked = row().justify_end().child(
        lifted(div(), c.raised, 2., c)
            .max_w(width::chat() * 0.6)
            .px(space::LG - space::XS)
            .py(space::WORDS)
            .rounded(radius::XL)
            .child(
                body("Search is slow on big workspaces. Find out why and fix it in both repos.")
                    .wraps(),
            ),
    );
    let waits = ask("s.ask", "Run the benchmark?")
        .why("It takes about a minute and changes nothing.")
        .exactly("cargo bench --bench index")
        .answer(button("s.yes", "Allow once").main())
        .answer(button("s.no", "Not now"))
        .answer(button("s.always", "Always allow").quiet());
    let talk = column()
        .p(space::LG)
        .gap(space::LG)
        .child(asked)
        .child(did("Read 12 files and ran 2 commands in 1 min 40 s"))
        .child(answer("s.found", FOUND, window, cx))
        .child(did("Changed 4 files in 2 repos"))
        .child(answer("s.left", LEFT, window, cx))
        .child(waits);
    let message = write("s.message", REPLY, false, window, cx);
    surface(cx)
        .size_full()
        .gap_0()
        .child(head)
        .child(divider(cx))
        .child(div().flex_1().min_h_0().child(scroll("s.talk", talk)))
        .child(div().px(space::LG).pb(space::LG).child(message))
}

fn file(id: &'static str, path: &'static str, added: usize, removed: usize) -> ListRow {
    let count = row()
        .gap(space::SM)
        .child(code(format!("+{added}")).tone(Tone::Good))
        .child(code(format!("\u{2212}{removed}")).tone(Tone::Bad));
    list_row(id, path)
        .leading(Icon::File)
        .trailing(count)
        .on_click(|_, _, _| {})
}

fn changes(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let c = colors(cx);
    let state = window.use_keyed_state("s.diff", cx, |_, cx| {
        let rust = Language::of_path("index.rs");
        let mut state = State::new(Mode::Unified, cx);
        state.set_file(File::parse(PATCH, rust).expect("the patch is whole"), cx);
        state
    });
    let views = ["Changes", "Checks", "Terminal", "Team", "Processes"];
    let head = row()
        .h(height::bar() + space::SM)
        .px(space::SM)
        .child(tabs("s.tools", views.map(|v| tab(v, v))).picked(0));
    let files = column()
        .gap(space::SM)
        .px(space::SM)
        .child(section("s.web", "web-client").rows([
            file("s.f1", "src/search/index.rs", 18, 9).picked(true),
            file("s.f2", "src/search/watch.rs", 24, 0),
            file("s.f3", "tests/search.rs", 31, 0),
        ]))
        .child(section("s.api", "billing-api").rows([file("s.f4", "src/query.rs", 7, 12)]));
    let open = sunk(column(), c)
        .flex_1()
        .min_h_0()
        .gap_0()
        .mx(space::MD)
        .rounded(radius::MD)
        .overflow_hidden()
        .child(
            row()
                .h(height::bar())
                .pl(space::MD)
                .pr(space::XS)
                .child(div().flex_1().child(code("src/search/index.rs")))
                .child(button("s.edit", "Edit").quiet())
                .child(button("s.viewed", "Mark viewed").quiet()),
        )
        .child(divider(cx))
        .child(div().flex_1().min_h_0().child(diff("index.rs", &state)));
    let foot = row()
        .p(space::MD)
        .child(
            column()
                .flex_1()
                .gap_0()
                .child(small("4 files changed").strong())
                .child(tiny("+80 \u{2212}21 in 2 repositories").dim()),
        )
        .child(button("s.open", "Open 2 merge requests").icon(Icon::Branch));
    surface(cx)
        .size_full()
        .gap(space::SM)
        .child(head)
        .child(files)
        .child(open)
        .child(foot)
}

pub(super) fn mission(bar: AnyElement, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let (chat, tools) = (chat(window, cx), changes(window, cx));
    let page = split("s.split", width::chat() * 0.75, chat, tools, |_, _, _| {});
    let c = colors(cx);
    column()
        .size_full()
        .gap_0()
        .bg(c.ground)
        .text_color(c.ink)
        .font_family(crate::theme(cx).font.clone())
        .child(bar)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .child(frame(page).rail(menu(), |_, _| {})),
        )
}
