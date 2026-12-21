//! Every action of docs/KEYMAP.md; the vertical owning an action's behavior registers its handler.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::{Rc, Weak};
use std::sync::{LazyLock, Mutex};

use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedSender};
use gpui_kit::{App, Global, Task, Window};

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

/// Append-only. The palette and menus list unregistered actions too, by these titles.
pub const ACTIONS: &[Action] = &[
    a("search.everywhere", "Search Everywhere", Group::Search),
    a("file.goto", "Go to File", Group::Search),
    a("find.inFiles", "Find in Files", Group::Search),
    a("action.find", "Find Action", Group::Search),
    a("file.recent", "Recent Files", Group::Navigate),
    a("editor.gotoLine", "Go to Line", Group::Navigate),
    a("file.save", "Save", Group::View),
    a("nav.back", "Back", Group::Navigate),
    a("nav.forward", "Forward", Group::Navigate),
    a("panel.project", "Project Tree", Group::View),
    a("vcs.update", "Update Project (Pull)", Group::Vcs),
    a("vcs.popup", "VCS Operations", Group::Vcs),
    a("vcs.fetch", "Fetch", Group::Vcs),
    a("vcs.fetchAll", "Fetch All Repositories", Group::Vcs),
    a("vcs.pullAll", "Pull All Repositories", Group::Vcs),
    a("vcs.checkout", "Checkout Branch…", Group::Vcs),
    a("vcs.newBranch", "New Branch…", Group::Vcs),
    a("vcs.deleteBranch", "Delete Branch…", Group::Vcs),
    a("vcs.prune", "Prune Remote Branches", Group::Vcs),
    a("vcs.pruneAll", "Prune All Repositories", Group::Vcs),
    a("diff.show", "Show Diff", Group::Diff),
    a("diff.next", "Next Change", Group::Diff),
    a("diff.prev", "Previous Change", Group::Diff),
    a("app.settings", "Settings…", Group::View),
    a("panel.log", "Git Log", Group::View),
    a("panel.mergeRequests", "Merge Requests", Group::View),
    a("panel.pipelines", "Pipelines", Group::View),
    a("vcs.fileHistory", "Show History for File", Group::Vcs),
    a(
        "vcs.lineHistory",
        "Show History for Selected Lines",
        Group::Vcs,
    ),
    a("mr.create", "Create Merge Request…", Group::Vcs),
    a("pipeline.run", "Run Pipeline…", Group::Vcs),
    a("markdown.preview", "Toggle Markdown Preview", Group::View),
    a("panel.terminal", "Terminal", Group::View),
    a("panel.terminalLocal", "New Local Terminal", Group::View),
    a("agent.chat", "New chat", Group::View),
    a("panel.council", "Council", Group::View),
    a("panel.docs", "Docs", Group::View),
    a("panel.processes", "Processes", Group::View),
    a("tabs.next", "Next Tab", Group::View),
    a("tabs.prev", "Previous Tab", Group::View),
    a("session.new", "New Session…", Group::View),
    a("session.adopt", "Adopt Worktrees…", Group::View),
    a("session.addRepo", "Add Repository…", Group::View),
    a("session.archiveCurrent", "Archive Session…", Group::View),
    a("session.rename", "Rename Session…", Group::View),
    a("session.archive", "Session Archive", Group::View),
    a("panel.sessions", "Show or Hide Sessions", Group::View),
    a("panel.changes", "Changes", Group::View),
    a("room.preview", "Preview", Group::View),
    a("room.council", "Council Findings", Group::View),
    a("room.processes", "Processes & Files", Group::View),
    a("chat.workers", "Workers board", Group::View),
    a("session.switch", "Switch Session or Tab", Group::View),
    a("waiting.show", "Needs you", Group::View),
    a("session.next", "Next Session", Group::View),
    a("session.prev", "Previous Session", Group::View),
    a("tabs.switcher", "Switch Tab", Group::View),
    a("tabs.switcherBack", "Switch Tab Backward", Group::View),
    a("pane.splitRight", "Split Right", Group::View),
    a("pane.splitDown", "Split Down", Group::View),
    a("pane.next", "Focus Next Pane", Group::View),
    a("pane.prev", "Focus Previous Pane", Group::View),
    a("pane.maximize", "Maximize or Restore Pane", Group::View),
    a("pane.close", "Close Pane", Group::View),
    a("tab.close", "Close Tab", Group::View),
    a("pane.focusLeft", "Focus Pane Left", Group::View),
    a("pane.resizeLeft", "Resize Pane Left", Group::View),
    a("tab.moveLeft", "Move Tab Left", Group::View),
    a("pane.focusRight", "Focus Pane Right", Group::View),
    a("pane.resizeRight", "Resize Pane Right", Group::View),
    a("tab.moveRight", "Move Tab Right", Group::View),
    a("pane.focusUp", "Focus Pane Up", Group::View),
    a("pane.resizeUp", "Resize Pane Up", Group::View),
    a("tab.moveUp", "Move Tab Up", Group::View),
    a("pane.focusDown", "Focus Pane Down", Group::View),
    a("pane.resizeDown", "Resize Pane Down", Group::View),
    a("tab.moveDown", "Move Tab Down", Group::View),
    a("panel.events", "Events", Group::View),
    a("panel.repositories", "Repositories", Group::View),
    a("panel.overview", "Overview", Group::View),
    a("panel.review", "Review", Group::View),
    a("panel.rightRail", "Show or Hide Right Rail", Group::View),
    a("text.increase", "Increase Text Size", Group::View),
    a("text.decrease", "Decrease Text Size", Group::View),
    a("text.reset", "Reset Text Size", Group::View),
    a("session.chatOnly", "Chat Only", Group::View),
    a("peek.toggle", "Quick Look / Peek", Group::View),
    a("mission.new", "New mission", Group::View),
    a("review.merge", "Accept & Merge", Group::Vcs),
    a("review.confirm", "Confirm Acceptance", Group::Vcs),
    a("review.next", "Next in Review", Group::Navigate),
    a("review.prev", "Previous in Review", Group::Navigate),
    a("review.rework", "Rework via Diff Notes", Group::Vcs),
    a("review.skip", "Skip in Review", Group::Navigate),
    a("workspace.switch", "Switch Workspace or Host", Group::View),
    a("remote.connect", "Connect to a Host…", Group::View),
    a("ports.open", "Ports", Group::View),
    a("hints.open", "Show Navigation Labels", Group::Navigate),
    a("keymap.sheet", "Keyboard Shortcuts", Group::View),
    a("chat.stop", "Stop Agent", Group::View),
    a("file.reveal", crate::files::REVEAL_LABEL, Group::Navigate),
    a("app.quit", "Quit", Group::View),
    a("agent.chatInRepo", "New chat in a repo…", Group::View),
    a("room.ci", "CI", Group::View),
    a("tour.welcome", "Show welcome tour", Group::View),
    a("tour.whatsNew", "What's new", Group::View),
    a("panel.jira", "Issues", Group::View),
    a(
        "jira.board.up",
        "Previous Card on Jira Board",
        Group::Navigate,
    ),
    a(
        "jira.board.down",
        "Next Card on Jira Board",
        Group::Navigate,
    ),
    a(
        "jira.board.left",
        "Previous Column on Jira Board",
        Group::Navigate,
    ),
    a(
        "jira.board.right",
        "Next Column on Jira Board",
        Group::Navigate,
    ),
    a(
        "jira.board.open",
        "Open Selected Jira Card",
        Group::Navigate,
    ),
    a("jira.board.moveLeft", "Move Jira Card Left", Group::Vcs),
    a("jira.board.moveRight", "Move Jira Card Right", Group::Vcs),
    a("settings.project", "Project Settings…", Group::View),
    a("panel.usage", "Usage", Group::View),
    a("extDoc.attach", "Attach Document to Chat", Group::View),
    a("terminal.selectAll", "Select All in Terminal", Group::View),
    a(
        "terminal.fontIncrease",
        "Increase Terminal Font Size",
        Group::View,
    ),
    a(
        "terminal.fontDecrease",
        "Decrease Terminal Font Size",
        Group::View,
    ),
    a(
        "terminal.fontReset",
        "Reset Terminal Font Size",
        Group::View,
    ),
    a("terminal.find", "Find in Terminal", Group::Search),
    a("terminal.findNext", "Find Next in Terminal", Group::Search),
    a(
        "terminal.findPrev",
        "Find Previous in Terminal",
        Group::Search,
    ),
    a("terminal.rename", "Rename Terminal Tab", Group::View),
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
    register(cx, intern(id), intern(title), Group::Plugins, handler)
}

pub(crate) fn register_plugin_when(
    cx: &mut App,
    id: &str,
    title: &str,
    disabled: impl Fn(&App) -> Option<&'static str> + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    register_with_reason(
        cx,
        intern(id),
        intern(title),
        Group::Plugins,
        move |_, cx| disabled(cx),
        handler,
    )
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

#[derive(Default)]
struct Handlers {
    last: u64,
    /// Latest last; the latest registration of an id is the one that runs.
    stack: Vec<(Action, u64, Handler, Available)>,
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
            if let Some(i) = h.stack.iter().position(|(_, key, ..)| *key == self.key) {
                let (action, ..) = h.stack.remove(i);
                if action.group == Group::Plugins {
                    h.notify_plugins();
                }
            }
        }
    }
}

/// Panics on an id missing from `ACTIONS`: a typo, caught by the first run.
pub fn register(
    cx: &mut App,
    id: &'static str,
    title: &'static str,
    group: Group,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    register_when(cx, id, title, group, |_| true, handler)
}

pub(crate) fn register_when(
    cx: &mut App,
    id: &'static str,
    title: &'static str,
    group: Group,
    available: impl Fn(&App) -> bool + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    register_with_context(cx, id, title, group, move |_, cx| available(cx), handler)
}

pub(crate) fn register_with_context(
    cx: &mut App,
    id: &'static str,
    title: &'static str,
    group: Group,
    available: impl Fn(Option<&Window>, &App) -> bool + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    register_with_reason(
        cx,
        id,
        title,
        group,
        move |window, cx| (!available(window, cx)).then_some(UNAVAILABLE),
        handler,
    )
}

fn register_with_reason(
    cx: &mut App,
    id: &'static str,
    title: &'static str,
    group: Group,
    disabled: impl Fn(Option<&Window>, &App) -> Option<&'static str> + 'static,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> Registration {
    assert!(
        find(id).is_some() || group == Group::Plugins && plugin_id(id).is_some(),
        "unknown action {id}"
    );
    let handlers = cx.default_global::<Registry>().0.clone();
    let mut h = handlers.borrow_mut();
    h.last += 1;
    let key = h.last;
    h.stack.push((
        Action { id, title, group },
        key,
        Rc::new(handler),
        Rc::new(disabled),
    ));
    if group == Group::Plugins {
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
        if let Some(i) = h.stack.iter().position(|(_, key, ..)| *key == reg.key) {
            let entry = h.stack.remove(i);
            plugin |= entry.0.group == Group::Plugins;
            h.stack.push(entry);
        }
    }
    if plugin {
        h.notify_plugins();
    }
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

fn registered(cx: &App, id: &str) -> Option<(Action, Handler, Available)> {
    let h = cx.try_global::<Registry>()?.0.borrow();
    let (a, _, f, available) = h.stack.iter().rev().find(|(a, ..)| a.id == id)?;
    Some((*a, f.clone(), available.clone()))
}

/// Every action in list order, as its latest registration titles it, and whether one is registered.
pub fn all(cx: &App) -> Vec<(Action, bool)> {
    all_in(None, cx)
        .into_iter()
        .map(|(a, disabled)| (a, disabled.is_none()))
        .collect()
}

pub(crate) fn all_in(window: Option<&Window>, cx: &App) -> Vec<(Action, Option<&'static str>)> {
    let shown = |a: &Action| {
        registered(cx, a.id).map_or((*a, Some(UNAVAILABLE)), |(r, _, disabled)| {
            (r, disabled(window, cx))
        })
    };
    let mut all: Vec<_> = ACTIONS.iter().map(shown).collect();
    if let Some(r) = cx.try_global::<Registry>() {
        let mut seen = BTreeSet::new();
        let h = r.0.borrow();
        all.extend(
            h.stack
                .iter()
                .rev()
                .filter(|(a, ..)| a.group == Group::Plugins && seen.insert(a.id))
                .map(|(a, _, _, disabled)| (*a, disabled(window, cx))),
        );
    }
    all
}

/// Whether a handler ran.
pub fn run(window: &mut Window, cx: &mut App, id: &str) -> bool {
    registered(cx, id).map(|(_, f, _)| f(window, cx)).is_some()
}

/// Runs `id`, or says in the status bar that it is not available.
pub fn dispatch(window: &mut Window, cx: &mut App, id: &str) {
    if !run(window, cx, id) {
        let title = find(id).map_or(id, |a| a.title);
        kernel::activity::say(format!("{title} is not available yet"), false, cx);
    }
}

/// Lets key bindings and menu items reach `dispatch` through `Run`.
pub fn init(cx: &mut App) {
    cx.on_action(|a: &Run, cx| {
        let id = a.0;
        if let Some(window) = crate::shell::main_window(cx) {
            // The window is still dispatching the key: run once it is free.
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| dispatch(window, cx, id))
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

    fn reg(
        cx: &mut App,
        id: &'static str,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Registration {
        register(cx, id, "Title", Group::View, f)
    }

    fn counter(n: &Rc<Cell<u32>>) -> impl Fn(&mut Window, &mut App) + 'static {
        let n = n.clone();
        move |_, _| n.set(n.get() + 1)
    }

    #[gpui_kit::test]
    fn runs_a_registered_action_and_unregisters_it(cx: &mut TestAppContext) {
        let ran = Rc::new(Cell::new(0));
        let cx = cx.add_empty_window();
        let off = cx.update(|_, cx| reg(cx, "file.goto", counter(&ran)));
        assert!(cx.update(|w, cx| run(w, cx, "file.goto")));
        drop(off);
        assert!(!cx.update(|w, cx| run(w, cx, "file.goto")));
        assert_eq!(ran.get(), 1);
    }

    #[gpui_kit::test]
    fn the_latest_registration_wins_and_dropping_it_restores_the_previous(cx: &mut TestAppContext) {
        let (main, mr) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let cx = cx.add_empty_window();
        let _main = cx.update(|_, cx| reg(cx, "diff.next", counter(&main)));
        let over = cx.update(|_, cx| reg(cx, "diff.next", counter(&mr)));
        cx.update(|w, cx| run(w, cx, "diff.next"));
        drop(over);
        cx.update(|w, cx| run(w, cx, "diff.next"));
        assert_eq!((main.get(), mr.get()), (1, 1));
    }

    #[gpui_kit::test]
    fn a_raised_registration_wins_again(cx: &mut TestAppContext) {
        let (a, b) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let cx = cx.add_empty_window();
        let first = cx.update(|_, cx| reg(cx, "diff.next", counter(&a)));
        let _second = cx.update(|_, cx| reg(cx, "diff.next", counter(&b)));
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
        let first = cx.update(|_, cx| reg(cx, "nav.back", counter(&a)));
        let second = cx.update(|_, cx| reg(cx, "nav.back", counter(&b)));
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
        cx.update(|cx| drop(reg(cx, "nope", |_, _| {})));
    }

    #[gpui_kit::test]
    fn lists_every_action_by_its_registered_title(cx: &mut TestAppContext) {
        let _r =
            cx.update(|cx| register(cx, "vcs.fetch", "Fetch Repo", Group::Navigate, |_, _| {}));
        let all = cx.update(|cx| all(cx));
        assert_eq!(all.len(), ACTIONS.len());
        let get = |id| *all.iter().find(|(a, _)| a.id == id).unwrap();
        assert_eq!(
            get("vcs.fetch"),
            (a("vcs.fetch", "Fetch Repo", Group::Navigate), true)
        );
        assert_eq!(get("vcs.prune"), (*find("vcs.prune").unwrap(), false));
    }

    #[test]
    fn ids_are_unique() {
        for (i, a) in ACTIONS.iter().enumerate() {
            assert!(ACTIONS[..i].iter().all(|b| b.id != a.id), "{}", a.id);
        }
        for removed in ["panel.chats", "panel.compare", "panel.projectTab"] {
            assert!(find(removed).is_none(), "{removed} should be removed");
        }
    }

    #[gpui_kit::test]
    fn observe_plugins_fires_on_plugin_register_raise_and_drop_only(cx: &mut TestAppContext) {
        let seen = Rc::new(Cell::new(0));
        let count = seen.clone();
        let _watch = cx.update(|cx| observe_plugins(cx, move |_| count.set(count.get() + 1)));

        let builtin = cx.update(|cx| reg(cx, "file.goto", |_, _| {}));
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
