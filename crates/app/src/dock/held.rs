//! Tabs of a session kept outside the panel's strip, one of them in sight.

use gpui_kit::base::dock::{Panel, PanelInfo, PanelState};
use gpui_kit::{App, Entity, Focusable, Window};
use serde::{Deserialize, Serialize};

use super::{DocTab, doc};

#[derive(Default)]
pub(super) struct Held {
    pub(super) tabs: Vec<Entity<DocTab>>,
    pub(super) shown: usize,
    /// Whether the keyboard is in them, not in the panel.
    pub(super) focused: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Saved {
    pub(super) tabs: Vec<PanelState>,
    shown: usize,
    #[serde(default)]
    focused: bool,
}

impl Held {
    pub(super) fn load(saved: Saved, cx: &mut App) -> Self {
        let tabs = saved.tabs.iter();
        Self {
            tabs: tabs
                .filter_map(|state| doc::load(state, cx)?.view().downcast().ok())
                .collect(),
            shown: saved.shown,
            focused: saved.focused,
        }
    }

    pub(super) fn dump(&self, cx: &App) -> Saved {
        Saved {
            tabs: self.tabs.iter().map(|tab| tab.read(cx).dump(cx)).collect(),
            shown: self.shown,
            focused: self.focused,
        }
    }

    pub(super) fn shown(&self) -> Option<&Entity<DocTab>> {
        self.tabs.get(self.shown).or_else(|| self.tabs.first())
    }

    fn drop_at(&mut self, at: usize) {
        self.tabs.remove(at);
        if at < self.shown || self.shown >= self.tabs.len() {
            self.shown = self.shown.saturating_sub(1);
        }
    }
}

/// Drops `tab` from the one of `all` that has it, and gives the key of that one.
pub(super) fn remove<'a>(
    all: impl Iterator<Item = (&'a String, &'a mut Held)>,
    tab: &Entity<DocTab>,
) -> Option<String> {
    for (key, held) in all {
        if let Some(at) = held.tabs.iter().position(|t| t == tab) {
            held.drop_at(at);
            return Some(key.clone());
        }
    }
    None
}

/// Tells the tab it is closed; true when it had the keyboard.
pub(super) fn closed(tab: &Entity<DocTab>, window: &mut Window, cx: &mut App) -> bool {
    let focused = tab.read(cx).focus_handle(cx).contains_focused(window, cx);
    tab.update(cx, |tab, cx| tab.on_removed(window, cx));
    focused
}

/// Takes the tabs `wanted` out of a layout where they stood among the others.
pub(super) fn take(
    panel: &mut PanelState,
    wanted: &dyn Fn(&PanelState) -> bool,
) -> Vec<PanelState> {
    let (mut out, mut rest) = (vec![], vec![]);
    for mut child in std::mem::take(&mut panel.children) {
        if wanted(&child) {
            out.push(child);
        } else {
            out.extend(take(&mut child, wanted));
            rest.push(child);
        }
    }
    if let PanelInfo::Tabs { active_index } = &mut panel.info {
        *active_index = (*active_index).min(rest.len().saturating_sub(1));
    }
    panel.children = rest;
    out
}
