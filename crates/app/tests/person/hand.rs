//! A person at the app: reads what is painted, finds a control by its words, presses it with the
//! mouse. The same hand works here, in another workspace and on another machine.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use detached_core::api;
use detached_core::git::testutil::Sandbox;
use detached_core::state::AppState;
use gpui_kit::base::test_support::{TextSnapshot, texts};
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    App, Bounds, ClipboardEntry, ClipboardItem, ClipboardString, ExternalPaths, Image, ImageFormat,
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Role, ScrollDelta,
    ScrollEvent, TestAppContext, VisualTestContext, Window, point, px, size,
};
use kernel::remote::Remote;
use kernel::repo::Repo;
use kernel::workspace::Workspace;

use crate::common;

/// Where the work is, seen from the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Here,
    OtherWorkspace,
    OtherMachine,
}

/// A test of its own for each place: `everywhere!(name, |place| …)`.
macro_rules! everywhere {
    ($(#[$about:meta])* $name:ident, $body:expr) => {
        $(#[$about])*
        mod $name {
            use super::*;
            use crate::hand::Place;
            #[test]
            fn here() {
                $body(Place::Here)
            }
            #[test]
            fn in_another_workspace() {
                $body(Place::OtherWorkspace)
            }
            #[test]
            fn on_another_machine() {
                $body(Place::OtherMachine)
            }
        }
    };
}
pub(crate) use everywhere;

/// `path` as this system writes it.
pub fn own(path: &str) -> String {
    path.replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// A line one can drag.
pub struct Line {
    pub at: Bounds<Pixels>,
    pub whole: Bounds<Pixels>,
}

impl Line {
    /// Whether it parts what is above it from what is below.
    pub fn flat(&self) -> bool {
        self.at.size.width > self.at.size.height
    }
}

struct Host {
    app: VisualTestContext,
    line: common::Line,
    workspace: String,
    shown: bool,
}

/// The keys that go to Home.
pub const HOME: &[&str] = &["secondary-shift-space", "o"];

/// Where git tells of each of its runs.
const TRACE: &str = "git.trace";

pub struct Person {
    pub cx: VisualTestContext,
    /// The disk the work is on.
    pub sb: Sandbox,
    /// The disk of the window, when the work is on another machine.
    pub own: Option<Sandbox>,
    host: Option<Host>,
    place: Place,
}

fn traces(sb: &Sandbox) {
    let trace = sb.path(TRACE).display().to_string();
    let mut env = sb.state.env.write().unwrap();
    env.vars.push(("GIT_TRACE".into(), trace));
}

pub fn pressable(e: &ElementSnapshot) -> bool {
    use Role::*;
    let roles = [
        Button,
        Link,
        Tab,
        MenuItem,
        MenuItemCheckBox,
        CheckBox,
        Switch,
        RadioButton,
        ComboBox,
        ListItem,
        ListBoxOption,
        TreeItem,
        Row,
    ];
    e.role().is_some_and(|role| roles.contains(&role))
}

fn field(e: &ElementSnapshot) -> bool {
    matches!(e.role(), Some(Role::TextInput | Role::MultilineTextInput))
}

/// How long a person waits; `WAIT=3` while a test is written.
fn patience() -> Duration {
    let wait = std::env::var("WAIT").ok().and_then(|s| s.parse().ok());
    detached_core::testutil::scaled(Duration::from_secs(wait.unwrap_or(30)))
}

/// What is on the screen in one moment.
#[derive(Clone)]
pub struct Look {
    pub things: Vec<ElementSnapshot>,
    pub texts: Vec<TextSnapshot>,
    pub window: Bounds<Pixels>,
}

impl Look {
    /// Whether `words` are written in a field.
    pub fn holds(&self, words: &str) -> bool {
        let holds = |e: &ElementSnapshot| e.value().is_some_and(|v| v.contains(words));
        self.things.iter().any(holds)
    }

    pub fn of(cx: &mut VisualTestContext) -> Self {
        cx.update(Self::drawn)
    }

    fn drawn(w: &mut Window, cx: &mut App) -> Self {
        w.refresh();
        w.render_frame(cx);
        Self {
            things: w.elements(),
            texts: texts(w),
            window: Bounds::new(Point::default(), w.viewport_size()),
        }
    }

    pub fn words(&self, e: &ElementSnapshot) -> String {
        let inside = self.texts.iter().filter(|t| t.path().starts_with(e.path()));
        inside.map(|t| t.text()).collect::<Vec<_>>().join(" ")
    }

    /// Everything that can be read, from the top.
    fn read(&self) -> String {
        let mut lines: Vec<_> = self.texts.iter().filter(|t| t.visible()).collect();
        lines.sort_by(|a, b| {
            let at = |t: &TextSnapshot| (t.bounds().top(), t.bounds().left());
            at(a).partial_cmp(&at(b)).unwrap()
        });
        lines
            .iter()
            .map(|t| t.text())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// How many lines on the screen say `words`.
    pub fn times(&self, words: &str) -> usize {
        self.read().lines().filter(|l| l.contains(words)).count()
    }

    /// Whether the agent's own words have `line`, not a message that waits for it.
    pub fn answers(&self, line: &str) -> bool {
        self.read().lines().any(|l| l == line)
    }

    /// The messages of the person in the chat with `line`.
    pub fn said(&self, line: &str) -> usize {
        let has = |e: &&ElementSnapshot| {
            let said = e.label().and_then(|l| l.strip_prefix("You: "));
            e.visible() && said.is_some_and(|said| said.lines().any(|l| l == line))
        };
        self.things.iter().filter(has).count()
    }

    pub fn buttons(&self, label: &str) -> usize {
        let named = |e: &&ElementSnapshot| pressable(e) && e.label() == Some(label);
        self.things.iter().filter(named).count()
    }

    /// Whether the app says `words`; what stands in a field the person typed, and a script is
    /// for the fake agent.
    pub(crate) fn says(&self, words: &str) -> bool {
        let has = |said: &str| said.split("fake:").next().unwrap().contains(words);
        let typed = |t: &TextSnapshot| {
            let mut fields = self.things.iter().filter(|e| field(e));
            fields.any(|e| t.path().starts_with(e.path()))
        };
        let label = |e: &ElementSnapshot| {
            let said = [e.label(), e.description()];
            e.visible() && !field(e) && said.into_iter().flatten().any(has)
        };
        let text = |t: &TextSnapshot| t.visible() && has(t.text()) && !typed(t);
        self.texts.iter().any(text) || self.things.iter().any(label)
    }

    /// The controls called `name`: those with just this name, else those that have it among their
    /// whole words; of one in another the inner.
    pub fn called(&self, name: &str) -> Vec<&ElementSnapshot> {
        self.called_among(name, |_| true)
    }

    pub fn has_field(&self, name: &str) -> bool {
        self.things
            .iter()
            .any(|e| field(e) && e.label() == Some(name) && e.visible())
    }

    pub fn has_keyboard(&self, name: &str) -> bool {
        let focused = |e: &ElementSnapshot| e.focused() == Some(true);
        let input = |e: &&ElementSnapshot| field(e) && e.label() == Some(name) && e.visible();
        let button = self.called(name).into_iter().any(focused);
        button || self.things.iter().filter(input).any(focused)
    }

    fn called_among(
        &self,
        name: &str,
        fits: impl Fn(&ElementSnapshot) -> bool,
    ) -> Vec<&ElementSnapshot> {
        let all = self.things.iter().filter(|e| pressable(e) && fits(e));
        let all: Vec<_> = all.collect();
        let exact = |e: &&ElementSnapshot| e.label() == Some(name) || self.words(e) == name;
        // "Installed" is not what is called "Install".
        let has = |text: &str| {
            text.match_indices(name).any(|(at, _)| {
                !text[..at].ends_with(char::is_alphanumeric)
                    && !text[at + name.len()..].starts_with(char::is_alphanumeric)
            })
        };
        let among = |e: &&ElementSnapshot| e.label().is_some_and(has) || has(&self.words(e));
        let mut found: Vec<_> = all.iter().copied().filter(exact).collect();
        if found.is_empty() {
            found = all.iter().copied().filter(among).collect();
        }
        let inner = |e: &ElementSnapshot| {
            let within = |o: &&ElementSnapshot| {
                o.path().len() > e.path().len() && o.path().starts_with(e.path())
            };
            !found.iter().any(within)
        };
        let inners = found
            .iter()
            .copied()
            .filter(|e| inner(e))
            .collect::<Vec<_>>();
        let seen: Vec<_> = inners.iter().copied().filter(|e| e.visible()).collect();
        if seen.is_empty() { inners } else { seen }
    }

    /// The lines one can drag, each with the name of the part it divides.
    pub fn lines(&self) -> Vec<(String, Line)> {
        let grips = self.things.iter();
        let grips = grips.filter(|e| e.role() == Some(Role::Splitter) && e.visible());
        let line = |grip: &ElementSnapshot| {
            let (at, far) = (grip.bounds(), px(20.));
            let around = self.things.iter().filter(|e| {
                let whole = e.bounds();
                let beside = whole.left() + far < at.left() && at.right() + far < whole.right();
                let over = whole.top() + far < at.top() && at.bottom() + far < whole.bottom();
                grip.path().starts_with(e.path()) && (beside || over)
            });
            let whole = around.max_by_key(|e| e.path().len())?;
            let line = Line {
                at: grip.bounds(),
                whole: whole.bounds(),
            };
            Some((whole.path().last()?.to_string(), line))
        };
        grips.filter_map(line).collect()
    }

    /// For the message of a failed test.
    pub fn describe(&self) -> String {
        let mut out = format!(
            "\n--- the screen reads\n{}\n--- can be pressed\n",
            self.read()
        );
        for e in self.things.iter().filter(|e| pressable(e) && e.visible()) {
            let off = if e.disabled() == Some(true) {
                " (off)"
            } else {
                ""
            };
            let name = e.label().map_or_else(|| self.words(e), String::from);
            _ = writeln!(out, "{:?} {name:?}{off}", e.role().unwrap());
        }
        for (name, _) in self.lines() {
            _ = writeln!(out, "Line in {name:?}");
        }
        for e in &self.things {
            let label = e.label().unwrap_or_default();
            if label.starts_with("You: ") {
                _ = writeln!(out, "Said {label:?}, in sight: {}", e.visible());
            }
            if field(e) && e.focused() == Some(true) {
                let value = e.value().unwrap_or_default();
                _ = writeln!(out, "The keyboard is in {label:?}, which holds {value:?}");
            }
        }
        out
    }
}

/// The app as it runs: it sees what others change on the disk.
fn starts(cx: &mut TestAppContext, sb: &Sandbox) -> VisualTestContext {
    let mut cx = common::boot_app(cx, sb);
    cx.update(|_, cx| goes_on(sb, cx));
    cx
}

/// What every start of the app needs; no other program gets a file from it.
pub(crate) fn goes_on(sb: &Sandbox, cx: &mut App) {
    kernel::invalidate::watch(cx);
    let shown = sb.path("shown");
    let finder = move |file: &Path| Ok(std::fs::write(&shown, file.display().to_string())?);
    detached_app::files::set_reveal_runner(finder, cx);
}

pub fn no_free_thread(cx: &mut VisualTestContext) -> impl Sized + use<> {
    let (go, gate) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Arc::new(std::sync::Mutex::new(gate));
    cx.update(|_, cx| {
        for _ in 0..kernel::blocking::THREADS {
            let gate = gate.clone();
            kernel::blocking::run(cx, move || _ = gate.lock().unwrap().recv()).detach();
        }
    });
    go
}

impl Person {
    /// The app over what `seed` has put on the disk at `place`, where the fake agent is.
    pub fn at(place: Place, seed: impl FnOnce(&Sandbox)) -> Self {
        let sb = Sandbox::new();
        let state = &sb.state;
        let folder = |name: &str| {
            let at = sb.path(name);
            std::fs::create_dir(&at).unwrap();
            at.display().to_string()
        };
        let repos = folder("repos");
        if place == Place::OtherWorkspace {
            api::add_folder(state, None, folder("elsewhere")).unwrap();
            let id = api::save_workspace(state, "Work".into(), None).unwrap();
            api::add_folder(state, Some(id), repos).unwrap();
        } else {
            api::add_folder(state, None, repos).unwrap();
        }
        common::claude(&sb, &detached_core::testutil::claude::fake());
        seed(&sb);
        traces(&sb);
        let mut first = TestAppContext::single();
        let mut cx = starts(&mut first, &sb);
        let mut own = None;
        let mut host = None;
        if place == Place::OtherMachine {
            let workspace = cx.update(|_, cx| {
                let w = kernel::workspace::Workspace::get(cx);
                w.local_id().workspace.clone()
            });
            let line = common::Line::to(&mut cx);
            let mine = Sandbox::new();
            let empty = mine.path("repos");
            std::fs::create_dir(&empty).unwrap();
            api::add_folder(&mine.state, None, empty.display().to_string()).unwrap();
            let window = starts(&mut first.new_app(), &mine);
            let app = std::mem::replace(&mut cx, window);
            own = Some(mine);
            host = Some(Host {
                app,
                line,
                workspace,
                shown: true,
            });
        }
        let mut person = Self {
            cx,
            sb,
            own,
            host,
            place,
        };
        person.go_to_the_work();
        person
    }

    /// The app over data like a person's: thirty repositories, long names, full lists.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn with_much() -> (Self, detached_forge_fake::Forge) {
        let sb = Sandbox::new();
        let forge = crate::real::seed(&sb);
        traces(&sb);
        let cx = starts(&mut TestAppContext::single(), &sb);
        let mut me = Self {
            cx,
            sb,
            own: None,
            host: None,
            place: Place::Here,
        };
        me.cx.update(|_, cx| crate::real::machines(cx));
        common::settle(&me.cx);
        (me, forge)
    }

    fn go_to_the_work(&mut self) {
        match self.place {
            Place::Here => {}
            Place::OtherWorkspace => {
                let was = self.cx.read(|cx| Workspace::get(cx).scope().id().clone());
                self.key("secondary-o");
                self.press("Work");
                common::wait_until(&mut self.cx, |cx| {
                    cx.read(|cx| {
                        let w = Workspace::get(cx);
                        *w.scope().id() != was
                            && w.loaded()
                            && w.repos()
                                .iter()
                                .all(|r| Repo::get(cx, &r.path).is_some_and(|r| r.status.is_some()))
                    })
                });
            }
            Place::OtherMachine => {
                let host = self.host.as_ref().unwrap();
                let work = host.line.pair(&mut self.cx, &host.workspace);
                self.cx.update(|_, cx| {
                    let remote = Remote::get(&work, cx).unwrap();
                    detached_app::remote::switch_to_host(remote, cx);
                });
            }
        }
        common::settle(&self.cx);
    }

    /// Writes a file into the repository itself, past the app.
    pub fn writes(&self, repo: &str, file: &str, text: &str) {
        std::fs::write(self.sb.path(&format!("repos/{repo}/{file}")), text).unwrap();
    }

    /// The worktree of `branch` of the repository `api`.
    pub fn tree(&self, branch: &str) -> PathBuf {
        let args = ["worktree", "list", "--porcelain"];
        let all = self.sb.git(&self.sb.path("repos/api"), &args);
        let mut trees = all.split("\n\n");
        let tree = trees.find(|t| t.contains(&format!("branch refs/heads/{branch}")));
        let at = tree.and_then(|t| t.lines().next()?.strip_prefix("worktree "));
        PathBuf::from(at.unwrap())
    }

    /// What the main branch of `repo` has in `file` on its server.
    pub fn on_server(&self, repo: &str, file: &str) -> String {
        let at = self.sb.path(&format!("{repo}.git"));
        self.sb.git(&at, &["show", &format!("main:{file}")])
    }

    /// Presses `key` as the line to the other machine goes, before anyone knows it.
    pub fn loses_the_line_at(&mut self, key: &str) {
        self.loses_the_line();
        self.key(key);
    }

    pub fn loses_the_line(&self) {
        self.host.as_ref().unwrap().line.cut();
    }

    /// The app's clock goes on by `seconds`.
    pub fn waits(&mut self, seconds: u64) {
        self.cx
            .executor()
            .advance_clock(Duration::from_secs(seconds));
        common::settle(&self.cx);
    }

    pub fn has_the_line_again(&mut self) {
        self.host.as_ref().unwrap().line.mend(&mut self.cx);
        common::settle(&self.cx);
    }

    /// Sits at the other machine itself for what `does`.
    pub fn over_there(&mut self, does: impl FnOnce(&mut Self)) {
        let trade = |me: &mut Self| {
            std::mem::swap(&mut me.cx, &mut me.host.as_mut().unwrap().app);
        };
        // The disk there is the one of the work.
        let own = self.own.take();
        trade(self);
        does(self);
        trade(self);
        self.own = own;
    }

    /// All threads of the app are at work until what it gives is dropped.
    pub fn has_no_free_thread(&mut self) -> impl Sized + use<> {
        no_free_thread(&mut self.cx)
    }

    /// The app where the work is done has no free thread until what it gives is dropped.
    pub fn work_waits(&mut self) -> impl Sized + use<> {
        no_free_thread(
            self.host
                .as_mut()
                .map_or(&mut self.cx, |host| &mut host.app),
        )
    }

    /// Nothing is saved until what it gives is dropped.
    pub fn saves_nothing(&mut self) -> impl Sized + use<> {
        let (go, gate) = std::sync::mpsc::channel::<()>();
        let save = move |cx: &mut App| kernel::blocking::save(cx, move || _ = gate.recv()).detach();
        self.cx.update(|_, cx| save(cx));
        go
    }

    /// Meanwhile another window of the app that has the work saves something.
    pub fn another_saves(&mut self, save: impl FnOnce(&AppState)) {
        let app = self
            .host
            .as_mut()
            .map_or(&mut self.cx, |host| &mut host.app);
        app.update(|_, cx| {
            save(kernel::core(cx));
            // The settings are read again after any work.
            kernel::blocking::run(cx, || ()).detach();
        });
        common::settle(&self.cx);
    }

    /// Whether a shell of the other machine keeps silent when it is asked for its screen.
    pub fn shells_keep_silent(&self, silent: bool) {
        self.host.as_ref().unwrap().line.mute.set(silent);
    }

    /// The other machine answers, and tells nothing of itself until `news_comes`.
    pub fn news_is_late(&mut self) {
        self.links_again(true);
    }

    pub fn news_comes(&mut self) {
        self.links_again(false);
    }

    fn links_again(&mut self, late: bool) {
        self.loses_the_line();
        self.host.as_ref().unwrap().line.late.set(late);
        self.has_the_line_again();
        self.sees_no("Home is unreachable");
    }

    /// Whether the other machine gets nothing of what it is asked.
    pub fn calls_are_lost(&self, lost: bool) {
        self.host.as_ref().unwrap().line.deaf.set(lost);
    }

    /// Whether what the other machine answers is lost, though it does what it is asked.
    pub fn answers_are_lost(&self, lost: bool) {
        self.host.as_ref().unwrap().line.one_way.set(lost);
    }

    /// Quits the app of the window and starts it again over the same disk.
    pub fn restarts(&mut self) {
        let next = self.closes();
        self.opens(next);
    }

    /// The app falls over with all written that it had begun to write, and is started again.
    pub fn falls_over(&mut self) {
        let written = (self.cx).update(|_, cx| kernel::blocking::save(cx, || ()));
        self.cx.foreground_executor().block_test(written);
        let next = self.stops(false);
        self.opens(next);
    }

    /// Closes the app; gives where the next one opens.
    pub fn closes(&mut self) -> TestAppContext {
        self.stops(true)
    }

    fn stops(&mut self, quits: bool) -> TestAppContext {
        let next = self.cx.new_app();
        let (window, core, on_host) = (self.cx).update(|window, cx| {
            let on_host = !Workspace::get(cx).scope().id().is_local();
            (window.window_handle(), kernel::core(cx).clone(), on_host)
        });
        if let Some(host) = self.host.as_mut().filter(|_| self.own.is_some()) {
            host.shown = on_host;
        }
        if quits {
            self.cx.quit();
        }
        self.cx.cx.update(kernel::end);
        while !core.ops.idle() {
            let tick = next.executor().timer(Duration::from_millis(5));
            next.foreground_executor().block_test(tick);
        }
        // The closed app goes, and its agents with it.
        self.cx = VisualTestContext::from_window(window, &next);
        next
    }

    pub fn opens(&mut self, next: TestAppContext) {
        self.opens_and(next, |_| ());
    }

    /// `does` comes before the app has read what is on the disk.
    pub fn opens_and(
        &mut self,
        mut next: TestAppContext,
        does: impl FnOnce(&mut VisualTestContext),
    ) {
        let disk = self.own.as_ref().unwrap_or(&self.sb);
        self.cx = common::launch(&mut next, disk, |cx| goes_on(disk, cx));
        does(&mut self.cx);
        if self.own.is_some() && self.place == Place::OtherMachine {
            if self.host.as_ref().is_some_and(|host| host.shown) {
                self.go_to_the_work();
            } else if let Some(host) = &self.host {
                host.line.pair(&mut self.cx, &host.workspace);
                common::settle(&self.cx);
            }
        }
    }

    fn look(&mut self) -> Look {
        common::settle(&self.cx);
        Look::of(&mut self.cx)
    }

    /// Looks until nothing on the screen changes any more.
    pub fn stands_still(&mut self) -> Look {
        self.stands_still_for(250)
    }

    pub fn stands_still_for(&mut self, ms: u64) -> Look {
        let (mut was, mut since) = (String::new(), Instant::now());
        self.until("the screen goes on changing", |look| {
            let now = look.describe();
            if std::mem::replace(&mut was, now.clone()) != now {
                since = Instant::now();
            }
            (since.elapsed() > Duration::from_millis(ms)).then(|| look.clone())
        })
    }

    /// Looks until `fits` says so.
    #[track_caller]
    pub fn comes_to(&mut self, what: &str, fits: impl Fn(&Look) -> bool) {
        self.until(what, |look| fits(look).then_some(()));
    }

    /// Looks until `find` gives something; else fails with `what` and all that is on the screen.
    #[track_caller]
    pub fn until<R>(&mut self, what: &str, mut find: impl FnMut(&Look) -> Option<R>) -> R {
        let mut found = None;
        let started = Instant::now();
        while found.is_none() {
            let began = Instant::now();
            let look = self.look();
            found = find(&look);
            let looked = began.elapsed();
            if found.is_none() {
                let late = started.elapsed() > patience();
                assert!(!late, "{:?}: {what}{}", self.place, look.describe());
                // The app's clock goes on only while the test waits by it, not while it looks, which
                // takes long on a loaded computer.
                let pause = started.elapsed().as_millis() as u64 / 4;
                let pause = Duration::from_millis(pause.clamp(5, 50));
                let tick = self.cx.executor().timer(pause.max(looked));
                self.cx.foreground_executor().block_test(tick);
            }
        }
        found.unwrap()
    }

    /// Waits until `words` can be read.
    #[track_caller]
    pub fn sees(&mut self, words: &str) {
        self.until(&format!("{words:?} never showed"), |l| {
            l.says(words).then_some(())
        });
    }

    /// Waits until a field holds `words`.
    #[track_caller]
    pub fn finds_written(&mut self, words: &str) {
        self.until(&format!("no field holds {words:?}"), |l| {
            l.holds(words).then_some(())
        });
    }

    /// Waits until `words` are gone.
    #[track_caller]
    pub fn sees_no(&mut self, words: &str) {
        self.until(&format!("{words:?} stayed"), |l| {
            (!l.says(words)).then_some(())
        });
    }

    /// Presses the one control called `name`.
    #[track_caller]
    pub fn press(&mut self, name: &str) {
        self.press_one(name, |look| look.called(name));
    }

    /// Presses the control called `name` if it is still there, the last one of several.
    pub fn tries(&mut self, name: &str) {
        let look = self.look();
        if let Some(one) = look.called(name).last()
            && one.disabled() != Some(true)
        {
            self.clicks(one.bounds().center(), false);
        }
    }

    /// Finishes the mission in sight, of which nothing is left; a slow computer asks first.
    #[track_caller]
    pub fn finishes(&mut self) {
        self.press("Finish");
        self.comes_to("the mission is not finished", |look| {
            look.buttons("Finish") == 0 || look.says("Nothing is left.")
        });
        if self.stands_still().says("Nothing is left.") {
            self.press_by("Cancel", "Finish");
        }
    }

    /// Presses the tab called `name`, where something else has this name too.
    #[track_caller]
    pub fn press_tab(&mut self, name: &str) {
        self.press_one(name, |look| {
            look.called_among(name, |e| e.role() == Some(Role::Tab))
        });
    }

    /// Puts the keyboard into the field called `name`.
    #[track_caller]
    pub fn goes_into(&mut self, name: &str) {
        let what = format!("no field {name:?}");
        let at = self.until(&what, |look| {
            let mut fields = look.things.iter().filter(|e| field(e) && e.visible());
            let one = fields.find(|e| e.label() == Some(name))?;
            Some(one.bounds().center())
        });
        self.clicks(at, false);
    }

    /// Presses the row called `name` of a list, where something else has this name too.
    #[track_caller]
    pub fn press_page(&mut self, name: &str) {
        self.press_one(name, |look| {
            look.called_among(name, |e| e.role() == Some(Role::ListItem))
        });
    }

    /// Presses the line called `name` in a list to choose from.
    #[track_caller]
    pub fn press_line(&mut self, name: &str) {
        self.press_one(name, |look| {
            look.called_among(name, |e| e.role() == Some(Role::ListBoxOption))
        });
    }

    /// Presses the control `name` that stands closest to the control, or else the words, `near`.
    #[track_caller]
    pub fn press_by(&mut self, near: &str, name: &str) {
        let what = format!("no {name:?} beside {near:?}");
        let mut was = None;
        let at = self.until(&what, |look| {
            let rails: Vec<_> = look
                .things
                .iter()
                .filter(|e| e.role() == Some(Role::Navigation) && e.label() == Some("Menu"))
                .collect();
            let control = look.called(near).first().copied().map(|e| {
                let in_menu = rails.iter().any(|r| e.path().starts_with(r.path()));
                (e.bounds(), in_menu)
            });
            let mut texts = look.texts.iter().filter(|t| t.visible());
            let words = || {
                texts.find(|t| t.text() == near).map(|t| {
                    let in_menu = rails.iter().any(|r| t.path().starts_with(r.path()));
                    (t.bounds(), in_menu)
                })
            };
            let (to, side) = control.or_else(words)?;
            // same line and same side of the menu beats a closer control across it
            let far = |e: &&ElementSnapshot| {
                let by = e.bounds().center() - to.center();
                let across = rails.iter().any(|r| e.path().starts_with(r.path())) != side;
                (across, by.y.abs() * 8. + by.x.abs())
            };
            let one = look.called(name).into_iter().min_by_key(far)?;
            let at = one.bounds();
            (was.replace(at) == Some(at)).then(|| one.path().to_vec())
        });
        self.press_one(name, |look| {
            let all = look.called(name).into_iter();
            all.filter(|e| e.path() == at).collect()
        });
    }

    /// Waits until the control `name` is there and cannot be pressed.
    #[track_caller]
    pub fn cannot(&mut self, name: &str) {
        self.until(&format!("{name:?} is not held"), |l| {
            let found = l.called(name);
            let held = found.iter().all(|e| e.disabled() == Some(true));
            (!found.is_empty() && held).then_some(())
        });
    }

    /// Waits until the control `name` cannot be pressed and says `why`.
    #[track_caller]
    pub fn cannot_as(&mut self, name: &str, why: &str) {
        self.until(&format!("{name:?} does not say {why:?}"), |l| {
            let says = |e: &&ElementSnapshot| {
                e.disabled() == Some(true) && e.description().is_some_and(|d| d.contains(why))
            };
            l.called(name).iter().any(says).then_some(())
        });
    }

    /// Waits until the app has left git alone for a second.
    #[track_caller]
    pub fn comes_to_rest(&mut self) {
        let trace = self.sb.path(TRACE);
        let (mut was, mut since) = (0, Instant::now());
        self.until("git is run without end", |_| {
            let now = std::fs::metadata(&trace).map_or(0, |m| m.len());
            if std::mem::replace(&mut was, now) != now {
                since = Instant::now();
            }
            (since.elapsed() > Duration::from_secs(1)).then_some(())
        });
    }

    /// The git commands that were run on the disk of the work.
    pub fn gits(&self) -> Vec<String> {
        let trace = std::fs::read(self.sb.path(TRACE)).unwrap_or_default();
        let trace = String::from_utf8_lossy(&trace);
        let ran = trace.lines().filter_map(|l| l.split_once("built-in: "));
        ran.map(|(_, command)| command.to_owned()).collect()
    }

    /// Waits until what was copied last has `words`.
    #[track_caller]
    pub fn has_copied(&mut self, words: &str) {
        let clipboard = self.cx.clone();
        self.until(&format!("{words:?} was not copied"), |_| {
            let copied = clipboard.read_from_clipboard().and_then(|c| c.text());
            copied.is_some_and(|c| c.contains(words)).then_some(())
        });
    }

    /// Waits until the fake agent has made the file `name`.
    #[track_caller]
    pub fn agent_makes(&mut self, name: &str) {
        let file = self.sb.path(&format!("claude/{name}"));
        let what = format!("the agent did not make {name}");
        self.until(&what, |_| file.exists().then_some(()));
    }

    /// Goes to a page or a mission by its line in the menu, above the machine at its foot.
    #[track_caller]
    pub fn goes_to(&mut self, name: &str) {
        let edge = self.line("menu.edge").at;
        let foot = edge.bottom() - px(60.);
        self.press_one(name, |look| {
            look.called_among(name, |e| {
                let at = e.bounds();
                at.right() <= edge.left() && at.top() < foot
            })
        });
    }

    #[track_caller]
    fn press_one(&mut self, name: &str, find: impl Fn(&Look) -> Vec<&ElementSnapshot>) {
        let what = format!("nothing to press called {name:?}");
        let mut was = None;
        for _ in 0..8 {
            let (at, scroll) = self.until(&what, |look| {
                let all = find(look);
                let one = match all[..] {
                    [] => return None,
                    [one] => one,
                    // The one with just this name may still come.
                    [some, ..] if some.label() != Some(name) && look.words(some) != name => {
                        return None;
                    }
                    _ => panic!("{} are called {name:?}{}", all.len(), look.describe()),
                };
                if one.disabled() == Some(true) {
                    return None;
                }
                let at = one.bounds().center();
                // A thing that still moves is not pressed.
                if was.replace(at) != Some(at) {
                    return None;
                }
                let holds = |e: &&ElementSnapshot| {
                    !one.visible()
                        && one.path().starts_with(e.path())
                        && e.path() != one.path()
                        && e.visible()
                        && !e.bounds().contains(&at)
                };
                let list = look
                    .things
                    .iter()
                    .filter(holds)
                    .max_by_key(|e| e.path().len());
                Some((at, list.map(|l| l.bounds().center())))
            });
            let Some(list) = scroll else {
                let pressed = self.cx.update(|w, cx| {
                    w.pointer_move(at, None, cx);
                    // It may have gone from under the pointer.
                    let look = Look::drawn(w, cx);
                    let mut all = find(&look).into_iter();
                    let there = all.any(|e| e.bounds().center() == at);
                    if there {
                        w.pointer_down(at, MouseButton::Left, cx);
                        w.pointer_up(at, MouseButton::Left, cx);
                    }
                    there
                });
                common::settle(&self.cx);
                match pressed {
                    true => return,
                    false => continue,
                }
            };
            self.rolls(list, point(px(0.), list.y - at.y));
        }
        panic!("{name:?} does not come into sight by scrolling");
    }

    /// Waits for the line one can drag in the part `of`.
    #[track_caller]
    pub fn line(&mut self, of: &str) -> Line {
        self.until(&format!("no line to drag in {of:?}"), |look| {
            let mut lines = look.lines().into_iter();
            lines.find_map(|(name, line)| (name == of).then_some(line))
        })
    }

    /// Clicks what is at `at`, with the right button for its menu.
    pub fn clicks(&mut self, at: Point<Pixels>, menu: bool) {
        let button = match menu {
            true => MouseButton::Right,
            false => MouseButton::Left,
        };
        self.cx.update(|w, cx| {
            w.pointer_move(at, None, cx);
            w.pointer_down(at, button, cx);
            w.pointer_up(at, button, cx);
        });
        common::settle(&self.cx);
    }

    /// Turns the wheel over `at`, which moves what is there `by` so much.
    pub fn rolls(&mut self, at: Point<Pixels>, by: Point<Pixels>) {
        self.cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(by),
            ..Default::default()
        });
        common::settle(&self.cx);
    }

    /// Where the middle of what reads `words` is.
    #[track_caller]
    pub fn place_of(&mut self, words: &str) -> Point<Pixels> {
        self.until(&format!("{words:?} is not there"), |look| {
            let mut all = look.things.iter().filter(|e| e.visible());
            let one = all.find(|e| e.label().is_some_and(|l| l.contains(words)))?;
            Some(one.bounds().center())
        })
    }

    /// Marks all that stands where `words` are, from the first corner to the last.
    #[track_caller]
    pub fn marks(&mut self, words: &str) {
        let at = self.until(&format!("{words:?} is not there"), |look| {
            let mut all = look.things.iter().filter(|e| e.visible());
            let one = all.find(|e| e.label().is_some_and(|l| l.contains(words)))?;
            Some(one.bounds())
        });
        let inside = point(px(2.), px(2.));
        self.drags(at.origin + inside, at.bottom_right() - inside);
    }

    /// Holds the mouse at `from`, moves it to `to` and lets go.
    pub fn drags(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.cx.update(|w, cx| w.drag(from, to, cx));
        common::settle(&self.cx);
    }

    /// Opens the menu of what is called `name` with the other button of the mouse.
    #[track_caller]
    pub fn menu_of(&mut self, name: &str) {
        let at = self.until(&format!("{name:?} is not there"), |look| {
            Some(look.called(name).first()?.bounds().center())
        });
        self.clicks(at, true);
    }

    /// Drags what is called `what` to the middle of what is called `to`.
    #[track_caller]
    pub fn drags_to(&mut self, what: &str, to: &str) {
        let (from, to) = self.ends(what, to);
        self.drags(from, to);
    }

    /// Drags it there and once more, before the app has done anything.
    #[track_caller]
    pub fn drags_twice_to(&mut self, what: &str, to: &str) {
        let (from, to) = self.ends(what, to);
        self.cx.update(|w, cx| {
            w.drag(from, to, cx);
            w.drag(from, to, cx);
        });
        common::settle(&self.cx);
    }

    #[track_caller]
    fn ends(&mut self, what: &str, to: &str) -> (Point<Pixels>, Point<Pixels>) {
        self.until(&format!("{what:?} or {to:?} is not there"), |look| {
            let at = |name| Some(look.called(name).first()?.bounds().center());
            Some((at(what)?, at(to)?))
        })
    }

    /// Waits until the first of these words stands over the second.
    #[track_caller]
    pub fn sees_over(&mut self, first: &str, second: &str) {
        self.comes_to(&format!("{first:?} is not over {second:?}"), |look| {
            let said = |name| {
                let mut things = look.things.iter();
                things.find(|e| e.visible() && e.label() == Some(name))
            };
            let top = |name| {
                let found = look.called(name).first().copied().or_else(|| said(name));
                Some(found?.bounds().top())
            };
            top(first).zip(top(second)).is_some_and(|(a, b)| a < b)
        });
    }

    /// Changes the size of the window.
    pub fn sizes(&mut self, width: f32, height: f32) {
        self.cx.simulate_resize(size(px(width), px(height)));
        common::settle(&self.cx);
    }

    /// The keyboard is at `name`.
    pub fn stands_at(&mut self, name: &str) {
        let what = format!("the keyboard is not at {name:?}");
        self.comes_to(&what, |look| look.has_keyboard(name));
    }

    /// Presses `key` until the keyboard is at `name`.
    pub fn walks_to(&mut self, key: &str, name: &str) {
        for _ in 0..80 {
            if self.look().has_keyboard(name) {
                return;
            }
            self.key(key);
        }
        panic!("{key} does not come to {name:?}");
    }

    /// Types where the keyboard is.
    pub fn types(&mut self, text: &str) {
        self.cx.update(|w, cx| w.input(text, cx));
        common::settle(&self.cx);
    }

    /// Sends `words` to the agent of the chat.
    pub fn says(&mut self, words: &str) {
        self.types(words);
        self.key("enter");
    }

    /// Waits until the agent has answered with just `words`.
    #[track_caller]
    pub fn hears(&mut self, words: &str) {
        self.comes_to(&format!("no answer {words:?}"), |l| l.answers(words));
    }

    /// Pastes a picture where the keyboard is.
    pub fn pastes_a_picture(&mut self) {
        let picture = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
        self.pastes(ClipboardEntry::Image(picture));
    }

    /// Pastes files copied in the file manager.
    pub fn pastes_files(&mut self, files: &[PathBuf]) {
        let files = ExternalPaths(files.iter().cloned().collect());
        self.pastes(ClipboardEntry::ExternalPaths(files));
    }

    pub fn pastes_text(&mut self, text: &str) {
        self.pastes(ClipboardEntry::String(ClipboardString::new(text.into())));
    }

    fn pastes(&mut self, what: ClipboardEntry) {
        self.copied(what);
        self.key("secondary-v");
    }

    /// Off the Mac a shell takes Ctrl+V.
    pub fn pastes_in_a_shell(&mut self, text: &str) {
        self.copied(ClipboardEntry::String(ClipboardString::new(text.into())));
        self.key(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-shift-v"
        });
    }

    fn copied(&mut self, what: ClipboardEntry) {
        let entries = vec![what];
        self.cx
            .update(|_, cx| cx.write_to_clipboard(ClipboardItem { entries }));
    }

    /// Presses the text that begins with `words`, a link of it.
    #[track_caller]
    pub fn press_words(&mut self, words: &str) {
        let at = self.at_words(words);
        self.clicks(at, false);
    }

    /// Opens the menu of the link that begins with `words`.
    #[track_caller]
    pub fn menu_of_words(&mut self, words: &str) {
        let at = self.at_words(words);
        self.clicks(at, true);
    }

    #[track_caller]
    fn at_words(&mut self, words: &str) -> Point<Pixels> {
        self.until(&format!("{words:?} is not there"), |look| {
            let mut texts = look.texts.iter().filter(|t| t.visible());
            let at = texts.find(|t| t.text().starts_with(words))?.bounds();
            Some(at.origin + point(px(8.), px(8.)))
        })
    }

    /// Waits until the Finder, or another program, is asked to show the file `name`.
    #[track_caller]
    pub fn finder_shows(&mut self, name: &str) {
        let shown = self.sb.path("shown");
        let ends = |file: String| file.replace('\\', "/").ends_with(name);
        let asked = || std::fs::read_to_string(&shown).is_ok_and(ends);
        self.comes_to(&format!("the Finder does not show {name:?}"), |_| asked());
        std::fs::remove_file(shown).unwrap();
    }

    /// Turns the wheel over the chat by `lines`, up when they are more than none.
    pub fn scrolls(&mut self, lines: f32) {
        let position = self.look().window.center();
        let delta = ScrollDelta::Pixels(point(px(0.), px(lines * 20.)));
        self.cx.simulate_event(ScrollEvent {
            position,
            delta,
            ..Default::default()
        });
        common::settle(&self.cx);
    }

    /// Holds the pointer over what is called `name`.
    #[track_caller]
    pub fn points_at(&mut self, name: &str) {
        let at = self.until(&format!("{name:?} is not there"), |look| {
            let control = look.called(name).first().map(|e| e.bounds());
            let mut texts = look.texts.iter().filter(|t| t.visible());
            let words = || texts.find(|t| t.text() == name).map(|t| t.bounds());
            Some(control.or_else(words)?.center())
        });
        self.cx.update(|w, cx| w.pointer_move(at, None, cx));
        common::settle(&self.cx);
    }

    /// Goes to another app, where Detached tells of what waits.
    pub fn looks_away(&mut self) {
        self.cx.deactivate_window();
        common::settle(&self.cx);
    }

    /// Sits at the small window over the other apps for what `does`.
    #[track_caller]
    pub fn in_the_small_window(&mut self, does: impl FnOnce(&mut Self)) {
        let mut found = None;
        let main = self.cx.update(|w, _| w.window_handle());
        let cx = self.cx.clone();
        self.until("no small window", |_| {
            let windows = cx.windows();
            found = windows.into_iter().find(|w| *w != main);
            found.map(|_| ())
        });
        let small = VisualTestContext::from_window(found.unwrap(), &self.cx);
        let main = std::mem::replace(&mut self.cx, small);
        does(self);
        self.cx = main;
    }

    /// `secondary` is Cmd on macOS and Ctrl elsewhere.
    pub fn key(&mut self, key: &str) {
        self.cx.update(|w, cx| w.press(key, cx));
        common::settle(&self.cx);
    }

    /// Presses one key after the other before the app has done anything of what they ask.
    pub fn keys_at_once(&mut self, keys: &[&str]) {
        self.cx
            .update(|w, cx| keys.iter().for_each(|key| w.press(key, cx)));
        common::settle(&self.cx);
    }

    /// Presses what is called `name` and at once the `keys`, before the app has done it.
    #[track_caller]
    pub fn press_and_at_once(&mut self, name: &str, keys: &[&str]) {
        self.press_at_once(name, 1);
        self.keys_at_once(keys);
    }

    /// Presses what is called `name` again before the app has done it.
    #[track_caller]
    pub fn press_again_at_once(&mut self, name: &str) {
        self.press_at_once(name, 2);
        common::settle(&self.cx);
    }

    /// Several clicks that are no double one.
    #[track_caller]
    fn press_at_once(&mut self, name: &str, times: usize) {
        let mut was = None;
        let at = self.until(&format!("{name:?} cannot be pressed"), |look| {
            let one = *look.called(name).first()?;
            let at = one.bounds().center();
            let still = was.replace(at) == Some(at) && one.visible();
            (still && one.disabled() != Some(true)).then_some(at)
        });
        self.cx.update(|w, cx| {
            w.pointer_move(at, None, cx);
            for _ in 0..times {
                w.pointer_down(at, MouseButton::Left, cx);
                w.pointer_up(at, MouseButton::Left, cx);
            }
        });
    }

    /// Puts the keyboard into the field that is called `name`.
    #[track_caller]
    pub fn press_field(&mut self, name: &str) {
        let mut was = None;
        let at = self.until(&format!("no field is called {name:?}"), |look| {
            let field = |e: &&ElementSnapshot| {
                matches!(e.role(), Some(Role::TextInput | Role::MultilineTextInput))
            };
            let named = |e: &&ElementSnapshot| e.label() == Some(name) && e.visible();
            // The one of a sheet stands over that of its page.
            let one = look.things.iter().filter(field).rfind(named)?;
            let at = one.bounds().center();
            (was.replace(at) == Some(at)).then_some(at)
        });
        self.clicks(at, false);
    }

    /// Has the panel beside the chat, which may come by itself.
    #[track_caller]
    pub fn shows_the_panel(&mut self) {
        let buttons = ["Show the panel", "Hide the panel"];
        self.comes_to("no panel", |l| buttons.iter().any(|b| l.buttons(b) > 0));
        self.tries(buttons[0]);
    }

    /// Moves the mouse down over what says `over` until something called `name` comes.
    #[track_caller]
    pub fn moves_over(&mut self, over: &str, name: &str) {
        let part = self.until(&format!("nothing says {over:?}"), |look| {
            let says = |e: &&ElementSnapshot| e.label().is_some_and(|l| l.contains(over));
            Some(look.things.iter().find(says)?.bounds())
        });
        for down in (0..part.size.height.as_f32() as u32).step_by(8) {
            let at = part.origin + point(px(80.), px(down as f32));
            self.cx.update(|w, cx| w.pointer_move(at, None, cx));
            if !self.look().called(name).is_empty() {
                return;
            }
        }
        panic!("no {name:?} under the mouse{}", self.look().describe());
    }

    /// Presses the line called `name` of an open menu, where something else has this name too.
    #[track_caller]
    pub fn press_item(&mut self, name: &str) {
        self.press_one(name, |look| {
            look.called_among(name, |e| {
                matches!(e.role(), Some(Role::MenuItem | Role::MenuItemCheckBox))
            })
        });
    }

    /// Gives `path` in the dialog of the system that asks for a file or a folder.
    #[track_caller]
    pub fn picks_file(&mut self, path: PathBuf) {
        let cx = self.cx.cx.clone();
        self.comes_to("no file is asked for", |_| cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(move |_| Some(vec![path]));
    }

    /// Goes to another app and back.
    pub fn comes_back(&mut self) {
        self.looks_away();
        self.cx.update(|w, _| w.activate_window());
        common::settle(&self.cx);
    }

    /// Waits until the setting `name` is `what`: a choice, a number or `on`.
    #[track_caller]
    pub fn has_set(&mut self, name: &str, what: &str) {
        self.comes_to(&format!("{name:?} is not {what:?}"), |look| {
            let mut rows = look.things.iter();
            let row = rows.find(|e| e.role() == Some(Role::Group) && e.label() == Some(name));
            let mut inside = look.things.iter().filter(|e| {
                row.is_some_and(|row| e.path().starts_with(row.path()) && e.path() != row.path())
            });
            inside.any(|e| {
                let named = e.label() == Some(what) || e.role() == Some(Role::Switch);
                match e.checked() {
                    Some(on) => named && on == (what != "off"),
                    None => e.label() == Some(what) || (!field(e) && e.value() == Some(what)),
                }
            })
        });
    }

    /// Taps Shift twice, which searches everywhere.
    pub fn taps_shift_twice(&mut self) {
        for _ in 0..2 {
            self.cx.simulate_modifiers_change(Modifiers::shift());
            self.cx.simulate_modifiers_change(Modifiers::none());
        }
        common::settle(&self.cx);
    }

    /// Opens the page `name` of the settings, which stands under `tab`.
    #[track_caller]
    pub fn opens_settings(&mut self, tab: &str, name: &str) {
        self.key("secondary-,");
        self.press_tab(tab);
        if tab != name {
            self.goes_to(name);
        }
    }

    /// The window whose title begins with `name`.
    #[track_caller]
    fn window_of(&mut self, name: &str, front: bool) -> VisualTestContext {
        let cx = self.cx.clone();
        // The window one was at may have closed.
        self.cx = VisualTestContext::from_window(cx.windows()[0], &cx);
        self.until(&format!("no window of {name:?}, in front: {front}"), |_| {
            let windows = cx.windows().into_iter();
            let mut windows = windows.map(|w| VisualTestContext::from_window(w, &cx));
            windows.find(|w| {
                let mut w = w.clone();
                w.window_title()
                    .is_some_and(|title| title.starts_with(name))
                    && (!front || w.update(|w, _| w.is_window_active()))
            })
        })
    }

    /// Goes to the window over the workspace `name`.
    #[track_caller]
    pub fn goes_to_the_window_of(&mut self, name: &str) {
        self.cx = self.window_of(name, false);
        self.cx.update(|w, _| w.activate_window());
        common::settle(&self.cx);
    }

    /// By a new computer, with one beside it that has what `seed` put there; neither knows the
    /// other yet, and the link between them is a real one.
    pub fn by_a_new_computer(seed: impl FnOnce(&Sandbox)) -> Self {
        let direct = |sb: &Sandbox| {
            let none = serde_json::json!({"public": false, "owned": []});
            sb.state
                .set_block(detached_app::remote::RELAY_BLOCK, none)
                .unwrap();
        };
        let mut me = Self::at(Place::Here, |sb| {
            direct(sb);
            seed(sb);
        });
        let own = Sandbox::new();
        direct(&own);
        let window = starts(&mut me.cx.new_app(), &own);
        let mut app = std::mem::replace(&mut me.cx, window);
        for cx in [&mut me.cx, &mut app] {
            cx.update(|_, cx| detached_app::remote::install(false, cx));
        }
        let line = common::Line::to(&mut app);
        let workspace = String::new();
        me.own = Some(own);
        me.host = Some(Host {
            app,
            line,
            workspace,
            shown: false,
        });
        me
    }

    /// The app of the other machine quits and starts again.
    pub fn starts_anew_there(&mut self) {
        self.begins_again_there(false, |_| true);
    }

    /// It does, and tells nothing of the chats it opens until `news_comes`.
    pub fn starts_anew_there_silently(&mut self) {
        self.begins_again_there(true, |_| true);
    }

    /// The app of the other machine crashes before it has written `key` on the disk.
    pub fn crashes_there_without(&mut self, key: &str) {
        self.begins_again_there(false, |kept| !kept.starts_with(key));
    }

    fn begins_again_there(&mut self, late: bool, keeps: impl Fn(&str) -> bool) {
        self.loses_the_line();
        self.over_there(|me| {
            let next = me.closes();
            let file = me.sb.state.config_dir.join("ui.json");
            let kept = std::fs::read_to_string(&file).unwrap_or("{}".into());
            let mut kept: serde_json::Map<_, _> = serde_json::from_str(&kept).unwrap();
            kept.retain(|key, _| keeps(key));
            std::fs::write(&file, serde_json::Value::from(kept).to_string()).unwrap();
            me.opens(next);
        });
        let host = self.host.as_mut().unwrap();
        host.line.late.set(late);
        host.line.leads_to(&mut host.app);
        self.has_the_line_again();
    }

    /// The other machine tells from now on that its version is of this level (0.11.3 is of 1), or its own.
    pub fn is_older_there(&mut self, level: Option<u32>) {
        self.loses_the_line();
        self.host.as_ref().unwrap().line.older.set(level);
        self.has_the_line_again();
    }

    /// The other machine speaks another protocol when `mismatch` is true, or its own.
    pub fn speaks_another_protocol_there(&mut self, mismatch: bool, reconnect: bool) {
        self.host.as_ref().unwrap().line.incompatible.set(mismatch);
        if reconnect {
            self.loses_the_line();
            self.has_the_line_again();
        }
    }

    /// Opens `files` with the app from outside, as the Finder does.
    pub fn is_handed(&mut self, files: &[PathBuf]) {
        let files = files.to_vec();
        self.cx
            .update(|_, cx| detached_app::files::open_paths(cx, files));
        common::settle(&self.cx);
    }

    /// Does what `does` while the keys `held` are down.
    pub fn holding(&mut self, held: Modifiers, does: impl FnOnce(&mut Self)) {
        self.cx.update(|w, cx| w.change_modifiers(held, cx));
        does(self);
        self.cx
            .update(|w, cx| w.change_modifiers(Modifiers::none(), cx));
    }

    /// Clicks twice on what is called `name`.
    #[track_caller]
    pub fn press_twice(&mut self, name: &str) {
        self.press(name);
        self.clicks_second(name);
    }

    /// The second click of a double one falls on what is called `name` by now.
    #[track_caller]
    pub fn clicks_second(&mut self, name: &str) {
        let position = self.place_of(name);
        let (button, modifiers) = (MouseButton::Left, Modifiers::none());
        self.cx.simulate_event(MouseDownEvent {
            position,
            button,
            modifiers,
            click_count: 2,
            first_mouse: false,
        });
        self.cx.simulate_event(MouseUpEvent {
            position,
            button,
            modifiers,
            click_count: 2,
        });
        common::settle(&self.cx);
    }

    /// The window over the workspace `name` comes to the front by itself.
    #[track_caller]
    pub fn is_taken_to(&mut self, name: &str) {
        self.cx = self.window_of(name, true);
    }

    /// Closes the window as its button does.
    pub fn closes_the_window(&mut self) {
        assert!(self.cx.simulate_close(), "something holds the window back");
        self.cx.update(|w, _| w.remove_window());
        self.cx.run_until_parked();
    }

    /// Finds the command `name` in the palette and runs it.
    #[track_caller]
    pub fn orders(&mut self, name: &str) {
        self.key("secondary-shift-p");
        self.types(name);
        self.press_line(name);
    }
}

impl Drop for Person {
    fn drop(&mut self) {
        self.cx.quit();
        if let Some(host) = &self.host {
            host.app.quit();
        }
    }
}
