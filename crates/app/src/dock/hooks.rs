//! Registration hooks filled by higher verticals and the shell so the dock never reaches up.

use std::collections::HashMap;
use std::path::PathBuf;

use futures::channel::oneshot::{Receiver, channel};
use gpui_kit::base::dock::NodeId;
use gpui_kit::{AnyElement, AnyWindowHandle, App, FocusHandle, Global, SharedString, Task, Window};
use kernel::calls::ScopeId;
use kit::controls::Menu;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostView {
    Overview,
    Session,
    Other,
}

#[derive(Clone, Copy)]
pub(crate) struct ShellHost {
    pub enter_session: fn(&mut Window, &mut App),
    pub active_view: fn(&App) -> Option<HostView>,
    pub main_window: fn(&App) -> Option<AnyWindowHandle>,
    pub show: fn(&mut App) -> Task<()>,
}

#[derive(Clone, Copy)]
pub(crate) struct ClosePolicy {
    pub quits_on_close: fn(&App) -> bool,
    pub stay_on_close: fn(&mut App),
}

#[derive(Clone, Copy)]
pub(crate) struct PathReveal {
    pub bind: fn(&FocusHandle, PathBuf, &mut App),
    pub unbind: fn(&FocusHandle, &mut App),
    pub items: fn(Menu, &str, &App) -> Menu,
}

/// What stands in the panel's first strip before its tabs and after them.
#[derive(Clone, Copy)]
pub(crate) struct StripEnds {
    pub lead: fn(&Window, &App) -> Option<AnyElement>,
    pub trail: fn(&App) -> Option<AnyElement>,
}

#[derive(Clone, Copy)]
pub(crate) struct TerminalBelow {
    pub shell_folder: fn(Option<String>, &mut App) -> Option<String>,
    pub open_below: fn(String, &mut Window, &mut App),
    pub catch_up: fn(&mut Window, &mut App),
}

pub(crate) type CheckoutCallback = Box<dyn FnOnce(String, &mut Window, &mut App)>;
pub(crate) type CheckoutPicker = fn(&'static str, bool, CheckoutCallback, &mut Window, &mut App);
pub(crate) type NewTabBuilder = fn(Menu, PaneTarget, &mut App) -> Menu;
/// The workspace, the mission, the folder and the number of a chat on screen.
pub(crate) type SeenChat = (ScopeId, String, String, u32);
pub(crate) type ChatVisibilityFn = fn(&[SeenChat], &mut App);
pub(crate) type LiveWorkFn = fn(Option<&ScopeId>, &App) -> Vec<String>;
pub(crate) type FocusBlockerFn = fn(&App) -> bool;
/// What is asked before work or changes go. `Ok(true)` is `keep`, the button that loses nothing.
pub(crate) struct Question {
    pub title: &'static str,
    pub says: String,
    pub go: SharedString,
    pub keep: Option<&'static str>,
}
pub(crate) type AskFn = fn(Question, &mut Window, &mut App) -> Receiver<bool>;
/// Whether the page in sight shows the file itself, so that the mission need not come forward.
pub(crate) type FilePageFn = fn(&kernel::doc::Doc, &mut Window, &mut App) -> bool;
pub(crate) type AppOpenerFn = fn(&mut Window, &mut App);
pub(crate) type ShowMrFn = fn(&mut App, &mut Window, String, u64);

#[derive(Clone, Copy)]
pub(crate) struct PaneTarget {
    node: NodeId,
}

impl PaneTarget {
    pub(super) fn new(node: NodeId) -> Self {
        Self { node }
    }

    pub(crate) fn focus(self, window: &mut Window, cx: &mut App) {
        super::panes::click(self.node, window, cx);
    }
}

#[derive(Default)]
struct Hooks {
    shell: Option<ShellHost>,
    close_policy: Option<ClosePolicy>,
    path_reveal: Option<PathReveal>,
    strip_ends: Option<StripEnds>,
    terminal_below: Option<TerminalBelow>,
    checkout_picker: Option<CheckoutPicker>,
    chat_visibility: Option<ChatVisibilityFn>,
    file_page: Option<FilePageFn>,
    show_mr: Option<ShowMrFn>,
    ask: Option<AskFn>,
    live_work: Vec<(&'static str, LiveWorkFn)>,
    focus_blockers: Vec<(&'static str, FocusBlockerFn)>,
    openers: HashMap<&'static str, AppOpenerFn>,
    new_tab: Vec<(&'static str, i32, NewTabBuilder)>,
}

impl Global for Hooks {}

pub(crate) fn register_shell_host(cx: &mut App, host: ShellHost) {
    cx.default_global::<Hooks>().shell = Some(host);
}

pub(crate) fn register_close_policy(cx: &mut App, policy: ClosePolicy) {
    cx.default_global::<Hooks>().close_policy = Some(policy);
}

pub(crate) fn register_path_reveal(cx: &mut App, reveal: PathReveal) {
    cx.default_global::<Hooks>().path_reveal = Some(reveal);
}

pub(crate) fn register_strip_ends(cx: &mut App, ends: StripEnds) {
    cx.default_global::<Hooks>().strip_ends = Some(ends);
}

pub(crate) fn register_file_page(cx: &mut App, page: FilePageFn) {
    cx.default_global::<Hooks>().file_page = Some(page);
}

pub(crate) fn register_show_mr(cx: &mut App, show: ShowMrFn) {
    cx.default_global::<Hooks>().show_mr = Some(show);
}

pub(crate) fn show_mr(repo: String, number: u64, window: &mut Window, cx: &mut App) {
    if let Some(show) = cx.try_global::<Hooks>().and_then(|h| h.show_mr) {
        show(cx, window, repo, number);
    }
}

pub(crate) fn register_ask(cx: &mut App, ask: AskFn) {
    cx.default_global::<Hooks>().ask = Some(ask);
}

/// Without a sheet to ask in, the answer is a no.
pub(super) fn ask(question: Question, window: &mut Window, cx: &mut App) -> Receiver<bool> {
    match cx.try_global::<Hooks>().and_then(|h| h.ask) {
        Some(ask) => ask(question, window, cx),
        None => channel().1,
    }
}

pub(super) fn on_file_page(doc: &kernel::doc::Doc, window: &mut Window, cx: &mut App) -> bool {
    let page = cx.try_global::<Hooks>().and_then(|h| h.file_page);
    page.is_some_and(|page| page(doc, window, cx))
}

pub(crate) fn register_terminal_below(cx: &mut App, below: TerminalBelow) {
    cx.default_global::<Hooks>().terminal_below = Some(below);
}

pub(crate) fn register_checkout_picker(cx: &mut App, picker: CheckoutPicker) {
    cx.default_global::<Hooks>().checkout_picker = Some(picker);
}

pub(crate) fn register_chat_visibility(cx: &mut App, hook: ChatVisibilityFn) {
    cx.default_global::<Hooks>().chat_visibility = Some(hook);
}

pub(crate) fn register_live_work(cx: &mut App, id: &'static str, provider: LiveWorkFn) {
    let list = &mut cx.default_global::<Hooks>().live_work;
    list.retain(|(key, _)| *key != id);
    list.push((id, provider));
}

pub(crate) fn register_focus_blocker(cx: &mut App, id: &'static str, blocked: FocusBlockerFn) {
    let list = &mut cx.default_global::<Hooks>().focus_blockers;
    list.retain(|(key, _)| *key != id);
    list.push((id, blocked));
}

pub(crate) fn register_opener(cx: &mut App, name: &'static str, open: AppOpenerFn) {
    cx.default_global::<Hooks>().openers.insert(name, open);
}

pub(crate) fn register_new_tab(cx: &mut App, id: &'static str, order: i32, builder: NewTabBuilder) {
    let list = &mut cx.default_global::<Hooks>().new_tab;
    list.retain(|(key, _, _)| *key != id);
    list.push((id, order, builder));
    list.sort_by_key(|(_, order, _)| *order);
}

pub(crate) fn enter_session(window: &mut Window, cx: &mut App) {
    if let Some(host) = cx.try_global::<Hooks>().and_then(|h| h.shell) {
        (host.enter_session)(window, cx);
    }
}

pub(super) fn active_view(cx: &App) -> Option<HostView> {
    let host = cx.try_global::<Hooks>()?.shell?;
    (host.active_view)(cx)
}

pub(super) fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    let host = cx.try_global::<Hooks>()?.shell?;
    (host.main_window)(cx)
}

pub(super) fn show_window(cx: &mut App) -> Task<()> {
    match cx.try_global::<Hooks>().and_then(|h| h.shell) {
        Some(host) => (host.show)(cx),
        None => Task::ready(()),
    }
}

pub(super) fn quits_on_close(cx: &App) -> bool {
    cx.try_global::<Hooks>()
        .and_then(|h| h.close_policy)
        .is_none_or(|p| (p.quits_on_close)(cx))
}

pub(super) fn stay_on_close(cx: &mut App) {
    if let Some(policy) = cx.try_global::<Hooks>().and_then(|h| h.close_policy) {
        (policy.stay_on_close)(cx);
    }
}

pub(super) fn bind_reveal(focus: &FocusHandle, path: PathBuf, cx: &mut App) {
    if let Some(reveal) = cx.try_global::<Hooks>().and_then(|h| h.path_reveal) {
        (reveal.bind)(focus, path, cx);
    }
}

pub(super) fn unbind_reveal(focus: &FocusHandle, cx: &mut App) {
    if let Some(reveal) = cx.try_global::<Hooks>().and_then(|h| h.path_reveal) {
        (reveal.unbind)(focus, cx);
    }
}

/// Adds to a tab's menu what can be done with the file at `path`.
pub(super) fn path_items(menu: Menu, path: &str, cx: &App) -> Menu {
    match cx.try_global::<Hooks>().and_then(|h| h.path_reveal) {
        Some(reveal) => (reveal.items)(menu, path, cx),
        None => menu,
    }
}

pub(super) fn strip_ends(cx: &App) -> Option<StripEnds> {
    cx.try_global::<Hooks>()?.strip_ends
}

pub(super) fn shell_folder(cwd: Option<String>, cx: &mut App) -> Option<String> {
    let below = cx.try_global::<Hooks>()?.terminal_below?;
    (below.shell_folder)(cwd, cx)
}

pub(super) fn open_below(cwd: String, window: &mut Window, cx: &mut App) {
    if let Some(below) = cx.try_global::<Hooks>().and_then(|h| h.terminal_below) {
        (below.open_below)(cwd, window, cx);
    }
}

pub(super) fn catch_up_terminals(window: &mut Window, cx: &mut App) {
    if let Some(below) = cx.try_global::<Hooks>().and_then(|h| h.terminal_below) {
        (below.catch_up)(window, cx);
    }
}

pub(super) fn choose_checkout(
    title: &'static str,
    writes: bool,
    f: CheckoutCallback,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(picker) = cx.try_global::<Hooks>().and_then(|h| h.checkout_picker) {
        picker(title, writes, f, window, cx);
    }
}

pub(super) fn chat_visibility(shown: &[SeenChat], cx: &mut App) {
    if let Some(hook) = cx.try_global::<Hooks>().and_then(|h| h.chat_visibility) {
        hook(shown, cx);
    }
}

pub(super) fn live_work(scope: Option<&ScopeId>, cx: &App) -> Vec<String> {
    cx.try_global::<Hooks>().map_or_else(Vec::new, |h| {
        h.live_work
            .iter()
            .flat_map(|(_, provider)| provider(scope, cx))
            .collect()
    })
}

/// Whether something over the page has the keyboard.
pub(crate) fn focus_blocked(cx: &App) -> bool {
    cx.try_global::<Hooks>()
        .is_some_and(|h| h.focus_blockers.iter().any(|(_, blocked)| blocked(cx)))
}

pub(super) fn opener(name: &str, cx: &App) -> Option<AppOpenerFn> {
    cx.try_global::<Hooks>()?.openers.get(name).copied()
}

pub(super) fn build_new_tab_menu(menu: Menu, node: NodeId, cx: &mut App) -> Menu {
    let target = PaneTarget::new(node);
    let parts = cx.default_global::<Hooks>().new_tab.clone();
    parts
        .into_iter()
        .fold(menu, |menu, (_, _, build)| build(menu, target, cx))
}

#[cfg(test)]
pub(crate) fn missing_hooks(cx: &App) -> Vec<&'static str> {
    let Some(Hooks {
        shell,
        close_policy,
        path_reveal,
        strip_ends,
        terminal_below,
        checkout_picker,
        chat_visibility,
        file_page,
        show_mr,
        ask,
        live_work,
        focus_blockers,
        openers,
        new_tab,
    }) = cx.try_global::<Hooks>()
    else {
        return vec!["hooks"];
    };
    [
        ("shell", shell.is_some()),
        ("close_policy", close_policy.is_some()),
        ("path_reveal", path_reveal.is_some()),
        ("strip_ends", strip_ends.is_some()),
        ("terminal_below", terminal_below.is_some()),
        ("checkout_picker", checkout_picker.is_some()),
        ("chat_visibility", chat_visibility.is_some()),
        ("file_page", file_page.is_some()),
        ("show_mr", show_mr.is_some()),
        ("ask", ask.is_some()),
        ("live_work", !live_work.is_empty()),
        ("focus_blockers", !focus_blockers.is_empty()),
        ("opener:terminal", openers.contains_key("terminal")),
        ("new_tab", !new_tab.is_empty()),
    ]
    .into_iter()
    .filter_map(|(name, present)| (!present).then_some(name))
    .collect()
}
