//! The next step: how the mission stands, one button and what else could be done.

use detached_core::processes::{Unusable, gate::Status};
use detached_core::sessions::acceptance::{Action, Row};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use kernel::repo::Repo;
use kernel::resource::Known;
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
use super::facts::{Facts, goes_to_main, set};
use super::next::{Act, At, Checks, Next, Stand};
use crate::forge::{self, COMMIT, uncommitted};
use crate::repos::branches::readiness::held;
use crate::settings;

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
        let bg = if c.grounded { c.hov } else { c.code };
        let held = self.held(next, cx);
        let head = self.headline(next, held.as_deref(), cx);
        let held = head.as_ref().and(held);
        let tone = match held {
            Some(_) => Tone::Waits,
            None => next.act.tone(),
        };
        let icon = div()
            .flex_none()
            .text_color(tone.color(cx))
            .child(Icon::Mr.into_element());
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
        let card = match self.card_button(next, cx) {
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
    fn headline(&self, next: &Next, held: Option<&str>, cx: &App) -> Option<String> {
        let facts = self.facts.read(cx);
        let mut of = next.of.iter().map(|&i| &facts.repos[i]);
        if state(cx) != MissionState::Ready || of.any(|repo| repo.mr(cx).is_some()) {
            return None;
        }
        (next.act == Act::Ready).then(|| headline_for(self.goes_to(next, cx).as_deref(), held))
    }

    fn card_button(&self, next: &Next, cx: &App) -> Option<(&'static str, &'static str, Icon)> {
        next.act.button().or_else(|| {
            let retry = next.act == Act::Blocked
                && self
                    .facts
                    .read(cx)
                    .stands(cx)
                    .into_iter()
                    .enumerate()
                    .any(|(i, s)| {
                        next.of.contains(&i)
                            && matches!(
                                s.at,
                                At::Open {
                                    checks: Checks::Unknown,
                                    ..
                                }
                            )
                    });
            retry.then_some(("mission.retry", "Try again", Icon::Refresh))
        })
    }

    fn act(&self, next: &Next, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let act = next.act;
        let repos = &self.facts.read(cx).repos;
        let of: Vec<_> = next.of.iter().map(|&i| repos[i].path.clone()).collect();
        let these = of.clone();
        let make = move |cx: &mut App| more(&view, act, &these, cx);
        let Some((id, name, icon)) = self.card_button(next, cx) else {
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
            .disabled(act != Act::Blocked && self.runs(cx) || fixing)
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
            Act::Blocked => {
                self.facts.update(cx, |facts, cx| facts.refresh(cx));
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

fn headline_for(goes_to: Option<&str>, held: Option<&str>) -> String {
    match (goes_to, held) {
        (Some(branch), Some(_)) => format!("Waits for {branch}"),
        (None, Some(_)) => "Waits before merge".into(),
        (Some(branch), None) => format!("Ready to merge into {branch}"),
        (None, None) => "Ready to merge".into(),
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
                matches!(row.gate, Ok(Status::Failed(_))) && can_run_check(row, cx)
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

fn no_request_reason(
    looked: bool,
    wants: bool,
    stands: &[Stand],
    to_main: bool,
) -> Option<&'static str> {
    if !looked {
        return Some("still looking");
    }
    if wants {
        return None;
    }
    if stands
        .iter()
        .any(|s| matches!(s.at, At::Open { .. } | At::Ahead { .. }))
    {
        return Some("already open");
    }
    if stands.iter().any(|s| matches!(s.at, At::Unread)) {
        return Some("merge requests could not be read");
    }
    if stands.iter().any(|s| matches!(s.at, At::Uncompared)) {
        return Some("changes could not be read");
    }
    if stands.iter().any(|s| {
        matches!(
            s.at,
            At::Changed { hosted: false, .. } | At::CheckFailed { hosted: false }
        )
    }) {
        return Some(if to_main {
            "work goes to main"
        } else {
            "not hosted"
        });
    }
    if stands
        .iter()
        .any(|s| matches!(s.at, At::Merged | At::Unpushed { .. }))
    {
        return Some("already merged");
    }
    Some("no new commits")
}

fn no_request(facts: &Facts, cx: &App) -> Option<&'static str> {
    let stands = facts.stands(cx);
    let to_main = facts.repos.iter().zip(&stands).any(|(repo, stand)| {
        matches!(
            stand.at,
            At::Changed { hosted: false, .. } | At::CheckFailed { hosted: false }
        ) && facts
            .row(&repo.path, cx)
            .is_some_and(|row| goes_to_main(&row.repo, cx))
    });
    no_request_reason(
        facts.looked(cx),
        wants_request(facts, cx).next().is_some(),
        &stands,
        to_main,
    )
}

fn no_push(facts: &Facts, cx: &App) -> Option<&'static str> {
    if facts.unpushed(cx) > 0 {
        return None;
    }
    if !facts.looked(cx) {
        return Some("still looking");
    }
    let unread = facts
        .stands(cx)
        .iter()
        .any(|s| matches!(s.at, At::Unread | At::Uncompared));
    Some(if unread {
        "could not be read"
    } else {
        "all is pushed"
    })
}

fn no_check_reason(list: &[&Row], may_work: impl Fn(&str) -> bool) -> Option<&'static str> {
    if list
        .iter()
        .any(|r| r.can_check() && r.barred.is_none() && may_work(&r.repo))
    {
        return None;
    }
    if list
        .iter()
        .any(|r| matches!(r.gate, Err(Unusable::NotAccepted)))
    {
        return Some("check not accepted yet");
    }
    if list
        .iter()
        .any(|r| matches!(r.gate, Err(Unusable::Broken(_))))
    {
        return Some("check cannot run");
    }
    let configured = |r: &&Row| {
        matches!(
            r.gate,
            Ok(Status::Needed | Status::Passed | Status::Failed(_))
        )
    };
    if list.iter().any(configured) {
        if list
            .iter()
            .filter(|r| configured(r))
            .any(|r| r.commit.as_ref().is_ok_and(|c| !c.clean))
        {
            return Some("commit changes first");
        }
        if list
            .iter()
            .filter(|r| configured(r))
            .any(|r| r.barred.is_some())
        {
            return Some("branch is not allowed");
        }
        if list
            .iter()
            .filter(|r| configured(r))
            .any(|r| !may_work(&r.repo))
        {
            return Some("agents may not work here");
        }
        return Some("worktree is not ready");
    }
    if list.iter().any(|r| r.commit.is_err()) {
        return Some("worktree is not ready");
    }
    Some("there is none")
}

fn no_check(facts: &Facts, cx: &App) -> Option<&'static str> {
    match facts.rows_known(cx) {
        Known::Reading => Some("still looking"),
        Known::Failed(_) => Some("could not be read"),
        Known::Is(..) => {
            let list: Vec<_> = rows(facts, cx).collect();
            no_check_reason(&list, |repo| settings::agents_may_work(repo, cx))
        }
    }
}

fn no_message(facts: &Facts, cx: &App) -> Option<&'static str> {
    match facts.rows_known(cx) {
        Known::Reading => Some("still looking"),
        Known::Failed(_) => Some("could not be read"),
        Known::Is(..) => {
            if rows(facts, cx).any(|r| matches!(r.staged, Ok(Some(_)))) {
                None
            } else if rows(facts, cx).any(|r| r.staged.is_err()) {
                Some("could not be read")
            } else {
                Some("nothing is staged")
            }
        }
    }
}

fn no_commit(facts: &Facts, cx: &App) -> Option<&'static str> {
    if facts.repos.iter().any(|r| uncommitted(&r.path, cx) > 0) {
        return None;
    }
    let statuses: Vec<_> = facts
        .repos
        .iter()
        .map(|r| Repo::get(cx, &r.path).and_then(|repo| repo.status.as_ref()))
        .collect();
    if statuses.iter().any(|s| matches!(s, Some(Err(_)))) {
        return Some("status could not be read");
    }
    if statuses.iter().any(Option::is_none) {
        return Some("still looking");
    }
    Some("all is committed")
}

/// What git can do with the changes.
pub(super) fn git(view: Entity<Mission>) -> impl IntoElement {
    let more = icon_button("mission.git", Icon::More, "What to do with the changes");
    menu_button(more, move |cx: &mut App| {
        let facts = view.read(cx).facts.read(cx);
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
        let check_why = view
            .read(cx)
            .runs(cx)
            .then_some("already running")
            .or_else(|| no_check(facts, cx));
        // What cannot be done now stays in its place: an open menu does not jump.
        menu()
            .item(request.grey(no_request(facts, cx)))
            .item(push.grey(no_push(facts, cx)))
            .line()
            .item(check.grey(check_why))
            .item(message.grey(no_message(facts, cx)))
            .item(commit.grey(no_commit(facts, cx)))
            .line()
            .item(all)
    })
}

#[cfg(test)]
mod tests {
    use detached_core::sessions::ComparisonBase;
    use detached_core::sessions::acceptance::{Commit, Merge};

    use super::*;
    use crate::sessions::mission::next::Checks;

    fn stand(at: At) -> Stand {
        Stand {
            name: "api".into(),
            at,
        }
    }

    fn row(gate: Result<Status, Unusable>, clean: bool) -> Row {
        Row {
            repo: "/r/api".into(),
            checkout: "/w/api".into(),
            base: ComparisonBase::Unavailable(String::new()),
            commit: Ok(Commit {
                branch: "topic".into(),
                sha: "abc".into(),
                ahead: Ok(1),
                clean,
            }),
            gate,
            gate_log: None,
            target: Ok("main".into()),
            behind: None,
            merge: Ok(Merge::NoCommits),
            staged: Ok(None),
            merged: false,
            loose: false,
            barred: None,
        }
    }

    #[test]
    fn held_multi_branch_mission_never_headlines_ready_to_merge() {
        assert_eq!(headline_for(Some("main"), None), "Ready to merge into main");
        assert_eq!(
            headline_for(Some("main"), Some("main has uncommitted changes")),
            "Waits for main"
        );
        assert_eq!(headline_for(None, None), "Ready to merge");
        assert_eq!(
            headline_for(None, Some("main has uncommitted changes")),
            "Waits before merge"
        );
    }

    #[test]
    fn open_merge_request_gives_the_reason_it_is_held() {
        assert_eq!(
            no_request_reason(false, false, &[], false),
            Some("still looking")
        );
        assert_eq!(no_request_reason(true, true, &[], false), None);
        assert_eq!(
            no_request_reason(true, false, &[stand(At::Unchanged)], false),
            Some("no new commits")
        );
        let open = At::Open {
            checks: Checks::None,
            conflict: false,
            review: false,
            blocked: None,
        };
        assert_eq!(
            no_request_reason(true, false, &[stand(open)], false),
            Some("already open")
        );
        assert_eq!(
            no_request_reason(true, false, &[stand(At::Unread)], false),
            Some("merge requests could not be read")
        );
        assert_eq!(
            no_request_reason(true, false, &[stand(At::Uncompared)], false),
            Some("changes could not be read")
        );
        let local = At::Changed {
            files: 1,
            hosted: false,
        };
        assert_eq!(
            no_request_reason(true, false, &[stand(local.clone())], true),
            Some("work goes to main")
        );
        assert_eq!(
            no_request_reason(true, false, &[stand(local)], false),
            Some("not hosted")
        );
        assert_eq!(
            no_request_reason(true, false, &[stand(At::Merged)], false),
            Some("already merged")
        );
    }

    #[test]
    fn run_check_gives_the_reason_it_is_held() {
        let ready = row(Ok(Status::Needed), true);
        assert_eq!(no_check_reason(&[&ready], |_| true), None);
        assert_eq!(
            no_check_reason(&[&ready], |_| false),
            Some("agents may not work here")
        );
        let dirty = row(Ok(Status::Needed), false);
        assert_eq!(
            no_check_reason(&[&dirty], |_| true),
            Some("commit changes first")
        );
        let mut barred = row(Ok(Status::Needed), true);
        barred.barred = Some("protected".into());
        assert_eq!(
            no_check_reason(&[&barred], |_| true),
            Some("branch is not allowed")
        );
        let unaccepted = row(Err(Unusable::NotAccepted), true);
        assert_eq!(
            no_check_reason(&[&unaccepted], |_| true),
            Some("check not accepted yet")
        );
        let broken = row(Err(Unusable::Broken("closed".into())), true);
        assert_eq!(
            no_check_reason(&[&broken], |_| true),
            Some("check cannot run")
        );
        let none = row(Ok(Status::Unconfigured), true);
        assert_eq!(no_check_reason(&[&none], |_| true), Some("there is none"));
    }
}
