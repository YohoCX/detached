//! What can be done with a branch, from the list of them and from the tab.

use gpui_kit::{App, AppContext, Entity, Window};
use kit::patterns::Chooser;

use super::edits::{checkout_branch, delete_local, set_upstream};
use super::state::{Branch, BranchState};
use super::{LIST, list, sheets};
use crate::window;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    Checkout,
    New,
    Track,
    Untrack,
    Delete,
    DeleteRemote,
}

pub(super) fn acts(b: &Branch) -> Vec<Act> {
    let mut acts = Vec::new();
    if !b.current() {
        acts.push(Act::Checkout);
    }
    acts.push(Act::New);
    match b {
        Branch::Remote(..) => acts.push(Act::DeleteRemote),
        Branch::Local(l) => {
            acts.push(Act::Track);
            if l.upstream.is_some() {
                acts.push(Act::Untrack);
            }
            if !l.current {
                acts.push(Act::Delete);
            }
        }
    }
    acts
}

impl Act {
    pub(super) fn label(self) -> &'static str {
        match self {
            Act::Checkout => "Checkout",
            Act::New => "New branch from here…",
            Act::Track => "Set tracking branch…",
            Act::Untrack => "Unset tracking branch",
            Act::Delete => "Delete",
            Act::DeleteRemote => "Delete on the remote…",
        }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Act::Checkout => "branches.act.checkout",
            Act::New => "branches.act.new",
            Act::Track => "branches.act.track",
            Act::Untrack => "branches.act.untrack",
            Act::Delete => "branches.act.delete",
            Act::DeleteRemote => "branches.act.delete-remote",
        }
    }

    pub(super) fn run(
        self,
        b: &Branch,
        state: &Entity<BranchState>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (state, name) = (state.clone(), b.full().to_owned());
        match (self, b) {
            (Act::Checkout, _) => checkout_branch(&state, b, cx),
            (Act::New, _) => sheets::new_branch(state, (name.clone(), name), "", window, cx),
            (Act::Track, _) => {
                let remote = list::upstreams(state, name);
                let close = |w: &mut Window, cx: &mut App| window::sink(w, cx);
                let chooser = cx.new(|cx| Chooser::new(LIST, remote, "", close, window, cx));
                window::float(LIST, chooser, window, cx);
            }
            (Act::Untrack, _) => set_upstream(&state, name, None, window, cx),
            (Act::Delete, _) => delete_local(state, name, false, window, cx),
            (Act::DeleteRemote, Branch::Remote(r, _)) => {
                sheets::delete_remote(state, r.clone(), name, window, cx);
            }
            (Act::DeleteRemote, Branch::Local(_)) => {}
        }
    }
}
