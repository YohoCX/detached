//! A task of Council: its rounds, the newest first, each with what became of its findings.

use detached_core::council::record::Ending;
use detached_core::council::run::Start;
use detached_core::council::track::Track;
use detached_core::council::{Counts, Run, ThreadMark};
use gpui_kit::relative;
use kernel::calls::{CouncilAction, CouncilRef, Scope};
use kernel::resource::Known;
use kit::basis::{heading, scroll, small, tiny};
use kit::controls::dot;
use kit::patterns::{ListRow, banner, empty, list_row};
use kit::tokens::{CHEVRON, METER, height};

use super::*;

pub(super) struct TaskDocs;
impl DocKind for TaskDocs {
    fn view(&self, doc: &mut Doc, read_only: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let Doc::CouncilTask { repo, task } = doc else {
            unreachable!()
        };
        let (repo, task) = (repo.clone(), task.clone());
        cx.new(|cx| TaskView {
            rounds: Interest::view(kernel::council::rounds_view(cx, &repo, read_only), cx),
            read_only,
            starting: false,
            _runs: kernel::council::live::observe_runs(cx),
            scope: Workspace::get(cx).scope().clone(),
            repo,
            task,
        })
        .into()
    }
    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::CouncilTask { repo, task } = doc else {
            unreachable!()
        };
        format!("doc.council-task.{repo}.{task}").into()
    }
    fn title(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString {
        let Doc::CouncilTask { task, .. } = doc else {
            unreachable!()
        };
        let view = view.and_then(|v| v.clone().downcast::<TaskView>().ok());
        let rounds = view.and_then(|v| v.read(cx).rounds.read(cx).value.as_ref());
        rounds
            .map_or_else(|| task.clone(), |r| finding::name_of(r, task))
            .into()
    }
}

struct TaskView {
    scope: Scope,
    repo: String,
    task: String,
    rounds: Interest<Rounds>,
    read_only: bool,
    starting: bool,
    _runs: Subscription,
}

pub(crate) fn open(repo: &str, task: &str, round: &str, finding: Option<&str>, cx: &mut App) {
    let scope = Workspace::get(cx).scope().id().clone();
    let doc = round_doc(&scope, repo, task, round, finding, cx);
    Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
}

/// Takes the findings of a run off what waits, on the machine that has it; an older one keeps them.
pub(crate) fn read(scope: &Scope, [repo, task, run]: [&str; 3], cx: &mut App) {
    if scope.is_older() {
        return;
    }
    let run = CouncilRef {
        repo: repo.into(),
        task: task.into(),
        run: run.into(),
    };
    let route = super::live::current_route(scope, cx);
    super::live::report(route.council_action(cx, run, CouncilAction::Seen), cx);
}

pub(crate) fn round_doc(
    scope: &ScopeId,
    repo: &str,
    task: &str,
    round: &str,
    finding: Option<&str>,
    cx: &mut App,
) -> Doc {
    if let Some(finding) = finding {
        kernel::ui_state::set(&selection_key(scope, repo, task, round), finding, cx);
        kernel::ui_state::set("council.mode", 2usize, cx);
    }
    Doc::Council {
        repo: repo.into(),
        task: task.into(),
        round: round.into(),
    }
}

impl TaskView {
    fn open_round(&self, round: &str, finding: Option<&str>, w: &mut Window, cx: &mut App) {
        let doc = round_doc(self.scope.id(), &self.repo, &self.task, round, finding, cx);
        if self.read_only {
            crate::dock::open_archived(doc, w, cx);
        } else if Workspace::get(cx).scope().id() == self.scope.id() {
            Workspace::global(cx).update(cx, |work, cx| work.show(doc, cx));
        }
    }
}

fn fate(task: &kernel::council::Task, index: usize, finding: &str) -> String {
    if let Some(t) = &task.track {
        return t
            .of(&task.rounds[index], finding)
            .map_or("set aside".into(), |(t, m)| {
                format!("{} → {}", m.text(), t.fate.text())
            });
    }
    let Some(thread) = task
        .threads
        .iter()
        .find(|t| t.rounds[index].as_ref().and_then(|o| o.finding.as_deref()) == Some(finding))
    else {
        return "→ still open".into();
    };
    let later = thread.rounds.iter().enumerate().skip(index + 1);
    let label = |i: usize| task.rounds[i].split('-').next().unwrap_or(&task.rounds[i]);
    if let Some((i, _)) = later
        .clone()
        .find(|(_, o)| o.as_ref().is_some_and(|o| o.mark == ThreadMark::Returned))
    {
        return format!("returned in {}", label(i));
    }
    if let Some((i, _)) = later
        .clone()
        .find(|(_, o)| o.as_ref().is_some_and(|o| o.mark == ThreadMark::Fixed))
    {
        return format!("→ fixed {}", label(i));
    }
    "→ still open".into()
}

/// How much was found, as long as the round that found the most.
fn bar(counts: Counts, most: usize, cx: &App) -> impl IntoElement {
    let all = [
        (counts.critical, "critical"),
        (counts.major, "major"),
        (counts.minor, "minor"),
    ];
    let all = all.into_iter().filter(|(n, _)| *n > 0);
    let parts: Vec<_> = all
        .map(|(n, severity)| {
            div()
                .h_full()
                .w(relative(n as f32 / most as f32))
                .bg(finding::tone(severity).color(cx))
        })
        .collect();
    div().flex().w_full().h(METER).children(parts)
}

/// The profile of a round, or the models that worked in it.
fn who(run: &Run) -> String {
    if !run.profile.is_empty() {
        return run.profile.clone();
    }
    let model = |p: &detached_core::council::Participant| {
        let model = match p.actual_model.is_empty() {
            true => &p.requested_model,
            false => &p.actual_model,
        };
        match p.effort.is_empty() {
            true => model.clone(),
            false => format!("{model}·{}", p.effort),
        }
    };
    let mut models: Vec<_> = run.participants.iter().map(model).collect();
    models.retain(|m| !m.is_empty());
    models.sort();
    models.dedup();
    match models.is_empty() {
        true => "–".into(),
        false => models.join(", "),
    }
}

impl TaskView {
    fn start(&mut self, mut start: Start, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.starting, true) {
            return;
        }
        let config = kernel::chat::provider_config_in(self.scope.id(), cx);
        start.who = start.who.on(&config);
        let started = super::live::start(&self.scope, start, cx);
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = started.await;
            _ = this.update(cx, |this, cx| {
                this.starting = false;
                cx.notify();
            });
            if let Err(e) = done {
                cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// Whether the loop stops, and Next round while it goes on.
    fn looping(
        &self,
        track: &Track,
        rounds: &Rounds,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let open = track.gating().count();
        let due = rounds.tasks.get(&self.task).is_some_and(|t| t.due);
        let last = track.rounds.last();
        let runs = last.is_some_and(|run| {
            kernel::council::live::find_in(self.scope.id(), cx, &self.repo, &self.task, run)
                .is_some_and(|c| c.read(cx).state.ended.is_none())
        });
        let (words, next) = match () {
            _ if track.running && runs => ("The latest round is running".to_string(), false),
            _ if due => ("Changed since the latest round".into(), true),
            _ if track.running || !track.complete => {
                ("The latest round did not finish".into(), true)
            }
            _ if open == 0 => ("No major or critical finding is open".into(), false),
            _ => (format!("{open} major or critical still open"), true),
        };
        let start = rounds.next(&self.task).filter(|_| next && !self.read_only);
        let start = start.map(|s| {
            let once = if s.untrusted {
                "read-only this once, "
            } else {
                ""
            };
            let what = if due { "Re-check" } else { "Next round" };
            let estimate = match rounds.estimate("gate") {
                Some(e) => format!("about {} tokens", kit::fmt::tokens(e)),
                None => "estimate unknown".into(),
            };
            button("council.task.next", what)
                .main()
                .busy(self.starting)
                .tip(format!("{what}: gate, {once}{estimate}"))
                .on_click(cx.listener(move |this, _, _, cx| this.start(s.clone(), cx)))
        });
        row()
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .id("council.task.loop")
                    .test_support()
                    .aria_label(words.clone())
                    .tooltip(kit::controls::tip(words.clone()))
                    .flex_1()
                    .min_w_0()
                    .child(small(words).dim()),
            )
            .children(start)
    }

    fn head(
        &self,
        task: &kernel::council::Task,
        rounds: &Rounds,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let major = |c: Option<&Counts>| c.map_or(0, |c| c.major);
        let last = task
            .rounds
            .last()
            .and_then(|r| rounds.records.get(&(self.task.clone(), r.clone())));
        let count = kit::fmt::count(task.rounds.len(), "round", "rounds");
        let facts = match last.is_none_or(detached_core::council::record::State::seeks_findings) {
            true => format!(
                "{count} · majors {} → {}",
                major(task.counts.first()),
                major(task.counts.last())
            ),
            false => count,
        };
        // An issue's or a document's task has no loop: no round gates it.
        let track = task
            .track
            .as_ref()
            .filter(|_| rounds.next(&self.task).is_some());
        let name = finding::name_of(rounds, &self.task);
        column()
            .flex_none()
            .min_w_0()
            .gap(space::XS)
            .p(space::SM)
            .child(
                column()
                    .id("council.task.header")
                    .test_support()
                    .aria_label(format!("{name} · {facts}"))
                    .min_w_0()
                    .gap_0()
                    .child(heading(name))
                    .child(tiny(facts).faint()),
            )
            .children(track.map(|track| self.looping(track, rounds, cx)))
    }

    fn fold_key(&self, round: &str) -> String {
        match self.scope.id() {
            of if of.is_local() => format!("council.expanded.{}.{}.{round}", self.repo, self.task),
            of => of.ui_key("council.expanded", &[&self.repo, &self.task, round]),
        }
    }

    fn expanded(&self, round: &str, cx: &App) -> bool {
        kernel::ui_state::get(&self.fold_key(round), cx).unwrap_or(false)
    }

    fn round_row(
        &self,
        run: &Run,
        record: Option<&detached_core::council::record::State>,
        ending: Option<Ending>,
        (counts, most): (Counts, usize),
        cx: &Context<Self>,
    ) -> ListRow {
        let name = &run.round;
        let key = self.fold_key(name);
        let expanded = self.expanded(name, cx);
        let time = match run.started_at {
            0 => "–".into(),
            at => crate::util::ago_text(at / 1000, crate::util::now()),
        };
        let found = finding::result(counts, record, ending);
        let who = who(run);
        let label = format!("{name} · {who} · {found} · {time}");
        let mark = match ending {
            Some(Ending::Failed) => Some(dot(Tone::Bad, "Failed")),
            _ => finding::troubled(run)
                .then(|| dot(Tone::Waits, "An agent failed or gave a warning")),
        };
        let bar = column()
            .id(SharedString::from(format!("council.task.bar.{name}")))
            .test_support()
            .aria_label(found.clone())
            .flex_none()
            .w(kit::tokens::width::letters(24))
            .gap(space::XS / 2.)
            .child(tiny(found).dim())
            .child(bar(counts, most, cx));
        let round = name.clone();
        let open = SharedString::from(format!("council.task.open.{name}"));
        let open = kit::controls::icon_button(open, Icon::Next, "Open")
            .on_click(cx.listener(move |view, _, w, cx| view.open_round(&round, None, w, cx)));
        let round = name.clone();
        let fold = if expanded { Icon::Down } else { Icon::Chevron };
        list_row(
            SharedString::from(format!("council.task.round.{name}")),
            name.clone(),
        )
        .under(format!("{who} · {time}"))
        .tip(label.clone())
        .says(label)
        .leading(fold.size(CHEVRON))
        .facts(row().flex_none().children(mark).child(bar))
        .action(open)
        .on_click(cx.listener(move |view, e: &ClickEvent, w, cx| {
            if e.click_count() > 1 {
                view.open_round(&round, None, w, cx);
            } else {
                kernel::ui_state::set(&key, !expanded, cx);
                cx.notify();
            }
        }))
    }

    /// A round, with what became of its findings while it is unfolded, and the fixes after it.
    fn round(
        &self,
        rounds: &Rounds,
        task: &kernel::council::Task,
        i: usize,
        run: &Run,
        most: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let name = &run.round;
        let at = (run.task.clone(), name.clone());
        let scope = self.scope.id();
        let live = kernel::council::live::find_in(scope, cx, &self.repo, &self.task, name);
        let record = rounds.records.get(&at);
        let ending = finding::ending(run, record, live.is_some());
        let findings = run.findings.iter().filter(|_| self.expanded(name, cx));
        let findings = findings.map(|f| {
            let fate = fate(task, i, &f.id);
            let (round, id) = (name.clone(), f.id.clone());
            let row = SharedString::from(format!("council.task.finding.{name}.{}", f.id));
            finding::row(row, f.title.clone(), &f.severity)
                .says(format!("{} · {fate}", f.title))
                .aside(fate)
                .on_click(
                    cx.listener(move |view, _, w, cx| view.open_round(&round, Some(&id), w, cx)),
                )
        });
        let fix = task.fixes[i].as_ref().filter(|_| i > 0).map(|fix| {
            let label = format!("fix {}  {}", fix.commits.join(", "), fix.stat);
            div()
                .id(SharedString::from(format!("council.task.fix.{name}")))
                .test_support()
                .aria_label(label.clone())
                .min_w_0()
                .px(space::SM)
                .child(tiny(label).faint())
        });
        column()
            .min_w_0()
            .gap_0()
            .child(self.round_row(run, record, ending, (task.counts[i], most), cx))
            .child(
                column()
                    .gap_0()
                    .pl(height::row() - space::SM)
                    .children(findings)
                    .children(fix),
            )
            .into_any_element()
    }
}

impl Render for TaskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let resource = self.rounds.read(cx);
        let error = resource.known().error().map(|e| {
            banner("council.task.error", e.to_owned())
                .tone(Tone::Bad)
                .button(
                    button("council.task.retry", "Try again")
                        .quiet()
                        .on_click(cx.listener(|view, _, _, cx| view.rounds.refresh(cx))),
                )
        });
        let content = match resource.known() {
            Known::Is(rounds, _) => match rounds.tasks.get(&self.task) {
                Some(task) => {
                    let all = task.counts.iter().map(|c| c.critical + c.major + c.minor);
                    let most = all.max().unwrap_or(1).max(1);
                    let shown = task.rounds.iter().enumerate().rev();
                    let shown = shown.filter_map(|(i, name)| {
                        let of = |r: &&Run| r.task == self.task && &r.round == name;
                        let run = rounds.runs.iter().find(of)?;
                        Some(self.round(rounds, task, i, run, most, cx))
                    });
                    let shown: Vec<_> = shown.collect();
                    Some(
                        column()
                            .gap(space::XS)
                            .child(self.head(task, rounds, cx))
                            .children(shown)
                            .into_any_element(),
                    )
                }
                None => Some(empty("This task has no rounds.").into_any_element()),
            },
            Known::Reading => Some(empty("Loading the rounds…").into_any_element()),
            Known::Failed(_) => None,
        };
        let content = column()
            .id("council.task")
            .test_support()
            .min_w_0()
            .w_full()
            .px(space::XS)
            .children(error)
            .children(content);
        div()
            .size_full()
            .min_w_0()
            .child(scroll("council.task.scroll", content))
    }
}
