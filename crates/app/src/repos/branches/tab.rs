//! The branches of a repository on its page.

use std::collections::HashSet;

use detached_core::os::now;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder,
};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, tiny};
use kit::controls::{FieldEvent, FieldState, Menu, button, dot, item, menu, search};
use kit::fuzzy;
use kit::patterns::{ListRow, banner, empty, list_row, section};
use kit::tokens::{ICON_SMALL, space, width};

use super::Intent;
use super::acts::{Act, acts};
use super::list::{ahead_behind, issue_of, tracked};
use super::sheets;
use super::state::{Branch, BranchState};
use crate::util::ago;

/// The most rows of a group; the field finds the rest.
const MOST: usize = 200;

pub(in crate::repos) struct BranchesTab {
    state: Entity<BranchState>,
    find: Entity<FieldState>,
    folded: HashSet<&'static str>,
    _seen: [Subscription; 2],
}

impl BranchesTab {
    pub(in crate::repos) fn new(repo: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| BranchState::new(Intent::Checkout, Some(repo.to_owned()), cx));
        let find = cx.new(|cx| FieldState::new(window, cx).placeholder("Find a branch"));
        Self {
            _seen: [
                cx.observe(&state, |_, _, cx| cx.notify()),
                cx.subscribe(&find, |_, _, e: &FieldEvent, cx| {
                    if matches!(e, FieldEvent::Change) {
                        cx.notify();
                    }
                }),
            ],
            state,
            find,
            folded: HashSet::new(),
        }
    }

    pub(in crate::repos) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.set_seen(seen, cx));
    }

    fn head(&self, read_only: bool, cx: &App) -> impl IntoElement + use<> {
        let state = self.state.clone();
        let find = search("branches.find", &self.find, "Find a branch", cx);
        let new = button("branches.add", "New branch").icon(Icon::Plus);
        row()
            .w_full()
            .max_w(width::page())
            .py(space::LG)
            .gap(space::LG)
            .child(div().flex_1().min_w_0().child(find))
            .when(!read_only, |d| {
                d.child(new.on_click(move |_, window, cx| {
                    let from = state.read(cx).from(cx);
                    sheets::new_branch(state.clone(), from, "", window, cx);
                }))
            })
    }

    /// How many of `all` are looked for, and those to show.
    fn found(&self, all: &[Branch], cx: &App) -> (usize, Vec<Branch>) {
        let typed = self.find.read(cx).value().trim().to_string();
        if typed.is_empty() {
            return (all.len(), all.iter().take(MOST).cloned().collect());
        }
        let found = fuzzy::filter(all, &typed, |b| b.full());
        let some = found.iter().take(MOST).map(|hit| hit.item.clone());
        (found.len(), some.collect())
    }

    fn group(
        &self,
        name: &'static str,
        (count, shown): (usize, Vec<Branch>),
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // What is looked for is not left in a folded group.
        let folded = self.folded.contains(name) && self.find.read(cx).value().trim().is_empty();
        let shown = if folded { vec![] } else { shown };
        let more = count - shown.len();
        let rows: Vec<_> = (shown.iter())
            .map(|b| self.row(b, read_only, window, cx))
            .collect();
        let id = SharedString::from(format!("branches.{}", name.to_lowercase()));
        let fold = cx.processor(move |this, on, _, cx| {
            match on {
                true => this.folded.insert(name),
                false => this.folded.remove(name),
            };
            cx.notify();
        });
        let list = section(id, name).count(count).rows(rows);
        let list = list.folded(folded).on_fold(fold);
        let more = (more > 0 && !folded).then(|| {
            let words = tiny(format!("{more} more, type to find one")).faint();
            div().px(space::SM).child(words)
        });
        (count > 0).then(|| column().child(list).children(more).into_any_element())
    }

    fn row(&self, b: &Branch, read_only: bool, window: &mut Window, cx: &mut App) -> ListRow {
        let last = b.last();
        let id = SharedString::from(format!("branches.{}", b.id()));
        let mark = match b.current() {
            true => dot(Tone::Good, "Current branch").into_any_element(),
            false => Icon::Branch.size(ICON_SMALL).into_any_element(),
        };
        let (place, counts) = match b {
            Branch::Local(l) => (tracked(l), ahead_behind(l.ahead, l.behind)),
            Branch::Remote(..) => (None, None),
        };
        let facts = row()
            .gap(space::MD)
            .children(issue_of(b, &self.state, window, cx))
            .children(
                [counts, place]
                    .into_iter()
                    .flatten()
                    .map(|w| tiny(w).faint()),
            );
        let row = list_row(id, b.full().to_owned())
            .leading(mark)
            .under(last.subject.clone())
            .facts(facts)
            .aside(ago(last.time, now()));
        if read_only {
            return row;
        }
        let (state, own) = (self.state.clone(), b.clone());
        let row = row.menu(move |cx| menu_of(&own, &state, cx));
        if b.current() {
            return row;
        }
        let (state, own) = (self.state.clone(), b.clone());
        let id = SharedString::from(format!("branches.checkout.{}", b.id()));
        let checkout = button(id, Act::Checkout.label());
        row.action(checkout.on_click(move |_, window, cx| {
            Act::Checkout.run(&own, &state, window, cx);
        }))
    }
}

fn middle(inner: impl IntoElement) -> Div {
    let place = row().w_full().justify_center();
    place.px(space::XL).child(inner)
}

fn menu_of(b: &Branch, state: &Entity<BranchState>, cx: &App) -> Menu {
    acts(b, state.read(cx), cx)
        .into_iter()
        .fold(menu(), |menu, act| {
            let (b, state) = (b.clone(), state.clone());
            let item = item(act.id(), act.label()).off(act.off());
            let (item, menu) = match act {
                Act::Delete | Act::DeleteRemote => (item.danger(), menu.line()),
                _ => (item, menu),
            };
            menu.item(item.on_click(move |window, cx| act.run(&b, &state, window, cx)))
        })
}

impl Render for BranchesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let read_only = (s.repo.as_deref()).is_some_and(|r| Workspace::get(cx).is_read_only(r));
        let failed = s.error.clone();
        let groups = (s.branches.as_ref())
            .map(|(local, remote)| (self.found(local, cx), self.found(remote, cx)));
        let typed = !self.find.read(cx).value().trim().is_empty();
        let state = self.state.clone();
        let again = move || {
            let state = state.clone();
            button("branches.again", "Try again")
                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.refresh(cx)))
        };
        let body = match groups {
            None => match failed {
                Some(why) => empty(format!("The branches could not be read: {why}."))
                    .button(again())
                    .id("branches.empty")
                    .into_any_element(),
                None => empty("Loading…").id("branches.empty").into_any_element(),
            },
            Some(((0, _), (0, _))) => {
                let fault = failed.map(|why| {
                    middle(
                        div().w_full().max_w(width::page()).child(
                            banner(
                                "branches.error",
                                format!("Could not refresh branches: {why}."),
                            )
                            .tone(Tone::Bad)
                            .button(again()),
                        ),
                    )
                });
                let said = match typed {
                    true => empty("No branches match."),
                    false => empty("No branches before the first commit."),
                }
                .id("branches.empty");
                column()
                    .size_full()
                    .children(fault)
                    .child(div().flex_1().min_h_0().child(said))
                    .into_any_element()
            }
            Some((local, remote)) => {
                let fault = failed.map(|why| {
                    banner(
                        "branches.error",
                        format!("Could not refresh branches: {why}."),
                    )
                    .tone(Tone::Bad)
                    .button(again())
                });
                let groups = column()
                    .w_full()
                    .max_w(width::page())
                    .gap(space::LG)
                    .children(fault)
                    .children(self.group("Local", local, read_only, window, cx))
                    .children(self.group("Remote", remote, read_only, window, cx));
                div()
                    .id("branches.groups")
                    .test_support()
                    .size_full()
                    .overflow_y_scroll()
                    .pb(space::LG)
                    .child(middle(groups))
                    .into_any_element()
            }
        };
        column()
            .id("branches.tab")
            .test_support()
            .size_full()
            .min_h_0()
            .gap_0()
            .child(middle(self.head(read_only, cx)).flex_none())
            .child(div().flex_1().min_h_0().child(body))
    }
}
