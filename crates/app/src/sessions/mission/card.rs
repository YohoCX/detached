//! The next step: how the mission stands, one button and what else could be done.

use detached_core::sessions::acceptance::{Action, Merge, Row};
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
use super::Mission;
use super::acts::{accept, can_run_check, fix, resolve_prompt, run_again};
use super::facts::{Facts, set};
use super::next::{Act, Next};
use crate::forge::{self, COMMIT, uncommitted};
use crate::repos::branches::readiness::held;

impl Act {
    pub(in crate::sessions) fn button(self) -> Option<(&'static str, &'static str, Icon)> {
        Some(match self {
            Act::Resolve => ("mission.resolve", "Resolve", Icon::Agent),
            Act::Fix => ("mission.fix", "Fix it", Icon::Agent),
            Act::Open => ("mission.open", "Open merge request", Icon::Mr),
            Act::Push => ("mission.push", "Push", Icon::Up),
            Act::Finish => ("mission.finish", "Finish", Icon::Check),
            Act::Run | Act::Review | Act::Blocked | Act::Ready => return None,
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
        Some(match next.act {
            Act::Open => "Ready for a merge request".into(),
            Act::Ready => match (self.goes_to(next, cx), self.held(next, cx)) {
                (Some(branch), Some(_)) => format!("Waits for {branch}"),
                (Some(branch), None) => format!("Ready to merge into {branch}"),
                (None, _) => "Ready to merge".into(),
            },
            _ => return None,
        })
    }

    fn act(&self, next: &Next, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let step = next.clone();
        let make = move |cx: &mut App| more(&view, &step, cx);
        let Some((id, name, icon)) = next.act.button() else {
            let more = icon_button("mission.else", Icon::More, "What else can be done");
            return menu_button(more, make).into_any_element();
        };
        let step = next.clone();
        let waits = matches!(next.act, Act::Open | Act::Push) && !self.facts.read(cx).looked(cx);
        let main = match state(cx) {
            MissionState::Working(_) => button(id, name),
            _ => button(id, name).main(),
        };
        let main = main
            .icon(icon)
            .disabled(waits || self.runs(cx))
            .on_click(cx.listener(move |this, _, w, cx| this.go(&step, w, cx)));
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

    fn go(&mut self, next: &Next, window: &mut Window, cx: &mut Context<Self>) {
        let facts = self.facts.read(cx);
        let of: Vec<_> = next.of.iter().map(|&i| &facts.repos[i]).collect();
        match next.act {
            Act::Resolve => {
                let ask = resolve_prompt(&of, cx);
                tell(ask, cx);
            }
            Act::Fix => fix(of[0], cx),
            Act::Open => self.request(false, window, cx),
            Act::Push => accept(facts, Action::Push, |_| true, cx),
            Act::Finish => {
                let id = set(cx).map(|set| set.id.clone());
                finish::open(id, window, cx);
            }
            Act::Run | Act::Review | Act::Blocked | Act::Ready => {}
        }
    }

    /// Opens the merge requests, or first asks for their words, repositories and branches.
    fn request(&self, ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        let facts = self.facts.read(cx);
        let mut changed: Vec<_> = (facts.repos.iter())
            .filter(|r| !r.asked(cx))
            .filter_map(|r| facts.row(&r.path, cx))
            .filter(|row| !matches!(row.merge, Ok(Merge::AlreadyMerged)))
            .collect();
        changed.sort_by_key(|row| !row.can_publish());
        let repos: Vec<_> = changed.iter().map(|row| row.checkout.clone()).collect();
        if let [one] = &changed[..]
            && !ask
            && one.can_publish()
            && uncommitted(&one.checkout, cx) == 0
            && !forge::has_words(&self.mission_id, &repos, cx)
        {
            let new = Action::Publish {
                title: set(cx).map_or_else(String::new, |set| set.name.clone()),
                text: String::new(),
                draft: false,
            };
            return accept(facts, new, Row::can_publish, cx);
        }
        if !repos.is_empty() {
            // The form belongs to another view, which may be reading this one.
            window.defer(cx, move |window, cx| {
                forge::create_mrs_for(repos, window, cx);
            });
        }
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

/// What can be done without a server.
fn here(view: &Entity<Mission>, facts: &Facts, cx: &App, menu: Menu) -> Menu {
    let rows: Vec<_> = rows(facts, cx).collect();
    let mut menu = menu.line();
    if rows.iter().any(|r| can_run_check(r, cx)) {
        menu = menu.item(act(
            "check",
            "Run the repository's check",
            view,
            |this, _, cx| {
                let may = |row: &Row| can_run_check(row, cx);
                accept(this.facts.read(cx), Action::Check, may, cx);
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
    if facts.repos.iter().any(|r| uncommitted(&r.path, cx) > 0) {
        let ask = item("commit", "Ask the agent to commit");
        menu = menu.item(ask.on_click(|_, cx| {
            tell(COMMIT.into(), cx);
        }));
    }
    menu
}
