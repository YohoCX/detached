//! What can be done with a branch, from the list of them and from the tab.

use gpui_kit::{App, Entity, SharedString, Window};

use super::edits::{checkout_branch, delete_local, land, lands, set_upstream};
use super::list::{track, upstreams};
use super::readiness::held;
use super::sheets;
use super::state::{Branch, BranchState};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Act {
    Checkout,
    New,
    /// Its work goes into this local branch, or why it cannot now.
    Merge(String, Option<String>),
    Track,
    Untrack,
    Delete,
    DeleteRemote,
}

pub(super) fn acts(b: &Branch, state: &BranchState, cx: &App) -> Vec<Act> {
    let mut acts = Vec::new();
    if !b.current() {
        acts.push(Act::Checkout);
    }
    acts.push(Act::New);
    match b {
        Branch::Remote(..) => acts.push(Act::DeleteRemote),
        Branch::Local(l) => {
            let row = state.work(&l.name, cx).map(|(_, row)| row);
            acts.extend(row.and_then(|row| Some(Act::Merge(row.target.clone().ok()?, held(row)))));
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
    pub(super) fn label(&self) -> SharedString {
        match self {
            Act::Checkout => "Checkout".into(),
            Act::New => "New branch from here…".into(),
            Act::Merge(target, _) => format!("Merge into {target}").into(),
            Act::Track => "Set tracking branch…".into(),
            Act::Untrack => "Unset tracking branch".into(),
            Act::Delete => "Delete".into(),
            Act::DeleteRemote => "Delete on the remote…".into(),
        }
    }

    pub(super) fn id(&self) -> &'static str {
        match self {
            Act::Checkout => "branches.act.checkout",
            Act::New => "branches.act.new",
            Act::Merge(..) => "branches.act.merge",
            Act::Track => "branches.act.track",
            Act::Untrack => "branches.act.untrack",
            Act::Delete => "branches.act.delete",
            Act::DeleteRemote => "branches.act.delete-remote",
        }
    }

    /// Why it cannot be done now.
    pub(super) fn off(&self) -> Option<SharedString> {
        match self {
            Act::Merge(_, why) => why.clone().map(Into::into),
            _ => None,
        }
    }

    pub(super) fn run(
        &self,
        b: &Branch,
        state: &Entity<BranchState>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (state, name) = (state.clone(), b.full().to_owned());
        match (self, b) {
            (Act::Checkout, _) => checkout_branch(&state, b, cx),
            (Act::New, _) => sheets::new_branch(state, (name.clone(), name), "", window, cx),
            (Act::Merge(..), _) => {
                let state = state.read(cx);
                if let Some((id, row)) = state.work(&name, cx)
                    && let Some(work) = lands(row)
                {
                    land(&state.scope, id, vec![work], cx);
                }
            }
            (Act::Track, _) => {
                let (pick, track) = (upstreams(&state, &name, cx), track(state, name));
                pick.open(track, window, cx);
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
