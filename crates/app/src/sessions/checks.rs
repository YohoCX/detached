//! The Checks tool: the last run of each repository of the mission.

use std::collections::HashSet;

use detached_core::processes::{Unusable, gate::Status};
use detached_core::sessions::acceptance::{Action, Merge, Row};
use detached_core::types::PipelineStatus;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window,
};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, scroll};
use kit::controls::{button, dot, icon_button, tag};
use kit::patterns::{ListRow, Section, banner, empty, list_row, section};
use kit::tokens::{ICON_SMALL, space};

use super::mission::acts::{accept, can_run_check, open_log, run_again};
use super::mission::facts::{Check, Facts, RepoFacts};
use crate::forge;
use crate::pages::Badge;
use crate::panel::{self, Shelf, ToolSpec};
use crate::settings;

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
        keys: None,
        repo: None,
    };
    panel::register_tool(cx, tool);
    crate::seen::on::<ChecksTool>(ChecksTool::set_seen, cx);
}

fn rank(tone: Tone) -> u8 {
    match tone {
        Tone::Bad => 0,
        Tone::Runs => 1,
        Tone::Waits => 2,
        _ => 3,
    }
}

fn own_badge(row: &Row, failed_run: bool) -> Option<(Tone, &'static str)> {
    if matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged)) {
        return None;
    }
    match &row.gate {
        Ok(Status::Failed(_)) => Some((Tone::Bad, "Repository's check: failed")),
        Ok(Status::Needed) if failed_run => Some((Tone::Bad, "Repository's check: failed")),
        Err(Unusable::Broken(_)) if row.commit.is_ok() => {
            Some((Tone::Bad, "Repository's check: cannot run"))
        }
        Err(Unusable::NotAccepted) => Some((Tone::Waits, "Repository's check: needs approval")),
        Ok(Status::Needed | Status::Passed | Status::Unconfigured) | Err(_) => None,
    }
}

fn combine_badges(
    forge: Option<(Tone, SharedString)>,
    local: Vec<(Tone, String)>,
) -> Option<Badge> {
    let mut worst = forge.as_ref().map(|(tone, _)| *tone);
    let mut lines: Vec<String> = forge.into_iter().map(|(_, s)| s.to_string()).collect();
    for (tone, line) in local {
        if worst.is_none_or(|cur| rank(tone) < rank(cur)) {
            worst = Some(tone);
        }
        lines.push(line);
    }
    worst.map(|tone| Badge::State(tone, lines.join("\n").into()))
}

pub(super) fn own_badges(cx: &App) -> Vec<(Tone, String)> {
    let Some(set) = super::mission::facts::set(cx) else {
        return Vec::new();
    };
    let Some(rows) = kernel::workset::acceptance::loaded_preview(cx, set) else {
        return Vec::new();
    };
    let w = Workspace::get(cx);
    let several = rows.len() > 1;
    let mut out: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let needed = matches!(row.gate, Ok(Status::Needed));
            let (tone, words) = own_badge(row, needed && check_failure(row, cx).is_some())?;
            let line = match several {
                true => format!("{}: {words}", w.name_of(&row.repo)),
                false => words.to_owned(),
            };
            Some((tone, line))
        })
        .collect();
    out.sort_by_key(|(tone, _)| rank(*tone));
    out
}

/// Whether a check failed, runs or waits for approval, and where.
pub(super) fn badge(cx: &App) -> Option<Badge> {
    combine_badges(forge::runs(cx), own_badges(cx))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bucket {
    Failed,
    Warned,
    Running,
    Pending,
    Passed,
    Skipped,
}

fn bucket(status: &PipelineStatus, allow_failure: bool) -> Bucket {
    match status {
        PipelineStatus::Failed if allow_failure => Bucket::Warned,
        PipelineStatus::Failed => Bucket::Failed,
        PipelineStatus::Running => Bucket::Running,
        PipelineStatus::Pending | PipelineStatus::Manual => Bucket::Pending,
        PipelineStatus::Success => Bucket::Passed,
        PipelineStatus::Cancelled | PipelineStatus::Skipped => Bucket::Skipped,
    }
}

fn aside(status: &PipelineStatus, took: Option<u64>) -> String {
    use PipelineStatus::*;
    match (status, took) {
        (Success | Failed | Running, Some(secs)) => kit::fmt::took(Some(secs)),
        (Success, None) => String::new(),
        (status, _) => forge::name(status),
    }
}

fn job(id: String, repo: &str, check: &Check, cx: &App) -> ListRow {
    let open = open_log(repo, check);
    let row = list_row(SharedString::from(id), check.job.name.clone())
        .on_click(move |_, w, cx| open(w, cx));
    if bucket(&check.job.status, check.job.allow_failure) == Bucket::Warned {
        let took = kit::fmt::took(check.job.duration);
        let row = row
            .leading(dot(Tone::Waits, "Allowed to fail"))
            .facts(tag("allowed to fail").tone(Tone::Waits));
        return match took.is_empty() {
            true => row,
            false => row.aside(took),
        };
    }
    row.leading(forge::mark(&check.job.status, cx))
        .aside(aside(&check.job.status, check.job.duration))
}

fn acceptance_run(cx: &App) -> Option<&kernel::workset::acceptance::Run> {
    let w = Workspace::get(cx);
    kernel::workset::acceptance::peek(cx, w.scope().id(), w.session_id())
}

fn is_checking(row: &Row, cx: &App) -> bool {
    acceptance_run(cx).is_some_and(|run| run.is_checking(&row.checkout))
}

fn is_dirty(row: &Row) -> bool {
    row.commit.as_ref().is_ok_and(|c| !c.clean)
}

/// Last failed `Action::Check` error for `row` in the active mission.
fn check_failure(row: &Row, cx: &App) -> Option<String> {
    acceptance_run(cx)?.check_failure(row).map(str::to_owned)
}

/// The repository's own check on this disk, when it has one for this commit.
fn own_check(id: String, facts: &Entity<Facts>, row: &Row, cx: &App) -> Option<ListRow> {
    if matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged)) {
        return None;
    }
    if is_checking(row, cx) {
        return Some(
            list_row(SharedString::from(id), "Repository's check")
                .tone(Tone::Ink)
                .leading(forge::mark(&PipelineStatus::Running, cx))
                .aside("running"),
        );
    }
    let failed_run = matches!(row.gate, Ok(Status::Needed))
        .then(|| check_failure(row, cx))
        .flatten();
    let (lead, tone, words) = match &row.gate {
        Ok(Status::Needed) if failed_run.is_some() => {
            (forge::mark(&PipelineStatus::Failed, cx), Tone::Ink, "here")
        }
        Ok(Status::Needed) => (
            dot(Tone::Dim, "Not run").into_any_element(),
            Tone::Dim,
            "not run",
        ),
        Ok(Status::Passed) => (forge::mark(&PipelineStatus::Success, cx), Tone::Ink, "here"),
        Ok(Status::Failed(_)) => (forge::mark(&PipelineStatus::Failed, cx), Tone::Ink, "here"),
        Err(Unusable::NotAccepted) => {
            let at = row.checkout.clone();
            let ask = list_row(SharedString::from(id), "Repository's check")
                .leading(dot(Tone::Waits, "Waits for you"))
                .under("Its command is new: look at it first")
                .on_click(move |_, w, cx| settings::show_check(&at, w, cx));
            return Some(ask);
        }
        Err(Unusable::Broken(why)) if row.commit.is_ok() => {
            let repo = row.checkout.clone();
            let broken = list_row(SharedString::from(id), "Repository's check")
                .leading(forge::mark(&PipelineStatus::Failed, cx))
                .aside("cannot run")
                .under(why.clone())
                .on_click(move |_, w, cx| {
                    panel::open_doc(Doc::Process { repo: repo.clone() }, w, cx);
                });
            return Some(broken);
        }
        Ok(Status::Unconfigured) | Err(_) => return None,
    };
    let own = list_row(SharedString::from(id), "Repository's check")
        .tone(tone)
        .leading(lead)
        .aside(words);
    let own = match &row.gate_log {
        Some(log_id) if matches!(row.gate, Ok(Status::Failed(_) | Status::Passed)) => {
            let doc = Doc::CheckLog {
                repo: row.checkout.clone(),
                id: log_id.clone(),
                name: "Repository's check".into(),
            };
            own.on_click(move |_, w, cx| panel::open_doc(doc.clone(), w, cx))
        }
        _ => own,
    };
    let id = SharedString::from(format!("checks.allow.{}", row.repo));
    let allow = settings::let_agents_work(id, &row.repo, |cx| cx.refresh_windows(), cx);
    let allow = allow.filter(|_| !matches!(row.gate, Ok(Status::Passed)));
    let own = match (&row.gate, failed_run, &row.barred) {
        (Ok(Status::Failed(why)), ..) => own.under(why.clone()),
        (Ok(Status::Needed), Some(why), _) => own.under(why),
        _ if allow.is_some() => own.under("Agents may not work here yet"),
        (Ok(Status::Needed), None, Some(why)) => own.under(why.clone()),
        (Ok(Status::Needed), None, None) if is_dirty(row) => {
            own.under("Commit or stash changes before running the check.")
        }
        _ => own,
    };
    if let Some(allow) = allow {
        return Some(own.offers(allow));
    }
    let running = acceptance_run(cx).is_some_and(|run| run.running);
    let (facts, checkout) = (facts.clone(), row.checkout.clone());
    Some(match can_run_check(row, cx) {
        true => own.action(
            icon_button("run", Icon::Refresh, "Run it")
                .disabled(running)
                .on_click(move |_, _, cx| {
                    let this = |row: &Row| row.checkout == checkout && row.can_check();
                    accept(facts.read(cx), Action::Check, this, cx);
                }),
        ),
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

fn summary_text(counts: &[(&str, usize)]) -> String {
    counts
        .iter()
        .filter(|(_, n)| *n > 0)
        .map(|(word, n)| format!("{n} {word}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Rows with the place of their repository.
type Placed = Vec<(usize, ListRow)>;

#[derive(Default)]
struct Collected {
    failed: Vec<((String, String), ListRow)>,
    running: Placed,
    unaccepted: Vec<(String, ListRow)>,
    pending: Placed,
    passed: Placed,
    warned: Placed,
    skipped: Placed,
    not_run: usize,
    /// Not run, and agents may not work there yet.
    barred: Placed,
    can_run_all: bool,
    /// The repositories where a check failed or has not ended.
    open: HashSet<usize>,
}

impl Collected {
    fn left(&self) -> usize {
        self.not_run + self.barred.len()
    }

    fn total(&self) -> usize {
        self.failed.len()
            + self.running.len()
            + self.unaccepted.len()
            + self.pending.len()
            + self.left()
            + self.passed.len()
            + self.warned.len()
            + self.skipped.len()
    }

    fn all_done(&self) -> bool {
        (!self.passed.is_empty() || !self.warned.is_empty())
            && self.failed.is_empty()
            && self.running.is_empty()
            && self.unaccepted.is_empty()
            && self.pending.is_empty()
            && self.left() == 0
    }
}

fn collect_checks(facts: &Entity<Facts>, cx: &App) -> Collected {
    let all = facts.read(cx);
    let several = all.repos.len() > 1;
    let label_repo = |row: ListRow, repo: &RepoFacts| match several {
        true => row.folder(format!("{} ", repo.name)),
        false => row,
    };
    let mut out = Collected::default();
    for (at, repo) in all.repos.iter().enumerate() {
        for (i, check) in repo.checks(cx).into_iter().enumerate() {
            let row = label_repo(
                job(format!("mission.check.{at}.{i}"), &repo.path, &check, cx),
                repo,
            );
            let kind = bucket(&check.job.status, check.job.allow_failure);
            if kind == Bucket::Failed || kernel::forge::active(&check.job.status) {
                out.open.insert(at);
            }
            match kind {
                Bucket::Failed => {
                    let key = (check.job.name.to_lowercase(), repo.name.to_lowercase());
                    out.failed.push((key, row));
                }
                Bucket::Warned => out.warned.push((at, row)),
                Bucket::Running => out.running.push((at, row)),
                Bucket::Pending => out.pending.push((at, row)),
                Bucket::Passed => out.passed.push((at, row)),
                Bucket::Skipped => out.skipped.push((at, row)),
            }
        }
        let Some(row) = all.row(&repo.path, cx) else {
            continue;
        };
        if matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged)) {
            continue;
        }
        if is_checking(row, cx) {
            if let Some(el) = own_check(format!("mission.check.own.{at}"), facts, row, cx) {
                out.running.push((at, label_repo(el, repo)));
                out.open.insert(at);
            }
            continue;
        }
        match &row.gate {
            Ok(Status::Needed) if check_failure(row, cx).is_some() => {
                if let Some(el) = own_check(format!("mission.check.own.{at}"), facts, row, cx) {
                    let key = ("repository's check".into(), repo.name.to_lowercase());
                    out.failed.push((key, label_repo(el, repo)));
                    out.open.insert(at);
                }
            }
            Ok(Status::Needed) if can_run_check(row, cx) => {
                out.not_run += 1;
                out.can_run_all = true;
            }
            Ok(Status::Needed) => {
                if let Some(el) = own_check(format!("mission.check.own.{at}"), facts, row, cx) {
                    out.barred.push((at, label_repo(el, repo)));
                }
            }
            Ok(Status::Failed(_)) | Err(Unusable::Broken(_)) => {
                if let Some(el) = own_check(format!("mission.check.own.{at}"), facts, row, cx) {
                    let key = ("repository's check".into(), repo.name.to_lowercase());
                    out.failed.push((key, label_repo(el, repo)));
                    out.open.insert(at);
                }
            }
            Ok(Status::Passed) => {
                if let Some(el) = own_check(format!("mission.check.own.{at}"), facts, row, cx) {
                    out.passed.push((at, label_repo(el, repo)));
                }
            }
            Err(Unusable::NotAccepted) => {
                if let Some(el) = own_check(format!("mission.check.own.{at}"), facts, row, cx) {
                    out.unaccepted
                        .push((row.checkout.clone(), label_repo(el, repo)));
                }
            }
            Ok(Status::Unconfigured) => {}
        }
    }
    out.failed.sort_by(|(a, _), (b, _)| a.cmp(b));
    out
}

fn grouped_label(verb: &str, repos: usize) -> String {
    let repos = kit::fmt::count(repos, "repository", "repositories");
    format!("{verb} in {repos}")
}

/// `rows` that say the same; one row for them once they are of several repositories.
fn grouped(rows: Placed, id: &'static str, verb: &str, lead: impl IntoElement) -> Vec<ListRow> {
    let repos = rows.iter().map(|(at, _)| at).collect::<HashSet<_>>().len();
    if repos < 2 {
        return rows.into_iter().map(|(_, row)| row).collect();
    }
    let one = list_row(id, grouped_label(verb, repos)).leading(lead);
    vec![one.on_click(|_, w, cx| panel::open_tool(NAME, w, cx))]
}

/// The checks of the whole mission, collapsed and ordered by urgency.
pub(super) fn group(facts: &Entity<Facts>, cx: &App) -> Option<Section> {
    let c = collect_checks(facts, cx);
    if c.total() == 0 {
        return None;
    }
    let left = c.left();
    let summary = summary_text(&[
        ("failed", c.failed.len()),
        ("running", c.running.len()),
        ("to accept", c.unaccepted.len()),
        ("waiting", c.pending.len()),
        ("not run", left),
        ("passed", c.passed.len()),
        ("skipped", c.skipped.len()),
    ]);
    let all_done = c.all_done();
    let can_run_all = c.can_run_all;
    let mut list: Vec<ListRow> = c.failed.into_iter().map(|(_, r)| r).collect();
    let spin = forge::mark(&PipelineStatus::Running, cx);
    list.extend(grouped(c.running, "mission.check.running", "Running", spin));
    if c.unaccepted.len() > 1 {
        let first = c.unaccepted[0].0.clone();
        list.push(
            list_row(
                "mission.check.accept",
                format!("{} checks need approval", c.unaccepted.len()),
            )
            .leading(dot(Tone::Waits, "Waits for you"))
            .on_click(move |_, w, cx| settings::show_check(&first, w, cx)),
        );
    } else if let Some((_, row)) = c.unaccepted.into_iter().next() {
        list.push(row);
    }
    let wait = forge::mark(&PipelineStatus::Pending, cx);
    list.extend(grouped(c.pending, "mission.check.pending", "Waiting", wait));
    if left == 1 && c.not_run == 0 {
        list.extend(c.barred.into_iter().map(|(_, row)| row));
    } else if left > 0 {
        let label = kit::fmt::count(left, "check not run", "checks not run");
        list.push(
            list_row("mission.check.notRun", label)
                .tone(Tone::Dim)
                .leading(dot(Tone::Dim, "Not run"))
                .on_click(|_, w, cx| panel::open_tool(NAME, w, cx)),
        );
    }
    let (part, whole): (Placed, Placed) =
        (c.passed.into_iter()).partition(|(at, _)| c.open.contains(at));
    let tick = forge::mark(&PipelineStatus::Success, cx);
    list.extend(grouped(whole, "mission.check.passed", "Passed", tick));
    list.extend(part.into_iter().map(|(_, row)| row));
    let warn = dot(Tone::Waits, "Allowed to fail");
    list.extend(grouped(
        c.warned,
        "mission.check.warned",
        "Allowed to fail",
        warn,
    ));
    let dim = forge::mark(&PipelineStatus::Skipped, cx);
    list.extend(grouped(c.skipped, "mission.check.skipped", "Skipped", dim));
    let more = list.len() > super::mission::LIMIT;
    list.truncate(super::mission::LIMIT);
    if more {
        list.push(
            list_row("mission.checks.all", "All checks")
                .on_click(|_, w, cx| panel::open_tool(NAME, w, cx)),
        );
    }
    let mut s = section("mission.checks", "Checks")
        .summary(summary)
        .folded(super::mission::folded("checks", all_done, cx))
        .on_fold(|to, _, cx| super::mission::set_folded("checks", to, cx))
        .rows(list);
    if can_run_all {
        let facts = facts.clone();
        let running = acceptance_run(cx).is_some_and(|run| run.running);
        let run = button("mission.checks.runAll", "Run all")
            .quiet()
            .disabled(running)
            .on_click(move |_, _, cx| {
                let may = |row: &Row| can_run_check(row, cx);
                accept(facts.read(cx), Action::Check, may, cx);
            });
        s = s.action(run);
    }
    Some(s)
}

struct ChecksTool {
    facts: Entity<Facts>,
    _subscriptions: [Subscription; 2],
}

impl ChecksTool {
    fn new(cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        let facts = Facts::shared(cx);
        facts.update(cx, |f, cx| f.hold_by(id, true, cx));
        Self {
            _subscriptions: [
                cx.observe(&facts, |_, _, cx| cx.notify()),
                kernel::workset::acceptance::observe_all(cx, |_, cx| cx.notify()),
            ],
            facts,
        }
    }

    fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        self.facts.update(cx, |f, cx| f.hold_by(id, seen, cx));
    }

    fn repo(&self, at: usize, repo: &RepoFacts, cx: &Context<Self>) -> Option<Section> {
        let rows = rows("checks", at, &self.facts, cx);
        let runs = repo.last_runs(cx);
        if rows.is_empty() && (runs.is_empty() || !repo.jobs_loaded(cx)) {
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
            let path = [repo.path.clone()];
            let again = button(("checks.again", at), "Run again").quiet();
            again.on_click(cx.listener(move |this, _, _, cx| {
                for repo in this.facts.read(cx).repos_at(&path) {
                    run_again(repo, cx);
                }
            }))
        });
        Some(head.action(row().gap(space::XS).children(again).child(all)))
    }
}

impl Render for ChecksTool {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let repos = &self.facts.read(cx).repos;
        let sections = repos.iter().enumerate();
        let runs: Vec<_> = sections
            .filter_map(|(at, repo)| self.repo(at, repo, cx))
            .collect();
        let known = |r: &RepoFacts| (r.path.clone(), r.name.clone(), r.runs_known(cx));
        let (why, told) = forge::bare(repos.iter().map(known).collect());
        let why = match Workspace::get(cx).loaded() {
            true => why,
            false => forge::Bare::Reading,
        };
        let again = || {
            button("checks.retry", "Try again").on_click(cx.listener(|this, _, _, cx| {
                this.facts.update(cx, |facts, cx| facts.refresh(cx));
            }))
        };
        let told = told.filter(|_| !runs.is_empty() || matches!(why, forge::Bare::Empty));
        let told = told.map(|why| {
            let bar = banner("checks.trouble", why).tone(Tone::Bad);
            bar.button(again())
        });
        let none = runs.is_empty().then(|| {
            let none = empty("No checks have run for this branch.");
            why.say("checks", again(), none)
        });
        let more = list_row("checks.all", "All runs")
            .leading(Icon::History.size(ICON_SMALL))
            .on_click(|_, w, cx| panel::open_tool("pipelines", w, cx));
        column()
            .id("checks")
            .test_support()
            .size_full()
            .gap_0()
            .px(space::WORDS - space::XS / 2.)
            .children(told)
            .children(none)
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

#[cfg(test)]
mod tests {
    use detached_core::processes::{Unusable, gate::Status};
    use detached_core::sessions::ComparisonBase;
    use detached_core::sessions::acceptance::{Commit, Merge, Row};
    use detached_core::types::PipelineStatus;
    use kit::Tone;

    use super::{Bucket, bucket, combine_badges, grouped_label, own_badge, summary_text};
    use crate::pages::Badge;

    fn row(gate: Result<Status, Unusable>, merge: Result<Merge, String>, ok_commit: bool) -> Row {
        let commit = match ok_commit {
            true => Ok(Commit {
                branch: "retry".into(),
                sha: "abc".into(),
                ahead: Ok(1),
                clean: true,
            }),
            false => Err("missing".into()),
        };
        Row {
            repo: "/r".into(),
            checkout: "/wt".into(),
            base: ComparisonBase::Unavailable(String::new()),
            commit,
            gate,
            gate_log: None,
            target: Ok("main".into()),
            behind: None,
            merge,
            staged: Ok(None),
            merged: false,
            loose: false,
            barred: None,
        }
    }

    #[test]
    fn allow_failure_jobs_warn_instead_of_failing() {
        use PipelineStatus::*;
        assert_eq!(bucket(&Failed, false), Bucket::Failed);
        assert_eq!(bucket(&Failed, true), Bucket::Warned);
        assert_eq!(bucket(&Success, true), Bucket::Passed);
        assert_eq!(bucket(&Running, true), Bucket::Running);
        assert_eq!(bucket(&Pending, true), Bucket::Pending);
        assert_eq!(bucket(&Manual, true), Bucket::Pending);
        assert_eq!(bucket(&Skipped, true), Bucket::Skipped);
        assert_eq!(bucket(&Cancelled, true), Bucket::Skipped);
    }

    #[test]
    fn checks_badge_includes_repository_checks_and_keeps_worst_tone() {
        let ff = Ok(Merge::FastForward {
            head: "h".into(),
            tree: None,
        });
        assert_eq!(
            own_badge(&row(Ok(Status::Passed), ff.clone(), true), false),
            None
        );
        assert_eq!(
            own_badge(&row(Ok(Status::Needed), ff.clone(), true), false),
            None
        );
        assert_eq!(
            own_badge(&row(Ok(Status::Needed), ff.clone(), true), true),
            Some((Tone::Bad, "Repository's check: failed"))
        );
        assert_eq!(
            own_badge(
                &row(Ok(Status::Failed("boom".into())), ff.clone(), true),
                false
            ),
            Some((Tone::Bad, "Repository's check: failed"))
        );
        assert_eq!(
            own_badge(
                &row(Err(Unusable::Broken("bad".into())), ff.clone(), true),
                false
            ),
            Some((Tone::Bad, "Repository's check: cannot run"))
        );
        assert_eq!(
            own_badge(
                &row(Err(Unusable::Broken("bad".into())), ff.clone(), false),
                false
            ),
            None
        );
        assert_eq!(
            own_badge(&row(Err(Unusable::NotAccepted), ff, true), false),
            Some((Tone::Waits, "Repository's check: needs approval"))
        );
        assert_eq!(
            own_badge(
                &row(
                    Ok(Status::Failed("boom".into())),
                    Ok(Merge::NoCommits),
                    true
                ),
                false
            ),
            None
        );

        assert_eq!(combine_badges(None, vec![]), None);
        assert_eq!(
            combine_badges(
                None,
                vec![(Tone::Waits, "Repository's check: needs approval".into())]
            ),
            Some(Badge::State(
                Tone::Waits,
                "Repository's check: needs approval".into()
            ))
        );
        assert_eq!(
            combine_badges(
                Some((Tone::Runs, "Pipeline #1: running".into())),
                vec![(Tone::Bad, "Repository's check: failed".into())]
            ),
            Some(Badge::State(
                Tone::Bad,
                "Pipeline #1: running\nRepository's check: failed".into()
            ))
        );
    }

    #[test]
    fn summary_text_joins_only_nonzero_counts() {
        assert_eq!(summary_text(&[("not run", 8), ("passed", 0)]), "8 not run");
        assert_eq!(summary_text(&[("failed", 0), ("passed", 3)]), "3 passed");
        assert_eq!(
            summary_text(&[("failed", 1), ("running", 2), ("passed", 4)]),
            "1 failed, 2 running, 4 passed"
        );
    }

    #[test]
    fn grouped_label_counts_repositories() {
        assert_eq!(grouped_label("Passed", 6), "Passed in 6 repositories");
        assert_eq!(grouped_label("Running", 2), "Running in 2 repositories");
    }
}
