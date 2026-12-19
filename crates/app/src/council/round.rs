use std::collections::HashMap;
use std::path::Path;

use super::*;
use crate::files::{Links, markdown_options_in};
use detached_core::council::record::{Disposition, End, Gate, Of, State};
use detached_core::council::track::{self, Fate, Track};
use detached_core::council::{Finding, Participant, Run};
use gpui_kit::component::input::{Enter, Escape, InputState};
use gpui_kit::{AnyElement, ClipboardItem, FocusHandle, KeyDownEvent, component::tooltip::Tooltip};
use kernel::calls::{CouncilAction, CouncilRef, Scope};
use kernel::council::live;
use render::{Markdown, MarkdownMode};
use ui::Edge;
use ui::key_hints::HintClick;

pub(super) struct CouncilDocs;
impl DocKind for CouncilDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "chats"
    }
    fn view(&self, doc: &mut Doc, read_only: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Council { repo, task, round } = doc else {
            unreachable!()
        };
        let (repo, task, round) = (repo.clone(), task.clone(), round.clone());
        let scope = Workspace::get(cx).scope().clone();
        cx.new(|cx| {
            let live = (!read_only)
                .then(|| live::find_in(scope.id(), cx, &repo, &task, &round))
                .flatten()
                .map(|p| RunView::attach_live(p, cx));
            RunView {
                read_only,
                scope,
                live,
                _runs: Subscription::join(
                    live::observe_runs(cx),
                    kernel::council::fixes::observe_runs(cx),
                ),
                confirm: None,
                reason: None,
                fixes: HashMap::new(),
                timeline_events: false,
                timeline_toggle: cx.focus_handle().tab_stop(true),
                findings_focus: cx.focus_handle().tab_stop(true),
                filter: FindingsFilter::All,
                flow_focus: HashMap::new(),
                flow_selection: None,
                rounds: Interest::view(kernel::council::rounds_view(cx, &repo, read_only), cx),
                mode: kernel::ui_state::get("council.mode", cx).unwrap_or(2),
                repo,
                task,
                round,
                diff: None,
                show_aside: false,
                selected: None,
                selected_data: None,
                range: None,
                markdown: None,
            }
        })
        .into()
    }
    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Council { repo, task, round } = doc else {
            unreachable!()
        };
        format!("doc.council.{repo}.{task}.{round}").into()
    }
    fn title(&self, doc: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        let Doc::Council { task, round, .. } = doc else {
            unreachable!()
        };
        format!("{task} / {round}").into()
    }
    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<RunView>() {
            v.update(cx, |v, cx| {
                v.mode = kernel::ui_state::get("council.mode", cx).unwrap_or(2);
                v.sync_selection(cx);
                cx.notify();
                if let Some(diff) = &v.diff {
                    diff.read(cx).raise(cx);
                }
            });
        }
    }
    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        let v = view.clone().downcast::<RunView>().ok()?;
        let v = v.read(cx);
        v.shows_findings(cx).then(|| v.findings_focus.clone())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FindingsFilter {
    All,
    Open,
    Verified,
}

fn participant_label(p: &Participant) -> String {
    format!(
        "{} · {} · {}{}{}",
        p.name,
        if p.degraded { "degraded" } else { "done" },
        if p.actual_model.is_empty() {
            "model unavailable"
        } else {
            &p.actual_model
        },
        if p.actual_model != p.requested_model && !p.requested_model.is_empty() {
            format!(" (actual; requested {})", p.requested_model)
        } else {
            String::new()
        },
        if p.cause.is_empty() {
            String::new()
        } else {
            format!(" · {}", p.cause)
        }
    )
}

fn short_location(file: &str, line: u32) -> String {
    let name = Path::new(file)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(file);
    if line > 0 {
        format!("{name}:{line}")
    } else {
        name.to_string()
    }
}

type LiveRun = (
    Entity<live::Council>,
    Subscription,
    gpui_kit::Task<()>,
    Entity<()>,
);

pub(super) struct RunView {
    scope: Scope,
    _runs: Subscription,
    read_only: bool,
    live: Option<LiveRun>,
    confirm: Option<String>,
    reason: Option<(String, Entity<InputState>)>,
    fixes: HashMap<String, (Entity<super::fix::FixCard>, Subscription)>,
    pub(super) timeline_events: bool,
    timeline_toggle: FocusHandle,
    findings_focus: FocusHandle,
    filter: FindingsFilter,
    flow_focus: HashMap<usize, FocusHandle>,
    pub(super) flow_selection: Option<usize>,
    pub repo: String,
    task: String,
    round: String,
    rounds: Interest<Rounds>,
    diff: Option<Entity<DiffView>>,
    show_aside: bool,
    pub mode: usize,
    selected: Option<String>,
    selected_data: Option<Finding>,
    range: Option<(String, String)>,
    markdown: Option<Entity<Markdown>>,
}

impl RunView {
    fn attach_live(p: Entity<live::Council>, cx: &mut Context<Self>) -> LiveRun {
        let watch = cx.observe(&p, |_, _, cx| cx.notify());
        let hold = live::hold(&p, cx);
        (p, watch, super::live::ticking(cx), hold)
    }

    pub(super) fn flow_focus(&mut self, node: usize, cx: &App) -> gpui_kit::FocusHandle {
        self.flow_focus
            .entry(node)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// The run: as the live council has it, else as its record or archive reads, with the findings a
    /// dismissal covers set aside.
    fn run(&self, cx: &App) -> Option<Run> {
        let mut run = match &self.live {
            Some((p, ..)) => p.read(cx).state.run(&self.task, &self.round),
            None => {
                let rounds = self.rounds.read(cx).value.as_ref()?;
                let one = |r: &&Run| r.task == self.task && r.round == self.round;
                rounds.runs.iter().find(one)?.clone()
            }
        };
        if let Some(t) = self.track(cx) {
            t.apply(&mut run);
        }
        Some(run)
    }

    /// The task's threads, when its runs are live ones.
    fn track<'a>(&self, cx: &'a App) -> Option<&'a Track> {
        let rounds = self.rounds.read(cx).value.as_ref()?;
        rounds.tasks.get(&self.task)?.track.as_ref()
    }

    /// The run's record as it replays.
    fn record<'a>(&self, cx: &'a App) -> Option<&'a State> {
        if let Some((p, ..)) = &self.live {
            return Some(&p.read(cx).state);
        }
        let rounds = self.rounds.read(cx).value.as_ref()?;
        rounds.records.get(&(self.task.clone(), self.round.clone()))
    }

    /// "new · open": the finding's mark in this round and where its thread stands.
    fn mark(&self, id: &str, cx: &App) -> Option<(String, Fate)> {
        let (thread, mark) = self.track(cx)?.of(&self.round, id)?;
        let mut text = format!("{} · {}", mark.text(), thread.fate.text());
        let rounds = self.rounds.read(cx).value.as_ref();
        if thread.fate == Fate::FixReady
            && rounds
                .and_then(|r| r.tasks.get(&self.task))
                .is_some_and(|t| t.due)
        {
            text.push_str(" · re-check due");
        }
        if let Some(why) = &thread.past {
            text.push_str(&format!(" · dismissed nearby before: {why}"));
        }
        Some((text, thread.fate.clone()))
    }

    fn shows_findings(&self, cx: &App) -> bool {
        self.mode == 2
            && self.run(cx).is_some_and(|run| {
                !run.findings.is_empty()
                    || !run.set_aside.is_empty()
                    || !self.record(cx).is_some_and(super::outcome::has)
            })
    }

    fn dispose(
        &mut self,
        id: &str,
        d: Disposition,
        why: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reason.take().is_some() {
            window.focus(&self.findings_focus, cx);
            cx.notify();
        }
        let run = CouncilRef {
            repo: self.repo.clone(),
            task: self.task.clone(),
            run: self.round.clone(),
        };
        let action = CouncilAction::Dispose {
            finding: id.into(),
            disposition: d,
            reason: why,
        };
        let t = super::live::current_route(&self.scope, cx).council_action(cx, run, action);
        super::live::report(t, cx);
    }

    /// Whether `id` takes a Fix now, and its card, when selected, is not already on its way.
    fn can_fix(&self, id: &str, cx: &App) -> bool {
        if self.read_only {
            return false;
        }
        let idle = self.fixes.get(id).is_none_or(|(c, _)| c.read(cx).idle());
        let task = (self.rounds.read(cx).value.as_ref()).and_then(|r| r.tasks.get(&self.task));
        let ids = [&*self.repo, &self.task, &self.round, id];
        idle && (self.record(cx))
            .is_some_and(|s| super::fix::fixable(&self.scope, ids, s, task, cx))
    }

    fn open_finding_file(&self, f: &Finding, window: &mut Window, cx: &mut App) {
        if f.file.is_empty() {
            return;
        }
        let doc = Doc::File(kernel::doc::Location {
            repo: self.repo.clone(),
            rev: self
                .read_only
                .then(|| self.range.as_ref().map(|(_, head)| head.clone()))
                .flatten(),
            path: f.file.clone(),
            line: (f.line > 0).then_some(f.line),
            doc: None,
        });
        if self.read_only {
            crate::dock::open_archived(doc, window, cx);
        } else if Workspace::get(cx).scope().id() == self.scope.id() {
            Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
        }
    }

    fn open_fix(&mut self, from_row: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.as_deref()
            && self.can_fix(id, cx)
            && let Some((c, _)) = self.fixes.get(id)
        {
            c.update(cx, |c, cx| c.open(from_row, window, cx));
        }
    }

    fn ask_reason(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Why dismiss it?"));
        input.update(cx, |s, cx| s.focus(window, cx));
        self.reason = Some((id, input));
        cx.notify();
    }

    fn confirm_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, input)) = self.reason.as_ref() {
            let (id, why) = (id.clone(), Some(input.read(cx).value().to_string()));
            self.dispose(&id, Disposition::Dismissed, why, window, cx);
        }
    }

    fn cancel_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reason.take().is_some() {
            window.focus(&self.findings_focus, cx);
            cx.notify();
        }
    }

    fn matches_filter(&self, f: &Finding, cx: &App) -> bool {
        match self.filter {
            FindingsFilter::All => true,
            FindingsFilter::Open => self
                .mark(&f.id, cx)
                .is_none_or(|(_, fate)| matches!(fate, Fate::Open | Fate::FixReady)),
            FindingsFilter::Verified => {
                matches!(f.verdict.as_deref(), Some("confirmed" | "refined"))
            }
        }
    }

    fn visible_findings(&self, run: &Run, cx: &App) -> Vec<Finding> {
        let mut out: Vec<_> = ["critical", "major", "minor"]
            .into_iter()
            .flat_map(|s| {
                run.findings
                    .iter()
                    .filter(move |f| f.severity == s && self.matches_filter(f, cx))
            })
            .cloned()
            .collect();
        if self.show_aside {
            out.extend(run.set_aside.iter().cloned());
        }
        out
    }

    fn step_finding(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(run) = self.run(cx) else { return };
        let items = self.visible_findings(&run, cx);
        if items.is_empty() {
            return;
        }
        let next = match self
            .selected
            .as_deref()
            .and_then(|id| items.iter().position(|f| f.id == id))
        {
            Some(i) => (i as isize + delta).clamp(0, items.len() as isize - 1) as usize,
            None if delta > 0 => 0,
            None => items.len() - 1,
        };
        self.select(&items[next], cx);
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.selected_data = None;
        self.markdown = None;
        self.diff = None;
        let key = selection_key(self.scope.id(), &self.repo, &self.task, &self.round);
        kernel::ui_state::set(&key, Option::<String>::None, cx);
    }

    fn set_filter(&mut self, filter: FindingsFilter, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = filter;
        window.focus(&self.findings_focus, cx);
        if let Some(run) = self.run(cx) {
            let items = self.visible_findings(&run, cx);
            if !self
                .selected
                .as_deref()
                .is_some_and(|id| items.iter().any(|f| f.id == id))
            {
                match items.first() {
                    Some(f) => self.select(f, cx),
                    None => self.clear_selection(cx),
                }
            }
        }
        cx.notify();
    }

    /// The detail's action bar for a finding of a live run: its mark, then Fix…, Dismiss… with
    /// its reason and Defer, or Reopen.
    fn actions(&self, f: &Finding, cx: &Context<Self>) -> Option<AnyElement> {
        let (text, fate) = self.mark(&f.id, cx)?;
        let verified = self.record(cx)?.found(&f.id)?.verdict.is_some();
        let id = f.id.clone();
        let mut row = div()
            .flex()
            .flex_wrap()
            .gap(space::SM)
            .items_center()
            .child(
                div()
                    .id("council.disposition")
                    .test_support()
                    .aria_label(text.clone())
                    .min_w_0()
                    .mr(space::XS)
                    .truncate()
                    .text_size(text::small())
                    .text_color(theme(cx).muted)
                    .child(text),
            );
        if self.read_only {
            return Some(row.into_any_element());
        }
        if self.can_fix(&f.id, cx)
            && let Some((card, _)) = self.fixes.get(&f.id)
        {
            row = row.child(
                ui::primary_button("council.fix", "Fix…", cx)
                    .test_support()
                    .track_focus(&card.read(cx).trigger)
                    .on_hint_click(cx.listener(|v, _, window, cx| v.open_fix(false, window, cx))),
            );
        }
        match fate {
            Fate::Open | Fate::FixReady => {
                let reason = (self.reason.as_ref()).filter(|(r, _)| *r == f.id);
                row = match reason {
                    Some((_, input)) => row
                        .child(
                            div()
                                .w(theme::graph::CHART)
                                .capture_action(cx.listener(|v, _: &Enter, window, cx| {
                                    v.confirm_dismiss(window, cx);
                                    cx.stop_propagation();
                                }))
                                .capture_action(cx.listener(|v, _: &Escape, window, cx| {
                                    v.cancel_dismiss(window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(ui::input(input, cx)),
                        )
                        .child(
                            ui::button("council.dismiss.confirm", "Dismiss", cx)
                                .test_support()
                                .on_hint_click(cx.listener(|v, _, window, cx| {
                                    v.confirm_dismiss(window, cx);
                                })),
                        )
                        .child(
                            ui::quiet_button("council.dismiss.cancel", "Cancel", cx)
                                .test_support()
                                .on_hint_click(cx.listener(|v, _, window, cx| {
                                    v.cancel_dismiss(window, cx);
                                })),
                        ),
                    None => row.child(
                        ui::button("council.dismiss", "Dismiss…", cx)
                            .test_support()
                            .on_hint_click(cx.listener(move |v, _, window, cx| {
                                v.ask_reason(id.clone(), window, cx)
                            })),
                    ),
                };
                if verified {
                    let id = f.id.clone();
                    row = row.child(
                        ui::button("council.defer", "Defer", cx)
                            .test_support()
                            .on_hint_click(cx.listener(move |v, _, window, cx| {
                                v.dispose(&id, Disposition::Deferred, None, window, cx);
                            })),
                    );
                }
            }
            Fate::Dismissed(_) | Fate::Deferred => {
                if matches!(fate, Fate::Deferred) {
                    let text = track::techdebt(f, &self.round);
                    row = row.child(
                        ui::button("council.defer.copy", "Copy TECHDEBT.md row", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                kernel::activity::Activity::global(cx).update(cx, |a, cx| {
                                    a.say("Copied a docs/TECHDEBT.md row", false, cx);
                                });
                            }),
                    );
                }
                row = row.child(
                    ui::button("council.reopen", "Reopen", cx)
                        .test_support()
                        .on_hint_click(cx.listener(move |v, _, window, cx| {
                            v.dispose(&id, Disposition::Open, None, window, cx)
                        })),
                );
            }
            Fate::Fixed => {}
        }
        Some(row.into_any_element())
    }

    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        let key = selection_key(self.scope.id(), &self.repo, &self.task, &self.round);
        let id: Option<String> = kernel::ui_state::get(&key, cx);
        if let Some(id) = id {
            // The run as the view draws it: a live run's state leads its record's reload.
            let run = self.run(cx);
            let run = run.as_ref();
            let range = run.and_then(|r| r.reviewed_range.clone());
            let f = run
                .and_then(|r| {
                    r.findings
                        .iter()
                        .chain(&r.set_aside)
                        .chain(&r.stages.merged)
                        .chain(&r.stages.raw)
                        .find(|f| f.id == id)
                })
                .cloned();
            match f {
                Some(f) if self.selected_data.as_ref() != Some(&f) || self.range != range => {
                    let mode = self.mode;
                    self.select(&f, cx);
                    self.mode = mode;
                    kernel::ui_state::set("council.mode", mode, cx);
                }
                None if run.is_some() => self.clear_selection(cx),
                _ => {}
            }
        }
    }

    pub fn select(&mut self, f: &Finding, cx: &mut Context<Self>) {
        self.flow_selection = None;
        let run = self.run(cx);
        let run = run.as_ref();
        let range = run.and_then(|r| r.reviewed_range.clone());
        if run.is_some_and(|r| r.set_aside.iter().any(|a| a.id == f.id)) {
            self.show_aside = true;
        }
        if !self.read_only && self.record(cx).is_some() && !self.fixes.contains_key(&f.id) {
            let ids = [&*self.repo, &self.task, &self.round, &f.id];
            let card = cx.new(|cx| {
                super::fix::FixCard::new(
                    self.scope.clone(),
                    ids,
                    self.rounds.resource().clone(),
                    cx,
                )
            });
            let watch = cx.observe(&card, |_, _, cx| cx.notify());
            self.fixes.insert(f.id.clone(), (card, watch));
        }
        self.selected = Some(f.id.clone());
        self.selected_data = Some(f.clone());
        self.mode = 2;
        kernel::ui_state::set("council.mode", self.mode, cx);
        kernel::ui_state::set(
            &selection_key(self.scope.id(), &self.repo, &self.task, &self.round),
            &f.id,
            cx,
        );
        let links = Links::Agent {
            folder: self.repo.clone().into(),
            rev: range.as_ref().map(|(_, head)| head.clone()),
        };
        let body = format!(
            "{}\n\n{}",
            f.body,
            if f.fix.is_empty() {
                String::new()
            } else {
                format!("### Suggested fix\n\n{}", f.fix)
            }
        );
        let scope = self.scope.clone();
        let opts = markdown_options_in(scope, links, MarkdownMode::Inline, true);
        self.markdown = Some(cx.new(|cx| Markdown::new(body, opts, cx)));
        self.range = range.clone();
        let (left, right) = range.map_or((Side::Head, Side::Worktree), |(a, b)| {
            (Side::Rev { rev: a }, Side::Rev { rev: b })
        });
        let doc = DiffDoc {
            repo: self.repo.clone(),
            path: f.file.clone(),
            orig_path: None,
            left,
            right,
        };
        self.diff = Some(cx.new(|cx| {
            let mut d = DiffView::new(doc, DiffOptions::default(), cx);
            d.reveal_line(f.line, cx);
            d
        }));
        cx.notify();
    }

    fn findings(&self, run: &Run, window: &Window, cx: &Context<Self>) -> AnyElement {
        let selected = self.selected_data.as_ref();
        let range_note = run.reviewed_range.as_ref().map_or_else(
            || "Archive has no pinned revisions. Diff: HEAD → working tree.".into(),
            |(a, b)| format!("Reviewed range: {a}..{b}"),
        );
        let t = theme(cx);
        let row = |f: &Finding| {
            let on = self.selected.as_ref() == Some(&f.id);
            let fate = self.mark(&f.id, cx).map(|(_, fate)| fate);
            let ids = [&*self.repo, &self.task, &self.round, &f.id];
            let running = kernel::council::fixes::find_in(self.scope.id(), &ids.into(), cx)
                .is_some_and(|x| {
                    use kernel::council::fixes::Phase;
                    matches!(
                        x.read(cx).phase,
                        Phase::Making | Phase::Working | Phase::Checking
                    )
                });
            let verdict = f.verdict.as_deref().unwrap_or("unverified");
            let said = match &fate {
                Some(fate) => format!("{verdict} · {}", fate.text()),
                None => verdict.to_string(),
            };
            let show_mark = verdict != "unverified" || !matches!(fate, None | Some(Fate::Open));
            let short_mark = match &fate {
                Some(Fate::Fixed) => "fixed",
                Some(Fate::FixReady) => "fix ready",
                Some(Fate::Dismissed(_)) => "dismissed",
                Some(Fate::Deferred) => "deferred",
                None | Some(Fate::Open) => verdict,
            };
            let full_loc = if f.file.is_empty() {
                String::new()
            } else if f.line > 0 {
                format!("{}:{}", f.file, f.line)
            } else {
                f.file.clone()
            };
            let tip = SharedString::from(if full_loc.is_empty() {
                format!("{}\n{} · {said}", f.title, f.severity)
            } else {
                format!("{}\n{full_loc} · {} · {said}", f.title, f.severity)
            });
            let small = |id: SharedString, icon: ui::Icon, title: &'static str| {
                ui::titled(
                    ui::icon_button(id, icon.size(theme::control::SMALL_ICON), cx)
                        .h(theme::council::status_button())
                        .min_w(theme::council::status_button())
                        .px(space::XXS),
                    title,
                )
                .test_support()
            };
            let mut actions = div().flex().gap(space::XS);
            let row_trigger = self
                .fixes
                .get(&f.id)
                .map(|(card, _)| &card.read(cx).row_trigger);
            if !f.file.is_empty() {
                let finding = f.clone();
                let id = SharedString::from(format!("council.row.open.{}", f.id));
                actions = actions.child(small(id, ui::Icon::File, "Open").on_hint_click(
                    cx.listener(move |v, _, window, cx| {
                        cx.stop_propagation();
                        v.select(&finding, cx);
                        v.open_finding_file(&finding, window, cx);
                    }),
                ));
            }
            if self.can_fix(&f.id, cx) {
                let finding = f.clone();
                let id = SharedString::from(format!("council.row.fix.{}", f.id));
                actions = actions.child(
                    small(id, ui::Icon::Edit, "Fix…")
                        .when_some(row_trigger, |b, trigger| b.track_focus(trigger))
                        .on_hint_click(cx.listener(move |v, _, window, cx| {
                            cx.stop_propagation();
                            v.select(&finding, cx);
                            v.open_fix(true, window, cx);
                        })),
                );
            }
            if !self.read_only && matches!(fate, Some(Fate::Open | Fate::FixReady)) {
                let finding = f.clone();
                let id = SharedString::from(format!("council.row.dismiss.{}", f.id));
                actions = actions.child(small(id, ui::Icon::Close, "Dismiss…").on_hint_click(
                    cx.listener(move |v, _, window, cx| {
                        cx.stop_propagation();
                        v.select(&finding, cx);
                        v.ask_reason(finding.id.clone(), window, cx);
                    }),
                ));
            }
            let ground = if on {
                t.active_bg
            } else {
                t.panel_bg.blend(t.hover)
            };
            let marks = div()
                .flex()
                .flex_none()
                .items_center()
                .min_h(theme::council::status_button())
                .max_w(theme::control::repo_chip_max())
                .overflow_hidden()
                .gap(space::XS)
                .text_size(text::small())
                .text_color(t.muted)
                .when(!f.file.is_empty(), |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("council.location.{}", f.id)))
                            .test_support()
                            .aria_label(full_loc)
                            .min_w_0()
                            .truncate()
                            .font_family(theme::mono(cx))
                            .child(short_location(&f.file, f.line)),
                    )
                })
                .when(show_mark, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("council.mark.{}", f.id)))
                            .test_support()
                            .aria_label(said.clone())
                            .flex_none()
                            .max_w(theme::rail::SUB_RIGHT_NARROW_MAX)
                            .min_w_0()
                            .truncate()
                            .child(short_mark.to_string()),
                    )
                });
            let finding = f.clone();
            ui::row(
                SharedString::from(format!("council.finding.{}", f.id)),
                on,
                cx,
            )
            .test_support()
            .aria_selected(on)
            .aria_label(format!("{} · {verdict} · {}", f.severity, f.title))
            .aria_description(tip.clone())
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .group(ui::HOVER)
            .w_full()
            .flex_none()
            .h(theme::room::row())
            .gap(space::SM)
            .px(space::MD)
            .py(space::XS)
            .when(
                matches!(fate, Some(Fate::Dismissed(_) | Fate::Deferred)),
                |r| r.opacity(0.55),
            )
            .child(ui::dot(severity(&f.severity, cx)))
            .child(
                div()
                    .id("title")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(f.title.clone()),
            )
            .when(running, |d| d.child(ui::spinner(t.accent)))
            .child(ui::hover_slot_pinned(
                marks,
                actions,
                ground,
                row_trigger.is_some_and(|trigger| trigger.is_focused(window)),
            ))
            .on_hint_click(cx.listener(move |v, _, window, cx| {
                window.focus(&v.findings_focus, cx);
                v.select(&finding, cx);
            }))
        };
        let filtered: Vec<&Finding> = run
            .findings
            .iter()
            .filter(|f| self.matches_filter(f, cx))
            .collect();
        let view = cx.entity().downgrade();
        let filter_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .px(space::SM)
            .pb(space::XS)
            .child(ui::segmented(
                "council.findings.filter",
                &[
                    (FindingsFilter::All, "All"),
                    (FindingsFilter::Open, "Open"),
                    (FindingsFilter::Verified, "Verified"),
                ],
                self.filter,
                move |filter, window, cx| {
                    let _ = view.update(cx, |v, cx| v.set_filter(filter, window, cx));
                },
                cx,
            ));
        let mut first_group = true;
        let list = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(filter_bar)
            .child(
                div()
                    .id("council.findings.list")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .pr(space::SM)
                    .overflow_y_scroll()
                    .children(["critical", "major", "minor"].into_iter().map(|s| {
                        let has = filtered.iter().any(|f| f.severity == s);
                        let top = if has && first_group {
                            first_group = false;
                            space::XS
                        } else {
                            space::SM
                        };
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .overflow_hidden()
                            .when(has, |d| {
                                d.child(
                                    div()
                                        .px(space::MD)
                                        .pt(top)
                                        .pb(space::XXS)
                                        .text_size(text::label())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme(cx).muted)
                                        .child(s.to_uppercase()),
                                )
                            })
                            .children(
                                filtered
                                    .iter()
                                    .copied()
                                    .filter(|f| f.severity == s)
                                    .map(row),
                            )
                    }))
                    .when(filtered.is_empty() && !run.findings.is_empty(), |d| {
                        d.child(
                            div()
                                .id("council.findings.empty")
                                .test_support()
                                .px(space::MD)
                                .py(space::SM)
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child("No matching findings"),
                        )
                    })
                    .when(!run.set_aside.is_empty(), |d| {
                        d.child(
                            ui::row("council.setAside", self.show_aside, cx)
                                .test_support()
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .truncate()
                                        .child(format!("Set aside ({})", run.set_aside.len())),
                                )
                                .on_hint_click(cx.listener(|v, _, _, cx| {
                                    v.show_aside = !v.show_aside;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(self.show_aside, |d| {
                        d.children(run.set_aside.iter().map(row))
                    }),
            );
        let fix_form = selected
            .and_then(|f| self.fixes.get(&f.id))
            .map(|(c, _)| c.clone())
            .filter(|c| !c.read(cx).idle());
        let detail = div()
            .id("council.findings.detail")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .px(GAP)
            .overflow_y_scroll()
            .gap(GAP)
            .when_some(selected, |d, f| {
                let verdict = f.verdict.as_deref().unwrap_or("unverified");
                let where_text = SharedString::from(format!("{}:{}", f.file, f.line));
                let where_tip = where_text.clone();
                d.child(
                    div()
                        .flex_none()
                        .min_w_0()
                        .text_size(text::heading())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(f.title.clone()),
                )
                .child(
                    div()
                        .id("council.detail.meta")
                        .test_support()
                        .flex()
                        .flex_none()
                        .w_full()
                        .items_center()
                        .gap(space::XS)
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(
                            div()
                                .flex_none()
                                .child(format!("{} · {verdict} ·", f.severity)),
                        )
                        .child({
                            let open_finding = f.clone();
                            let tip: SharedString = if f.file.is_empty() {
                                where_tip
                            } else {
                                format!("Open {where_tip}").into()
                            };
                            div()
                                .id("council.detail.location")
                                .test_support()
                                .min_w_0()
                                .truncate()
                                .font_family(theme::mono(cx))
                                .when(!f.file.is_empty(), |d| {
                                    d.cursor_pointer()
                                        .text_color(t.accent)
                                        .hover(|s| s.underline())
                                        .on_hint_click(cx.listener(move |v, _, window, cx| {
                                            v.open_finding_file(&open_finding, window, cx);
                                        }))
                                })
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .child(where_text)
                        })
                        .when(!f.sources.is_empty(), |d| {
                            let from = SharedString::from(format!("· {}", f.sources.join(", ")));
                            let tip = from.clone();
                            d.child(
                                div()
                                    .id("council.detail.sources")
                                    .test_support()
                                    .max_w(theme::council::sources_max())
                                    .min_w_0()
                                    .truncate()
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tip.clone()).build(window, cx)
                                    })
                                    .child(from),
                            )
                        }),
                )
                .children(self.actions(f, cx))
                .when(fix_form.is_none(), |d| {
                    d.children(self.fixes.get(&f.id).map(|(c, _)| c.clone()))
                })
            })
            .when_some(self.markdown.clone(), |d, m| {
                d.child(
                    div()
                        .flex_none()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .child(m),
                )
            });
        let line = theme(cx).line;
        let diff = self.diff.clone().map(|diff| {
            ui::pane("council.findings.diff", Edge::Top, 360., 120., 1400.)
                .named("Finding diff divider")
                .max_h(gpui_kit::relative(0.45))
                .flex()
                .flex_col()
                .gap(space::SM)
                .pt(GAP)
                .px(GAP)
                .border_t_1()
                .border_color(line)
                .child(
                    div()
                        .id("council.diff.range")
                        .test_support()
                        .aria_label(range_note.clone())
                        .flex_none()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .text_color(theme(cx).muted)
                        .child(range_note),
                )
                .child(
                    div()
                        .id("council.diff")
                        .test_support()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .child(diff),
                )
        });
        div()
            .id("council.findings")
            .test_support()
            .track_focus(&self.findings_focus)
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                let m = &e.keystroke.modifiers;
                if m.control || m.alt || m.platform || !crate::keymap::navigating(window) {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "j" | "down" => {
                        v.step_finding(1, cx);
                        cx.stop_propagation();
                    }
                    "k" | "up" => {
                        v.step_finding(-1, cx);
                        cx.stop_propagation();
                    }
                    "enter" if v.findings_focus.is_focused(window) => {
                        if let Some(f) = v.selected_data.clone() {
                            v.open_finding_file(&f, window, cx);
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(
                ui::pane("council.findings.list", Edge::Right, 320., 200., 700.)
                    .named("Findings list divider")
                    .max_w(gpui_kit::relative(0.45))
                    .h_full()
                    .border_r_1()
                    .border_color(line)
                    .child(list),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .overflow_hidden()
                    .child(div().flex_1().min_h_0().child(detail))
                    .when_some(fix_form, |d, form| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_none()
                                .min_h_0()
                                .max_h(gpui_kit::relative(0.55))
                                .overflow_hidden()
                                .px(GAP)
                                .pb(GAP)
                                .child(form),
                        )
                    })
                    .children(diff),
            )
            .into_any_element()
    }
}

impl RunView {
    /// The round's band: its mode, subject, state, counts and the view switch, then its facts.
    fn band(&self, run: &Run, record: Option<&State>, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let live = self.live.as_ref().map(|(p, ..)| p.read(cx));
        let started = record.and_then(|s| s.started.as_ref());
        let title = started.map_or(run.task.clone(), |s| {
            let mut mode = s.mode.replace('-', " ");
            if let Some(c) = mode.get_mut(..1) {
                c.make_ascii_uppercase();
            }
            mode
        });
        let subject = started.map(|s| &s.subject);
        let chips = subject.filter(|s| matches!(s.of, Of::Branch | Of::Mr { .. }));
        let (state, ink) = match (live.map(|p| &p.phase), record) {
            (Some(live::Phase::Failed(_)), _) => ("Failed", t.error),
            (Some(live::Phase::Preparing | live::Phase::Running | live::Phase::Ending), _) => {
                ("Running", t.accent)
            }
            (_, Some(s)) => match &s.ended {
                None => ("Interrupted", t.warning),
                Some(End::Done {
                    gate: Some(Gate::Ship),
                }) => ("Ship", t.success),
                Some(End::Done {
                    gate: Some(Gate::Block),
                }) => ("Do not ship", t.error),
                Some(End::Done {
                    gate: Some(Gate::Incomplete),
                }) => ("Incomplete", t.warning),
                Some(End::Done { gate: None }) => ("Done", t.success),
                Some(End::Cancelled) => ("Cancelled", t.muted),
                Some(End::Failed { .. }) => ("Failed", t.error),
                Some(End::Interrupted) => ("Interrupted", t.warning),
            },
            (_, None) => ("Done", t.success),
        };
        let ms = match record {
            Some(s) if s.at > 0 => {
                let to = match s.ended {
                    Some(_) => s.last,
                    None => detached_core::council::record::now(),
                };
                (to - s.at).max(0) as u64
            }
            _ => run.duration_ms,
        };
        let duration = (ms > 0).then(|| format!("{}m {:02}s", ms / 60_000, ms / 1000 % 60));
        let tokens = live.map_or(run.tokens, |p| p.tokens(cx));
        let at = subject.map(|s| format!("at {}", &s.head_sha[..s.head_sha.len().min(8)]));
        let all = run.participants.len();
        let reported = run.participants.iter().filter(|p| !p.degraded).count();
        let facts: Vec<String> = [
            Some(run.round.clone()),
            at,
            (!run.profile.is_empty()).then(|| run.profile.clone()),
            duration,
            Some(format!("{} tokens", super::live::tokens(tokens))),
        ]
        .into_iter()
        .flatten()
        .collect();
        let reported_text = SharedString::from(format!("{reported}/{all} reported"));
        let reported_tip = SharedString::from(
            run.participants
                .iter()
                .map(participant_label)
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let chip = |id: &'static str, b: &str| {
            let text = SharedString::from(b.to_string());
            let tip = text.clone();
            div()
                .id(id)
                .min_w_0()
                .truncate()
                .px(space::SM)
                .rounded(theme::radius::KBD)
                .bg(t.selected_inactive)
                .font_family(theme::mono(cx))
                .text_size(text::small())
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(text)
        };
        let title_tip = SharedString::from(title.clone());
        let view = cx.entity().downgrade();
        let modes = ui::segmented(
            "council.modes",
            &[(0usize, "Flow"), (1, "Timeline"), (2, "Findings")],
            self.mode,
            move |mode, _, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.mode = mode;
                    kernel::ui_state::set("council.mode", mode, cx);
                    cx.notify();
                });
            },
            cx,
        )
        .flex_none()
        .test_support();
        ui::band(div(), cx)
            .id("council.header")
            .test_support()
            .flex()
            .flex_col()
            .flex_none()
            .justify_center()
            .gap(space::XXS)
            .min_h(theme::council::header_min())
            .px(space::LG)
            .py(space::SM)
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .gap(space::MD)
                            .child(
                                div()
                                    .id("council.title")
                                    .test_support()
                                    .min_w_0()
                                    .max_w(theme::council::title_max())
                                    .truncate()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(title_tip.clone()).build(window, cx)
                                    })
                                    .child(title),
                            )
                            .children(chips.map(|s| {
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .items_center()
                                    .gap(space::XS)
                                    .child(chip("council.branch", &s.branch))
                                    .child(div().flex_none().text_color(t.muted).child("→"))
                                    .child(chip("council.base", &s.base))
                            }))
                            .child(
                                div()
                                    .id("council.state")
                                    .test_support()
                                    .aria_label(state)
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::SM)
                                    .text_size(text::small())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(ink)
                                    .child(ui::dot(ink))
                                    .child(state),
                            )
                            .child(div().flex_none().child(count_badges(run.counts(), cx))),
                    )
                    .child(modes),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(space::XS)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(div().min_w_0().truncate().child(facts.join(" · ")))
                    .when(all > 0, |d| {
                        let tip = reported_tip.clone();
                        d.child(div().flex_none().child("·")).child(
                            div()
                                .id("council.reported")
                                .test_support()
                                .flex_none()
                                .aria_label(reported_text.clone())
                                .aria_description(reported_tip)
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .child(reported_text),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for RunView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.read_only {
            let run = live::find_in(self.scope.id(), cx, &self.repo, &self.task, &self.round);
            if run.as_ref() != self.live.as_ref().map(|(p, ..)| p) {
                self.live = run.map(|p| Self::attach_live(p, cx));
            }
        }
        self.sync_selection(cx);
        let run = self.run(cx);
        let compare = self.track(cx).and_then(|t| t.compare(&self.round));
        let resource = self.rounds.read(cx);
        let error = resource.error.clone();
        let record = self.record(cx).cloned();
        let mut band = None;
        let mut content = div()
            .id("council.content")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .gap(space::SM);
        if let Some(run) = run {
            let has_findings = !run.findings.is_empty() || !run.set_aside.is_empty();
            let outcome =
                (record.as_ref()).and_then(|s| super::outcome::render(s, &run, !has_findings, cx));
            let show_findings = has_findings || outcome.is_none();
            if self.selected.is_none()
                && self.mode == 2
                && let Some(f) = self.visible_findings(&run, cx).first()
            {
                self.select(f, cx);
            }
            band = Some(self.band(&run, record.as_ref(), cx));
            let troubled: Vec<_> = if self.live.is_none() {
                run.participants
                    .iter()
                    .filter(|p| p.degraded || !p.cause.is_empty())
                    .collect()
            } else {
                Vec::new()
            };
            content = content
                .when_some(error, |d, e| {
                    d.child(
                        div()
                            .id("council.stale")
                            .test_support()
                            .aria_label(e.clone())
                            .text_color(theme(cx).error)
                            .child(e),
                    )
                })
                .when_some(compare, |d, c| {
                    d.child(
                        div()
                            .id("council.compare")
                            .test_support()
                            .aria_label(c.clone())
                            .flex_none()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .text_color(theme(cx).muted)
                            .child(c),
                    )
                })
                .when_some(self.live.as_ref(), |d, (p, ..)| {
                    d.child(super::live::header(p, cx))
                })
                .children(record.and_then(|state| {
                    let edit = (!self.read_only).then(|| (&self.scope, cx.weak_entity()));
                    super::live::record_actions(
                        [&self.repo, &self.task, &self.round],
                        &state,
                        self.live.is_some(),
                        self.confirm.as_deref(),
                        edit,
                        |v: &mut RunView, c| v.confirm = c,
                        cx,
                    )
                }))
                .when(!troubled.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .min_w_0()
                            .overflow_hidden()
                            .flex_wrap()
                            .gap(space::SM)
                            .children(troubled.into_iter().enumerate().map(|(i, p)| {
                                let label = participant_label(p);
                                let t = theme(cx);
                                let tip = SharedString::from(label.clone());
                                div()
                                    .id(("council.participant", i))
                                    .test_support()
                                    .aria_label(label)
                                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                    .min_w_0()
                                    .max_w_full()
                                    .h(theme::segment::height())
                                    .px(space::MD)
                                    .flex()
                                    .items_center()
                                    .gap(space::SM)
                                    .rounded(theme::radius::PILL)
                                    .bg(t.hover)
                                    .text_size(text::small())
                                    .child(ui::dot(if p.degraded { t.warning } else { t.success }))
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(p.name.clone()),
                                    )
                                    .when(!p.cause.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(t.warning)
                                                .child(p.cause.clone()),
                                        )
                                    })
                            })),
                    )
                })
                .children(run.warnings.iter().map(|w| {
                    div()
                        .flex_none()
                        .min_w_0()
                        .truncate()
                        .text_color(theme(cx).warning)
                        .child(w.clone())
                }));
            content = content.child(match self.mode {
                0 | 1 => div()
                    .id("council.scroll")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    // The flow and timeline scroll sideways inside: each takes only its own axis.
                    .restrict_scroll_to_axis()
                    .child(if self.mode == 0 {
                        super::flow::render(&run, cx)
                    } else {
                        super::timeline::render(
                            &run,
                            self.timeline_events,
                            &self.timeline_toggle,
                            cx,
                        )
                    })
                    .into_any_element(),
                _ => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap(GAP)
                    .children(outcome)
                    .when(show_findings, |d| d.child(self.findings(&run, window, cx)))
                    .into_any_element(),
            });
        } else {
            content = content.child(error.unwrap_or_else(|| "Loading round…".into()));
        }
        div()
            .id("council.run")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .children(band)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(space::MD)
                    .p(space::SM)
                    .min_w_0()
                    .overflow_hidden()
                    .when_some(self.live.as_ref(), |d, (p, ..)| {
                        d.child(super::live::participants(p, cx))
                    })
                    .child(content),
            )
    }
}
