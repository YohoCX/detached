//! The next step: how the mission stands, one button and what else could be done.

use detached_core::processes::gate::Status as GateStatus;
use detached_core::sessions::acceptance::{Action, Row};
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

use super::super::state::{MissionState, mission_state};
use super::super::tell::tell;
use super::super::{changes, finish};
use super::Mission;
use super::acts::{accept, can_run_check, fix, resolve_prompt, run_again};
use super::facts::{Facts, set};
use super::next::{Act, At, Next};
use crate::forge::{self, COMMIT, uncommitted};
use crate::repos::branches::readiness::held;

impl Act {
    pub(in crate::sessions) fn button(self) -> Option<(&'static str, &'static str, Icon)> {
        Some(match self {
            Act::Resolve => ("mission.resolve", "Resolve", Icon::Agent),
            Act::Fix => ("mission.fix", "Fix it", Icon::Agent),
            Act::Push => ("mission.push", "Push", Icon::Up),
            Act::Finish => ("mission.finish", "Finish", Icon::Check),
            // What git does is with the changes.
            _ => return None,
        })
    }

    fn tone(self) -> Tone {
        match self {
            Act::Resolve | Act::Fix => Tone::Bad,
            Act::Run => Tone::Runs,
            Act::Review | Act::Blocked => Tone::Waits,
            Act::Ready | Act::Push | Act::Finish => Tone::Good,
            Act::Open => Tone::Dim,
        }
    }
}

fn state(cx: &App) -> MissionState {
    mission_state(set(cx), Workspace::get(cx).session_id(), cx)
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
        let head = self.headline(next, cx);
        let held = head.as_ref().and_then(|_| self.held(next, cx));
        let told = match held {
            Some(why) => format!("{}. {why}", next.words).into(),
            None => next.words.clone(),
        };
        let words = small(told.clone());
        let quiet = head.is_some() || matches!(next.act, Act::Run | Act::Review | Act::Blocked);
        let words = match quiet {
            true => words.dim(),
            false => words.strong(),
        };
        let words = div()
            .id("mission.next.words")
            .min_w_0()
            .child(words.wraps());
        let line = row().gap(space::XS).child(icon).children(number);
        let text = column().gap_0().flex_1().min_w_0();
        let text = match head {
            Some(head) => {
                let head = div().flex_1().min_w_0().child(small(head).strong().wraps());
                text.child(line.child(head)).child(words)
            }
            None => text.child(line.child(words.flex_1())),
        };
        let card = match next.act.button() {
            Some(_) => column().gap(space::SM).child(text.w_full().flex_none()),
            None => row().child(text),
        };
        card.id("mission.next")
            .test_support()
            .aria_label(told)
            .flex_none()
            .w_full()
            .p(space::MD)
            .mb(space::SM)
            .rounded(radius::CARD)
            .bg(bg)
            .child(self.act(next, cx))
    }

    /// What finished work waits for, over the words about its files.
    fn headline(&self, next: &Next, cx: &App) -> Option<String> {
        let facts = self.facts.read(cx);
        let mut of = next.of.iter().map(|&i| &facts.repos[i]);
        if state(cx) != MissionState::Ready || of.any(|repo| repo.mr(cx).is_some()) {
            return None;
        }
        (next.act == Act::Ready).then(|| match (self.goes_to(next, cx), self.held(next, cx)) {
            (Some(branch), Some(_)) => format!("Waits for {branch}"),
            (Some(branch), None) => format!("Ready to merge into {branch}"),
            (None, _) => "Ready to merge".into(),
        })
    }

    fn act(&self, next: &Next, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let act = next.act;
        let repos = &self.facts.read(cx).repos;
        let of: Vec<_> = next.of.iter().map(|&i| repos[i].path.clone()).collect();
        let these = of.clone();
        let make = move |cx: &mut App| more(&view, act, &these, cx);
        let Some((id, name, icon)) = act.button() else {
            let more = icon_button("mission.else", Icon::More, "What else can be done");
            return menu_button(more, make).into_any_element();
        };
        let main = match state(cx) {
            MissionState::Working(_) => button(id, name),
            _ => button(id, name).main(),
        };
        let fixing = act == Act::Fix && self.fixing(cx);
        let main = main
            .icon(icon)
            .busy(fixing)
            .disabled(self.runs(cx) || fixing)
            .on_click(cx.listener(move |this, _, w, cx| this.go(act, &of, w, cx)));
        split_button(main, "What else can be done", make)
            .wide()
            .into_any_element()
    }

    /// Why the work cannot go into its local branch now.
    fn held(&self, next: &Next, cx: &App) -> Option<String> {
        let facts = self.facts.read(cx);
        let mut rows = (next.of.iter()).filter_map(|&i| facts.row(&facts.repos[i].path, cx));
        (next.act == Act::Ready)
            .then(|| rows.find_map(held))
            .flatten()
    }

    /// The one local branch that the work is for.
    fn goes_to(&self, next: &Next, cx: &App) -> Option<String> {
        let facts = self.facts.read(cx);
        let target = |&i: &usize| facts.row(&facts.repos[i].path, cx)?.target.clone().ok();
        let mut all = next.of.iter().map(target);
        let first = all.next()??;
        all.all(|b| b.as_ref() == Some(&first)).then_some(first)
    }

    /// Whether work is merged, checked or sent just now.
    fn runs(&self, cx: &App) -> bool {
        let w = Workspace::get(cx);
        acceptance::peek(cx, w.scope().id(), w.session_id()).is_some_and(|run| run.running)
    }

    fn go(&mut self, act: Act, of: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let of = self.facts.read(cx).repos_at(of);
        match act {
            Act::Resolve if !of.is_empty() => {
                let ask = resolve_prompt(&of, cx);
                tell(ask, cx).detach();
            }
            Act::Fix => {
                if self.fixing(cx) {
                    return;
                }
                let w = Workspace::get(cx);
                let of_mission = (w.scope().id().clone(), w.session_id().to_owned());
                if fix(cx.weak_entity(), self.facts.read(cx), &of, cx) {
                    self.fixing = Some(of_mission);
                    cx.notify();
                }
            }
            Act::Push => {
                let paths: std::collections::HashSet<&str> =
                    of.iter().map(|r| r.path.as_str()).collect();
                accept(
                    self.facts.read(cx),
                    Action::Push,
                    |row| paths.contains(row.checkout.as_str()),
                    cx,
                );
            }
            Act::Finish => {
                let id = set(cx).map(|set| set.id.clone());
                finish::open(id, window, cx);
            }
            _ => {}
        }
    }

    /// Asks for the words, the repositories and the branches of new merge requests.
    fn request(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed: Vec<_> = wants_request(self.facts.read(cx), cx).collect();
        changed.sort_by_key(|row| !row.can_publish());
        let repos: Vec<_> = changed.iter().map(|row| row.checkout.clone()).collect();
        // The form belongs to another view, which may be reading this one.
        window.defer(cx, move |window, cx| {
            forge::create_mrs_for(repos, window, cx);
        });
    }
}

fn rows<'a>(facts: &'a Facts, cx: &'a App) -> impl Iterator<Item = &'a Row> {
    facts.repos.iter().filter_map(|r| facts.row(&r.path, cx))
}

/// The work that has no merge request and could have one.
fn wants_request<'a>(facts: &'a Facts, cx: &'a App) -> impl Iterator<Item = &'a Row> {
    let all = facts.repos.iter().zip(facts.stands(cx));
    all.filter(|(_, stand)| {
        matches!(
            stand.at,
            At::Changed { hosted: true, .. } | At::CheckFailed { hosted: true }
        )
    })
    .filter_map(|(repo, _)| facts.row(&repo.path, cx))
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
fn more(view: &Entity<Mission>, next: Act, paths: &[String], cx: &App) -> Menu {
    let facts = view.read(cx).facts.read(cx);
    let of = facts.repos_at(paths);
    let mrs = of.iter().enumerate();
    let mrs = mrs.filter_map(|(n, r)| Some((n, r, r.mr(cx)?)));
    let menu = mrs.fold(menu(), |menu, (n, r, mr)| {
        let (repo, number) = (r.path.clone(), mr.number);
        let id = SharedString::from(format!("mr-{n}"));
        let open = format!("Open {}", forge::number(mr));
        let show = match of.len() {
            1 => item(id, open),
            _ => item(id, format!("{open} in {}", r.name)),
        };
        menu.item(show.on_click(move |w, cx| forge::show_mr(cx, w, repo.clone(), number)))
    });
    let mut runs = of.iter().flat_map(|r| r.last_runs(cx));
    let again = (next == Act::Fix && runs.any(|run| run.retryable)).then(|| {
        let paths = paths.to_vec();
        act("again", "Run the checks again", view, move |this, _, cx| {
            for repo in this.facts.read(cx).repos_at(&paths) {
                run_again(repo, cx);
            }
        })
    });
    let menu = again.into_iter().fold(menu, Menu::item);
    let recheck = (next == Act::Fix
        && of.iter().any(|r| {
            facts.row(&r.path, cx).is_some_and(|row| {
                matches!(row.gate, Ok(GateStatus::Failed(_))) && can_run_check(row, cx)
            })
        }))
    .then(|| {
        let paths = paths.to_vec();
        act(
            "recheck",
            "Run the repository's check",
            view,
            move |this, _, cx| {
                let may = |row: &Row| paths.contains(&row.checkout) && can_run_check(row, cx);
                accept(this.facts.read(cx), Action::Check, may, cx);
            },
        )
        .grey(view.read(cx).runs(cx).then_some("already running"))
    });
    let menu = recheck.into_iter().fold(menu, Menu::item);
    menu.line()
        .item(act("refresh", "Look again", view, |this, _, cx| {
            this.facts.update(cx, |facts, cx| facts.refresh(cx));
        }))
}

/// What git can do with the changes.
pub(super) fn git(view: Entity<Mission>) -> impl IntoElement {
    let more = icon_button("mission.git", Icon::More, "What to do with the changes");
    menu_button(more, move |cx: &mut App| {
        let facts = view.read(cx).facts.read(cx);
        let no_request = match (facts.looked(cx), wants_request(facts, cx).next()) {
            (false, _) => Some("still looking"),
            (_, None) => Some("no new commits"),
            _ => None,
        };
        let request = act("request", "Open merge request…", &view, |this, w, cx| {
            this.request(w, cx);
        });
        let push = act("push", "Push", &view, |this, _, cx| {
            let facts = this.facts.read(cx);
            let paths: std::collections::HashSet<&str> = facts
                .repos
                .iter()
                .zip(facts.stands(cx))
                .filter(|(_, stand)| matches!(stand.at, At::Unpushed { .. } | At::Ahead { .. }))
                .map(|(repo, _)| repo.path.as_str())
                .collect();
            accept(
                facts,
                Action::Push,
                |row| paths.contains(row.checkout.as_str()),
                cx,
            );
        });
        let check = act(
            "check",
            "Run the repository's check",
            &view,
            |this, _, cx| {
                let may = |row: &Row| can_run_check(row, cx);
                accept(this.facts.read(cx), Action::Check, may, cx);
            },
        );
        let message = act("message", "Write a commit message", &view, |this, _, cx| {
            this.write_message(false, cx);
        });
        let commit = item("commit", "Ask the agent to commit");
        let commit = commit.on_click(|_, cx| {
            tell(COMMIT.into(), cx).detach();
        });
        let all = item("all", "Show all changes").on_click(changes::show_all);
        let staged = |r: &Row| matches!(r.staged, Ok(Some(_)));
        let left = facts.repos.iter().any(|r| uncommitted(&r.path, cx) > 0);
        let checks = rows(facts, cx).any(|r| can_run_check(r, cx));
        let check_why = match (view.read(cx).runs(cx), checks) {
            (true, _) => Some("already running"),
            (false, false) => Some("there is none"),
            (false, true) => None,
        };
        // What cannot be done now stays in its place: an open menu does not jump.
        menu()
            .item(request.grey(no_request))
            .item(push.grey((facts.unpushed(cx) == 0).then_some("all is pushed")))
            .line()
            .item(check.grey(check_why))
            .item(message.grey((!rows(facts, cx).any(staged)).then_some("nothing is staged")))
            .item(commit.grey((!left).then_some("all is committed")))
            .line()
            .item(all)
    })
}
