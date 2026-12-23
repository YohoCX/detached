//! The Checks tool: the last run of each repository of the mission.

use detached_core::processes::gate::Status;
use detached_core::sessions::acceptance::{Action, Merge, Row};
use detached_core::types::PipelineStatus;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kit::Tone;
use kit::basis::{Icon, column, row, scroll, spinner};
use kit::controls::{button, dot, icon_button};
use kit::patterns::{ListRow, Section, empty, list_row, section};
use kit::tokens::{ICON_SMALL, space};

use super::mission::acts::{accept, open_log, run_again};
use super::mission::facts::{Check, Facts, RepoFacts};
use crate::forge;
use crate::pages::Badge;
use crate::panel::{self, Shelf, ToolSpec};

pub(super) const NAME: &str = "checks";

pub(super) fn register(cx: &mut App) {
    let tool = ToolSpec {
        name: NAME,
        id: "tab.checks",
        title: "Checks",
        icon: Icon::Check,
        shelf: Shelf::Add(10),
        action: Some("room.ci"),
        badge: Some(badge),
        view: |_, cx| cx.new(ChecksTool::new).into(),
        shown: None,
        repo: None,
    };
    panel::register_tool(cx, tool);
}

/// Whether a check failed or runs, and where.
pub(super) fn badge(cx: &App) -> Option<Badge> {
    forge::runs(cx).map(|(tone, words)| Badge::State(tone, words))
}

fn mark(status: &PipelineStatus, cx: &App) -> gpui_kit::AnyElement {
    use PipelineStatus::*;
    let icon = |icon: Icon, tone: Tone| {
        let color = tone.color(cx);
        div()
            .text_color(color)
            .child(icon.size(ICON_SMALL))
            .into_any_element()
    };
    match status {
        Success => icon(Icon::Check, Tone::Good),
        Failed => icon(Icon::Close, Tone::Bad),
        Running => div()
            .size(ICON_SMALL)
            .child(spinner(Tone::Runs.color(cx)))
            .into_any_element(),
        Pending => dot(Tone::Waits, "Waits to run").into_any_element(),
        Manual => dot(Tone::Waits, "Waits for a person").into_any_element(),
        Canceled | Skipped => dot(Tone::Dim, "Did not run").into_any_element(),
    }
}

fn aside(status: &PipelineStatus, took: Option<u64>) -> String {
    use PipelineStatus::*;
    match (status, took) {
        (Success | Failed | Running, Some(secs)) => forge::took(Some(secs)),
        (Success, None) => String::new(),
        (Manual, _) => "by hand".into(),
        (status, _) => forge::name(status),
    }
}

fn job(id: String, repo: &str, check: &Check, cx: &App) -> ListRow {
    let open = open_log(repo, check);
    list_row(SharedString::from(id), check.job.name.clone())
        .leading(mark(&check.job.status, cx))
        .aside(aside(&check.job.status, check.job.duration))
        .on_click(move |_, w, cx| open(w, cx))
}

/// The repository's own check on this disk, when it has one for this commit.
fn own_check(id: String, facts: &Entity<Facts>, row: &Row, cx: &App) -> Option<ListRow> {
    if matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged)) {
        return None;
    }
    let (status, words) = match &row.gate {
        Ok(Status::Needed) => (PipelineStatus::Pending, "not run"),
        Ok(Status::Passed) => (PipelineStatus::Success, "here"),
        Ok(Status::Failed(_)) => (PipelineStatus::Failed, "here"),
        Err(why) if why == "Accept it on the Sharing page first." => {
            let at = row.checkout.clone();
            let ask = list_row(SharedString::from(id), "Repository's check")
                .leading(dot(Tone::Waits, "Waits for you"))
                .under("Its command is new: look at it first")
                .on_click(move |_, _, cx| crate::settings::open_sharing_check(at.clone(), cx));
            return Some(ask);
        }
        Ok(Status::Unconfigured) | Err(_) => return None,
    };
    let own = list_row(SharedString::from(id), "Repository's check")
        .leading(mark(&status, cx))
        .aside(words);
    let own = match &row.gate {
        Ok(Status::Failed(why)) => own.under(why.clone()),
        _ => own,
    };
    let (facts, checkout) = (facts.clone(), row.checkout.clone());
    Some(match row.can_check() {
        true => own.action(icon_button("run", Icon::Refresh, "Run it").on_click(
            move |_, _, cx| {
                let this = |row: &Row| row.checkout == checkout && row.can_check();
                accept(facts.read(cx), Action::Check, this, cx);
            },
        )),
        false => own,
    })
}

fn rows(prefix: &str, at: usize, facts: &Entity<Facts>, cx: &App) -> Vec<ListRow> {
    let all = facts.read(cx);
    let repo = &all.repos[at];
    let jobs = repo.checks(cx).into_iter().enumerate();
    let jobs = jobs.map(|(i, check)| job(format!("{prefix}.{at}.{i}"), &repo.path, &check, cx));
    let own = all.row(&repo.path, cx);
    let own = own.and_then(|row| own_check(format!("{prefix}.own.{at}"), facts, row, cx));
    jobs.chain(own).collect()
}

/// The checks of the whole mission; with several repositories a row says which.
pub(super) fn group(facts: &Entity<Facts>, cx: &App) -> Option<Section> {
    let repos = &facts.read(cx).repos;
    let several = repos.len() > 1;
    let mut all = Vec::new();
    for (at, repo) in repos.iter().enumerate() {
        for row in rows("mission.check", at, facts, cx) {
            all.push(match several {
                true => row.folder(format!("{} ", repo.name)),
                false => row,
            });
        }
    }
    (!all.is_empty()).then(|| section("mission.checks", "Checks").rows(all))
}

struct ChecksTool {
    facts: Entity<Facts>,
    _facts: Subscription,
}

impl ChecksTool {
    fn new(cx: &mut Context<Self>) -> Self {
        let facts = Facts::shared(cx);
        Self {
            _facts: cx.observe(&facts, |_, _, cx| cx.notify()),
            facts,
        }
    }

    fn repo(&self, at: usize, repo: &RepoFacts, cx: &Context<Self>) -> Option<Section> {
        let rows = rows("checks", at, &self.facts, cx);
        let runs = repo.last_runs(cx);
        if rows.is_empty() && runs.is_empty() {
            return None;
        }
        let head = section(("checks.repo", at), repo.name.clone())
            .icon(Icon::Repo)
            .rows(rows);
        let path = repo.path.clone();
        let all = format!("All runs of {}", repo.name);
        let all = icon_button(("checks.all", at), Icon::History, all)
            .on_click(move |_, w, cx| forge::show_runs(path.clone(), w, cx));
        let again = runs.iter().any(|run| run.retryable).then(|| {
            let again = button(("checks.again", at), "Run again").quiet();
            again.on_click(cx.listener(move |this, _, _, cx| {
                run_again(&this.facts.read(cx).repos[at], cx);
            }))
        });
        Some(head.action(row().gap(space::XS).children(again).child(all)))
    }
}

impl Render for ChecksTool {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let repos = self.facts.read(cx).repos.iter().enumerate();
        let runs: Vec<_> = repos
            .filter_map(|(at, repo)| self.repo(at, repo, cx))
            .collect();
        let more = list_row("checks.all", "All runs")
            .leading(Icon::History.size(ICON_SMALL))
            .on_click(|_, w, cx| panel::open_tool("pipelines", w, cx));
        column()
            .id("checks")
            .test_support()
            .size_full()
            .gap_0()
            .px(space::WORDS - space::XS / 2.)
            .when(runs.is_empty(), |d| {
                d.child(empty("No checks have run for this branch."))
            })
            .child(scroll(
                "checks.runs",
                column()
                    .gap(space::LG)
                    .pb(space::MD)
                    .children(runs)
                    .child(more),
            ))
    }
}
