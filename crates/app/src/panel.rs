//! The panel beside a mission's chat: the tools a feature gives it and the documents opened in it.

use std::collections::HashMap;

use gpui_kit::{AnyView, App, AppContext, Empty, Global, Window};
use kernel::doc::Doc;
use kernel::ui_state;
use kit::basis::Icon;

use crate::actions::{self, Group, Registration};
use crate::pages::Badge;

/// Where a tool stands; a lower number comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shelf {
    /// In every mission's panel from the start.
    Pinned(i32),
    /// Behind `+`.
    Add(i32),
    /// Opened by an action or a link only.
    Hidden,
}

#[derive(Clone, Copy)]
pub struct ToolSpec {
    /// What a saved panel knows it by.
    pub name: &'static str,
    /// The tab's element id.
    pub id: &'static str,
    pub title: &'static str,
    pub icon: Icon,
    pub shelf: Shelf,
    /// The action that opens it.
    pub action: Option<&'static str>,
    /// What its tab says beside the title.
    pub badge: Option<fn(&App) -> Option<Badge>>,
    /// Built when its tab first comes on screen.
    pub view: fn(&mut Window, &mut App) -> AnyView,
    /// Runs each time its tab comes on screen.
    pub shown: Option<fn(&mut Window, &mut App)>,
    /// The one repository the view is on, when it picks its own.
    pub repo: Option<fn(&AnyView, &App) -> Option<String>>,
}

/// What puts tools and documents in the panel.
#[derive(Clone, Copy)]
pub struct Opener {
    pub tool: fn(&str, &mut Window, &mut App),
    pub doc: fn(Doc, &mut Window, &mut App),
    pub open_count: fn(&str, &App) -> usize,
    pub return_to_chat: fn(&mut Window, &mut App) -> bool,
}

#[derive(Default)]
struct Tools {
    tools: Vec<ToolSpec>,
    wide: HashMap<&'static str, fn(&AnyView, &App) -> bool>,
    actions: Vec<Registration>,
    opener: Option<Opener>,
}

impl Global for Tools {}

pub(crate) fn set_opener(cx: &mut App, opener: Opener) {
    cx.default_global::<Tools>().opener = Some(opener);
}

/// Adds a tool and its action; call it before the window opens.
pub fn register_tool(cx: &mut App, tool: ToolSpec) {
    if let Some(id) = tool.action {
        let title = actions::find(id).map_or(tool.title, |a| a.title);
        let show = move |w: &mut Window, cx: &mut App| open_tool(tool.name, w, cx);
        let action = actions::register(cx, id, title, Group::View, show);
        cx.default_global::<Tools>().actions.push(action);
    }
    cx.default_global::<Tools>().tools.push(tool);
}

/// Every tool, in the order registered.
pub fn tools(cx: &App) -> Vec<ToolSpec> {
    cx.try_global::<Tools>().map_or(vec![], |t| t.tools.clone())
}

const KEPT: &str = "panel.kept";

/// Whether the person keeps the tool in every mission.
pub(crate) fn is_kept(name: &str, cx: &App) -> bool {
    ui_state::has(KEPT, name, cx)
}

pub(crate) fn keep(name: &str, on: bool, cx: &mut App) {
    ui_state::keep(KEPT, name, on, cx);
}

/// What stands in every mission's panel: the pinned tools, then those the person keeps.
pub(crate) fn standing(cx: &App) -> Vec<ToolSpec> {
    let mut tools = tools(cx);
    tools.retain(|tool| matches!(tool.shelf, Shelf::Pinned(_)) || is_kept(tool.name, cx));
    tools.sort_by_key(|tool| tool.shelf);
    tools
}

/// Shows the tool in the current mission's panel.
pub fn open_tool(name: &str, window: &mut Window, cx: &mut App) {
    if let Some(opener) = cx.try_global::<Tools>().and_then(|t| t.opener) {
        (opener.tool)(name, window, cx);
    }
}

/// Shows a document as a tab of the current mission's panel.
pub fn open_doc(doc: Doc, window: &mut Window, cx: &mut App) {
    if let Some(opener) = cx.try_global::<Tools>().and_then(|t| t.opener) {
        (opener.doc)(doc, window, cx);
    }
}

/// How many tabs of document `kind` are open in the current mission's panel.
pub(crate) fn open_count(kind: &str, cx: &App) -> usize {
    cx.try_global::<Tools>()
        .and_then(|t| t.opener)
        .map_or(0, |opener| (opener.open_count)(kind, cx))
}

pub(crate) fn register_wide_tool(
    cx: &mut App,
    name: &'static str,
    wide: fn(&AnyView, &App) -> bool,
) {
    cx.default_global::<Tools>().wide.insert(name, wide);
}

pub(crate) fn is_wide_tool(name: &str, view: &AnyView, cx: &App) -> bool {
    cx.try_global::<Tools>()
        .and_then(|t| t.wide.get(name).copied())
        .is_some_and(|wide| wide(view, cx))
}

pub(crate) fn return_to_chat(window: &mut Window, cx: &mut App) -> bool {
    cx.try_global::<Tools>()
        .and_then(|t| t.opener)
        .is_some_and(|opener| (opener.return_to_chat)(window, cx))
}

/// A tool's view in a place of its own, outside of the panel.
pub(crate) fn tool_view(name: &str, window: &mut Window, cx: &mut App) -> AnyView {
    match tools(cx).into_iter().find(|tool| tool.name == name) {
        Some(tool) => (tool.view)(window, cx),
        None => cx.new(|_| Empty).into(),
    }
}
