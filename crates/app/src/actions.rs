//! Every action of docs/KEYMAP.md; the vertical owning an action's behavior registers its handler.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::{Rc, Weak};
use std::sync::{LazyLock, Mutex};

use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedSender};
use gpui_kit::{App, EntityId, Global, Task, Window, WindowId};
use kernel::workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Navigate,
    Search,
    Vcs,
    Diff,
    View,
    Plugins,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Action {
    pub id: &'static str,
    pub title: &'static str,
    pub group: Group,
}

const fn a(id: &'static str, title: &'static str, group: Group) -> Action {
    Action { id, title, group }
}

/// Append-only. The palette and menus list them by these titles, registered or not.
pub const ACTIONS: &[Action] = &[
    a("search.everywhere", "Search everywhere", Group::Search),
    a("file.goto", "Go to file", Group::Search),
    a("find.inFiles", "Find in files", Group::Search),
    a("action.find", "Find action", Group::Search),
    a("file.recent", "Recent files", Group::Navigate),
    a("editor.gotoLine", "Go to line", Group::Navigate),
    a("file.edit", "Edit file", Group::View),
    a("file.save", "Save", Group::View),
    a("nav.back", "Back", Group::Navigate),
    a("nav.forward", "Forward", Group::Navigate),
    a("panel.project", "Files", Group::View),
    a("vcs.update", "Update project (pull)", Group::Vcs),
    a("vcs.popup", "VCS operations", Group::Vcs),
    a("vcs.fetch", "Fetch", Group::Vcs),
    a("vcs.fetchAll", "Fetch all repositories", Group::Vcs),
    a("vcs.pullAll", "Pull all repositories", Group::Vcs),
    a("vcs.checkout", "Checkout branch…", Group::Vcs),
    a("vcs.newBranch", "New branch…", Group::Vcs),
    a("vcs.deleteBranch", "Delete branch…", Group::Vcs),
    a("vcs.prune", "Prune remote branches", Group::Vcs),
    a("vcs.pruneAll", "Prune all repositories", Group::Vcs),
    a("diff.show", "Show diff", Group::Diff),
    a("diff.next", "Next change", Group::Diff),
    a("diff.prev", "Previous change", Group::Diff),
    a("app.settings", "Settings…", Group::View),
    a("panel.log", "Git log", Group::View),
    a("panel.mergeRequests", "Merge requests", Group::View),
    a("panel.pipelines", "Pipelines", Group::View),
    a("vcs.fileHistory", "Show history for file", Group::Vcs),
    a(
        "vcs.lineHistory",
        "Show history for selected lines",
        Group::Vcs,
    ),
    a("mr.create", "Create merge request…", Group::Vcs),
    a("pipeline.run", "Run pipeline…", Group::Vcs),
    a("markdown.preview", "Toggle markdown preview", Group::View),
    a("panel.terminal", "Terminal", Group::View),
    a("panel.terminalLocal", "New local terminal", Group::View),
    a("agent.chat", "New chat in All repositories", Group::View),
    a("panel.docs", "Docs", Group::View),
    a("tabs.next", "Next tab", Group::View),
    a("tabs.prev", "Previous tab", Group::View),
    a("session.adopt", "Adopt worktrees…", Group::View),
    a(
        "session.addRepo",
        "Add a repository to the mission…",
        Group::View,
    ),
    a("session.archiveCurrent", "Archive the mission", Group::View),
    a("work.finish", "Finish the mission…", Group::View),
    a("work.finishAll", "Finish every mission…", Group::View),
    a("session.rename", "Rename the mission", Group::View),
    a("session.archive", "History", Group::View),
    a("panel.sessions", "Show or hide the menu", Group::View),
    a("menu.customize", "Customize menu", Group::View),
    a("panel.changes", "Changes", Group::View),
    a("room.processes", "Processes", Group::View),
    a("chat.workers", "Agents", Group::View),
    a("panel.council", "Council", Group::View),
    a("session.switch", "Switch mission or tab", Group::View),
    a("waiting.show", "Next that needs you", Group::View),
    a("session.next", "Next mission", Group::View),
    a("session.prev", "Previous mission", Group::View),
    a("tabs.switcher", "Switch tab", Group::View),
    a("tabs.switcherBack", "Switch tab backward", Group::View),
    a("pane.splitDown", "Second tool under this one", Group::View),
    a("pane.next", "Next part of the page", Group::View),
    a("pane.prev", "Previous part of the page", Group::View),
    a("pane.maximize", "Panel over the whole window", Group::View),
    a(
        "pane.close",
        "Close the lower half or the panel",
        Group::View,
    ),
    a("tab.close", "Close tab", Group::View),
    a("pane.focusLeft", "Focus the chat", Group::View),
    a("pane.resizeLeft", "Wider panel", Group::View),
    a("tab.moveLeft", "Move tab left", Group::View),
    a("pane.focusRight", "Focus the panel", Group::View),
    a("pane.resizeRight", "Narrower panel", Group::View),
    a("tab.moveRight", "Move tab right", Group::View),
    a("pane.focusUp", "Focus the panel's upper half", Group::View),
    a("pane.resizeUp", "Higher lower half", Group::View),
    a(
        "pane.focusDown",
        "Focus the panel's lower half",
        Group::View,
    ),
    a("pane.resizeDown", "Shorter lower half", Group::View),
    a("panel.repositories", "Repositories", Group::View),
    a("panel.machines", "Machines", Group::View),
    a("panel.rightRail", "Show or hide the panel", Group::View),
    a("text.increase", "Increase text size", Group::View),
    a("text.decrease", "Decrease text size", Group::View),
    a("text.reset", "Reset text size", Group::View),
    a("session.chatOnly", "Only the chat, and back", Group::View),
    a("mission.new", "New mission", Group::View),
    a("window.new", "New window", Group::View),
    a("workspace.switch", "Switch workspace or host", Group::View),
    a("remote.connect", "Connect to a host…", Group::View),
    a("ports.open", "Ports", Group::View),
    a("hints.open", "Show navigation labels", Group::Navigate),
    a("keymap.sheet", "Keyboard shortcuts", Group::View),
    a("chat.stop", "Stop agent", Group::View),
    a("file.reveal", crate::files::REVEAL_LABEL, Group::Navigate),
    a("app.quit", "Quit", Group::View),
    a("agent.chatInRepo", "New mission here", Group::View),
    a("room.ci", "Checks", Group::View),
    a("tour.welcome", "Show welcome tour", Group::View),
    a("tour.whatsNew", "What is new", Group::View),
    a("panel.jira", "Issues", Group::View),
    a(
        "jira.board.up",
        "Previous card on Jira board",
        Group::Navigate,
    ),
    a(
        "jira.board.down",
        "Next card on Jira board",
        Group::Navigate,
    ),
    a(
        "jira.board.left",
        "Previous column on Jira board",
        Group::Navigate,
    ),
    a(
        "jira.board.right",
        "Next column on Jira board",
        Group::Navigate,
    ),
    a(
        "jira.board.open",
        "Open selected Jira card",
        Group::Navigate,
    ),
    a(
        "jira.board.moveLeft",
        "Move Jira card left",
        Group::Navigate,
    ),
    a(
        "jira.board.moveRight",
        "Move Jira card right",
        Group::Navigate,
    ),
    a("settings.project", "Repository settings…", Group::View),
    a("panel.usage", "Usage", Group::View),
    a("extDoc.attach", "Attach document to chat", Group::View),
    a("terminal.selectAll", "Select all in terminal", Group::View),
    a("terminal.find", "Find in terminal", Group::Search),
    a("terminal.findNext", "Find next in terminal", Group::Search),
    a(
        "terminal.findPrev",
        "Find previous in terminal",
        Group::Search,
    ),
    a("terminal.rename", "Rename terminal tab", Group::View),
    a("file.run", "Run mark at caret", Group::View),
    a("find.here", "Find in the chat, file or diff", Group::Search),
];

pub fn find(id: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|a| a.id == id)
}

pub fn plugin_id(id: &str) -> Option<&'static str> {
    let parts: Vec<_> = id.strip_prefix("plugin.")?.split('.').collect();
    let valid = |s: &&str| {
        (1..=40).contains(&s.len())
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    };
    ((2..=3).contains(&parts.len()) && parts.iter().all(valid)).then(|| intern(id))
}

fn intern(s: &str) -> &'static str {
    static STRINGS: LazyLock<Mutex<BTreeSet<&'static str>>> = LazyLock::new(Mutex::default);
    let mut strings = STRINGS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = strings.get(s) {
        return s;
    }
    let s = s.to_owned().leak();
    strings.insert(s);
    s
}

pub(crate) const UNAVAILABLE: &str = "Unavailable in this view";

pub(crate) fn register_plugin(
    cx: &mut App,
    id: &str,
    title: &str,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    register_plugin_when(cx, id, title, |_| None, handler)
}

pub(crate) fn register_plugin_when(
    cx: &mut App,
    id: &str,
    title: &str,
    disabled: impl Fn(&App) -> Option<&'static str> + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    let id = plugin_id(id).unwrap_or_else(|| panic!("unknown action {id}"));
    let action = Action {
        id,
        title: intern(title),
        group: Group::Plugins,
    };
    add(cx, action, move |_, cx| disabled(cx), handler)
}

/// What key bindings and menu items carry: the action id to dispatch.
#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = detached, no_json)]
pub struct Run(pub &'static str);

#[derive(Clone, PartialEq, Debug, gpui_kit::Action)]
#[action(namespace = detached, no_json)]
pub(crate) struct JumpRecent(pub usize);

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type Available = Rc<dyn Fn(Option<&Window>, &App) -> Option<&'static str>>;

struct Entry {
    action: Action,
    key: u64,
    /// That of the view it came with; one without a window is of all.
    window: Option<WindowId>,
    /// `None` is always active; `Some(n)` counts active drawn handles (`0` is hidden).
    drawn: Option<usize>,
    handler: Handler,
    disabled: Available,
    silent: bool,
}

#[derive(Default)]
struct Handlers {
    last: u64,
    /// Latest last; the latest registration of an id is the one that runs.
    stack: Vec<Entry>,
    plugin_watchers: Vec<UnboundedSender<()>>,
}

impl Handlers {
    fn notify_plugins(&mut self) {
        self.plugin_watchers
            .retain(|tx| tx.unbounded_send(()).is_ok());
    }
}

#[derive(Default)]
struct Registry(Rc<RefCell<Handlers>>);

impl Global for Registry {}

/// Dropping it removes its handler, so an earlier registration of the id runs again.
#[must_use]
pub struct Registration {
    key: u64,
    handlers: Weak<RefCell<Handlers>>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(h) = self.handlers.upgrade() {
            let mut h = h.borrow_mut();
            if let Some(i) = h.stack.iter().position(|e| e.key == self.key)
                && h.stack.remove(i).action.group == Group::Plugins
            {
                h.notify_plugins();
            }
        }
    }
}

/// Panics on an id missing from `ACTIONS`: a typo, caught by the first run.
pub fn register(
    cx: &mut App,
    id: &str,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    register_when(cx, id, |_| true, handler)
}

pub(crate) fn register_when(
    cx: &mut App,
    id: &str,
    available: impl Fn(&App) -> bool + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    register_with_context(cx, id, move |_, cx| available(cx), handler)
}

pub(crate) fn register_with_context(
    cx: &mut App,
    id: &str,
    available: impl Fn(Option<&Window>, &App) -> bool + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    let action = *find(id).unwrap_or_else(|| panic!("unknown action {id}"));
    let disabled = move |w: Option<&Window>, cx: &App| (!available(w, cx)).then_some(UNAVAILABLE);
    add(cx, action, disabled, handler)
}

pub(crate) fn register_silent(cx: &mut App, id: &str) -> Registration {
    let action = *find(id).unwrap_or_else(|| panic!("unknown action {id}"));
    add_entry(cx, action, |_, _| Some(UNAVAILABLE), |_, _| {}, true)
}

fn add(
    cx: &mut App,
    action: Action,
    disabled: impl Fn(Option<&Window>, &App) -> Option<&'static str> + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    add_entry(cx, action, disabled, handler, false)
}

fn add_entry(
    cx: &mut App,
    action: Action,
    disabled: impl Fn(Option<&Window>, &App) -> Option<&'static str> + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
    silent: bool,
) -> Registration {
    let handlers = cx.default_global::<Registry>().0.clone();
    let mut h = handlers.borrow_mut();
    h.last += 1;
    let key = h.last;
    h.stack.push(Entry {
        action,
        key,
        window: workspace::window(cx),
        drawn: None,
        handler: Rc::new(handler),
        disabled: Rc::new(disabled),
        silent,
    });
    if action.group == Group::Plugins {
        h.notify_plugins();
    }
    Registration {
        key,
        handlers: Rc::downgrade(&handlers),
    }
}

/// Puts `regs` over every other registration of their ids, as for the tab that came on screen.
pub fn raise(regs: &[Registration], cx: &App) {
    let Some(r) = cx.try_global::<Registry>() else {
        return;
    };
    let mut h = r.0.borrow_mut();
    let mut plugin = false;
    for reg in regs {
        if let Some(i) = h.stack.iter().position(|e| e.key == reg.key) {
            let entry = h.stack.remove(i);
            plugin |= entry.action.group == Group::Plugins;
            h.stack.push(entry);
        }
    }
    if plugin {
        h.notify_plugins();
    }
}

struct Drawn {
    keys: Vec<u64>,
    handlers: Weak<RefCell<Handlers>>,
}

impl Drop for Drawn {
    fn drop(&mut self) {
        if let Some(h) = self.handlers.upgrade() {
            let mut h = h.borrow_mut();
            for entry in &mut h.stack {
                if self.keys.contains(&entry.key) {
                    entry.drawn = entry.drawn.map(|n| n.saturating_sub(1));
                }
            }
        }
    }
}

/// Keeps `all` active while the view `id` is drawn, over any registration that is not.
pub fn while_drawn(all: &[Registration], id: EntityId, window: &mut Window, cx: &mut App) {
    let keys: Vec<u64> = all.iter().map(|r| r.key).collect();
    let handlers = cx.default_global::<Registry>().0.clone();
    window.use_keyed_state(("actions.drawn", id), cx, |_, _| {
        {
            let mut h = handlers.borrow_mut();
            for &key in &keys {
                if let Some(i) = h.stack.iter().position(|e| e.key == key) {
                    let mut entry = h.stack.remove(i);
                    entry.drawn = Some(entry.drawn.unwrap_or(0) + 1);
                    h.stack.push(entry);
                }
            }
        }
        Drawn {
            keys,
            handlers: Rc::downgrade(&handlers),
        }
    });
}

/// Runs `changed` whenever a plugin action is registered, raised or dropped.
pub fn observe_plugins(cx: &mut App, mut changed: impl FnMut(&mut App) + 'static) -> Task<()> {
    let (tx, mut rx) = mpsc::unbounded();
    cx.default_global::<Registry>()
        .0
        .borrow_mut()
        .plugin_watchers
        .push(tx);
    kernel::spawn(cx, async move |cx| {
        while rx.next().await.is_some() {
            while rx.try_recv().is_ok() {}
            cx.update(&mut changed);
        }
    })
}

fn registered(cx: &App, id: &str) -> Option<(Action, Handler, Available, bool)> {
    let h = cx.try_global::<Registry>()?.0.borrow();
    let e = here(&h, cx).find(|e| e.action.id == id)?;
    Some((e.action, e.handler.clone(), e.disabled.clone(), e.silent))
}

/// Those that the window at hand can run, drawn views first, then the rest, latest first.
fn here<'a>(handlers: &'a Handlers, cx: &App) -> impl Iterator<Item = &'a Entry> {
    let window = workspace::window(cx);
    let own = move |e: &&Entry| e.window.is_none() || e.window == window;
    let drawn = handlers
        .stack
        .iter()
        .rev()
        .filter(move |e| own(e) && e.drawn.is_some_and(|n| n > 0));
    let always = handlers
        .stack
        .iter()
        .rev()
        .filter(move |e| own(e) && e.drawn.is_none());
    drawn.chain(always)
}

#[derive(Clone, Copy)]
enum Works {
    Anywhere,
    Uncovered,
    WithTabs,
}

fn scope(id: &str) -> Works {
    if id.starts_with("tab.")
        || id.starts_with("pane.")
        || matches!(id, "tabs.next" | "tabs.prev" | "chat.stop")
    {
        Works::WithTabs
    } else if id.starts_with("tabs.switcher")
        || id.starts_with("session.")
        || id.starts_with("panel.")
        || id.starts_with("nav.")
        || matches!(id, "hints.open" | "find.here" | "menu.customize")
    {
        Works::Uncovered
    } else {
        Works::Anywhere
    }
}

#[derive(Clone, Copy)]
pub(crate) struct GateState {
    pub covered: bool,
    pub tour: bool,
    pub mission: bool,
    pub file_tabs: bool,
}

struct Gate(fn(&Window, &App) -> GateState);

impl Global for Gate {}

pub(crate) fn set_gate(cx: &mut App, gate: fn(&Window, &App) -> GateState) {
    cx.set_global(Gate(gate));
}

fn gate(window: &Window, cx: &App) -> Option<GateState> {
    Some((cx.try_global::<Gate>()?.0)(window, cx))
}

pub(crate) fn on_file_tabs(window: &Window, cx: &App) -> bool {
    gate(window, cx).is_some_and(|s| s.file_tabs)
}

fn allows(id: &str, state: GateState, held: bool) -> bool {
    if state.tour {
        return id == "app.quit";
    }
    match scope(id) {
        Works::Anywhere => true,
        Works::Uncovered => !state.covered,
        Works::WithTabs => {
            !state.covered
                && !held
                && (state.mission
                    || (state.file_tabs
                        && (id.starts_with("tab.") || matches!(id, "tabs.next" | "tabs.prev"))))
        }
    }
}

/// Whether a shortcut for `id` may run in `window` right now.
pub fn works(window: &Window, cx: &App, id: &str) -> bool {
    let Some(state) = gate(window, cx) else {
        return true;
    };
    let held = kit::basis::modal_held(window.window_handle().window_id(), cx);
    allows(id, state, held)
}

/// Runs `id` from a key binding or menu bar item when this window allows it.
pub fn press(window: &mut Window, cx: &mut App, id: &str) {
    if works(window, cx, id) {
        dispatch(window, cx, id);
    }
}

/// Every action in list order and whether one is registered.
pub fn all(cx: &App) -> Vec<(Action, bool)> {
    all_in(None, cx)
        .into_iter()
        .map(|(a, disabled)| (a, disabled.is_none()))
        .collect()
}

pub(crate) fn all_in(window: Option<&Window>, cx: &App) -> Vec<(Action, Option<&'static str>)> {
    let state = window.and_then(|w| gate(w, cx));
    let allowed = |id: &str| state.is_none_or(|s| allows(id, s, false));
    let shown = |a: &Action| {
        if !allowed(a.id) {
            return (*a, Some(UNAVAILABLE));
        }
        registered(cx, a.id).map_or((*a, Some(UNAVAILABLE)), |(r, _, disabled, _)| {
            (r, disabled(window, cx))
        })
    };
    let mut all: Vec<_> = ACTIONS.iter().map(shown).collect();
    if let Some(r) = cx.try_global::<Registry>() {
        let mut seen = BTreeSet::new();
        let h = r.0.borrow();
        all.extend(
            here(&h, cx)
                .filter(|e| e.action.group == Group::Plugins && seen.insert(e.action.id))
                .map(|e| {
                    let off = (!allowed(e.action.id))
                        .then_some(UNAVAILABLE)
                        .or_else(|| (e.disabled)(window, cx));
                    (e.action, off)
                }),
        );
    }
    all
}

/// Whether a handler ran.
pub fn run(window: &mut Window, cx: &mut App, id: &str) -> bool {
    let Some((_, f, disabled, _)) = registered(cx, id) else {
        return false;
    };
    if disabled(Some(window), cx).is_some() {
        return false;
    }
    f(window, cx);
    true
}

/// Runs `id`, or says why it is unavailable; silent stand-ins stay quiet.
pub fn dispatch(window: &mut Window, cx: &mut App, id: &str) {
    let Some((action, f, disabled, silent)) = registered(cx, id) else {
        let title = find(id).map_or(id, |a| a.title);
        return kernel::activity::say(format!("{title} is not available yet"), false, cx);
    };
    match disabled(Some(window), cx) {
        None => f(window, cx),
        Some(_) if silent => {}
        Some(why) => kernel::activity::say(format!("{}: {why}", action.title), false, cx),
    }
}

/// Lets key bindings and menu items reach `press` through `Run`.
pub fn init(cx: &mut App) {
    cx.on_action(|a: &Run, cx| {
        let id = a.0;
        if let Some(window) = crate::shell::main_window(cx) {
            // The window is still dispatching the key: run once it is free.
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| press(window, cx, id))
                    .ok();
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::TestAppContext;

    use super::*;

    fn counter(n: &Rc<Cell<u32>>) -> impl Fn(&mut Window, &mut App) + 'static {
        let n = n.clone();
        move |_, _| n.set(n.get() + 1)
    }

    #[gpui_kit::test]
    fn runs_a_registered_action_and_unregisters_it(cx: &mut TestAppContext) {
        let ran = Rc::new(Cell::new(0));
        let cx = cx.add_empty_window();
        let off = cx.update(|_, cx| register(cx, "file.goto", counter(&ran)));
        assert!(cx.update(|w, cx| run(w, cx, "file.goto")));
        drop(off);
        assert!(!cx.update(|w, cx| run(w, cx, "file.goto")));
        assert_eq!(ran.get(), 1);
    }

    #[gpui_kit::test]
    fn run_skips_disabled_actions(cx: &mut TestAppContext) {
        let ran = Rc::new(Cell::new(0));
        let cx = cx.add_empty_window();
        let _off = cx.update(|_, cx| register_when(cx, "file.edit", |_| false, counter(&ran)));
        let _ctx = cx.update(|_, cx| {
            register_with_context(cx, "file.run", |w, _| w.is_none(), counter(&ran))
        });
        let _plugin = cx.update(|_, cx| {
            register_plugin_when(
                cx,
                "plugin.demo.blocked",
                "Demo · Blocked",
                |_| Some("Blocked"),
                counter(&ran),
            )
        });
        for id in ["file.edit", "file.run", "plugin.demo.blocked"] {
            assert!(!cx.update(|w, cx| run(w, cx, id)), "{id}");
        }
        assert_eq!(ran.get(), 0);
    }

    #[gpui_kit::test]
    fn the_latest_registration_wins_and_dropping_it_restores_the_previous(cx: &mut TestAppContext) {
        let (main, mr) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let cx = cx.add_empty_window();
        let _main = cx.update(|_, cx| register(cx, "diff.next", counter(&main)));
        let over = cx.update(|_, cx| register(cx, "diff.next", counter(&mr)));
        cx.update(|w, cx| run(w, cx, "diff.next"));
        drop(over);
        cx.update(|w, cx| run(w, cx, "diff.next"));
        assert_eq!((main.get(), mr.get()), (1, 1));
    }

    #[gpui_kit::test]
    fn a_raised_registration_wins_again(cx: &mut TestAppContext) {
        let (a, b) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let cx = cx.add_empty_window();
        let first = cx.update(|_, cx| register(cx, "diff.next", counter(&a)));
        let _second = cx.update(|_, cx| register(cx, "diff.next", counter(&b)));
        cx.update(|w, cx| {
            raise(std::slice::from_ref(&first), cx);
            run(w, cx, "diff.next")
        });
        assert_eq!((a.get(), b.get()), (1, 0));
    }

    #[gpui_kit::test]
    fn an_earlier_registration_dropped_first_stays_gone(cx: &mut TestAppContext) {
        let (a, b) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let cx = cx.add_empty_window();
        let first = cx.update(|_, cx| register(cx, "nav.back", counter(&a)));
        let second = cx.update(|_, cx| register(cx, "nav.back", counter(&b)));
        drop(first);
        cx.update(|w, cx| run(w, cx, "nav.back"));
        drop(second);
        assert!(!cx.update(|w, cx| run(w, cx, "nav.back")));
        assert_eq!((a.get(), b.get()), (0, 1));
    }

    #[gpui_kit::test]
    #[should_panic(expected = "unknown action nope")]
    fn rejects_unknown_ids(cx: &mut TestAppContext) {
        assert!(find("search.everywhere").is_some());
        cx.update(|cx| drop(register(cx, "nope", |_, _| {})));
    }

    #[gpui_kit::test]
    fn lists_every_action_and_whether_it_can_run(cx: &mut TestAppContext) {
        let _r = cx.update(|cx| register(cx, "vcs.fetch", |_, _| {}));
        let all = cx.update(|cx| all(cx));
        assert_eq!(all.len(), ACTIONS.len());
        let get = |id| *all.iter().find(|(a, _)| a.id == id).unwrap();
        assert_eq!(get("vcs.fetch"), (*find("vcs.fetch").unwrap(), true));
        assert_eq!(get("vcs.prune"), (*find("vcs.prune").unwrap(), false));
    }

    #[test]
    fn ids_are_unique() {
        for (i, a) in ACTIONS.iter().enumerate() {
            assert!(ACTIONS[..i].iter().all(|b| b.id != a.id), "{}", a.id);
        }
        for removed in [
            "panel.chats",
            "panel.compare",
            "panel.events",
            "panel.projectTab",
        ] {
            assert!(find(removed).is_none(), "{removed} should be removed");
        }
        for (old, new) in detached_core::settings::MOVED {
            assert!(find(old).is_none(), "{old} is still a live action");
            assert!(find(new).is_some(), "{new} is not a live action");
        }
    }

    #[gpui_kit::test]
    fn observe_plugins_fires_on_plugin_register_raise_and_drop_only(cx: &mut TestAppContext) {
        let seen = Rc::new(Cell::new(0));
        let count = seen.clone();
        let _watch = cx.update(|cx| observe_plugins(cx, move |_| count.set(count.get() + 1)));

        let builtin = cx.update(|cx| register(cx, "file.goto", |_, _| {}));
        cx.run_until_parked();
        assert_eq!(seen.get(), 0);
        cx.update(|cx| raise(std::slice::from_ref(&builtin), cx));
        cx.run_until_parked();
        assert_eq!(seen.get(), 0);
        drop(builtin);
        cx.run_until_parked();
        assert_eq!(seen.get(), 0);

        let plugin =
            cx.update(|cx| register_plugin(cx, "plugin.demo.open", "Demo · Open", |_, _| {}));
        cx.run_until_parked();
        assert_eq!(seen.get(), 1);
        cx.update(|cx| raise(std::slice::from_ref(&plugin), cx));
        cx.run_until_parked();
        assert_eq!(seen.get(), 2);
        drop(plugin);
        cx.run_until_parked();
        assert_eq!(seen.get(), 3);
    }
}
