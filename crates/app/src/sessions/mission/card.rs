//! The next step: how the mission stands, one button and what else could be done.

use detached_core::sessions::acceptance::{Action, Row};
use detached_core::types::MergeMethod;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use kernel::workset::acceptance;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, small};
use kit::controls::{Item, Menu, button, icon_button, item, menu, menu_button, split_button};
use kit::theme::colors;
use kit::tokens::{radius, space};

use super::super::finish;
use super::super::state::{MissionState, mission_state};
use super::super::tell::tell;
use super::acts::{accept, fix, resolve_prompt, run_again};
use super::facts::{Facts, RepoFacts, set};
use super::next::{Act, Next};
use super::sheets::Open;
use super::{How, Mission};
use crate::forge;

/// Letters of a branch's name that a button has room for.
const BRANCH_MOST: usize = 24;

impl Act {
    pub(in crate::sessions) fn button(self) -> Option<(&'static str, &'static str, Icon)> {
        Some(match self {
            Act::Resolve => ("mission.resolve", "Resolve", Icon::Agent),
            Act::Fix => ("mission.fix", "Fix it", Icon::Agent),
            Act::Open => ("mission.open", "Open merge request", Icon::Mr),
            Act::Join | Act::Merge => ("mission.merge", "Merge", Icon::Merge),
            Act::Push => ("mission.push", "Push", Icon::Up),
            Act::Finish => ("mission.finish", "Finish", Icon::Check),
            Act::Run | Act::Review | Act::Blocked => return None,
        })
    }

    fn headline(self, at: &MissionState) -> Option<&'static str> {
        match (self, at) {
            (Act::Open | Act::Join, MissionState::Working(_)) => Some("Still at work"),
            (Act::Open, MissionState::Ready) => Some("Ready for a merge request"),
            (Act::Join, MissionState::Ready) => Some("Ready to merge"),
            _ => None,
        }
    }

    fn tone(self) -> Tone {
        match self {
            Act::Resolve | Act::Fix => Tone::Bad,
            Act::Run => Tone::Runs,
            Act::Review | Act::Blocked => Tone::Waits,
            Act::Merge | Act::Push | Act::Finish => Tone::Good,
            Act::Open | Act::Join => Tone::Dim,
        }
    }
}

fn method(m: &MergeMethod) -> &'static str {
    match m {
        MergeMethod::Merge => "With a merge commit",
        MergeMethod::Squash => "Squashed into one commit",
        MergeMethod::Rebase => "Rebased on the target",
    }
}

fn state(cx: &App) -> MissionState {
    mission_state(set(cx), Workspace::get(cx).session_id(), cx)
}

fn can_join(row: &Row) -> bool {
    row.can_merge() || row.can_rebase()
}

/// Into the local target branch: forward, or rebased first where it has moved.
pub(super) fn join(facts: &Facts, cx: &App) {
    accept(facts, Action::Merge, Row::can_merge, cx);
    accept(facts, Action::Rebase, Row::can_rebase, cx);
}

impl Mission {
    pub(super) fn card(&self, next: &Next, cx: &Context<Self>) -> impl IntoElement + use<> {
        let c = colors(cx);
        let facts = self.facts.read(cx);
        let of: Vec<_> = next.of.iter().map(|&i| &facts.repos[i]).collect();
        let number = match &of[..] {
            [repo] => repo
                .mr(cx)
                .map(|mr| (repo.path.clone(), mr.number, forge::number(mr))),
            _ => None,
        };
        let number = number.map(|(repo, n, words)| {
            div()
                .id("mission.mr")
                .test_support()
                .flex_none()
                .cursor_pointer()
                .child(small(words).strong())
                .on_click(move |_, w, cx| forge::show_mr(cx, w, repo.clone(), n))
        });
        let icon = div()
            .flex_none()
            .text_color(next.act.tone().color(cx))
            .child(Icon::Mr.into_element());
        let bg = if c.grounded { c.hov } else { c.code };
        if next.act.button().is_none() {
            return row()
                .id("mission.next")
                .test_support()
                .aria_label(next.words.clone())
                .flex_none()
                .w_full()
                .p(space::MD)
                .mb(space::SM)
                .rounded(radius::CARD)
                .bg(bg)
                .child(icon)
                .children(number)
                .child(
                    div()
                        .id("mission.next.words")
                        .flex_1()
                        .min_w_0()
                        .child(small(next.words.clone()).dim().wraps()),
                )
                .child(self.act(next, cx))
                .into_any_element();
        }
        let text = match next.act.headline(&state(cx)) {
            Some(head) => column()
                .gap_0()
                .w_full()
                .child(
                    row()
                        .gap(space::XS)
                        .child(icon)
                        .child(div().flex_1().min_w_0().child(small(head).strong().wraps())),
                )
                .child(
                    div()
                        .id("mission.next.words")
                        .w_full()
                        .min_w_0()
                        .child(small(next.words.clone()).dim().wraps()),
                ),
            None => column().gap_0().w_full().child(
                row().gap(space::XS).child(icon).children(number).child(
                    div()
                        .id("mission.next.words")
                        .flex_1()
                        .min_w_0()
                        .child(small(next.words.clone()).strong().wraps()),
                ),
            ),
        };
        column()
            .id("mission.next")
            .test_support()
            .aria_label(next.words.clone())
            .flex_none()
            .w_full()
            .gap(space::SM)
            .p(space::MD)
            .mb(space::SM)
            .rounded(radius::CARD)
            .bg(bg)
            .child(text)
            .child(self.act(next, cx))
            .into_any_element()
    }

    fn act(&self, next: &Next, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let step = next.clone();
        let make = move |cx: &mut App| more(&view, &step, cx);
        let Some((id, name, icon)) = next.act.button() else {
            let more = icon_button("mission.else", Icon::More, "What else can be done");
            return menu_button(more, make).into_any_element();
        };
        let into = self.goes_to(next, cx).filter(|b| b.len() <= BRANCH_MOST);
        let name = into.map_or(name.into(), |branch| format!("{name} into {branch}"));
        let step = next.clone();
        let waits = matches!(next.act, Act::Open | Act::Join | Act::Push)
            && !self.facts.read(cx).looked(cx);
        let main = match state(cx) {
            MissionState::Working(_) => button(id, name),
            _ => button(id, name).main(),
        };
        let main = main
            .icon(icon)
            .disabled(waits || self.busy || self.joins(cx))
            .on_click(cx.listener(move |this, _, w, cx| this.go(&step, w, cx)));
        split_button(main, "What else can be done", make)
            .wide()
            .into_any_element()
    }

    /// The one branch that a merge goes to.
    fn goes_to(&self, next: &Next, cx: &App) -> Option<String> {
        let facts = self.facts.read(cx);
        let mut all = next.of.iter().map(|&i| {
            let repo = &facts.repos[i];
            match next.act {
                Act::Merge => Some(repo.mr(cx)?.target_branch.clone()),
                Act::Join => facts.row(&repo.path, cx)?.target.clone().ok(),
                _ => None,
            }
        });
        let first = all.next()??;
        all.all(|b| b.as_ref() == Some(&first)).then_some(first)
    }

    /// Whether work goes into a local branch, is checked or sent just now.
    fn joins(&self, cx: &App) -> bool {
        let w = Workspace::get(cx);
        acceptance::peek(cx, w.scope().id(), w.session_id()).is_some_and(|run| run.running)
    }

    fn go(&mut self, next: &Next, window: &mut Window, cx: &mut Context<Self>) {
        let facts = self.facts.read(cx);
        let of: Vec<_> = next.of.iter().map(|&i| &facts.repos[i]).collect();
        let paths: Vec<_> = of.iter().map(|r| r.path.clone()).collect();
        match next.act {
            Act::Resolve => {
                let ask = resolve_prompt(&of, cx);
                tell(ask, cx);
            }
            Act::Fix => fix(of[0], cx),
            Act::Open => self.request(false, window, cx),
            Act::Join if rows(facts, cx).any(can_join) => join(facts, cx),
            Act::Join => self.show(Open::Local, cx),
            Act::Push => accept(facts, Action::Push, |_| true, cx),
            Act::Merge if paths.len() == 1 => {
                let how = self.how.clone();
                self.merge(&paths, &how, cx);
            }
            Act::Merge => self.show(Open::Merge(paths.into_iter().collect()), cx),
            Act::Finish => {
                let id = set(cx).map(|set| set.id.clone());
                finish::open(id, window, cx);
            }
            Act::Run | Act::Review | Act::Blocked => {}
        }
    }

    pub(super) fn show(&mut self, sheet: Open, cx: &mut Context<Self>) {
        self.sheet = Some(sheet);
        cx.notify();
    }
}

fn rows<'a>(facts: &'a Facts, cx: &'a App) -> impl Iterator<Item = &'a Row> {
    facts.repos.iter().filter_map(|r| facts.row(&r.path, cx))
}

/// An item that acts on the view.
fn act(
    id: &'static str,
    label: impl Into<SharedString>,
    view: &Entity<Mission>,
    f: impl Fn(&mut Mission, &mut Window, &mut Context<Mission>) + 'static,
) -> Item {
    let view = view.clone();
    item(id, label).on_click(move |w, cx| view.update(cx, |this, cx| f(this, w, cx)))
}

/// What else could be done now.
fn more(view: &Entity<Mission>, next: &Next, cx: &App) -> Menu {
    let this = view.read(cx);
    let facts = this.facts.read(cx);
    let of: Vec<_> = next.of.iter().map(|&i| &facts.repos[i]).collect();
    let menu = on_server(view, next, &of, cx);
    let menu = match next.act {
        Act::Fix => of[0].last_runs(cx).iter().any(|r| r.retryable).then(|| {
            let at = next.of[0];
            act("again", "Run the checks again", view, move |this, _, cx| {
                run_again(&this.facts.read(cx).repos[at], cx);
            })
        }),
        Act::Open => Some(act(
            "words",
            "With a title and text…",
            view,
            |this, w, cx| {
                this.request(true, w, cx);
            },
        )),
        _ => None,
    }
    .into_iter()
    .fold(menu, Menu::item);
    here(view, facts, cx, menu).item(act("refresh", "Look again", view, |this, _, cx| {
        this.facts.update(cx, |facts, cx| facts.refresh(cx));
    }))
}

/// How the server merges.
fn on_server(view: &Entity<Mission>, next: &Next, of: &[&RepoFacts], cx: &App) -> Menu {
    let how = &view.read(cx).how;
    let mrs: Vec<_> = of
        .iter()
        .filter_map(|r| Some((&r.path, r.mr(cx)?)))
        .collect();
    let menu = mrs.iter().fold(menu(), |menu, (repo, mr)| {
        let (repo, number) = ((*repo).clone(), mr.number);
        let id = SharedString::from(format!("mr-{repo}"));
        let show = item(id, format!("Open {}", forge::number(mr)));
        menu.item(show.on_click(move |w, cx| forge::show_mr(cx, w, repo.clone(), number)))
    });
    let Some((_, first)) = mrs.first() else {
        return menu;
    };
    if matches!(next.act, Act::Run | Act::Blocked) {
        let paths: Vec<_> = mrs.iter().map(|(repo, _)| (*repo).clone()).collect();
        return menu.line().item(act(
            "later",
            "Merge when the checks pass",
            view,
            move |this, _, cx| {
                let how = How {
                    later: true,
                    ..this.how.clone()
                };
                this.merge(&paths, &how, cx);
            },
        ));
    }
    if next.act != Act::Merge {
        return menu;
    }
    let picked = how.method.as_ref().or(first.merge_methods.first());
    let menu = first.merge_methods.iter().fold(menu.line(), |menu, m| {
        let chosen = m.clone();
        let one = act(method(m), method(m), view, move |this, _, cx| {
            this.how.method = Some(chosen.clone());
            cx.notify();
        });
        menu.item(one.checked(picked == Some(m)))
    });
    let delete = act("delete", "Delete the branch after", view, |this, _, cx| {
        this.how.delete = !this.how.delete;
        cx.notify();
    });
    menu.line().item(delete.checked(how.delete))
}

/// What can be done without a server.
fn here(view: &Entity<Mission>, facts: &Facts, cx: &App, menu: Menu) -> Menu {
    let rows: Vec<_> = rows(facts, cx).collect();
    let into = rows.iter().find_map(|r| r.target.as_ref().ok());
    let into = into.map_or("the target", String::as_str);
    let mut menu = menu.line();
    if rows.iter().any(|r| can_join(r)) {
        menu = menu.item(act(
            "here",
            format!("Merge into {into} on this disk"),
            view,
            |this, _, cx| {
                join(this.facts.read(cx), cx);
            },
        ));
    }
    if rows.iter().any(|r| r.can_check()) {
        menu = menu.item(act(
            "check",
            "Run the repository's check",
            view,
            |this, _, cx| {
                accept(this.facts.read(cx), Action::Check, Row::can_check, cx);
            },
        ));
    }
    if rows.iter().any(|r| matches!(r.staged, Ok(Some(_)))) {
        menu = menu.item(act(
            "message",
            "Write a commit message",
            view,
            |this, _, cx| {
                this.write_message(cx);
            },
        ));
    }
    menu.item(act(
        "local",
        "How it stands here…",
        view,
        |this, _, cx| {
            this.show(Open::Local, cx);
        },
    ))
}
